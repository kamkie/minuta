"""Synthetic controls for #114. No models or recordings required."""

import importlib.util
import io
from pathlib import Path
import runpy
import struct
import sys
import unittest
from unittest.mock import Mock, patch
import wave

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bilingual as replay


def span(key, start, end, lang="pl", **extra):
    row = dict(id=key, start_ms=start, end_ms=end, meeting="m", split="eval", kind="synthetic",
               speaker="a", channel="system", language=lang, wav="speech.wav")
    return row | extra


def fixture(*rows):
    with patch.object(replay, "read_json", return_value={"version": 1, "spans": list(rows)}):
        return replay.load_fixture("fixture.json")


def audio():
    buf = io.BytesIO()
    with wave.open(buf, "wb") as file:
        file.setparams((2, 2, 24000, 0, "NONE", ""))
        file.writeframes(bytes(24 * 4) + struct.pack("<6h", 1, -7, 2, 2, 3, 10) * 4000)
    buf.seek(0)
    return buf


class Fixture(unittest.TestCase):
    def test_worker_frame_and_meeting_clock(self):
        samples = bytes(8000 * 24 * 2)
        rows = fixture(span("x", 4000, 12000))
        with (patch.object(replay, "file_hash", return_value="hash"),
              patch.object(replay, "pcm24", return_value=samples),
              patch.object(replay.subprocess, "CREATE_NO_WINDOW", 0, create=True),
              patch.object(replay.subprocess, "check_output", return_value=b'["py","tc","np"]'),
              patch.object(replay.subprocess, "Popen") as process):
            worker = process.return_value.__enter__.return_value
            worker.stdout = io.BytesIO(b'cpu\n{"text":"Yes.","words":[["Yes.",10,420]]}\n')
            prediction, = replay.decode(rows, Path("runtime"), {})
            worker.stdin.write.assert_called_once_with(struct.pack("<IB", 192000, 0) + samples)
            self.assertEqual(prediction["words"], [["Yes.", 4010, 4420]])
            self.assertNotIn("language", prediction)

    def test_exact_unpadded_audio_and_digest(self):
        s, = fixture(span("x", 101, 601, origin_ms=100, track=1))
        data = audio().getvalue()
        with patch.object(replay.wave, "open", side_effect=lambda *_: wave.Wave_read(io.BytesIO(data))):
            self.assertEqual(replay.pcm24(s), struct.pack("<3h", -7, 2, 10) * 4000)
            self.assertEqual(replay.pcm16(s), struct.pack("<2h", -4, 7) * 4000)
            digest = replay.fixture_sha256([s])
            self.assertEqual(digest, replay.fixture_sha256([s | dict(wav="copy.wav")]))
            self.assertNotEqual(digest, replay.fixture_sha256([s | dict(track=0)]))
            self.assertNotEqual(digest, replay.fixture_sha256([s | dict(language="en")]))
            data = data[:-1] + bytes([data[-1] ^ 1])
            self.assertNotEqual(digest, replay.fixture_sha256([s]))
            with self.assertRaisesRegex(ValueError, "truncated"):
                replay.pcm24(s | dict(end_ms=602))

    def test_refuse_result_from_another_fixture(self):
        rows = fixture(span("x", 0, 1000))
        with (patch.object(sys, "argv", ["bilingual.py", "score", "fixture", "result", "report"]),
              patch.object(replay, "load_fixture", return_value=rows),
              patch.object(replay, "fixture_sha256", return_value="new"),
              patch.object(replay, "read_json", return_value=dict(version=1, fixture_sha256="old")),
              self.assertRaisesRegex(ValueError, "digest mismatch")):
            replay.main()

    def test_mixed_caption_and_adjacent_context(self):
        mixed = span("mixed", 700, 1500, "en", text="Yes. Sure.",
                     words=[["Yes.", 700, 1080], ["Sure.", 1100, 1490]],
                     activity=[[700, 1100, "a"], [1100, 1500, "b"]], word_speakers=["a", "b"])
        rows = fixture(mixed, span("second", 350, 700), span("first", 0, 350))
        self.assertEqual([s["id"] for s in rows], ["first", "second", "mixed"])
        self.assertEqual(rows[2]["word_speakers"], ["a", "b"])
        self.assertEqual(replay.live_alignment(rows[2], "Yes. Sure."), "candidate")
        with self.assertRaisesRegex(ValueError, "speaker occurs in both splits"):
            fixture(mixed, span("x", 0, 500, meeting="n", speaker="b", split="tune"))

    def test_crop_and_original_share_a_split_even_across_distinct_files(self):
        a = span("a", 0, 500, kind="cropped", meeting="m1-c1", source={"meeting": "m1"})
        b = span("b", 0, 500, wav="other.wav", meeting="m1", speaker="b", split="tune")
        with self.assertRaisesRegex(ValueError, "source meeting crosses splits"):
            fixture(a.copy(), b.copy())
        with self.assertRaisesRegex(ValueError, "source meeting crosses splits"):
            fixture(b | dict(kind="cropped", meeting="m1-c2", source={"meeting": "m1"}), a.copy())
        with self.assertRaisesRegex(ValueError, "WAV crosses splits"):
            fixture(a.copy(), b | dict(meeting="m2", wav="./speech.wav"))
        with self.assertRaisesRegex(ValueError, "source.meeting"):
            fixture(span("x", 0, 500, kind="cropped"))
        rows = fixture(a.copy(), b | dict(split="eval"))
        self.assertEqual(len(rows), 2)

    def test_reject_leakage_duplicates_and_bad_times(self):
        a = span("a", 0, 8000, tags=["boundary"])
        for b in [span("a", 8000, 8300), span("b", 7999, 8300), span("b", 8000, 16001),
                  span("b", 8000, 8500, meeting="n", split="tune"),
                  span("b", 8000, 8500, speaker="b", split="tune"),
                  span("b", 8000, 8500, words=[["bad", 10, 20]])]:
            with self.subTest(b=b), self.assertRaises(ValueError):
                fixture(a, b)
        for predictions in [[dict(id="a")] * 2, [dict(id="missing")], [dict(id="a", detected_ms=5)]]:
            with self.assertRaises(ValueError):
                replay.score([a], predictions)


class Scoring(unittest.TestCase):
    def test_reference_warnings_preserve_explicit_switches_and_reset_per_meeting(self):
        rows = fixture(span("p", 0, 1000), span("m", 100, 200, "mixed", channel="mic"),
                       span("q", 500, 1500, "en", channel="mic"), span("s", 1500, 1700, "silence"),
                       span("r", 1700, 2400, switch_from="de"), span("n", 0, 500, "en", meeting="n"))
        groups = replay.score(rows, [])["eval/synthetic"]
        self.assertEqual(groups["all"]["switches"], 1)
        self.assertEqual(groups["all"]["unmarked_transitions"], 1)
        self.assertEqual(groups["all"]["contradictory_switches"], 1)
        self.assertEqual(groups["channel/mic"]["unmarked_transitions"], 1)
        self.assertEqual(groups["direction/de-pl"]["contradictory_switches"], 1)
        self.assertEqual(groups["meeting/n"]["unmarked_transitions"], 0)

    def test_first_reply_delay_abstention_and_word_cutoff(self):
        rows = fixture(
            span("q", 7500, 8000, "en", switch_from="pl", text="When?", channel="mic"),
            span("a", 8000, 8500, "en", first_reply=True, speaker="b", text="Now."),
            span("b", 8500, 11500, "en", words=[["Yes", 8550, 9100], ["later", 10500, 11200]]),
            span("p", 11500, 12500, switch_from="en", text="Dziś", first_reply=True),
            span("m", 12500, 13000, "mixed"),
            span("d", 13000, 13500, "de"),
            span("u", 13500, 14000, "ambiguous"),
            span("s", 14000, 15000, "silence"))
        predictions = [dict(id="q", language="pl", text="when"),
                       dict(id="a", language="en", detected_ms=8375, text=""),
                       dict(id="b", language="en", words=[["no", 8900, 9200], ["later", 10500, 11100]]),
                       dict(id="p", language=None, text="DZIŚ!"), dict(id="m", language=None),
                       dict(id="d", language="de")]
        groups = replay.score(rows, predictions)["eval/synthetic"]
        report = groups["all"]
        self.assertEqual(report["first_replies"], 2)
        self.assertEqual(report["reply_success"], 0.5)
        self.assertEqual(report["coverage"], 4/5)
        self.assertEqual(report["abstentions"], 2)
        self.assertEqual(report["missing_prediction"], 2)
        self.assertEqual(report["missed"], 1)
        self.assertEqual(report["detection_delays_ms"], [875])
        self.assertEqual(report["full"]["wer"], 2/5)
        self.assertEqual(report["first_3s"]["wer"], 2/4)
        self.assertEqual(groups["direction/pl-en"]["first_3s"]["words"], 3)
        self.assertEqual(groups["duration_ms/500"]["spans"], 5)
        self.assertEqual(groups["speaker/b"]["reply_correct"], 1)
        self.assertEqual(groups["first_reply"]["full"]["scored"], 2)
        self.assertEqual(groups["first_reply"]["full"]["exact"], 1)
        self.assertEqual(groups["first_reply"]["full"]["omissions"], 1)
        self.assertEqual(groups["meeting/m"]["full"], report["full"])
        self.assertEqual(groups["language/de"]["correct"], 1)
        self.assertEqual(groups["duration_ms/5000"]["spans"], 0)

    def test_exposure_collapses_overlap_and_repeated_wrong_decisions(self):
        rows = fixture(span("a", 0, 500, tags=["technical"]),
                       span("b", 300, 1000, channel="mic", speaker="b", tags=["overlap"]),
                       span("c", 1000, 1500), span("d", 1500, 2000),
                       span("e", 0, 500, meeting="n"),
                       span("f", 0, 500, meeting="o", kind="cropped", source={"meeting": "m"}),
                       span("g", 0, 500, meeting="r", kind="natural"))
        predictions = [dict(id=key, language="pl" if key == "c" else "en") for key in "abcdefg"]
        results = replay.score(rows, predictions)
        self.assertEqual(set(results), {"eval/natural", "eval/cropped", "eval/synthetic"})
        groups = results["eval/synthetic"]
        self.assertEqual(groups["pl_only"]["exposure_ms"], 2500)
        self.assertEqual(groups["pl_only"]["false_switches"], 3)
        self.assertEqual(groups["meeting/m"]["false_per_hour"], 3600)
        self.assertEqual(groups["tag/overlap"]["spans"], 1)

    def test_third_language_entry_at_switch_is_false_once_even_if_corrected(self):
        rows = fixture(span("p", 0, 1000), span("q", 1000, 1500, "en", switch_from="pl"),
                       span("r", 1500, 2000, "en"))
        for onset, reply, false, missed in [("de", "de", 1, 1), ("de", "en", 1, 0), ("pl", "pl", 0, 1)]:
            predictions = [dict(id="p", language="pl"), dict(id="q", language=onset),
                           dict(id="r", language=reply)]
            report = replay.score(rows, predictions)["eval/synthetic"]
            self.assertEqual(report["all"]["false_switches"], false)
            self.assertEqual(report["direction/pl-en"]["false_switches"], false)
            self.assertEqual(report["all"]["missed"], missed)
        report = replay.score(rows[1:], predictions[1:])["eval/synthetic"]["all"]
        self.assertEqual(report["false_switches"], 0)

    def test_target_window_keeps_next_exchange_errors_out_of_switch_direction(self):
        rows = fixture(span("q", 1000, 1500, "en", switch_from="pl", text="What happened?"),
                       span("a", 1500, 2000, "en", text="Nothing."),
                       span("p", 2000, 4000, switch_from="en", text="Dziś mamy nowe dane."))
        results = [dict(id="q", text="What happened?"), dict(id="a", text="Nothing."), dict(id="p", text="")]
        groups = replay.score(rows, results)["eval/synthetic"]
        english = groups["direction/pl-en"]
        self.assertEqual(english["first_3s"]["wer"], 4/7)
        self.assertEqual(english["first_3s_target"]["words"], 3)
        self.assertEqual(english["first_3s_target"]["errors"], 0)
        self.assertEqual(groups["direction/en-pl"]["first_3s_target"]["errors"], 4)

    def test_simultaneous_switches_get_the_same_deadline_in_either_channel_order(self):
        for a, b in [("mic", "system"), ("system", "mic")]:
            rows = fixture(span("x", 1000, 1500, "en", channel=a, switch_from="pl", text="What went wrong?"),
                           span("y", 1000, 1500, "pl", channel=b, switch_from="en", text="Tak."),
                           span("z", 2000, 2500, "en", channel=a, switch_from="pl", text="Okay."))
            predictions = [dict(id="x", language="en", detected_ms=1500, text=""),
                           dict(id="y", language="pl", detected_ms=1500, text="Tak."),
                           dict(id="z", language="en", detected_ms=2500, text="Okay.")]
            report = replay.score(rows, predictions)["eval/synthetic"]
            for key in ("x", "y"):
                self.assertEqual(report["all"]["switch_records"][key], dict(status="on_time", delay_ms=500))
            self.assertEqual(report["channel/" + a]["first_3s_target"]["rows"], 2)
            self.assertEqual(report["direction/pl-en"]["first_3s_target"]["errors"], 3)
            self.assertEqual(report["direction/en-pl"]["first_3s_target"]["words"], 1)
            predictions[0]["language"] = "pl"
            report = replay.score(rows, predictions)["eval/synthetic"]["all"]
            self.assertEqual(report["switch_records"]["x"], dict(status="missed", delay_ms=None))

    def test_hit_search_includes_a_simultaneous_reply_on_either_channel(self):
        for a, b in [("mic", "system"), ("system", "mic")]:
            rows = fixture(span("x", 1000, 1500, "en", channel=a, switch_from="pl"),
                           span("y", 1000, 1500, "en", channel=b))
            for label in (None, "en"):
                predictions = [dict(id="x", language=label), dict(id="y", language="en", detected_ms=1400)]
                report = replay.score(rows, predictions)["eval/synthetic"]["all"]
                self.assertEqual(report["immediate"], int(label == "en"))
                self.assertEqual(report["switch_records"]["x"], dict(status="on_time", delay_ms=400))

    def test_target_window_clips_overlap_and_ignores_other_languages(self):
        rows = fixture(span("q", 0, 2000, "en", switch_from="pl",
                            words=[["First", 0, 500], ["second", 1000, 1400]]),
                       span("d", 300, 600, "de", channel="mic", text="Ja"),
                       span("p", 1000, 1500, switch_from="en", channel="mic", text="Tak"))
        predictions = [dict(id="q", words=[["First", 10, 450], ["wrong", 1000, 1430]]),
                       dict(id="d", text=""), dict(id="p", text="")]
        report = replay.score(rows, predictions)["eval/synthetic"]["direction/pl-en"]
        self.assertEqual(report["first_3s"]["wer"], 3/4)
        self.assertEqual(report["first_3s_target"]["words"], 1)
        self.assertEqual(report["first_3s_target"]["errors"], 0)

    def test_common_support_matches_intersections_instead_of_entire_spans(self):
        rows = fixture(span("q", 0, 1000, "en", switch_from="pl", text="When?"),
                       span("p", 1000, 4000, switch_from="en",
                            words=[["Tak", 1100, 1300], ["już", 3300, 3600]]))
        question = dict(id="q", text="When?")
        arms = {"empty": [question, dict(id="p", text="")],
                "untimed": [dict(id="p", text="Tak już."), question],
                "timed": [question, dict(id="p", words=rows[1]["words"])]}
        reports = replay.common_support(rows, arms)
        for name, report in reports.items():
            groups = report["eval/synthetic"]
            window = groups["direction/pl-en"]["first_3s"]
            self.assertEqual((window["rows"], window["scored"], window["words"]), (2, 1, 1))
            self.assertEqual(window["excluded"], int(name != "untimed"))
            self.assertEqual(window["partial_unscored"], 1)
            self.assertEqual(groups["direction/en-pl"]["first_3s"]["words"], 2)
            self.assertEqual(groups["all"]["full"]["words"], 3)
            self.assertEqual(groups["all"]["first_3s_target"]["words"], 3)
        self.assertEqual(reports["empty"]["eval/synthetic"]["all"]["first_3s"]["errors"], 2)

    def test_common_support_excludes_missing_rows_and_five_second_cutoffs(self):
        rows = fixture(span("a", 0, 5000, "en", switch_from="pl",
                            words=[["Sure.", 0, 400], ["Yes.", 3200, 3700]]),
                       span("b", 5000, 5500, "en", text="Okay."))
        arms = {"auto": [dict(id="a", text=""), dict(id="b", text="Okay.")],
                "retry": [dict(id="a", text="Sure.")]}
        reports = replay.common_support(rows, arms)
        for report in reports.values():
            group = report["eval/synthetic"]["all"]
            self.assertEqual(group["full"]["scored"], 1)
            self.assertEqual(group["full"]["words"], 2)
            for key in ("first_3s", "first_3s_target"):
                self.assertEqual(group[key]["scored"], 0)
                self.assertIsNone(group[key]["wer"])
        auto = reports["auto"]["eval/synthetic"]["all"]
        self.assertEqual(auto["first_3s"]["excluded_words"], 1)
        self.assertEqual(auto["full"]["excluded"], 1)

    def test_auto_missing_labels_and_untimed_partial_rows(self):
        rows = fixture(span("a", 0, 5000, "en", switch_from="pl", first_reply=True,
                            words=[["Sure.", 0, 400], ["Yes.", 3200, 3700]]))
        report = replay.score(rows, [dict(id="a", text="Sure.")])["eval/synthetic"]["all"]
        self.assertEqual(report["unavailable"], 1)
        self.assertEqual(report["switch_records"], {"a": dict(status=None, delay_ms=None)})
        self.assertEqual(report["abstentions"], 0)
        for key in ("reply_success", "false_per_hour", "missed", "coverage"):
            self.assertIsNone(report[key])
        self.assertEqual(report["full"]["wer"], 0.5)
        self.assertIsNone(report["first_3s"]["wer"])
        self.assertEqual(report["first_3s"]["partial_unscored"], 1)
        self.assertEqual(report["first_3s"]["unscored_words"], 1)

    def test_paired_delays_drop_an_unmatched_slow_switch(self):
        rows = fixture(span("x", 1000, 2000, "en", switch_from="pl"),
                       span("y", 3000, 5000, switch_from="en"))
        arms = {"a": [dict(id="x", language="en", detected_ms=1300), dict(id="y", language="pl", detected_ms=4900)],
                "b": [dict(id="x", language="en", detected_ms=1400), dict(id="y", language=None)]}
        reports = replay.common_support(rows, arms)
        a = reports["a"]["eval/synthetic"]["all"]
        b = reports["b"]["eval/synthetic"]["all"]
        self.assertEqual(a["detection_delays_ms"], [300, 1900])
        self.assertEqual(b["detection_delays_ms"], [400])
        self.assertEqual(b["switch_records"]["y"], dict(status="missed", delay_ms=None))
        self.assertEqual(a["paired_switch_ids"], ["x"])
        self.assertEqual(a["paired_detection_delays_ms"], [300])
        self.assertEqual(b["paired_detection_delays_ms"], [400])
        self.assertEqual((a["excluded_delays"], b["excluded_delays"]), (1, 0))
        self.assertEqual(reports["a"]["eval/synthetic"]["direction/en-pl"]["paired_switch_ids"], [])

    def test_equal_length_delay_lists_pair_only_shared_ids_including_late_hits(self):
        rows = fixture(span("x", 1000, 1500, "en", switch_from="pl"),
                       span("y", 1500, 2000, switch_from="en"),
                       span("z", 2000, 2500, "en", switch_from="pl"))
        arms = {"a": [dict(id="x", language="en", detected_ms=1600),
                      dict(id="y", language="pl", detected_ms=1700), dict(id="z", language="en")],
                "b": [dict(id="z", language="en", detected_ms=2400),
                      dict(id="x", language="en", detected_ms=1500)]}
        reports = replay.common_support(rows, arms)
        a = reports["a"]["eval/synthetic"]["all"]
        b = reports["b"]["eval/synthetic"]["all"]
        self.assertEqual(a["detection_delays_ms"], [600, 200])
        self.assertEqual(b["detection_delays_ms"], [500, 400])
        self.assertEqual(a["switch_records"]["x"], dict(status="late", delay_ms=600))
        self.assertEqual(a["switch_records"]["z"], dict(status="untimed", delay_ms=None))
        self.assertEqual(b["switch_records"]["x"], dict(status="on_time", delay_ms=500))
        for report, delay in [(a, 600), (b, 500)]:
            self.assertEqual(report["paired_switch_ids"], ["x"])
            self.assertEqual(report["paired_detection_delays_ms"], [delay])
            self.assertEqual(report["excluded_delays"], 1)
        arms["c"] = [dict(id="x", language="en")]
        for report in replay.common_support(rows, arms).values():
            self.assertEqual(report["eval/synthetic"]["all"]["paired_detection_delays_ms"], [])

    def test_switch_hits_do_not_depend_on_reporting_latency(self):
        rows = fixture(span("p", 0, 1000), span("d", 1000, 1500, "de", switch_from="pl"),
                       span("b", 1500, 2500, switch_from="de"))
        results = [dict(id=s["id"], language=s["language"]) for s in rows]
        untimed = replay.score(rows, results)["eval/synthetic"]["all"]
        timed = [p | dict(detected_ms=s["end_ms"] + 50) for p, s in zip(results, rows)]
        measured = replay.score(rows, timed)["eval/synthetic"]["all"]
        for report in (untimed, measured):
            self.assertEqual((report["missed"], report["immediate"]), (0, 2))
        self.assertEqual((untimed["untimed"], untimed["on_time"], untimed["late"]), (2, 0, 0))
        self.assertEqual((measured["untimed"], measured["on_time"], measured["late"]), (0, 1, 1))
        self.assertEqual(measured["detection_delays_ms"], [550, 1050])


class Alignment(unittest.TestCase):
    def test_only_exclusive_activity_counts_towards_live_splitting(self):
        def alignment(*activity):
            return replay.live_alignment(span("x", 0, 4000, activity=activity), "Yes. One moment.")

        self.assertEqual(alignment([0, 3000, "a"], [1000, 1400, "b"]), "bypass")
        self.assertEqual(alignment([0, 3000, "a"], [2900, 3100, "b"], [3000, 3319, "b"]), "bypass")
        self.assertEqual(alignment([0, 3000, "a"], [2900, 3100, "b"], [3000, 3320, "b"]), "candidate")

    def test_sure_live_and_offline_contexts(self):
        choose = runpy.run_path(str(replay.ROOT / "src/nemotron.py"))["language_selector"]
        rows = [dict(id="opening", channel="system", text="Wróćmy do spotkania."),
                dict(id="question", channel="mic", text="What happened?"),
                dict(id="answer", channel="system", text="Sure."),
                dict(id="back", channel="system", text="Zacznijmy od początku.")]
        detect = Mock(side_effect=["pl", "en", "pl", "pl", "pl", "pl"])
        probe = replay.selectors(rows, [], lambda r, langs: choose(r, langs, detect))
        self.assertEqual(detect.call_args_list[1].args, ("What happened? Sure.",))
        self.assertEqual(detect.call_args_list[4].args, ("Wróćmy do spotkania. Sure. Zacznijmy od początku.",))
        self.assertEqual(replay.live_alignment(rows[2], "Sure."), "bypass")
        self.assertEqual(probe["answer"], dict(live_selector="en", offline_selector="pl"))
        self.assertEqual(replay.selectors(rows, ["pl"], choose)["answer"]["live_selector"], "pl")
        if importlib.util.find_spec("lingua"):
            self.assertEqual(replay.selectors(rows, ["pl", "en"], choose)["answer"], probe["answer"])


if __name__ == "__main__":
    unittest.main()
