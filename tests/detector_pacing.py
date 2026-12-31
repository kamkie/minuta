"""Two bracketed fixed-span contention trials. See docs/DETECTORS.md."""
import argparse
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bilingual as replay
import detectors

VARIANTS = ("tiny", "tiny-sliding", "ecapa", "ecapa-sliding")


def schedule():
    yield "warmup", "off"
    for direction, variants in (("forward", VARIANTS), ("reverse", reversed(VARIANTS))):
        yield direction + "-before", "off"
        for variant in variants:
            yield direction + "-" + variant, variant
        yield direction + "-after", "off"


def screen(actual, before, after, budget, noise_limit=None):
    if None in (actual, before, after):
        return dict(outcome="inconclusive")
    deltas = [actual - before, actual - after]
    noise = abs(after - before)
    if ((noise_limit is not None and noise >= noise_limit)
            or min(deltas) <= budget < max(deltas)):
        outcome = "inconclusive"
    else:
        outcome = "pass" if max(deltas) <= budget else "fail"
    return dict(observed=actual, off_before=before, off_after=after, off_spread=noise,
                added_ms=deltas, outcome=outcome)


def compare(doc, before, after):
    docs = (doc, before, after)
    controls = [r["controls"][0] for r in docs]
    for item in docs:
        if len(item["controls"]) != 1 or item["fixture_sha256"] != doc["fixture_sha256"]:
            raise ValueError("expected one identical meeting")
        for key in ("split", "harness_sha256", "threads", "max_age_ms"):
            if item["settings"][key] != doc["settings"][key]:
                raise ValueError("inconsistent replay settings")
    for key in ("cohere", "cohere_threads", "speaker_threads", "packets"):
        if len({c[key] for c in controls}) != 1:
            raise ValueError("inconsistent worker configuration")
    hashes = {k: len({c[k] for c in controls}) == 1 for k in ("captions_sha256", "speakers_sha256")}
    summary = doc["summary"]
    result = dict(hashes_equal=hashes, workload=summary["workload"], status=summary["status"],
                  cpu_ms_per_audio_min=summary.get("cpu_ms_per_audio_min"))
    if not all(hashes.values()):
        return dict(result, outcome="output mismatch")
    if not summary["workload"]["sufficient"]:
        return dict(result, outcome="insufficient detector work")
    for phase in ("preview", "final"):
        samples = [c["latency_ms"][phase] for c in controls]
        if len({len(v) for v in samples}) != 1:
            raise ValueError("different request counts")
        p95 = [detectors.quantiles(v).get("p95") for v in samples]
        result[phase] = screen(*p95, budget=100, noise_limit=50)
    result["stop"] = screen(*(c["stop_ms"] for c in controls), budget=1000)
    outcomes = {result[k]["outcome"] for k in ("preview", "final", "stop")}
    if "inconclusive" in outcomes:
        return dict(result, outcome="inconclusive")
    return dict(result, outcome="fail" if "fail" in outcomes else "pass")


def run(fixture, output, home, assets, split):
    spans = [s for s in replay.load_fixture(fixture) if s["split"] == split]
    if len({s["meeting"] for s in spans}) != 1:
        raise ValueError("choose a single continuous meeting for pacing")
    output.mkdir(parents=True)
    order = list(schedule())
    for i, (name, variant) in enumerate(order, 1):
        print(f"{i}/{len(order)} {name}", flush=True)
        args = [sys.executable, "-I", "-B", Path(detectors.__file__).resolve(), fixture,
                output / (name + ".json"), "--home", home, "--assets", assets, "--load",
                "--split", split, "--backend", variant.split("-")[0]]
        if variant.endswith("-sliding"):
            args.append("--sliding")
        subprocess.run(args, check=True, creationflags=subprocess.CREATE_NO_WINDOW)

    # Keep only compact comparisons here. Individual observations remain in the run files.
    report = {}
    for direction in ("forward", "reverse"):
        prefix = direction + "-"
        before = replay.read_json(output / (prefix + "before.json"))
        after = replay.read_json(output / (prefix + "after.json"))
        report[direction] = {v: compare(replay.read_json(output / (prefix + v + ".json")), before, after)
                             for v in VARIANTS}
    replay.write_json(output / "summary.json", report)
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--home", type=Path, default=replay.ROOT / "dist")
    parser.add_argument("--assets", type=Path, required=True)
    parser.add_argument("--split", choices=("tune", "eval"), default="tune")
    run(**vars(parser.parse_args()))
