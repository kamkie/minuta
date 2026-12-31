"""Model-free invariants for the optional speech experiments."""

from pathlib import Path
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import reference_cohere as cohere
import reference_whisperx as wx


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

    def test_other_channel_does_not_hide_touching_context(self):
        rows = [span(), span(id="mic", channel="mic", start_ms=500, end_ms=700),
                span(id="b", start_ms=800, end_ms=1500)]
        self.assertEqual(cohere.context(rows, 0)["end_ms"], 1500)
        self.assertEqual(cohere.context(rows, 2)["start_ms"], 0)
        self.assertIsNone(cohere.context(rows, 1))
        rows[2]["speaker"] = "B"
        self.assertIsNone(cohere.context(rows, 0))

    def test_timing_owns_only_complete_target_words(self):
        result = SimpleNamespace(text="Tak tak", words=[
            SimpleNamespace(text="Tak", t0_ms=0, t1_ms=400),
            SimpleNamespace(text="tak", t0_ms=800, t1_ms=1300)])
        self.assertEqual(cohere.owned_caption(result, span(end_ms=1500), span()),
                         dict(text="Tak", words=[["Tak", 0, 400]]))
        result.words[1].t0_ms = 780
        with self.assertRaisesRegex(cohere.DecodeFailure, "crosses_splice"):
            cohere.owned_caption(result, span(end_ms=1500), span())
        result.words[1].t0_ms = 1400
        with self.assertRaisesRegex(cohere.DecodeFailure, "invalid_timing"):
            cohere.owned_caption(result, span(end_ms=1500), span())
        result.words.clear()
        with self.assertRaisesRegex(cohere.DecodeFailure, "incomplete_timing"):
            cohere.owned_caption(result, span(end_ms=1500), span())

    def test_bad_audio_aborts_but_decoder_error_preserves_auto(self):
        speech = MagicMock()
        speech.run.side_effect = ValueError("decoder details")
        def retry():
            return cohere.retry([span()], 0, "original", "explicit", {"a": span(strong=True)},
                                ["pl"], lambda *args: cohere.decode(speech, *args))

        with patch.dict(sys.modules, {"numpy": MagicMock()}), patch.object(cohere.bilingual, "pcm16") as pcm:
            row = retry()
            self.assertEqual((row["text"], row["failure"]), ("original", "model_error"))
            pcm.side_effect = ValueError("truncated span")
            with self.assertRaisesRegex(ValueError, "truncated span"):
                retry()
            pcm.side_effect = FileNotFoundError()
            with self.assertRaises(FileNotFoundError):
                retry()

    def test_timed_auto_survives_replay_and_partial_scoring(self):
        s = span(split="tune", kind="synthetic", start_ms=900, end_ms=8900,
                 switch_from="en", words=[["Tak", 1000, 1400], ["tak", 4100, 4300]])
        speech, np = MagicMock(), MagicMock()
        audio = np.frombuffer.return_value.astype.return_value.__truediv__.return_value
        audio.__len__.return_value = 8 * 16000
        result = SimpleNamespace(text=s["text"], words=[
            SimpleNamespace(text=w, t0_ms=a-900, t1_ms=b-900) for w, a, b in s["words"]])
        speech.run.return_value = result
        with patch.dict(sys.modules, {"numpy": np}), patch.object(cohere.bilingual, "pcm16"):
            variants = cohere.replay([s], {}, [], lambda *args: cohere.decode(speech, *args))
            speech.run.assert_called_once_with(audio, timestamps="word", language=None)
            result.words[0].t0_ms = -1
            invalid = cohere.decode(speech, s, s)
            self.assertNotIn("words", invalid)
            self.assertIn("raw_words", invalid)
        for rows in variants.values():
            self.assertEqual(rows[0]["words"], s["words"])
            self.assertEqual(rows[0]["timing_source"], "auto")
        for report in cohere.score_variants([s], variants).values():
            window = report["common_support"]["tune/synthetic"]["all"]["first_3s"]
            self.assertEqual((window["scored"], window["words"], window["errors"]), (1, 1, 0))

    def test_changed_text_cannot_inherit_auto_times(self):
        def decode(clip, target, lang):
            return dict(text="New") if lang else dict(text="Old", words=[["Old", 0, 400]])

        variants = cohere.replay([span()], {"a": dict(language="pl", strong=True)}, ["pl"], decode)
        self.assertNotIn("words", variants["explicit"][0])
        self.assertTrue(variants["explicit"][0]["changed"])

    def test_retry_uses_independent_decision_or_keeps_auto(self):
        def retry(s, p, run=self.fail):
            return cohere.retry([s], 0, "original", "explicit", {"a": p}, ["pl", "en"], run)

        for p in ({}, dict(language=None, strong=True), dict(language="xx", strong=True),
                  dict(language="en", strong=False), dict(language="en", strong=True, conflict=True),
                  dict(language="pl", strong=True, detected_ms=801)):
            self.assertEqual(retry(span(), p)["text"], "original")
        for s in (span(end_ms=3000), span(language="mixed"), span(language="de"), span(tags=["overlap"])):
            self.assertEqual(retry(s, span(strong=True))["text"], "original")

        for run in (lambda *args: dict(text=""), lambda *args: dict(text="...")):
            self.assertEqual(retry(span(), span(strong=True), run)["text"], "original")
        prediction = dict(language="en", strong=True)
        self.assertEqual(retry(span(), prediction, lambda s, t, lang: dict(text=lang))["text"], "en")

    def test_repeats_and_ties(self):
        for text, expected in [("tak tak", "helped"), ("tak", "unchanged"),
                               ("Tak!", "changed_tie"), ("", "hurt")]:
            self.assertEqual(cohere.compare(span(), "tak", text)["outcome"], expected)

    def test_decision_deadline_includes_first_decode(self):
        labels = {"a": dict(language="en", strong=True, detected_ms=830)}
        self.assertEqual(cohere.decision(span(), labels, 830), ("en", "after_span"))
        self.assertEqual(cohere.decision(span(), labels, 829), (None, "stale"))
        self.assertEqual(cohere.decision(span(), labels, None), ("en", "after_span"))

    def test_protected_decisions_show_long_and_stale_controls_separately(self):
        spans = [span(language="mixed"), span(id="b", language="de"),
                 span(id="c", language="mixed", end_ms=4000), span(id="d", language="silence")]
        labels = {key: dict(language="pl", strong=True) for key in ("a", "b", "c")}
        labels["b"]["detected_ms"] = 900
        rows = [cohere.retry(spans, i, "original", "explicit", labels, ["pl"], self.fail)
                for i in range(len(spans))]
        self.assertEqual([r["strong_language"] for r in rows], ["pl", "pl", "pl", None])
        self.assertEqual(rows[1]["evidence"], "stale")
        for r in rows:
            r.update(changed=False, outcome="unchanged")
        report = cohere.summary(rows)
        self.assertEqual(report["protected_strong_decision"], 3)
        self.assertEqual(report["masked_retry"], 1)
        self.assertEqual(report["evidence"], {})
        self.assertEqual(report["control_evidence"], {"untimed": 2, "stale": 1, "abstained": 1})

    def test_arrival_counts_cover_retry_candidates_even_when_they_abstain(self):
        spans = [span(id=key) for key in ("a", "b", "c")] + [
            span(id="d", end_ms=3000), span(id="e", language="mixed")]
        labels = {key: dict(language="pl", strong=True, detected_ms=ms)
                  for key, ms in (("a", 810), ("b", 830), ("d", 3001), ("e", 900))}
        rows = [cohere.retry(spans, i, "original", "explicit", labels, ["pl"],
                             lambda *args: dict(text="original"), auto_ms=20)
                for i in range(len(spans))]
        for row in rows:
            row.update(changed=False, outcome="unchanged")
        report = cohere.summary(rows)
        self.assertEqual(report["evidence"], {"after_span": 1, "stale": 1, "abstained": 1})
        self.assertEqual(report["control_evidence"], {"after_span": 1, "stale": 1})

    def test_scored_windows_show_standalone_and_common_denominators(self):
        rows = [span(split="tune", kind="synthetic", end_ms=4000, switch_from="en",
                     words=[["Tak", 100, 500], ["tak", 3200, 3600]])]
        variants = dict(auto=[dict(id="a", words=rows[0]["words"])],
                        explicit=[dict(id="a", text="Tak tak")])
        reports = cohere.score_variants(rows, variants)
        auto = reports["auto"]["scores"]["tune/synthetic"]["all"]
        for key in ("first_3s", "first_3s_target"):
            self.assertEqual(auto[key]["scored"], 1)
            for name, report in reports.items():
                common = report["common_support"]["tune/synthetic"]["all"]
                self.assertEqual(common[key]["scored"], 0)
                self.assertEqual(common[key]["excluded"], int(name == "auto"))
                self.assertEqual(common["full"]["words"], 2)

    def test_incorrect_label_stress_is_separate_and_silence_stays_auto(self):
        rows = [span(end_ms=300, text="Tak."), span(id="b", language="silence", text="")]
        def decode(clip, target, lang):
            if target["id"] == "b":
                self.assertIsNone(lang)
            return dict(text="Wrong" if lang == "en" else target["text"])

        labels = {"a": dict(language="pl", strong=True), "b": dict(language="en", strong=True)}
        variants = cohere.replay(rows, labels, ["pl", "en"], decode, True)
        self.assertEqual(variants["wrong_language"][0]["outcome"], "hurt")
        for mode, predictions in variants.items():
            self.assertEqual(predictions[1]["text"], "")
            if mode != "wrong_language":
                self.assertEqual(predictions[0]["text"], "Tak.")

    def test_fifo_accounts_for_next_request_and_stop(self):
        rows = [span(), span(start_ms=800, end_ms=900)]
        base = [dict(wall_ms=50)] * 2
        retry = [dict(wall_ms=90, lookahead_ms=0), dict(wall_ms=0)]
        self.assertEqual(cohere.serial_cost(rows, base, retry)["m"],
                         dict(added_final_wait_ms=[0, 40], added_drain_ms=40))


class Alignment(unittest.TestCase):
    def setUp(self):
        self.row = span(activity=[[0, 400, "A"], [400, 800, "B"]],
                        words=[["Tak", 40, 250], ["tak", 460, 750]], word_speakers=["A", "B"])
        self.raw = [dict(word="Tak", start=.05, end=.25), dict(word="tak", start=.46, end=.74)]
        self.models = wx.Models(self.load)

    def load(self, lang):
        if lang == "en":
            raise FileNotFoundError()
        return SimpleNamespace(align=lambda *args: {"word_segments": self.raw}), None, None

    def compare(self, path="live", selector="en", languages=(), s=None, probe=False):
        return wx.compare(s or self.row, "Tak  tak", path, selector, languages,
                          {"a": dict(language="pl", strong=True)}, self.models, None, probe, 0)

    def test_one_word_and_overlap(self):
        gate = wx.eligibility
        self.assertEqual(gate(self.row, "Sure", "live")[0], "one_word")
        self.assertEqual(gate(self.row, "Sure", "offline")[0], "mixed")
        self.assertEqual(gate(span(), "Tak tak", "live")[0], "unknown")
        overlap = span(activity=[[0, 600, "A"], [250, 800, "B"]])
        self.assertEqual(gate(overlap, "Tak tak", "live")[0], "not_mixed")
        self.assertEqual(gate(overlap, "Tak tak", "offline")[0], "mixed")
        self.assertEqual(gate(span(activity=[[0, 320, "A"], [320, 640, "B"]]),
                              "Tak tak", "live")[0], "mixed")

    def test_live_requires_exclusive_milliseconds_even_with_duplicate_activity(self):
        for boundary, expected in [(319, "not_mixed"), (320, "mixed")]:
            s = span(activity=[[0, 480, "A"], [0, 450, "A"], [boundary, 800, "B"]])
            gate, _ = wx.eligibility(s, "One two", "live")
            self.assertEqual(gate, expected)
            self.assertEqual(wx.bilingual.live_alignment(s, "One two"),
                             "candidate" if expected == "mixed" else "bypass")

    def test_offline_filters_runs_before_bridging_and_clipping(self):
        s = span(end_ms=2400, activity=[[0, 1040, "A"], [1040, 1200, "B"], [1200, 2400, "A"]])
        gate, data = wx.eligibility(s, "One two", "offline")
        self.assertEqual((gate, data["frames"]), ("not_mixed", [1] * 30))
        self.assertEqual(list(wx.filtered_runs([(0, 4), (7, 11), (12, 14), (15, 19)])),
                         [(0, 4), (4, 11), (15, 19)])
        prior = self.row | dict(offline_activity=[[0, 640, "A"], [640, 800, "B"]])
        self.assertEqual(wx.eligibility(prior, "One two", "offline")[0], "prior")
        following = span(id="b", start_ms=800, end_ms=960, activity=[[800, 960, "B"]])
        for other, expected in [(following, "mixed"), (following | dict(track=1), "prior"),
                                (following | dict(meeting="z"), "prior")]:
            cache = wx.offline_timelines([prior, other])
            self.assertEqual(wx.eligibility(prior, "One two", "offline", cache)[0], expected)

    def test_offline_run_threshold_is_stable_across_frame_phases(self):
        for start in range(80):
            for duration, expected in ((170, "not_mixed"), (240, "not_mixed"), (320, "mixed")):
                s = span(activity=[[0, 800, "A"], [start, start + duration, "B"]])
                gate, data = wx.eligibility(s, "One two", "offline")
                self.assertEqual(gate, expected, (start, duration))
                self.assertEqual(data["frames"].count(-1), 4 if duration == 320 else 0)

    def test_handoff_frame_has_one_owner_even_when_both_captions_see_it(self):
        for boundary, expected in ((1000, ["mixed", "not_mixed"]),
                                   (1030, ["not_mixed", "mixed"]),
                                   (1040, ["not_mixed", "not_mixed"])):
            rows = [span(end_ms=boundary, activity=[[0, boundary, "A"]]),
                    span(id="b", start_ms=boundary, end_ms=2000, activity=[[boundary, 2000, "B"]])]
            cache = wx.offline_timelines(rows)
            self.assertEqual([wx.eligibility(s, s["text"], "offline", cache)[0] for s in rows], expected)
            for data in cache.values():
                self.assertNotIn(-1, data["frames"])

    def test_missing_model_then_same_frozen_words_succeed(self):
        for path in ("live", "offline"):
            result = self.compare(path)
            self.assertEqual(result["control"]["status"], "failure")
            self.assertEqual(result["text"], "Tak  tak")
            candidate = result["candidate"]
            self.assertEqual(candidate["assigned"], ["A", "B"])
            self.assertEqual(candidate["onset_error_ms"], 10)
            self.assertEqual(candidate["end_error_ms"], 10)
            self.assertEqual(candidate["wrong"], 0)
            metrics = wx.summarize([result])["eligible"]
            self.assertEqual(metrics["control"]["fallback_rows"], 1)
            self.assertEqual(metrics["candidate"]["median_boundary_ms"], 5)
            self.assertEqual(metrics["candidate"]["p95_boundary_ms"], 10)

    def test_offline_prior_and_explicit_choice(self):
        prior = self.row | dict(offline_activity=[[0, 800, "A"]])
        result = self.compare("offline", "pl", ["pl"], prior)
        self.assertEqual(result["gate"], "prior")
        self.assertEqual(result["control"]["assigned"], ["A", "B"])
        self.assertTrue(self.compare(languages=["en"])["reused"])
        self.assertIsNone(self.compare(selector=None, languages=["de"])["selected"])
        self.raw[1].update(start=.26, end=.30)
        result = self.compare("offline", "pl", ["pl"], prior)
        self.assertEqual(result["control"]["status"], "prior_rejected")

    def test_manual_mic_and_probes_separate(self):
        manual = self.compare(s=span(manual_speaker="Ada"), probe=True)
        self.assertEqual(manual["manual_speaker"], "Ada")
        self.assertNotIn("sample", manual)
        self.assertNotIn("sample", self.compare(s=span(channel="mic"), probe=True))
        forced = self.compare(s=span(activity=[[0, 800, "A"]]), probe=True)
        summary = wx.summarize([forced, self.compare(), manual])
        self.assertEqual(summary["forced"]["rows"], 1)
        self.assertEqual(summary["eligible"]["rows"], 1)
        self.assertEqual(summary["eligibility"]["bypassed"], 2)

    def test_timing_probes_cannot_score_impossible_speaker_choices(self):
        for path in ("live", "offline"):
            solo = self.row | dict(activity=[[0, 800, "A"]], word_speakers=["A", "A"])
            missing = self.row.copy()
            del missing["activity"]
            rows = [self.compare(path, "pl", s=s, probe=True) for s in (solo, missing)]
            sample = wx.summarize(rows)["forced"]
            self.assertEqual(sample["activity"], {"missing": 1, "single_voice": 1})
            self.assertEqual(sample["control"]["timed"], 4)
            self.assertEqual(sample["control"]["attribution_words"], 0)
            self.assertEqual(sample["control"]["unknown"], 0)

    def test_interruption_owner_counts_without_exclusive_frames(self):
        s = self.row | dict(end_ms=1600, activity=[[0, 1600, "A"], [640, 1120, "B"]],
                            words=[["Tak", 40, 250], ["tak", 700, 950]])
        for path, sample in (("offline", "eligible"), ("live", "forced")):
            for start, end, wrong, unknown in ((.35, .55, 1, 0), (.7, .95, 0, 1)):
                self.raw[1].update(start=start, end=end)
                result = self.compare(path, "pl", s=s, probe=True)
                self.assertEqual(result["sample"], sample)
                self.assertEqual(result["activity_kind"], "single_voice")
                metrics = wx.summarize([result])[sample]["control"]
                self.assertEqual((metrics["attribution_words"], metrics["wrong"], metrics["unknown"]),
                                 (2, wrong, unknown))

    def test_ownership_survives_missing_voice_and_full_overlap(self):
        for path in ("live", "offline"):
            solo = self.row | dict(activity=[[0, 800, "A"]])
            result = self.compare(path, "pl", s=solo, probe=True)
            self.assertEqual(result["sample"], "forced")
            self.assertEqual(result["control"]["wrong"], 1)
            overlap = self.row | dict(activity=[[0, 800, "A"], [0, 800, "B"]])
            result = self.compare(path, "pl", s=overlap, probe=True)
            self.assertEqual(result["activity_kind"], "no_exclusive_voice")
            self.assertEqual(result["control"]["attribution_words"], 2)
            self.assertEqual(result["control"]["unknown"], 2)

    def test_word_mismatch_missing_and_reversed_times(self):
        self.raw[1]["word"] = "other"
        self.assertEqual(self.compare()["candidate"]["status"], "mismatch")
        self.raw[1] = dict(word="tak")
        candidate = self.compare()["candidate"]
        self.assertEqual((candidate["timed"], candidate["unknown"]), (1, 1))
        self.raw[1].update(start=.01, end=.02)
        self.assertEqual(self.compare()["candidate"]["status"], "invalid_timing")
        self.raw[1].update(start=.26, end=.30)
        self.assertEqual(self.compare()["candidate"]["wrong"], 1)


if __name__ == "__main__":
    unittest.main()
