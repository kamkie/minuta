"""Observational language policies for cached detector scores. See docs/LANGUAGE_POLICY.md."""
import argparse
from collections import Counter, defaultdict, deque
from dataclasses import asdict, dataclass
import itertools
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bilingual as replay
import detectors

MODES = ("pair", "raw", "meeting", "exchange")


@dataclass(frozen=True)
class Thresholds:
    strong: float = 0.75
    mass: float = 0.5
    margin: float = 0.2
    exchange_ms: int = 5000

    def __post_init__(self):
        if not (0.5 < self.strong <= 1 and 0 < self.mass <= 1 and 0 < self.margin <= 1
                and type(self.exchange_ms) is int and self.exchange_ms > 0):
            raise ValueError("invalid thresholds")


class Context:
    """One meeting. Only independent final observations can change state."""

    def __init__(self):
        self.votes = deque(maxlen=12)
        self.recent = None
        self.last_end = -1

    def add(self, span, language):
        end = span["end_ms"]
        overlaps = span["start_ms"] < self.last_end
        self.last_end = max(self.last_end, end)
        if overlaps:
            self.recent = None
            return
        if language in detectors.PAIR:
            if end - span["start_ms"] >= 1000:
                self.votes.append((end, language))
            self.recent = end, language
        else:
            self.recent = None

    def preference(self, span, mode, thresholds):
        start = span["start_ms"]
        if mode == "exchange" and self.recent:
            end, language = self.recent
            if 0 <= start - end <= thresholds.exchange_ms:
                return language, "exchange"
        if mode in ("meeting", "exchange"):
            votes = [code for end, code in self.votes if end <= start]
            for code in detectors.PAIR:
                if len(votes) >= 3 and votes.count(code) * 3 >= 2 * len(votes):
                    return code, "meeting"
        return None, "uncertain"


def choose(probs, span, mode, thresholds, context, evidence):
    pl, en = probs["pl"], probs["en"]
    best = max(probs, key=probs.get)
    if mode == "pair":
        return ("pl" if pl >= en else "en"), "forced"
    if probs[best] >= thresholds.strong:
        code = best.split("-")[0]
        if replay.language(code):
            return code, "direct"
        return None, "out_of_set"
    if best not in detectors.PAIR or pl + en < thresholds.mass:
        return None, "out_of_set"
    if abs(pl - en) >= thresholds.margin:
        return best, "raw"
    if len(evidence) == 1:
        return next(iter(evidence)), "span"
    return context.preference(span, mode, thresholds)


def abstain(key, reason):
    return dict(id=key, language=None, strong=False, reason=reason)


def direct_pair(row):
    """Keep the original global winner and arrival time only for strong PL/EN evidence."""
    if row["language"] is None or (row["reason"] == "direct" and row["strong"]
                                   and row["language"] in detectors.PAIR):
        return row
    return abstain(row["id"], "outside_pair" if row["language"] not in detectors.PAIR else "not_strong")


def index_cache(spans, cache):
    settings = cache["settings"]
    labels = settings["labels"]
    if len(set(labels)) != len(labels) or not set(detectors.PAIR) <= set(labels):
        raise ValueError("invalid label set")
    expected = {(s["id"], start, end): end == s["end_ms"] for s in spans
                for start, end in detectors.windows(s, settings["sliding"])}
    seen = {}
    grouped = defaultdict(list)
    for row in cache["observations"]:
        key = row["id"], row["start_ms"], row["end_ms"]
        if key not in expected or expected[key] is not row["final"]:
            raise ValueError("unexpected detector window")
        if key in seen:
            if seen[key] != row:
                raise ValueError("contradictory duplicate window")
            continue
        seen[key] = row
        if row["status"] == "ok" or (row["status"] == "stale" and "scores" in row):
            row = dict(row, probs=detectors.distribution(labels, row["scores"]))
            if row["status"] == "ok" or "ready_ms" in row:
                ready = row.get("ready_ms")
                if type(ready) is not int or ready < row["end_ms"]:
                    raise ValueError("impossible completion time")
                if ready - row["end_ms"] > detectors.MAX_AGE:
                    row["status"] = "stale"
        grouped[row["id"]].append(row)
    if seen.keys() != expected.keys():
        raise ValueError("incomplete cache")
    return grouped


def paired_final_scores(spans, left, right, thresholds):
    """Compare final-window classifiers without changing either cache's clock."""
    groups = {}
    for span in spans:
        target = span["language"]
        if not replay.language(target):
            continue
        group = groups.setdefault(span["kind"], dict(clear=0, completed_together=0,
                                                     on_time_together=0, arms={}))
        group["clear"] += 1
        finals = [next(r for r in cache[span["id"]] if r["final"]) for cache in (left, right)]
        completed = all("probs" in r for r in finals)
        timely = all(r["status"] == "ok" for r in finals)
        group["completed_together"] += completed
        group["on_time_together"] += timely
        for side, row in zip(("left", "right"), finals):
            arm = group["arms"].setdefault(side, dict(completed=0, on_time=0, scores={}))
            arm["completed"] += "probs" in row
            arm["on_time"] += row["status"] == "ok"
            if "probs" not in row:
                continue
            choices = detectors.alternatives(row["probs"])
            winner = choices["full"]
            choices["direct"] = (winner if winner in detectors.PAIR and
                                 row["probs"][winner] >= thresholds.strong else None)
            for mode in ("full", "cohere", "pair", "direct"):
                label = (choices[mode] or "").split("-")[0]
                counts = arm["scores"].setdefault(mode, Counter())
                for sample, include in (("paired", completed), ("paired_timed", timely),
                                        ("timed", row["status"] == "ok")):
                    counts[sample + "_decided"] += int(include and replay.language(label))
                    counts[sample + "_correct"] += int(include and label == target)
    return groups


def meeting_decisions(spans, grouped, mode, thresholds):
    context = Context()
    owned, latest = set(), {}
    final, first = {}, {}
    evidence = defaultdict(set)
    latest_clear = {}
    events = []
    for span in spans:
        key = span["id"]
        source = span["channel"], span.get("audio_id", key)
        if not detectors.load.spoken(span):
            final[key] = abstain(key, "excluded")
        elif span["language"] == "silence":
            final[key] = abstain(key, "silence")
        elif source in owned:
            final[key] = abstain(key, "carried")
        else:
            owned.add(source)
            for row in grouped[key]:
                if row["status"] == "ok":
                    events.append((row["ready_ms"], row["end_ms"], key, span, row))
                elif row["final"]:
                    final[key] = abstain(key, row["status"])

    for ready, end, key, span, row in sorted(events):
        channel = span["channel"]
        if end <= latest.get(channel, -1):
            if row["final"]:
                final[key] = abstain(key, "superseded")
            continue
        latest[channel] = end
        code, reason = choose(row["probs"], span, mode, thresholds, context, evidence[key])
        if reason == "direct":
            evidence[key].add(code)
        if reason in ("direct", "raw"):
            latest_clear[key] = code
        elif reason == "out_of_set" and evidence[key]:
            # Low pair mass alone says nothing about the previous strong window.
            probs = row["probs"]
            best = max(probs, key=probs.get)
            runner_up = max(p for label, p in probs.items() if label != best)
            clear_lead = probs[best] >= thresholds.mass and probs[best] - runner_up >= thresholds.margin
            if best not in detectors.PAIR and (probs[best] >= thresholds.strong or clear_lead):
                latest_clear[key] = best.split("-")[0]
        decision = abstain(key, reason)
        if len(evidence[key]) > 1 or (reason == "span" and latest_clear[key] != code):
            decision.update(conflict=True, reason="conflict")
        elif code:
            decision.update(language=code, detected_ms=ready, strong=row["final"] and reason == "direct")
            first.setdefault(key, decision)
        if row["final"]:
            final[key] = decision
            if decision["reason"] in ("direct", "span"):
                context.add(span, code)
            elif decision.get("conflict") or (reason == "raw" and context.recent
                                               and code != context.recent[1]):
                context.recent = None
    for span in spans:
        key = span["id"]
        yield final[key], first.get(key, final[key])


def compare(spans, grouped, mode, thresholds):
    pairs = []
    for _, meeting in itertools.groupby(spans, key=lambda s: s["meeting"]):
        pairs.extend(meeting_decisions(list(meeting), grouped, mode, thresholds))
    final, first = map(list, zip(*pairs))
    return dict(predictions=final, first_predictions=first, groups=replay.score(spans, final),
                first_groups=replay.score(spans, first))


def summary(groups):
    output = {}
    for group, facets in groups.items():
        for name in ("all", "pl_only"):
            if name in facets:
                data = facets[name]
                output[group + "/" + name] = {k: data[k] for k in (
                    "clear", "decided", "correct", "coverage", "abstentions", "first_replies",
                    "reply_correct", "reply_success", "switches", "immediate", "missed",
                    "on_time", "late", "untimed", "unmarked_transitions", "contradictory_switches",
                    "false_switches", "exposure_ms", "false_per_hour")}
                output[group + "/" + name]["delay_ms"] = detectors.quantiles(data["detection_delays_ms"])
    return output


def run(args):
    fixture = replay.load_fixture(args.fixture)
    digest = replay.fixture_sha256(fixture)
    cache = replay.read_json(args.cache)
    if cache["version"] != 1 or cache["fixture_sha256"] != digest:
        raise ValueError("wrong fixture or cache version")
    settings = cache["settings"]
    if "failure" in settings or settings["backend"] not in ("tiny", "ecapa"):
        raise ValueError("need a successful detector replay")
    split = settings["split"]
    if args.sweep and split != "tune":
        raise ValueError("sweep uses the tuning split")
    spans = [s for s in fixture if s["split"] == split]
    grouped = index_cache(spans, cache)
    thresholds = Thresholds(args.strong, args.mass, args.margin, args.exchange_ms)
    metadata = dict(thresholds=asdict(thresholds), detector=settings,
                    cache_sha256=replay.file_hash(args.cache), policy_sha256=replay.file_hash(Path(__file__)))
    if args.compare_with:
        other = replay.read_json(args.compare_with)
        peer = other["settings"]
        if (other["version"] != 1 or other["fixture_sha256"] != digest or "failure" in peer
                or peer["backend"] not in ("tiny", "ecapa") or peer["split"] != split
                or peer["sliding"] != settings["sliding"]):
            raise ValueError("need a successful cache with matching fixture, split and windows")
        paired = paired_final_scores(spans, grouped, index_cache(spans, other), thresholds)
    args.output.mkdir(parents=True)
    if args.compare_with:
        replay.write_json(args.output / "paired.json", dict(
            fixture_sha256=digest, split=split, strong=thresholds.strong, groups=paired,
            left=dict(backend=settings["backend"], sha256=metadata["cache_sha256"]),
            right=dict(backend=peer["backend"], sha256=replay.file_hash(args.compare_with))))
    report = {}
    for mode in MODES:
        result = compare(spans, grouped, mode, thresholds)
        report[mode] = dict(final=summary(result["groups"]), first=summary(result["first_groups"]))
        variant = cache["variant"].removesuffix("-full") + "-" + mode
        replay.write_json(args.output / (mode + ".json"),
                          dict(version=1, fixture_sha256=digest, settings=metadata, variant=variant, **result))
        if mode == "exchange":
            direct = [direct_pair(row) for row in result["predictions"]]
            replay.write_json(args.output / "direct.json",
                              dict(version=1, fixture_sha256=digest, settings=metadata,
                                   variant=variant + "-direct-pl-en", predictions=direct,
                                   groups=replay.score(spans, direct)))
    replay.write_json(args.output / "comparison.json", report)
    if args.sweep:
        sweep = []
        for strong, mass, margin in itertools.product((0.65, 0.8), (0.35, 0.55), (0.1, 0.25)):
            candidate = Thresholds(strong, mass, margin, thresholds.exchange_ms)
            scores = {m: summary(compare(spans, grouped, m, candidate)["groups"])
                      for m in MODES if m != "pair"}
            sweep.append(dict(thresholds=asdict(candidate), scores=scores))
        replay.write_json(args.output / "sweep.json", sweep)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--strong", type=float, default=Thresholds.strong)
    parser.add_argument("--mass", type=float, default=Thresholds.mass)
    parser.add_argument("--margin", type=float, default=Thresholds.margin)
    parser.add_argument("--exchange-ms", type=int, default=Thresholds.exchange_ms)
    parser.add_argument("--sweep", action="store_true")
    parser.add_argument("--compare-with", type=Path, help="another cache for paired final-window accuracy")
    run(parser.parse_args())
