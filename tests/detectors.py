"""Opt-in fixed-span language detector replay. See docs/DETECTORS.md."""
import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import itertools
import json
import math
from pathlib import Path
import platform
import sys
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bilingual as replay
import detector_load as load
import detector_native as native

COHERE = "ar de el en es fr it ja ko nl pl pt vi zh".split()
PAIR = ["pl", "en"]
MAX_AGE = 500  # ms after the end of the actual scored window


def windows(span, sliding):
    start, end = span["start_ms"], span["end_ms"]
    if sliding:
        for at in range(start + 500, end, 500):
            yield max(start, at - 2000), at
    yield max(start, end - 2000) if sliding else start, end


def jobs(spans, sliding):
    for span in spans:
        reason = None
        if not load.spoken(span):
            reason = "excluded"
        elif span["language"] == "silence":
            reason = "silence"
        elif span["end_ms"] - span["start_ms"] < 500:
            reason = "short"
        pcm = None if reason else replay.pcm16(span)
        for start, end in windows(span, sliding):
            row = dict(id=span["id"], start_ms=start, end_ms=end, final=end == span["end_ms"])
            data = None
            if reason:
                row["status"] = reason
            else:
                offset = 32 * (start - span["start_ms"])
                data = memoryview(pcm)[offset:offset + 32 * (end - start)]
                if not any(data):
                    row["status"] = "silence"
            yield row, data


def distribution(labels, scores):
    if (len(labels) != len(scores) or any(not 0 <= p <= 1 for p in scores)
            or not math.isclose(sum(scores), 1, abs_tol=0.0001)):
        raise ValueError("invalid probabilities")
    return dict(zip(labels, scores))


def alternatives(probs):
    return dict(full=max(probs, key=probs.get), cohere=max(COHERE, key=probs.get),
                pair=max(PAIR, key=probs.get),
                outside_pl_en=sum(p for k, p in probs.items() if k not in PAIR))


def start_worker(stack, args, settings):
    if args.backend == "off":
        return None
    start = load.now()
    try:
        worker = stack.enter_context(load.process(
            args.home / "cohere", Path(native.__file__).resolve(), args.backend,
            args.assets.resolve(), str(args.threads), args.tiny_dll_sha256))
        info = json.loads(replay.worker_read(worker, 30))
        if "error" in info:
            settings["failure"] = info["error"]
            return None
        labels = info["labels"]
        count = 79 if args.backend == "tiny" else 107
        if len(labels) != count or len(set(labels)) != count or not set(COHERE) <= set(labels):
            raise ValueError("unexpected detector labels")
        settings.update(info)
        return worker
    except (OSError, RuntimeError, ValueError, KeyError) as error:
        settings["failure"] = type(error).__name__
        return None
    finally:
        settings["cold_start_ms"] = load.now() - start


def observe(worker, settings, batch, clock=None):
    """Serial offline. Under load allow one running and one pending without waiting to submit."""
    capacity = threading.BoundedSemaphore(2)
    previous = 0

    def classify(row, data):
        nonlocal previous
        try:
            if "failure" in settings:
                row["status"] = "unavailable"
                return
            start = load.now()
            at = row["end_ms"]
            dispatch = max(at, previous) if clock is None else max(at, start - clock)
            expired = dispatch - at >= MAX_AGE
            if clock is not None and expired:
                row["status"] = "stale"
                return
            # The pipe watchdog kills a wedged native process. Never retry a failed model.
            result = json.loads(replay.worker_read(worker, 2, data))
            elapsed = load.now() - start
            if "error" in result:
                settings["failure"] = result["error"]
                row["status"] = "failed"
                return
            probs = distribution(settings["labels"], result["scores"])
            settings.update(cpu_ms=result["cpu_ms"], peak_bytes=result["peak_bytes"])
            # Retain late computations for offline classification, never for timed decisions.
            row.update(inference_ms=result["inference_ms"], scores=result["scores"], **alternatives(probs))
            if expired:
                # This offline-only computation would never have occupied the paced worker.
                row["status"] = "stale"
            else:
                previous = math.ceil(dispatch + elapsed)
                row.update(ready_ms=previous, status="stale" if previous - at > MAX_AGE else "ok")
        except (OSError, RuntimeError, ValueError, KeyError, TypeError) as error:
            settings["failure"] = type(error).__name__
            row["status"] = "failed"
        finally:
            capacity.release()

    with ThreadPoolExecutor(1) as pool:
        for row, data in batch:
            if "status" in row:
                continue
            if not worker:
                row["status"] = "disabled" if settings["backend"] == "off" else "unavailable"
                continue
            if clock is not None:
                load.wait_until(clock + row["end_ms"])
            if not capacity.acquire(blocking=False):
                row["status"] = "dropped"
            elif clock is None:
                classify(row, data)
            else:
                pool.submit(classify, row, data)


def quantiles(values):
    values = sorted(values)
    if not values:
        return dict(n=0)
    return dict(n=len(values), p50=values[math.ceil(0.5 * len(values)) - 1],
                p95=values[math.ceil(0.95 * len(values)) - 1], maximum=values[-1])


def workload(rows):
    """Count eligible work even when the observer dropped it before dispatch."""
    eligible = [r for r in rows if r["status"] not in ("silence", "short", "excluded")]
    result = {}
    for name, sample in (("windows", eligible), ("finals", [r for r in eligible if r["final"]])):
        on_time = sum(r["status"] == "ok" for r in sample)
        result[name] = dict(eligible=len(sample), on_time=on_time,
                            fraction=replay.ratio(on_time, len(sample)))
    result["sufficient"] = all((result[k]["fraction"] or 0) >= 0.9 for k in ("windows", "finals"))
    return result


def summarize(rows, controls, settings, audio_ms):
    timed = [r for r in rows if "inference_ms" in r]
    warm = defaultdict(list)
    for row in timed[1:]:
        duration = row["end_ms"] - row["start_ms"]
        bucket = next((str(t) for t in replay.DURATIONS if duration <= t), "longer")
        warm[bucket].append(row["inference_ms"])
    result = dict(status=Counter(r["status"] for r in rows), audio_ms=audio_ms,
                  first_ms=timed[0]["inference_ms"] if timed else None,
                  warm_ms={k: quantiles(v) for k, v in warm.items()})
    if "cpu_ms" in settings and audio_ms:
        work = settings["cpu_ms"] - settings["startup_cpu_ms"]
        result["cpu_ms_per_audio_min"] = work * 60000 / audio_ms
    if controls:
        if settings["backend"] != "off":
            result["workload"] = workload(rows)
        for phase in ("preview", "final"):
            result[phase + "_ms"] = quantiles(v for c in controls for v in c["latency_ms"][phase])
        result["stop_ms"] = quantiles(c["stop_ms"] for c in controls)
    return result


def predictions(rows, subset):
    for row in rows:
        if not row["final"]:
            continue
        label = row.get(subset) if row["status"] == "ok" else None
        # Keep model-specific labels in the cache. v1 accepts only ISO language codes.
        if label:
            label = label.split("-")[0]
        if not replay.language(label):
            label = None
        p = dict(id=row["id"], language=label, reason=row["status"], strong=False)
        if label:
            p.update(detected_ms=row["ready_ms"])
        yield p


def cpu_name():
    if sys.platform == "win32":
        import winreg
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as cpu:
            return winreg.QueryValueEx(cpu, "ProcessorNameString")[0].strip()
    return platform.processor()


def run(args):
    all_spans = replay.load_fixture(args.fixture)
    spans = [s for s in all_spans if s["split"] == args.split]
    if not spans:
        raise ValueError("empty split")
    digest = replay.fixture_sha256(all_spans)
    settings = dict(backend=args.backend, threads=args.threads, cpu=cpu_name(), os=platform.platform(),
                    split=args.split, sliding=args.sliding, load=args.load, max_age_ms=MAX_AGE,
                    harness_sha256={p.name: replay.file_hash(p) for p in map(Path, (
                        __file__, native.__file__, load.__file__, replay.__file__))})
    rows, controls = [], []
    with ExitStack() as stack:
        worker = start_worker(stack, args, settings)
        for _, group in itertools.groupby(spans, key=lambda s: s["meeting"]):
            meeting = list(group)
            batch = sorted(jobs(meeting, args.sliding), key=lambda job: job[0]["end_ms"])
            if args.load:
                controls.append(load.run(args.home, meeting, lambda t: observe(worker, settings, batch, t)))
            else:
                observe(worker, settings, batch)
            rows.extend(r for r, _ in batch)
    audio_ms = sum(s["end_ms"] - s["start_ms"] for s in spans if load.spoken(s))
    summary = summarize(rows, controls, settings, audio_ms)
    decisions = {k: list(predictions(rows, k)) for k in ("full", "cohere", "pair")}
    comparison = {key: {group: facets["all"] for group, facets in replay.score(spans, ps).items()}
                  for key, ps in decisions.items()}
    return dict(version=1, fixture_sha256=digest, settings=settings, observations=rows,
                controls=controls, summary=summary, comparison=comparison,
                variant=args.backend + ("-sliding" if args.sliding else "-whole") + "-full",
                predictions=decisions["full"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("result", type=Path)
    parser.add_argument("--home", type=Path, default=replay.ROOT / "dist")
    parser.add_argument("--backend", choices=("off", "tiny", "ecapa"), default="off")
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--tiny-dll-sha256", default=native.TINY_DLL)
    parser.add_argument("--threads", type=int, choices=range(1, 9), default=2)
    parser.add_argument("--split", choices=("tune", "eval"), default="tune")
    parser.add_argument("--sliding", action="store_true")
    parser.add_argument("--load", action="store_true")
    args = parser.parse_args()
    args.home = args.home.resolve()
    if args.backend != "off" and not args.assets:
        parser.error("--assets required for detector")
    if args.result.exists():
        parser.error("result already exists")
    result = run(args)
    replay.write_json(args.result, result)
    print(json.dumps(result["summary"]))
    if "failure" in result["settings"]:
        sys.exit("detector unavailable, see local result")


if __name__ == "__main__":
    main()
