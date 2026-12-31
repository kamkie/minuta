"""Compare live and offline WhisperX language choices on frozen captions."""

from collections import Counter, defaultdict
from importlib.metadata import version
import math
import os
from pathlib import Path
import runpy
from statistics import median
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bilingual
from reference_replay import arguments, decision, groups, inputs, measure, prepare

WORKER = runpy.run_path(str(Path(__file__).resolve().parents[1] / "src/nemotron.py"))


def timeline(s, activity):
    """Project fixed speaker activity onto the 80 ms worker clock."""
    start, end = s["start_ms"], s["end_ms"]
    names = [None] + sorted({speaker for _, _, speaker in activity})
    if len(names) > 9:
        raise ValueError(f"{s['id']}: more than eight speakers")
    edges = {start, end}
    for a, b, _ in activity:
        if not start <= a < b <= end:
            raise ValueError(f"{s['id']}: activity outside clip")
        edges.update((a, b))
    edges = sorted(edges)
    durations = Counter()
    frames = [0] * ((end + 79) // 80 - start // 80)
    centers = [0] * ((end - start + 79) // 80)
    for a, b in zip(edges, edges[1:]):
        speakers = {name for x, y, name in activity if x <= a < y}
        if not speakers:
            continue
        voice = names.index(next(iter(speakers))) if len(speakers) == 1 else -1
        if voice > 0:
            durations[voice] += b - a
            for i in range(len(centers)):
                if a <= min(start + 80*i + 40, end - 1) < b:
                    centers[i] = voice
        for frame in range(a // 80, (b + 79) // 80):
            i = frame - start // 80
            frames[i] = voice if frames[i] in (0, voice) else -1
    return dict(names=names, frames=frames, centers=centers, shift=start % 80,
                sustained=sum(ms >= 320 for ms in durations.values()), voices=len(names) - 1)


def filtered_runs(intervals):
    """Mirror offline_activity on one speaker's half-open frame ranges."""
    runs = []
    for a, b in sorted(intervals):
        if runs and a <= runs[-1][1]:
            runs[-1][1] = max(runs[-1][1], b)
        else:
            runs.append([a, b])
    last = None
    for a, b in runs:
        if b - a < 4:
            continue
        if last is not None and a - last <= 3:
            a = last
        yield a, b
        last = b


def offline_timelines(spans):
    """Filter each recording track before slicing its activity into captions."""
    sources = defaultdict(list)
    for s in spans:
        key = tuple(s[k] for k in ("meeting", "channel", "wav", "track", "origin_ms"))
        sources[key].append(s)
    results = {}
    for rows in sources.values():
        intervals = defaultdict(list)
        for s in rows:
            for a, b, name in s.get("offline_activity", s.get("activity", [])):
                if not s["start_ms"] <= a < b <= s["end_ms"]:
                    raise ValueError(f"{s['id']}: activity outside clip")
                # Only frame centers in [a, b) count: a <= 80*i + 40 < b.
                first, stop = (a + 39) // 80, (b + 39) // 80
                if first < stop:
                    intervals[name].append((first, stop))
        active = defaultdict(set)
        for name, intervals_for_voice in intervals.items():
            for a, b in filtered_runs(intervals_for_voice):
                for i in range(a, b):
                    active[i].add(name)
        for s in rows:
            start, end = s["start_ms"], s["end_ms"]
            frames = [active.get(i, set()) for i in range(start // 80, (end + 79) // 80)]
            names = [None] + sorted(set().union(*frames))
            if len(names) > 9:
                raise ValueError(f"{s['id']}: more than eight speakers")
            ids = [names.index(next(iter(v))) if len(v) == 1 else (-1 if v else 0) for v in frames]
            results[s["id"]] = dict(frames=ids, names=names, voices=len(names) - 1, shift=start % 80)
    return results


def eligibility(s, text, path, offline=None):
    live = timeline(s, s.get("activity", []))
    data = live
    if path == "offline":
        data = (offline if offline is not None else offline_timelines([s]))[s["id"]]
    if s["channel"] != "system":
        return "mic", data
    if not text.strip():
        return "empty", data
    if s.get("manual_speaker") or "manual" in s.get("tags", []):
        return "manual", data
    if path == "live":
        if len(text.split()) < 2:
            return "one_word", data
        if "activity" not in s:
            return "unknown", data
        return ("mixed" if live["sustained"] >= 2 else "not_mixed"), live
    if "activity" not in s and "offline_activity" not in s:
        return "unknown", data
    if data["voices"] < 2:
        if s["end_ms"] - s["start_ms"] <= 2500 and live["sustained"] == 2:
            return "prior", dict(live, frames=live["centers"], shift=0)
        return "not_mixed", data
    frames = data["frames"]
    while frames and frames[0] == 0:
        frames = frames[1:]
    while frames and frames[-1] == 0:
        frames = frames[:-1]
    return ("sustained_solo" if WORKER["single_voice"](frames) else "mixed"), data


class Capture:
    """Observe raw segments before the shipped worker substitutes missing starts."""

    def __init__(self, wx):
        self.wx = wx
        self.words = []

    def align(self, *args):
        reply = self.wx.align(*args)
        self.words = reply["word_segments"]
        return reply


class Models:
    def __init__(self, loader=WORKER["load_aligner"]):
        self.loader = loader
        self.cache = {}

    def align(self, path, lang, text, duration, data, audio):
        shift = data["shift"]
        if lang not in self.cache:
            wx, net, meta = self.loader(lang)
            self.cache[lang] = Capture(wx), net, meta
        capture = self.cache[lang][0]
        capture.words = []
        if path == "live":
            req = dict(text=text, duration=duration, shift=shift, frames=data["frames"])
            labels = WORKER["turn_labels"](self.cache, lang, req, audio)
        else:
            # Offline slices on an absolute clock. Retain the frame phase while
            # exposing only this span's samples to the aligner.
            if shift:
                import numpy as np
                audio = np.pad(audio, (shift * 16, 0))
            labels = WORKER["offline_labels"](self.cache, lang, text, audio,
                                              shift, shift + duration, data["frames"])
            if labels:
                labels = [[ms - shift, voice] for ms, voice in labels]
        return labels, capture.words


def activity_kind(s, data, path):
    if "activity" not in s and (path == "live" or "offline_activity" not in s):
        return "missing"
    choices = {v for v in data["frames"] if v > 0}
    if not choices:
        return "no_exclusive_voice"
    return "competing" if len(choices) > 1 else "single_voice"


def reference_owners(s, data, path, gate):
    """Keep reference ownership independent of which voices won frame votes."""
    owners = s.get("word_speakers")
    if not owners or gate in ("mixed", "prior"):
        return owners
    activity = s.get("activity", [])
    if path == "offline":
        activity = s.get("offline_activity", activity)
    if not activity:
        return None
    voices = set(owners).union(data["names"][1:], (name for _, _, name in activity))
    return owners if len(voices) > 1 else None


def assess(s, text, data, labels, raw, path, gate):
    words = text.split()
    if [w["word"] for w in raw] != words:
        return dict(status="mismatch" if raw else "failure")
    fallback = None
    if not labels:
        fallback = "no_labels"
    elif len(labels) != len(words):
        return dict(status="invalid_labels")
    elif gate == "prior" and len({v for _, v in labels if v}) < 2:
        fallback = "prior_rejected"
    start, end = s["start_ms"], s["end_ms"]
    offset = start if path == "live" else start - data["shift"]
    ref = s.get("words", [])
    comparable = len(ref) == len(words) and all(
        bilingual.tokens(r[0]) == bilingual.tokens(w) for r, w in zip(ref, words))
    owners = reference_owners(s, data, path, gate) if comparable else None
    score = Counter()
    starts, ends, assigned, errors = [], [], [], []
    last = start
    for i, segment in enumerate(raw):
        if not fallback:
            ms, voice = labels[i]
            if not last <= start + ms < end or not 0 <= voice < len(data["names"]):
                return dict(status="invalid_labels")
            last = start + ms
            assigned.append(data["names"][voice])
        if owners:
            speaker = None if fallback else assigned[-1]
            score.update(attribution_words=1, unknown=int(speaker is None),
                         wrong=int(speaker is not None and speaker != owners[i]))
        if "start" not in segment or "end" not in segment:
            continue
        a, b = (offset + round(1000 * segment[k]) for k in ("start", "end"))
        if not start <= a < b <= end or (starts and a < starts[-1]):
            return dict(status="invalid_timing")
        starts.append(a)
        ends.append(b)
        if comparable:
            errors.extend((abs(a - ref[i][1]), abs(b - ref[i][2])))
            score.update(compared=1, onset_error_ms=abs(a - ref[i][1]),
                         end_error_ms=abs(b - ref[i][2]))
    return dict(status=fallback or ("aligned" if len(starts) == len(words) else "partial"),
                boundary_errors_ms=errors,
                timed=len(starts), starts_ms=starts, ends_ms=ends, assigned=assigned, **score)


def trial(s, text, path, gate, data, lang, models, audio):
    result = dict(model=lang, words_total=len(text.split()))
    if not lang:
        return dict(result, status="disabled")
    try:
        labels, raw = measure(result, lambda: models.align(
            path, lang, text, s["end_ms"] - s["start_ms"], data, audio))
        result.update(assess(s, text, data, labels, raw, path, gate))
    except (OSError, RuntimeError, LookupError, ValueError, ImportError, OverflowError) as exc:
        result.update(status="failure", failure=type(exc).__name__)
    return result


def compare(s, text, path, selector, languages, decisions, models, audio, probe, delay, offline=None):
    gate, data = eligibility(s, text, path, offline)
    eligible = gate in ("mixed", "prior")
    category = "eligible" if eligible else "unknown" if gate == "unknown" else "bypassed"
    deadline = s["end_ms"] + delay if path == "live" else None
    label, evidence = decision(s, decisions, deadline)
    allowed = [lang for lang in ("pl", "en") if not languages or lang in languages]
    override = label in allowed and len(allowed) > 1 and selector is not None
    result = dict(id=s["id"], text=text, manual_speaker=s.get("manual_speaker"),
                  activity_kind=activity_kind(s, data, path),
                  gate=gate, eligibility=category, selector=selector, evidence=evidence,
                  selected=label if override else selector, deadline_ms=deadline)
    if not eligible and (not probe or gate in ("mic", "manual", "empty")):
        return result
    result["sample"] = "eligible" if eligible else "forced"
    baseline = trial(s, text, path, gate, data, selector, models, audio)
    candidate = baseline
    if result["selected"] != selector:
        candidate = trial(s, text, path, gate, data, label, models, audio)
    result.update(control=baseline, candidate=candidate, reused=candidate is baseline)
    return result


def summarize(rows):
    report = dict(rows=len(rows), gates=Counter(r["gate"] for r in rows),
                  activity=Counter(r["activity_kind"] for r in rows),
                  eligibility=Counter(r["eligibility"] for r in rows))
    for sample in ("eligible", "forced"):
        subset = [r for r in rows if r.get("sample") == sample]
        stats = dict(rows=len(subset), changed=sum(not r["reused"] for r in subset),
                     activity=Counter(r["activity_kind"] for r in subset),
                     evidence=Counter(r["evidence"] for r in subset))
        for mode in ("control", "candidate"):
            trials = [r[mode] for r in subset]
            errors = sorted(e for trial in trials for e in trial.get("boundary_errors_ms", []))
            counts = {k: sum(t.get(k, 0) for t in trials) for k in (
                "words_total", "timed", "compared", "onset_error_ms", "end_error_ms",
                "attribution_words", "wrong", "unknown")}
            stats[mode] = dict(counts, status=Counter(t["status"] for t in trials),
                               attempted=sum(t["model"] is not None for t in trials),
                               median_boundary_ms=median(errors) if errors else None,
                               p95_boundary_ms=errors[math.ceil(.95 * len(errors)) - 1] if errors else None,
                               fallback_rows=sum(t["status"] not in ("aligned", "partial") for t in trials),
                               coverage=bilingual.ratio(counts["timed"], counts["words_total"]),
                               onset_mae_ms=bilingual.ratio(counts["onset_error_ms"], counts["compared"]),
                               end_mae_ms=bilingual.ratio(counts["end_error_ms"], counts["compared"]))
        report[sample] = stats
    return report


def main():
    parser = arguments(__doc__)
    parser.add_argument("--frozen", type=Path, help="v1 captions, defaults to fixture words")
    parser.add_argument("--languages", nargs="+", default=[])
    parser.add_argument("--probe-bypassed", action="store_true")
    parser.add_argument("--live-delay-ms", type=int, default=0)
    args = parser.parse_args()
    if args.live_delay_ms < 0:
        parser.error("live delay must be nonnegative")
    spans, decisions, metadata = prepare(args)
    settings = metadata["settings"]
    frozen = {s["id"]: s for s in spans}
    if args.frozen:
        frozen, settings["frozen"] = inputs(args.frozen, spans, metadata["fixture_sha256"])
    meetings = defaultdict(list)
    texts = {}
    for s in spans:
        item = frozen[s["id"]]
        text = item.get("text")
        if text is None:
            text = " ".join(w[0] for w in item.get("words", []))
        texts[s["id"]] = text
        meetings[s["meeting"]].append(dict(id=s["id"], channel=s["channel"], text=text))
    choices = {}
    for rows in meetings.values():
        choices.update(bilingual.selectors(rows, args.languages, WORKER["language_selector"]))
    settings.update(languages=args.languages, live_delay_ms=args.live_delay_ms,
                    offline_deadline=None, activity="fixed annotations",
                    probe_bypassed=args.probe_bypassed, whisperx=version("whisperx"),
                    lingua=version("lingua-language-detector"))
    output = args.output.resolve()
    os.chdir(args.runtime)
    import numpy as np
    WORKER["resample"].__globals__["np"] = np
    models = Models()
    offline = offline_timelines(spans)
    results = {"live": [], "offline": []}
    for i, s in enumerate(spans):
        key = s["id"]
        audio = WORKER["resample"](bilingual.pcm24(s))
        for path, rows in results.items():
            selector = choices.get(key, {}).get(path + "_selector")
            rows.append(compare(s, texts[key], path, selector, args.languages, decisions,
                                models, audio, args.probe_bypassed, args.live_delay_ms, offline))
        print(f"{i+1}/{len(spans)} {key}", flush=True)
    for path, rows in results.items():
        if any(r["text"] != texts[s["id"]] or r["manual_speaker"] != s.get("manual_speaker")
               for s, r in zip(spans, rows, strict=True)):
            raise ValueError("Frozen caption or manual speaker changed")
        bilingual.write_json(output / (path + ".json"),
                             dict(metadata, variant=path, predictions=rows,
                                  paired={k: summarize(v) for k, v in groups(spans, rows)}))


if __name__ == "__main__":
    main()
