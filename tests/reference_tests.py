"""Model-free invariants for the optional speech experiments."""

from pathlib import Path
import sys
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import reference_cohere as cohere


def span(**changes):
    return dict(id="a", speaker="A", language="pl", meeting="m", channel="system",
                start_ms=0, end_ms=800, wav="voice.wav", track=0, origin_ms=0,
                text="Tak tak") | changes


class Cohere(unittest.TestCase):
    def test_only_touching_same_speaker_same_language(self):
        left = span()
        right = span(id="b", start_ms=800, end_ms=1500)
        self.assertEqual(cohere.context([left, right], 0)["end_ms"], 1500)
        self.assertEqual(cohere.context([left, right], 1)["start_ms"], 0)
        for change in (dict(meeting="z"), dict(speaker="B"), dict(language="en"),
                       dict(channel="mic"), dict(track=1), dict(origin_ms=10), dict(start_ms=801),
                       dict(switch_from="en"), dict(tags=["overlap"]), dict(end_ms=8001),
                       dict(activity=[[800, 1150, "B"]]), dict(word_speakers=["A", "B"])):
            self.assertIsNone(cohere.context([left, right | change], 0), change)

    def test_timing_owns_only_complete_target_words(self):
        result = SimpleNamespace(text="Tak tak", words=[
            SimpleNamespace(text="Tak", t0_ms=0, t1_ms=400),
            SimpleNamespace(text="tak", t0_ms=800, t1_ms=1300)])
        self.assertEqual(cohere.owned_text(result, span(end_ms=1500), span()), "Tak")
        result.words[1].t0_ms = 780
        with self.assertRaises(ValueError):
            cohere.owned_text(result, span(end_ms=1500), span())

    def test_retry_uses_independent_decision_or_keeps_auto(self):
        def retry(s, p, run=self.fail):
            return cohere.retry([s], 0, "original", "explicit", {"a": p}, ["pl", "en"], run)

        for p in ({}, dict(language=None, strong=True), dict(language="xx", strong=True),
                  dict(language="en", strong=False), dict(language="en", strong=True, conflict=True),
                  dict(language="pl", strong=True, detected_ms=801)):
            self.assertEqual(retry(span(), p)["text"], "original")
        for s in (span(end_ms=3000), span(language="mixed"), span(tags=["overlap"])):
            self.assertEqual(retry(s, span(strong=True))["text"], "original")

        def failed(*args):
            raise RuntimeError()

        for run in (failed, lambda *args: ""):
            self.assertEqual(retry(span(), span(strong=True), run)["text"], "original")
        prediction = dict(language="en", strong=True)
        self.assertEqual(retry(span(), prediction, lambda s, t, lang: lang)["text"], "en")

    def test_repeats_and_ties(self):
        for text, expected in [("tak tak", "helped"), ("tak", "unchanged"),
                               ("Tak!", "changed_tie"), ("", "hurt")]:
            self.assertEqual(cohere.compare(span(), "tak", text)["outcome"], expected)

    def test_decision_deadline_includes_first_decode(self):
        labels = {"a": dict(language="en", strong=True, detected_ms=830)}
        self.assertEqual(cohere.decision(span(), labels, 830), ("en", "after_span"))
        self.assertEqual(cohere.decision(span(), labels, 829), (None, "stale"))

    def test_fifo_accounts_for_next_request_and_stop(self):
        rows = [span(), span(start_ms=800, end_ms=900)]
        base = [dict(wall_ms=50)] * 2
        retry = [dict(wall_ms=90, lookahead_ms=0), dict(wall_ms=0)]
        self.assertEqual(cohere.serial_cost(rows, base, retry)["m"],
                         dict(added_final_wait_ms=[0, 40], added_drain_ms=40))


if __name__ == "__main__":
    unittest.main()
