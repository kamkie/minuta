"""Observational language policies for cached detector scores. See docs/LANGUAGE_POLICY.md."""
import argparse
from collections import defaultdict, deque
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


def choose(probs, span, mode, thresholds, context):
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
    return context.preference(span, mode, thresholds)


def abstain(key, reason):
    return dict(id=key, language=None, strong=False, reason=reason)


def direct_pair(row):
    """Keep the original global winner and arrival time only for strong PL/EN evidence."""
    if row["language"] is None or (row["strong"] and row["language"] in detectors.PAIR):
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
        if row["status"] == "ok":
            ready = row["ready_ms"]
            if type(ready) is not int or ready < row["end_ms"]:
                raise ValueError("impossible completion time")
            probs = detectors.distribution(labels, row["scores"])
            if ready - row["end_ms"] > detectors.MAX_AGE:
                row = dict(row, status="stale")
            else:
                row = dict(row, probs=probs)
        grouped[row["id"]].append(row)
    if seen.keys() != expected.keys():
        raise ValueError("incomplete cache")
    return grouped


def meeting_decisions(spans, grouped, mode, thresholds):
    context = Context()
    owned, latest = set(), {}
    final, first = {}, {}
    evidence = defaultdict(set)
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
        code, reason = choose(row["probs"], span, mode, thresholds, context)
        if reason == "direct":
            evidence[key].add(code)
        decision = abstain(key, reason)
        if len(evidence[key]) > 1:
            decision.update(conflict=True, reason="conflict")
        elif code:
            decision.update(language=code, detected_ms=ready, strong=reason == "direct")
            first.setdefault(key, decision)
        if row["final"]:
            final[key] = decision
            if decision["strong"]:
                context.add(span, code)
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
    args.output.mkdir(parents=True)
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
    run(parser.parse_args())
