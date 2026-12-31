"""Deterministic score sequences. Run with stock Python, without either detector."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import language_policy as policy

PL = [.9, .06, .03, .01]
EN = [.06, .9, .03, .01]
DE = [.05, .01, .93, .01]
CLOSE = [.44, .41, .1, .05]
WEAK = [.12, .15, .16, .57]


def span(key, start, duration=1000, **extra):
    return dict(dict(id=key, start_ms=start, end_ms=start + duration, channel="system",
                     meeting="m", speaker="a", split="tune", kind="synthetic", language="pl"), **extra)


def cache_for(spans, scores, sliding=False):
    rows = []
    for s, values in zip(spans, scores, strict=True):
        for start, end in policy.detectors.windows(s, sliding):
            rows.append(dict(id=s["id"], start_ms=start, end_ms=end, final=end == s["end_ms"],
                             status="ok", scores=values, ready_ms=end + 20))
    return dict(settings=dict(labels=["pl", "en", "de", "other"], sliding=sliding), observations=rows)


def compare(spans, cache, mode="exchange"):
    return policy.compare(spans, policy.index_cache(spans, cache), mode, policy.Thresholds())


def decisions(spans, scores, mode="exchange"):
    return compare(spans, cache_for(spans, scores), mode)["predictions"]


class PolicyTests(unittest.TestCase):
    def test_first_reply_overrides_meeting_across_speakers_and_switches_back(self):
        spans = [span(str(i), i * 1000) for i in range(4)] + [
            span("question", 4000, language="en", switch_from="pl"),
            span("reply", 5000, 500, speaker="b", channel="mic", first_reply=True, language="en"),
            span("back", 5500, language="pl", switch_from="en")]
        cache = cache_for(spans, [PL] * 4 + [EN, CLOSE, PL])
        for mode, expected in zip(policy.MODES, ["pl", None, "pl", "en"]):
            result = compare(spans, cache, mode)
            question, reply, back = result["predictions"][-3:]
            self.assertEqual(question["detected_ms"], 5020)
            self.assertEqual(reply["language"], expected)
            self.assertFalse(reply["strong"])
            self.assertEqual(back["language"], "pl")
            self.assertEqual(back["detected_ms"], 6520)
            group = result["groups"]["tune/synthetic"]["all"]
            self.assertEqual(group["reply_success"], float(mode == "exchange"))
            self.assertEqual(group["detection_delays_ms"], [1020, 1020])
        self.assertEqual(reply["reason"], "exchange")
        self.assertTrue(back["strong"])

    def test_reference_language_speaker_text_and_switch_fields_do_not_decide(self):
        spans = [span("a", 0), span("b", 1000)]
        before = decisions(spans, [EN, CLOSE])
        spans[1].update(language="mixed", switch_from="de", first_reply=True, speaker="b", text="API")
        self.assertEqual(before, decisions(spans, [EN, CLOSE]))

    def test_technical_term_and_third_language_do_not_flip_meeting(self):
        spans = [span(str(i), i * 1000) for i in range(6)]
        result = decisions(spans, [PL, PL, PL, [.58, .38, .03, .01], DE, CLOSE])
        self.assertEqual([r["language"] for r in result[-3:]], ["pl", "de", "pl"])
        self.assertEqual(result[-1]["reason"], "meeting")

    def test_weak_outside_and_silence_abstain_even_in_context(self):
        spans = [span("a", 0), span("b", 1000), span("c", 2000, language="silence"),
                 span("d", 3000), span("e", 4000)]
        rows = decisions(spans, [PL, WEAK, EN, [.01, .02, .02, .95], [.22, .21, .29, .28]])
        for row in rows[1:]:
            self.assertIsNone(row["language"])
            self.assertNotIn("detected_ms", row)
            self.assertFalse(row["strong"])
        self.assertEqual(decisions(spans[:2], [PL, WEAK], "pair")[1]["language"], "en")

    def test_inferred_decisions_do_not_refresh_or_vote(self):
        spans = [span(str(i), i * 1000) for i in range(8)]
        rows = decisions(spans, [EN] + [CLOSE] * 7)
        self.assertEqual(rows[6]["reason"], "exchange")
        self.assertEqual(rows[7]["reason"], "uncertain")
        self.assertTrue(all(not row["strong"] for row in rows[1:]))

    def test_repeated_previews_and_carry_do_not_multiply_votes(self):
        spans = [span("original", 0, 8000, audio_id="same"), span("carry", 8000, audio_id="same"),
                 span("new", 9000), span("reply", 16000)]
        cache = cache_for(spans, [PL, PL, PL, CLOSE], sliding=True)
        cache["observations"] += cache["observations"][:16]
        result = compare(spans, cache)
        self.assertEqual(result["first_predictions"][0]["detected_ms"], 520)
        self.assertEqual(result["predictions"][0]["detected_ms"], 8020)
        self.assertEqual(result["predictions"][1]["reason"], "carried")
        self.assertEqual(result["predictions"][-1]["reason"], "uncertain")
        spans[1]["channel"] = "mic"
        self.assertTrue(compare(spans, cache)["predictions"][1]["strong"])

    def test_late_old_preview_cannot_replace_the_final(self):
        spans = [span("x", 0, 600)]
        cache = cache_for(spans, [EN], sliding=True)
        cache["observations"][0].update(scores=PL, ready_ms=630)
        result = compare(spans, cache)
        self.assertEqual(result["predictions"], result["first_predictions"])
        self.assertEqual(result["predictions"][0]["language"], "en")

    def test_strong_switch_survives_close_last_window_and_anchors_the_reply(self):
        spans = [span(str(i), i * 1000) for i in range(3)] + [
            span("switch", 3000, 3000, language="en", switch_from="pl"),
            span("reply", 6000, 500, channel="mic", speaker="b", language="en")]
        cache = cache_for(spans, [PL, PL, PL, EN, CLOSE], sliding=True)
        cache["observations"][-2]["scores"] = CLOSE
        for mode in ("raw", "meeting", "exchange"):
            result = compare(spans, cache, mode)
            switch, reply = result["predictions"][-2:]
            self.assertEqual(result["first_predictions"][-2]["detected_ms"], 3520)
            self.assertFalse(result["first_predictions"][-2]["strong"])
            self.assertEqual(switch, dict(id="switch", language="en", detected_ms=6020,
                                          strong=False, reason="span"))
            self.assertEqual(policy.direct_pair(switch), policy.abstain("switch", "not_strong"))
            self.assertIsNone(policy.direct_pair(dict(switch, strong=True))["language"])
            if mode == "exchange":
                self.assertEqual((reply["language"], reply["reason"]), ("en", "exchange"))
        cache["observations"][-2]["status"] = "stale"
        self.assertIsNone(compare(spans, cache)["predictions"][-2]["language"])

    def test_contrary_raw_windows_block_carrying_an_early_strong_misread(self):
        spans = [span("x", 0, 6000), span("reply", 6000, 500, channel="mic")]
        cache = cache_for(spans, [[.70, .25, .03, .02], CLOSE], sliding=True)
        cache["observations"][0]["scores"] = EN
        cache["observations"][-2]["scores"] = CLOSE
        for mode in ("raw", "meeting", "exchange"):
            result = compare(spans, cache, mode)
            self.assertEqual(result["first_predictions"][0]["language"], "en")
            final, reply = result["predictions"]
            self.assertTrue(final["conflict"])
            self.assertIsNone(final["language"])
            self.assertIsNone(reply["language"])
        cache["observations"][-3]["scores"] = EN
        self.assertEqual(compare(spans, cache)["predictions"][0]["language"], "en")

    def test_conflict_retains_first_observation_but_never_supplies_context(self):
        spans = [span("x", 0), span("y", 1000)]
        cache = cache_for(spans, [PL, CLOSE], sliding=True)
        cache["observations"][0]["scores"] = EN
        result = compare(spans, cache)
        self.assertEqual(result["first_predictions"][0]["language"], "en")
        self.assertTrue(result["predictions"][0]["conflict"])
        self.assertEqual([r["language"] for r in result["predictions"]], [None, None])

    def test_outside_winner_blocks_span_carry_but_uncertainty_does_not(self):
        spans = [span("x", 0, 6000), span("reply", 6000, 500, channel="mic")]
        for scores, blocks in (([.12, .13, .70, .05], True),  # clear third language
                               ([.05, .10, .05, .80], True),  # strong other
                               ([.26, .21, .22, .31], False),  # diffuse outside mass
                               ([.04, .05, .51, .40], False),  # narrow lead
                               ([.28, .20, .25, .27], False)):  # low pair mass
            with self.subTest(scores=scores):
                cache = cache_for(spans, [scores, CLOSE], sliding=True)
                cache["observations"][0]["scores"] = EN
                for row in cache["observations"][-3:-1]:
                    row["scores"] = CLOSE
                result = compare(spans, cache)
                self.assertEqual(result["first_predictions"][0]["language"], "en")
                final, reply = result["predictions"]
                self.assertEqual(final["reason"], "conflict" if blocks else "span")
                self.assertEqual(reply["reason"], "uncertain" if blocks else "exchange")
                self.assertEqual([final["language"], reply["language"]], [None if blocks else "en"] * 2)
                self.assertIsNone(policy.direct_pair(final)["language"])

    def test_contrary_raw_or_conflicted_final_ends_recent_exchange_without_voting(self):
        spans = [span("x", 0), span("y", 1000), span("z", 2000)]
        raw_pl = [.70, .25, .03, .02]
        rows = decisions(spans, [EN, raw_pl, CLOSE])
        self.assertEqual([r["reason"] for r in rows], ["direct", "raw", "uncertain"])
        cache = cache_for(spans, [EN, PL, CLOSE], sliding=True)
        cache["observations"][2]["scores"] = EN
        rows = compare(spans, cache)["predictions"]
        self.assertEqual([r["reason"] for r in rows], ["direct", "conflict", "uncertain"])
        # A compatible moderate score neither cancels nor extends the initial exchange.
        self.assertEqual(decisions(spans, [PL, raw_pl, CLOSE])[-1]["reason"], "exchange")
        spans[-1]["start_ms"], spans[-1]["end_ms"] = 6001, 7001
        self.assertEqual(decisions(spans, [PL, raw_pl, CLOSE])[-1]["reason"], "uncertain")

    def test_receipt_not_audio_end_controls_availability(self):
        spans = [span("a", 0), span("b", 1000, 500), span("c", 1500)]
        cache = cache_for(spans, [EN, CLOSE, CLOSE])
        cache["observations"][0]["ready_ms"] = 1501
        self.assertEqual([r["reason"] for r in compare(spans, cache)["predictions"]],
                         ["stale", "uncertain", "uncertain"])
        cache["observations"][0]["ready_ms"] = 1500
        self.assertEqual(compare(spans, cache)["predictions"][1]["reason"], "exchange")

    def test_paired_accuracy_keeps_completed_stale_scores_out_of_timed_history(self):
        spans = [span("a", 0), span("b", 1000), span("c", 2000), span("d", 3000)]
        left, right = [cache_for(spans, scores) for scores in ([PL] * 4, [EN, CLOSE, PL, PL])]
        for cache in (left, right):
            extra = [c for c in policy.detectors.COHERE if c not in cache["settings"]["labels"]]
            cache["settings"]["labels"].extend(extra)
            for r in cache["observations"]:
                r["scores"] = r["scores"] + [0.] * len(extra)
        late, _, dropped, _ = right["observations"]
        late.update(status="stale", ready_ms=1501)
        del late["ready_ms"]  # Expired before dispatch, scored for offline comparison only.
        dropped.update(status="dropped")
        del dropped["scores"], dropped["ready_ms"]
        decisions = compare(spans, right)["predictions"]
        self.assertEqual([r["reason"] for r in decisions], ["stale", "uncertain", "dropped", "direct"])
        paired = policy.paired_final_scores(spans, policy.index_cache(spans, left),
                                            policy.index_cache(spans, right), policy.Thresholds())["synthetic"]
        self.assertEqual((paired["clear"], paired["completed_together"], paired["on_time_together"]),
                         (4, 3, 2))
        a, b = [v["scores"]["pair"] for v in paired["arms"].values()]
        self.assertEqual((a["paired_correct"], b["paired_correct"]), (3, 2))
        self.assertEqual((a["paired_timed_correct"], b["paired_timed_correct"]), (2, 2))
        self.assertEqual((a["timed_decided"], b["timed_decided"]), (4, 2))

    def test_excluded_audio_new_meeting_and_simultaneous_sources(self):
        spans = [span("a", 0, private_dictation=True), span("b", 1000, tags=["muted"]),
                 span("c", 2000, command=True), span("d", 3000), span("e", 4000),
                 span("f", 4000, channel="mic"), span("g", 5000), span("h", 6000),
                 span("i", 7000, meeting="new")]
        rows = decisions(spans, [PL, PL, PL, CLOSE, EN, PL, CLOSE, EN, CLOSE])
        self.assertEqual([r["reason"] for r in rows[:4]], ["excluded"] * 3 + ["uncertain"])
        self.assertIsNone(rows[6]["language"])
        self.assertIsNone(rows[-1]["language"])

    def test_cache_integrity(self):
        spans = [span("x", 0)]
        for change in (dict(id="y"), dict(ready_ms=999), dict(final=False), dict(start_ms=5)):
            cache = cache_for(spans, [PL])
            cache["observations"][0].update(change)
            with self.assertRaises(ValueError):
                compare(spans, cache)
        cache = cache_for(spans, [PL])
        cache["observations"].append(dict(cache["observations"][0], scores=EN))
        with self.assertRaises(ValueError):
            compare(spans, cache)

    def test_direct_export_keeps_only_independent_pair_evidence_and_real_arrival(self):
        spans = [span("q", 0, language="en", switch_from="pl"),
                 span("a", 1000, language="pl", switch_from="en"), span("b", 2000),
                 span("c", 3000), span("d", 4000)]
        rows = decisions(spans, [EN, CLOSE, DE, [.65, .25, .08, .02], WEAK])
        direct = list(map(policy.direct_pair, rows))
        self.assertEqual(direct[0], rows[0])
        self.assertEqual([r["language"] for r in direct], ["en", None, None, None, None])
        self.assertTrue(all("detected_ms" not in p and not p["strong"] for p in direct[1:]))
        counts = policy.summary(policy.replay.score(spans, direct))["tune/synthetic/all"]
        self.assertEqual([counts[k] for k in ("on_time", "late", "untimed", "missed")], [0, 1, 0, 1])
        self.assertEqual(counts["delay_ms"]["p95"], 1020)


if __name__ == "__main__":
    unittest.main()
