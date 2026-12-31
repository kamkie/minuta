"""Inputs shared by the opt-in Cohere and WhisperX comparisons."""

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import time

import bilingual


def arguments(description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("output", type=Path, help="fresh directory")
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--labels", type=Path, help="independent v1 decisions, null to abstain")
    return parser


def inputs(path, spans, digest):
    data = path.read_bytes()
    doc = json.loads(data)
    if doc.get("version") != 1 or doc.get("fixture_sha256") != digest:
        raise ValueError(f"{path}: wrong version or fixture")
    return (bilingual.predictions_by_id(spans, doc["predictions"]),
            {"variant": doc["variant"], "sha256": hashlib.sha256(data).hexdigest()})


def prepare(args):
    spans = bilingual.load_fixture(args.fixture)
    digest = bilingual.fixture_sha256(spans)
    if args.labels:
        decisions, source = inputs(args.labels, spans, digest)
    else:
        decisions = {s["id"]: dict(language=s["language"], strong=True) for s in spans}
        source = {"variant": "reference"}
    args.output.mkdir(parents=True)
    return spans, decisions, dict(version=1, fixture_sha256=digest, settings={"labels": source})


def decision(s, decisions, deadline):
    row = decisions.get(s["id"], {})
    if row.get("strong") is not True or row.get("conflict") or not bilingual.language(row.get("language")):
        return None, "abstained"
    detected = row.get("detected_ms")
    if detected is None:
        return row["language"], "untimed"
    if deadline is not None and detected > deadline:
        return None, "stale"
    return row["language"], "after_span" if detected > s["end_ms"] else "within_span"


def groups(spans, rows):
    buckets = defaultdict(list)
    other = {s["meeting"] for s in spans if s["language"] not in ("pl", "silence")}
    for s, row in zip(spans, rows, strict=True):
        prefix = f"{s['split']}/{s['kind']}/"
        for key in ["all", "meeting/" + s["meeting"], "language/" + (s["language"] or "unknown")]:
            buckets[prefix + key].append(row)
        if s.get("first_reply"):
            buckets[prefix + "first_reply"].append(row)
        if s["meeting"] not in other:
            buckets[prefix + "pl_only"].append(row)
        for tag in set(s.get("tags", [])):
            buckets[prefix + "tag/" + tag].append(row)
    return buckets.items()


def measure(row, fn):
    wall, cpu = time.perf_counter(), time.process_time()
    try:
        return fn()
    finally:
        row.update(wall_ms=round((time.perf_counter() - wall) * 1000, 3),
                   cpu_ms=round((time.process_time() - cpu) * 1000, 3))
