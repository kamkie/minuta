"""Local, fixed-span speech replay. See docs/BILINGUAL.md for the v1 contract."""

import argparse
from array import array
from bisect import bisect_left
from collections import Counter, defaultdict
import hashlib
import importlib.metadata
import json
from pathlib import Path
import platform
import runpy
import struct
import subprocess
import sys
import threading
import time
import unicodedata
import wave

ROOT = Path(__file__).resolve().parents[1]
DURATIONS = (500, 1000, 2000, 3000, 5000)
UNCLEAR = (None, "mixed", "ambiguous", "silence")


def read_json(path):
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def write_json(path, data):
    with Path(path).open("x", encoding="utf-8") as out:
        json.dump(data, out, ensure_ascii=False, indent=2, allow_nan=False)
        out.write("\n")


def language(value):
    return (isinstance(value, str) and len(value) in (2, 3)
            and value.isascii() and value.isalpha() and value.islower())


def check_text(span, row):
    if "text" in row and not isinstance(row["text"], str):
        raise ValueError(f"{span['id']}: expected text")
    if "words" in row:
        previous = span["start_ms"]
        for word, start, end in row["words"]:
            if (not isinstance(word, str) or not word.strip() or type(start) is not int
                    or type(end) is not int or not previous <= start < end <= span["end_ms"]):
                raise ValueError(f"{span['id']}: invalid word times or text")
            previous = start
        if "text" in row and tokens(row["text"]) != tokens(" ".join(w[0] for w in row["words"])):
            raise ValueError(f"{span['id']}: words disagree with text")


def load_fixture(path):
    fixture = read_json(path)
    if fixture.get("version") != 1 or not fixture.get("spans"):
        raise ValueError("Expected v1 with nonempty spans")
    spans = fixture["spans"]
    ids, speakers, meetings = set(), {}, {}
    source_splits, wav_splits = {}, {}
    for s in spans:
        for key in ("id", "speaker", "meeting", "wav"):
            if not isinstance(s.get(key), str) or not s[key].strip():
                raise ValueError(f"Missing {key}")
        if s["id"] in ids:
            raise ValueError(f"Duplicate span {s['id']}")
        ids.add(s["id"])
        if s["kind"] not in ("natural", "cropped", "synthetic") or s["split"] not in ("tune", "eval"):
            raise ValueError(f"{s['id']}: unknown kind or split")
        if speakers.setdefault(s["speaker"], s["split"]) != s["split"]:
            raise ValueError(f"{s['id']}: speaker occurs in both splits")
        group = (s["split"], s["kind"])
        if meetings.setdefault(s["meeting"], group) != group:
            raise ValueError(f"{s['id']}: meeting crosses groups")
        # A crop can have its own replay ID and file. Bind both meeting IDs
        # to the same split, even if the original appears later in the list.
        source = s.get("source", {})
        if s["kind"] == "cropped" or "source" in s:
            if (not isinstance(source, dict) or not isinstance(source.get("meeting"), str)
                    or not source["meeting"].strip()):
                raise ValueError(f"{s['id']}: expected source.meeting")
        for meeting in (s["meeting"], source.get("meeting", s["meeting"])):
            if source_splits.setdefault(meeting, s["split"]) != s["split"]:
                raise ValueError(f"{s['id']}: source meeting crosses splits")
        s.setdefault("origin_ms", 0)
        s.setdefault("track", 0)
        if (s["channel"] not in ("mic", "system")
                or any(type(s[k]) is not int or s[k] < 0 for k in ("start_ms", "end_ms", "origin_ms", "track"))
                or s["start_ms"] < s["origin_ms"] or not 0 < s["end_ms"] - s["start_ms"] <= 8000):
            raise ValueError(f"{s['id']}: invalid channel or time range")
        if s["language"] not in UNCLEAR and not language(s["language"]):
            raise ValueError(f"{s['id']}: invalid language")
        if ("switch_from" in s and (not language(s["switch_from"]) or s["switch_from"] == s["language"]
                                    or not language(s["language"]))):
            raise ValueError(f"{s['id']}: invalid switch")
        if (type(s.get("first_reply", False)) is not bool or not isinstance(s.get("tags", []), list)
                or not all(isinstance(t, str) for t in s.get("tags", []))):
            raise ValueError(f"{s['id']}: invalid annotation")
        check_text(s, s)
        if "word_speakers" in s and len(s["word_speakers"]) != len(s["words"]):
            raise ValueError(f"{s['id']}: one speaker per word required")
        for start, end, speaker in s.get("activity", []):
            if not s["start_ms"] <= start < end <= s["end_ms"]:
                raise ValueError(f"{s['id']}: invalid activity range")
            if speakers.setdefault(speaker, s["split"]) != s["split"]:
                raise ValueError(f"{s['id']}: activity speaker crosses splits")
        for speaker in s.get("word_speakers", []):
            if speakers.setdefault(speaker, s["split"]) != s["split"]:
                raise ValueError(f"{s['id']}: word speaker crosses splits")
        wav = (Path(path).parent / s["wav"]).resolve()
        if wav_splits.setdefault(wav, s["split"]) != s["split"]:
            raise ValueError(f"{s['id']}: WAV crosses splits")
        s["wav"] = str(wav)
    spans.sort(key=lambda s: (s["meeting"], s["start_ms"], s["channel"], s["id"]))
    last = {}
    for s in spans:
        key = (s["meeting"], s["channel"])
        if last.get(key, 0) > s["start_ms"]:
            raise ValueError(f"{s['id']}: overlapping spans on one channel")
        last[key] = s["end_ms"]
    return spans


def pcm24(span):
    """Exact mono PCM16 bytes sent to the production worker."""
    count = (span["end_ms"] - span["start_ms"]) * 24
    track = span["track"]
    with wave.open(span["wav"], "rb") as wav:
        channels = wav.getnchannels()
        if (wav.getframerate() != 24000 or wav.getsampwidth() != 2
                or channels not in (1, 2) or track >= channels):
            raise ValueError(f"{span['id']}: expected 24 kHz mono/stereo PCM16 and valid track")
        wav.setpos((span["start_ms"] - span["origin_ms"]) * 24)
        data = wav.readframes(count)
    if len(data) != count * channels * 2:
        raise ValueError(f"{span['id']}: truncated span")
    return data if channels == 1 else array("h", data)[track::channels].tobytes()


def pcm16(span):
    """Match cohere.py's integer truncation before its one-second padding."""
    audio = array("h")
    for a, b, c in struct.iter_unpack("<hhh", pcm24(span)):
        audio.append(int((2*a + b) / 3))
        audio.append(int((b + 2*c) / 3))
    if sys.byteorder == "big":
        audio.byteswap()
    return audio.tobytes()


def fixture_sha256(spans):
    digest = hashlib.sha256()
    for s in spans:
        annotation = {k: v for k, v in s.items() if k != "wav"}
        digest.update(json.dumps(annotation, sort_keys=True, separators=(",", ":")).encode())
        digest.update(hashlib.sha256(pcm24(s)).digest())
    return digest.hexdigest()


def tokens(text):
    words = unicodedata.normalize("NFC", text).casefold().split()
    return [word for raw in words if (word := "".join(c for c in raw if c.isalnum()))]


def transcript(row, start, end):
    if "words" in row:
        return tokens(" ".join(w for w, a, _ in row["words"] if start <= a < end))
    if "text" in row:
        return tokens(row["text"])
    return None


def errors(reference, hypothesis):
    costs = list(range(len(hypothesis) + 1))
    for i, word in enumerate(reference, 1):
        step = [i]
        for j, candidate in enumerate(hypothesis, 1):
            step.append(min(costs[j] + 1, step[-1] + 1, costs[j-1] + (word != candidate)))
        costs = step
    return costs[-1]


def usable(row, partial):
    return "words" in row or ("text" in row and (not partial or not tokens(row["text"])))


def word_score(span, prediction, start, end, support=None):
    """A clipped row requires word onset times on both sides, unless empty."""
    counts = Counter(rows=1)
    ref = transcript(span, start, end)
    hyp = transcript(prediction, start, end)
    partial = start > span["start_ms"] or end < span["end_ms"]
    counts["partial"] = int(partial)
    if not usable(span, partial):
        counts["reference_unavailable"] = 1
    elif not usable(prediction, partial):
        counts["prediction_unavailable"] = 1
        counts["unscored_words"] = len(ref)
    elif support is not None and (span["id"], partial) not in support:
        counts.update(excluded=1, excluded_words=len(ref))
    else:
        counts.update(scored=1, words=len(ref), errors=errors(ref, hyp),
                      exact=int(ref == hyp), omissions=int(bool(ref) and not hyp))
    counts["partial_unscored"] = int(partial and not counts["scored"])
    return counts


def predictions_by_id(spans, predictions):
    index = {s["id"]: s for s in spans}
    found = {}
    for p in predictions:
        key = p["id"]
        if key in found or key not in index:
            raise ValueError(f"Unknown or duplicate prediction {key}")
        span = index[key]
        check_text(span, p)
        if p.get("language") is not None and not language(p["language"]):
            raise ValueError(f"{key}: invalid decision")
        if "detected_ms" in p and (not p.get("language") or type(p["detected_ms"]) is not int
                                   or p["detected_ms"] < span["start_ms"]):
            raise ValueError(f"{key}: invalid detection time")
        found[key] = p
    return found


def events(rows, found, support=None):
    """Evaluate in meeting order before grouping so a speaker change retains context."""
    previous = None
    previous_reference = None
    starts = [s["start_ms"] for s in rows]
    changes = sorted({s["start_ms"] for s in rows if "switch_from" in s})
    cutoffs = dict(zip(changes, changes[1:] + [float("inf")]))
    for i, s in enumerate(rows):
        p = found.get(s["id"], {})
        target, label = s["language"], p.get("language")
        clear = language(target)
        counts = Counter(spans=1, missing_prediction=int(not p), clear=int(clear),
                         unavailable=int("language" not in p),
                         abstentions=int("language" in p and label is None),
                         decisions=int(label is not None))
        if clear:
            if previous_reference is not None:
                if "switch_from" in s:
                    counts["contradictory_switches"] = int(s["switch_from"] != previous_reference)
                elif target != previous_reference:
                    counts["unmarked_transitions"] = 1
            previous_reference = target
            counts.update(labeled=int("language" in p), decided=int(label is not None),
                          correct=int(label == target))
            if s.get("first_reply"):
                counts.update(first_replies=1, reply_labeled=int("language" in p),
                              reply_correct=int(label == target))
        if clear and label is not None:
            # A fixture may start at the switch with no earlier detector output.
            if label != target and label != (previous or s.get("switch_from")):
                counts["false_switches"] += 1
            previous = label
        first, first_target = Counter(), Counter()
        delay = None
        if "switch_from" in s:
            counts.update(switches=1)
            start = s["start_ms"]
            stop = start + 3000
            cutoff = cutoffs[start]
            target_stop = min(stop, cutoff)
            # Include both channels and any simultaneous speech already in progress.
            j = i
            while j and rows[j-1]["start_ms"] > start - 8000:
                j -= 1
            while j < len(rows) and rows[j]["start_ms"] < stop:
                other = rows[j]
                if other["end_ms"] > start:
                    result = found.get(other["id"], {})
                    window = word_score(other, result, start, stop, support)
                    first.update(window)
                    if other["language"] == target and max(start, other["start_ms"]) < target_stop:
                        if target_stop < stop:
                            window = word_score(other, result, start, target_stop, support)
                        first_target.update(window)
                j += 1
            # Include both channels at onset and neither at the next distinct change.
            hits = []
            for j in range(bisect_left(starts, start), bisect_left(starts, cutoff)):
                other = rows[j]
                result = found.get(other["id"], {})
                if other["language"] == target and result.get("language") == target:
                    hits.append((other["start_ms"], result.get("detected_ms")))
            counts.update(immediate=int(label == target), missed=int(not hits))
            if hits:
                if all(t is None for onset, t in hits if onset == hits[0][0]):
                    counts["untimed"] = 1
                else:
                    arrival = min(t for _, t in hits if t is not None)
                    delay = arrival - start
                    counts["late" if arrival > cutoff else "on_time"] = 1
        words = word_score(s, p, s["start_ms"], s["end_ms"], support)
        yield s, counts, words, first, first_target, delay


def ratio(n, d):
    return n / d if d else None


def summarize(samples, has_language):
    counts, words, first, first_target = Counter(), Counter(), Counter(), Counter()
    switches = {}
    last = {}
    for span, observation, full, window, target_window, delay in samples:
        counts.update(observation)
        words.update(full)
        first.update(window)
        first_target.update(target_window)
        if "switch_from" in span:
            status = next(k for k in ("missed", "untimed", "on_time", "late") if observation[k])
            switches[span["id"]] = dict(status=status if has_language else None, delay_ms=delay)
        # Concurrent channels contribute one interval of wall-clock exposure.
        if language(span["language"]):
            meeting = span["meeting"]
            end = last.get(meeting, 0)
            counts["exposure_ms"] += max(0, span["end_ms"] - max(end, span["start_ms"]))
            last[meeting] = max(end, span["end_ms"])
    for key in ("spans clear labeled decisions decided correct abstentions unavailable missing_prediction "
                "switches immediate missed untimed on_time late first_replies reply_labeled reply_correct "
                "false_switches exposure_ms unmarked_transitions contradictory_switches").split():
        counts.setdefault(key, 0)
    if not has_language:
        for key in ("correct", "immediate", "missed", "untimed", "on_time", "late", "reply_correct", "false_switches"):
            counts[key] = None
    for group in (words, first, first_target):
        for key in ("rows", "scored", "words", "errors", "exact", "omissions", "reference_unavailable",
                    "prediction_unavailable", "unscored_words", "partial", "partial_unscored",
                    "excluded", "excluded_words"):
            group.setdefault(key, 0)
        group["wer"] = ratio(group["errors"], group["words"])
    return {
        **counts,
        "coverage": ratio(counts["decided"], counts["clear"]) if has_language else None,
        "reply_success": ratio(counts["reply_correct"], counts["first_replies"]) if has_language else None,
        "false_per_hour": ratio(counts["false_switches"] * 3600000, counts["exposure_ms"]) if has_language else None,
        "switch_records": switches,
        "detection_delays_ms": [r["delay_ms"] for r in switches.values() if r["delay_ms"] is not None],
        "full": words, "first_3s": first, "first_3s_target": first_target,
    }


def score(spans, predictions):
    return grouped_scores(spans, predictions_by_id(spans, predictions))


def common_support(spans, arms):
    """Pair scorable words by window and measured delays by switch onset ID."""
    indexed = {name: predictions_by_id(spans, rows) for name, rows in arms.items()}
    # Each window uses the same reference bounds across arms. A transcript can
    # support a full intersection but lack the word times needed for a clip.
    support = {(s["id"], partial) for s in spans for partial in (False, True)
               if all(usable(found.get(s["id"], {}), partial) for found in indexed.values())}
    reports = {name: grouped_scores(spans, found, support) for name, found in indexed.items()}
    for group, facets in next(iter(reports.values()), {}).items():
        for facet in facets:
            summaries = [report[group][facet] for report in reports.values()]
            shared = [key for key in summaries[0]["switch_records"]
                      if all(s["switch_records"][key]["delay_ms"] is not None for s in summaries)]
            for summary in summaries:
                records = summary["switch_records"]
                summary["paired_switch_ids"] = shared
                summary["paired_detection_delays_ms"] = [records[key]["delay_ms"] for key in shared]
                summary["excluded_delays"] = len(summary["detection_delays_ms"]) - len(shared)
    return reports


def grouped_scores(spans, found, support=None):
    has_language = any("language" in p for p in found.values())
    meetings = defaultdict(list)
    for s in spans:
        meetings[s["meeting"]].append(s)
    groups = defaultdict(lambda: defaultdict(list))
    for rows in meetings.values():
        pl_only = all(s["language"] in ("pl", "silence") for s in rows)
        for event in events(rows, found, support):
            s = event[0]
            facets = groups[s["split"], s["kind"]]
            duration = s["end_ms"] - s["start_ms"]
            bucket = next((str(d) for d in DURATIONS if duration <= d), "longer")
            keys = ["all", "meeting/" + s["meeting"], "speaker/" + s["speaker"],
                    "language/" + (s["language"] or "unknown"), "duration_ms/" + bucket,
                    "channel/" + s["channel"]]
            if pl_only:
                keys.append("pl_only")
            if s.get("first_reply"):
                keys.append("first_reply")
            if "switch_from" in s:
                keys.append("direction/" + s["switch_from"] + "-" + s["language"])
            keys.extend("tag/" + t for t in sorted(set(s.get("tags", []))))
            for key in keys:
                facets[key].append(event)
    result = {}
    for (split, kind), facets in groups.items():
        for bucket in (*DURATIONS, "longer"):
            facets.setdefault(f"duration_ms/{bucket}", [])
        result[f"{split}/{kind}"] = {name: summarize(rows, has_language) for name, rows in facets.items()}
    return result


def file_hash(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def worker_read(worker, timeout, data=None, *, assess=False):
    alarm = threading.Timer(timeout, worker.kill)
    alarm.start()
    try:
        if data is not None:
            worker.stdin.write(struct.pack("<IB", len(data) // 2, assess) + data)
            worker.stdin.flush()
        line = worker.stdout.readline()
        if not line:
            raise RuntimeError("Cohere closed its pipe or exceeded its time budget")
        return line.strip()
    finally:
        alarm.cancel()


def decode(spans, root, settings):
    source = ROOT / "src/cohere.py"
    native = root / "transcribe-native-windows-x86_64-cpu-vulkan/transcribe.dll"
    settings["sha256"] = {p.name: file_hash(p) for p in (
        source, ROOT / "src/nemotron.py", Path(__file__), native, root / "cohere.gguf", root / "turn.gguf")}
    python = [root / "env/Scripts/python.exe", "-I", "-B", "-u"]
    versions = subprocess.check_output([*python, "-c",
        "import sys, json, importlib.metadata as m; print(json.dumps([sys.version, "
        "m.version('transcribe_cpp'), m.version('numpy')]))"], timeout=30,
        creationflags=subprocess.CREATE_NO_WINDOW)
    settings["python"], settings["transcribe_cpp"], settings["numpy"] = json.loads(versions)
    predictions = []
    start = time.perf_counter()
    with subprocess.Popen([*python, source], cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as worker:
        try:
            backend = worker_read(worker, 90).decode()
            if backend not in ("cpu", "vulkan"):
                raise RuntimeError("Unexpected Cohere startup response")
            settings.update(backend=backend, ready_ms=round(1000 * (time.perf_counter() - start)))
            for s in spans:
                data = pcm24(s)
                start = time.perf_counter()
                reply = json.loads(worker_read(worker, 30, data))
                prediction = dict(id=s["id"], text=reply["text"],
                                  decode_ms=round(1000 * (time.perf_counter() - start)))
                if reply["words"]:
                    offset = s["start_ms"]
                    prediction["words"] = [[w, a+offset, b+offset] for w, a, b in reply["words"]]
                    try:
                        check_text(s, prediction)
                    except ValueError:
                        prediction["raw_words"] = prediction.pop("words")
                predictions.append(prediction)
        finally:
            worker.stdin.close()
            try:
                worker.wait(timeout=10)
            except subprocess.TimeoutExpired:
                worker.kill()
    return predictions


def selectors(rows, languages, choose):
    """Run the shipped selector on live and offline caption contexts."""
    previous, system = "", []
    choices = {}
    for row in rows:
        text = row["text"]
        if not text.strip():
            continue
        if row["channel"] == "system":
            system.append(row)
            live = choose([(0, 0, previous), (0, 0, text)], languages)(1)
            choices[row["id"]] = dict(live_selector=live)
        previous = text
    offline = choose([(0, 0, row["text"]) for row in system], languages)
    for i, row in enumerate(system):
        choices[row["id"]]["offline_selector"] = offline(i)
    return choices


def selector_worker():
    choose = runpy.run_path(str(ROOT / "src/nemotron.py"))["language_selector"]
    languages, meetings = json.load(sys.stdin)
    choices = {}
    for rows in meetings.values():
        choices.update(selectors(rows, languages, choose))
    print(json.dumps([importlib.metadata.version("lingua-language-detector"), choices]))


def live_alignment(span, text):
    """Eligibility proxy using annotated activity in place of measured live frames."""
    if span["channel"] != "system" or len(text.split()) < 2:
        return "bypass"
    if "activity" not in span:
        return "unknown"
    changes = defaultdict(Counter)
    for a, b, speaker in span["activity"]:
        changes[a][speaker] += 1
        changes[b][speaker] -= 1
    active, exclusive = Counter(), Counter()
    last = 0
    for boundary in sorted(changes):
        if len(active) == 1:
            exclusive[next(iter(active))] += boundary - last
        active += changes[boundary]  # Counter drops speakers whose last interval just ended.
        last = boundary
    return "candidate" if sum(ms >= 320 for ms in exclusive.values()) > 1 else "bypass"


def auto(spans, home, languages):
    settings = dict(mode="AUTO", threads=4, languages=languages, os=platform.platform(),
                    revision=subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT,
                                                     creationflags=subprocess.CREATE_NO_WINDOW,
                                                     text=True).strip())
    predictions = decode(spans, home / "cohere", settings)
    meetings = defaultdict(list)
    for s, p in zip(spans, predictions):
        meetings[s["meeting"]].append(dict(id=s["id"], channel=s["channel"], text=p["text"]))
    data = subprocess.check_output(
        [home / "speakers/env/Scripts/python.exe", "-I", "-B", Path(__file__).resolve(), "_selector"],
        input=json.dumps([languages, meetings]).encode(), timeout=120,
        creationflags=subprocess.CREATE_NO_WINDOW)
    settings["lingua"], choices = json.loads(data)
    for s, p in zip(spans, predictions):
        p.update(choices.get(p["id"], {}))
        p["live_alignment"] = live_alignment(s, p["text"])
    return dict(variant="auto", settings=settings, predictions=predictions)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="command", required=True)
    replay = commands.add_parser("auto")
    replay.add_argument("--home", type=Path, default=ROOT / "dist")
    replay.add_argument("--languages", nargs="+", default=["pl", "en"])
    report = commands.add_parser("score")
    for command in (replay, report):
        command.add_argument("fixture", type=Path)
        command.add_argument("result", type=Path)
    report.add_argument("report", type=Path)
    args = cli.parse_args()
    spans = load_fixture(args.fixture)
    digest = fixture_sha256(spans)
    if args.command == "auto":
        if args.result.exists():
            raise FileExistsError(args.result)
        result = auto(spans, args.home.resolve(), args.languages)
        write_json(args.result, dict(version=1, fixture_sha256=digest, **result))
    else:
        result = read_json(args.result)
        if result["version"] != 1 or result["fixture_sha256"] != digest:
            raise ValueError("Result version or fixture digest mismatch")
        groups = score(spans, result["predictions"])
        write_json(args.report, dict(version=1, variant=result["variant"], fixture_sha256=digest,
                                     result_sha256=file_hash(args.result), groups=groups))


if __name__ == "__main__":
    if sys.argv[1:] == ["_selector"]:
        selector_worker()
    else:
        main()
