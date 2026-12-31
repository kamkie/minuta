"""Replay AUTO, contiguous AUTO context and an independent language retry."""

from collections import Counter, defaultdict
from importlib.metadata import version
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bilingual
from reference_replay import arguments, decision, groups, measure, prepare


def safe(s):
    blocked = {"overlap", "mixed", "manual", "conflict", "interruption"}
    return (s["language"] in ("pl", "en") and not blocked.intersection(s.get("tags", []))
            and not s.get("manual_speaker")
            and all(name == s["speaker"] for _, _, name in s.get("activity", []))
            and all(name == s["speaker"] for name in s.get("word_speakers", [])))


def context(spans, i):
    """Use one adjacent, annotated part of the same utterance, preferring past audio."""
    s = spans[i]
    for step in (-1, 1):
        j = i + step
        while (0 <= j < len(spans) and spans[j]["meeting"] == s["meeting"]
               and spans[j]["channel"] != s["channel"]):
            j += step
        if not 0 <= j < len(spans):
            continue
        other = spans[j]
        if not safe(other) or any(s[k] != other[k] for k in (
                "meeting", "channel", "speaker", "language", "wav", "track", "origin_ms")):
            continue
        left, right = (other, s) if j < i else (s, other)
        if (left["end_ms"] == right["start_ms"] and "switch_from" not in right
                and right["end_ms"] - left["start_ms"] <= 8000):
            return dict(s, start_ms=left["start_ms"], end_ms=right["end_ms"])
    return None


class DecodeFailure(ValueError):
    """A stable reason for rejecting a decoder result."""


def decode(speech, clip, target, language=None):
    import numpy as np
    # Same integer downmix, one-second padding and timestamp request as cohere.py.
    audio = np.frombuffer(bilingual.pcm16(clip), dtype="<i2").astype(np.float32) / 32768
    if len(audio) < 16000:
        audio = np.pad(audio, (0, 16000 - len(audio)))
    timed = clip is not target or len(audio) == 8 * 16000
    try:
        result = speech.run(audio, timestamps="word" if timed else "none", language=language)
    except (RuntimeError, ValueError, OSError) as exc:
        raise DecodeFailure("model_error") from exc
    if clip is not target:
        return owned_caption(result, clip, target)
    caption = dict(text=result.text)
    if timed and result.words:
        offset = target["start_ms"]
        caption["words"] = [[w.text, offset + w.t0_ms, offset + w.t1_ms] for w in result.words]
        try:
            bilingual.check_text(target, caption)
        except ValueError:
            caption["raw_words"] = caption.pop("words")
    return caption


def owned_caption(result, clip, target):
    # Unreliable ownership at the splice cannot replace AUTO.
    if not result.words or bilingual.tokens(result.text) != bilingual.tokens(
            " ".join(w.text for w in result.words)):
        raise DecodeFailure("incomplete_timing")
    selected = []
    last = clip["start_ms"]
    for word in result.words:
        a, b = clip["start_ms"] + word.t0_ms, clip["start_ms"] + word.t1_ms
        if not word.text.strip() or not last <= a < b <= clip["end_ms"]:
            raise DecodeFailure("invalid_timing")
        last = a
        if a < target["end_ms"] and b > target["start_ms"]:
            if a < target["start_ms"] or b > target["end_ms"]:
                raise DecodeFailure("crosses_splice")
            selected.append([word.text.strip(), a, b])
    return dict(text=" ".join(w[0] for w in selected), words=selected)


def retry(spans, i, auto, mode, decisions, supported, run, auto_ms=0):
    s = spans[i]
    row = dict(id=s["id"], text=auto, wall_ms=0, cpu_ms=0, lookahead_ms=0)
    short = s["end_ms"] - s["start_ms"] < 3000
    protected = not safe(s)
    lang, clip = None, s
    if mode != "context":
        row["deadline_ms"] = None if auto_ms is None else s["end_ms"] + auto_ms
        lang, row["evidence"] = decision(s, decisions, row["deadline_ms"])
        row["strong_language"], _ = decision(s, decisions, None)
        row["protected_strong_decision"] = protected and row["strong_language"] is not None
        row["masked_retry"] = protected and short and lang in ("pl", "en") and lang in supported
    if not short:
        return dict(row, status="long_control")
    if protected:
        return dict(row, status="protected")
    if mode == "context":
        clip = context(spans, i)
        if not clip:
            return dict(row, status="no_context")
        row.update(lookahead_ms=clip["end_ms"] - s["end_ms"], clip=[clip["start_ms"], clip["end_ms"]])
    else:
        if lang not in ("pl", "en") or lang not in supported:
            return dict(row, status="abstained")
        row["requested_language"] = lang
    try:
        caption = measure(row, lambda: run(clip, s, lang))
    except DecodeFailure as exc:
        return dict(row, status="failed", failure=str(exc))
    if not bilingual.tokens(caption["text"]):
        return dict(row, status="empty")
    return dict(row, **caption, status="retried")


def compare(s, base, candidate):
    old, new = bilingual.tokens(base), bilingual.tokens(candidate)
    ref = bilingual.transcript(s, s["start_ms"], s["end_ms"])
    if ref is None:
        return {"outcome": "unscored"}
    a, b = bilingual.errors(ref, old), bilingual.errors(ref, new)
    outcome = ("helped" if b < a else "hurt" if b > a else
               "unchanged" if base == candidate else "changed_tie")
    return dict(outcome=outcome, auto_errors=a, errors=b,
                omitted=bool(ref and not new), auto_omitted=bool(ref and not old),
                missing_tokens=sum((Counter(ref) - Counter(new)).values()),
                extra_tokens=sum((Counter(new) - Counter(ref)).values()))


def summary(rows):
    evidence, control_evidence = Counter(), Counter()
    for row in rows:
        if "evidence" in row:
            bucket = control_evidence if row["status"] in ("long_control", "protected") else evidence
            bucket[row["evidence"]] += 1
    return dict(rows=len(rows), status=Counter(r["status"] for r in rows),
                failures=Counter(r["failure"] for r in rows if "failure" in r),
                protected_strong_decision=sum(r.get("protected_strong_decision", False) for r in rows),
                masked_retry=sum(r.get("masked_retry", False) for r in rows),
                evidence=evidence, control_evidence=control_evidence,
                outcomes=Counter(r["outcome"] for r in rows),
                retried_outcomes=Counter(r["outcome"] for r in rows if r["status"] == "retried"),
                review_ids=[r["id"] for r in rows if r["changed"]],
                **{k: round(sum(r.get(k, 0) for r in rows), 3) for k in
                   ("auto_errors", "errors", "auto_omitted", "omitted", "missing_tokens",
                    "extra_tokens", "wall_ms", "cpu_ms", "lookahead_ms")})


def serial_cost(spans, auto, rows):
    """Model a single FIFO decoder. Final requests win ties with retries."""
    events = defaultdict(list)
    for s, base, extra in zip(spans, auto, rows, strict=True):
        requests = events[s["meeting"]]
        requests.append((s["end_ms"], 0, base["wall_ms"]))
        if extra is not base and extra["wall_ms"]:
            requests.append((s["end_ms"] + extra["lookahead_ms"], 1, extra["wall_ms"]))
    result = {}
    for meeting, requests in events.items():
        baseline = finish = 0
        waits = []
        for at, retrying, duration in sorted(requests, key=lambda x: x[:2]):
            finish = max(finish, at) + duration
            if not retrying:
                baseline = max(baseline, at) + duration
                waits.append(round(finish - baseline, 3))
        result[meeting] = dict(added_final_wait_ms=waits, added_drain_ms=round(finish - baseline, 3))
    return result


def replay(spans, decisions, supported, run, wrong_language_control=False, offline_labels=False):
    variants = {"auto": [], "context": [], "explicit": []}
    if wrong_language_control:
        variants["wrong_language"] = []
        swapped = {s["id"]: dict(language={"pl": "en", "en": "pl"}.get(s["language"]), strong=True)
                   for s in spans}
    for i, s in enumerate(spans):
        baseline = dict(id=s["id"], status="auto")
        caption = measure(baseline, lambda: run(s, s, None))
        baseline.update(caption)
        text = caption["text"]
        for mode, rows in variants.items():
            evidence = swapped if mode == "wrong_language" else decisions
            row = baseline if mode == "auto" else retry(
                spans, i, text, mode, evidence, supported, run, None if offline_labels else baseline["wall_ms"])
            row.update(compare(s, text, row["text"]), changed=row["text"] != text)
            if not row["changed"] and "words" in baseline:
                row["words"] = baseline["words"]
                row["timing_source"] = "auto"
            elif "words" in row:
                row["timing_source"] = mode
            rows.append(row)
        print(f"{i+1}/{len(spans)} {s['id']}", flush=True)
    return variants


def score_variants(spans, variants):
    shared = bilingual.common_support(spans, variants)
    return {mode: dict(scores=bilingual.score(spans, rows), common_support=shared[mode])
            for mode, rows in variants.items()}


def main():
    parser = arguments(__doc__)
    parser.add_argument("--wrong-language-control", action="store_true")
    parser.add_argument("--offline-labels", action="store_true", help="use all available strong decisions")
    args = parser.parse_args()
    spans, decisions, metadata = prepare(args)
    root = args.runtime.resolve()
    native = root / "transcribe-native-windows-x86_64-cpu-vulkan"
    os.environ["TRANSCRIBE_LIBRARY"] = str(native / "transcribe.dll")
    with os.add_dll_directory(str(native)):
        import numpy as np
        import transcribe_cpp as tc
        tc.set_log_callback(lambda *_: None)
        backend = "vulkan" if any(d.kind == "vulkan" for d in tc.backends()) else "cpu"
        with tc.Model(root / "cohere.gguf", backend=backend) as model, model.session(n_threads=4) as speech:
            speech.run(np.zeros(16000, dtype=np.float32), timestamps="none")
            supported = model.capabilities.languages
            metadata["settings"].update(backend=backend, threads=4, languages=supported,
                                        deadline=None if args.offline_labels else "span end + measured AUTO wall_ms",
                                        transcribe_cpp=version("transcribe_cpp"),
                                        model_sha256=bilingual.file_hash(root / "cohere.gguf"))
            variants = replay(spans, decisions, supported, lambda *args: decode(speech, *args),
                              args.wrong_language_control, args.offline_labels)
    reports = score_variants(spans, variants)
    metadata["settings"].update(compared_variants=list(variants),
                                scorer_sha256=bilingual.file_hash(Path(bilingual.__file__)))
    for mode, rows in variants.items():
        settings = metadata["settings"].copy()
        if mode == "wrong_language":
            settings["labels"] = {"variant": "swapped_pl_en_negative_control"}
        bilingual.write_json(args.output / (mode + ".json"),
                             dict(metadata, variant=mode, settings=settings, predictions=rows,
                                  serial_estimate=serial_cost(spans, variants["auto"], rows),
                                  paired={k: summary(v) for k, v in groups(spans, rows)},
                                  **reports[mode]))


if __name__ == "__main__":
    main()
