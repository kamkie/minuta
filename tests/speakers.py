"""Exercise the local worker's decisions without installing speech models."""
import contextlib
import io
import json
from pathlib import Path
import runpy
import sys
import unittest
from unittest.mock import MagicMock, patch

worker = runpy.run_path(str(Path(__file__).resolve().parents[1] / "src" / "nemotron.py"))


class SpeakerRules(unittest.TestCase):
    def test_timed_only_votes_preserve_overlap_and_short_reply_without_models(self):
        req = dict(shift=0, duration=20000,
                   frames=[1] * 100 + [-1] * 3 + [2] * 3 + [1] * 144,
                   words=[["Tak", 0, 320], ["or", 8000, 8240], ["no", 8240, 8480]])
        stdin, output = MagicMock(), io.StringIO()
        stdin.buffer = io.BytesIO(("null\n" + json.dumps(req) + "\n").encode())
        unavailable = dict.fromkeys(["numpy", "lingua", "torch", "whisperx"])
        with (patch.dict(sys.modules, unavailable), patch("sys.stdin", stdin),
              contextlib.redirect_stdout(output)):
            worker["turns"]()
        self.assertEqual(json.loads(output.getvalue().splitlines()[1]),
                         [[0, 1], [8000, 0], [8240, 2]])

    def test_timed_turn_skips_whisperx_then_untimed_turn_reads_audio(self):
        timed = dict(shift=60, duration=260, frames=[1, 1, -1, 2],
                     words=[["Tak", 0, 100], ["or", 110, 170], ["no", 180, 260]])
        untimed = dict(shift=60, duration=260, frames=timed["frames"],
                       text="Yes no", previous="", languages=["en"])

        def line(req):
            return (json.dumps(req) + "\n").encode()

        pcm = bytes(48 * 260)
        stdin, output = MagicMock(), io.StringIO()
        stdin.buffer = io.BytesIO(line(None) + line(timed) + line(untimed) + pcm + line(timed))
        turns = worker["turns"]
        load, select, resample = MagicMock(), MagicMock(), MagicMock()
        select.return_value.return_value = "en"
        align = MagicMock(return_value=[[0, 1], [180, 2]])
        with (patch.dict(sys.modules, {"numpy": MagicMock()}), patch("sys.stdin", stdin),
              patch.dict(turns.__globals__, load_aligner=load, language_selector=select,
                         resample=resample, turn_labels=align), contextlib.redirect_stdout(output)):
            turns()
        labels = [[0, 1], [110, 0], [180, 2]]
        self.assertEqual(output.getvalue().splitlines(),
                         ["ready", json.dumps(labels), "loading", json.dumps(align.return_value),
                          json.dumps(labels)])
        load.assert_not_called()
        select.assert_called_once()
        resample.assert_called_once_with(pcm)
        align.assert_called_once_with({}, "en", untimed, resample.return_value)

    def test_missing_fallback_packages_do_not_stop_the_speaker_worker(self):
        req = dict(text="One two", duration=160, shift=0, frames=[1, 2])
        with patch.dict(sys.modules, {"lingua": None}):
            self.assertIsNone(worker["language_selector"]([], ["en", "pl"])(0))
        missing = MagicMock(side_effect=ImportError)
        self.assertIsNone(worker["turn_labels"]({}, "en", req, None, missing))
        self.assertIsNone(worker["offline_labels"]({}, "pl", "Jeden", None, 0, 160, [1, 2], missing))

    def test_offline_keeps_live_splits_without_an_alignment_language(self):
        offline = worker["offline"]
        for languages in (["de"], ["pl", "en"]):
            for clipped in (False, True):
                with self.subTest(languages=languages, clipped=clipped):
                    frames = [1] * 5 + [2] * 5
                    request = dict(rows=[[0, 800, "One two"]], languages=languages,
                                   short={"0": frames} if clipped else {})
                    stdin, np, activity = MagicMock(), MagicMock(), MagicMock()
                    activity.return_value.__getitem__.return_value.sum.return_value = len(frames)
                    stdin.buffer = io.BytesIO(json.dumps(request).encode() + b"\n")
                    np.flatnonzero.return_value = [0] if clipped else [0, 1]
                    np.where.return_value = frames
                    np.trim_zeros.return_value.tolist.return_value = frames
                    with (patch.dict(sys.modules, {"lingua": None}), patch("sys.stdin", stdin),
                          patch.dict(offline.__globals__, np=np, offline_activity=activity)):
                        result = offline()
                    self.assertEqual(result["fallback"], [0])
                    self.assertEqual(len(result["turns"]), 1)

    def test_only_sustained_solo_speech_bypasses_word_alignment(self):
        solo = worker["single_voice"]
        speech = [2]*20 + [-1]*4 + [2]*16
        self.assertEqual(solo(speech), 2)
        self.assertEqual(solo([2]*16 + [1]*2 + [2]*16), 0)
        self.assertEqual(solo([2]*10 + [-1]*8 + [2]*8), 0)
        self.assertEqual(solo([-1] + speech), 0)

    def test_alignment_continues_after_language_failure(self):
        class Fake:
            @staticmethod
            def align(*args):
                if args[0][0]["text"] == "Bad segment":
                    raise RuntimeError("invalid input")
                return {"word_segments": [{"word": "One", "start": 0., "end": .1},
                                          {"word": "Two", "start": .16, "end": .24}]}

        def load(lang):
            if lang == "pl":
                raise OSError("missing weights")
            return Fake, None, None

        req = dict(text="One Two", duration=240, shift=0, frames=[1, 1, 2])
        labels = worker["turn_labels"]
        models = {}
        self.assertIsNone(labels(models, "pl", req, None, load))
        self.assertEqual(labels(models, "en", req, None, load), [[0, 1], [160, 2]])

        offline = worker["offline_labels"]
        models = {}
        self.assertIsNone(offline(models, "pl", "Jeden", None, 0, 1040, [1]*12+[2], load))
        self.assertIsNone(models["pl"])
        self.assertIsNone(offline(models, "en", "Bad segment", None, 0, 240, [1, 1, 2], load))
        self.assertIsNotNone(models["en"])
        self.assertEqual(offline(models, "en", "One Two", None, 0, 240, [1, 1, 2], load),
                         [[0, 1], [160, 2]])

    def test_language_switch_and_short_answer(self):
        select = worker["language_selector"]
        rows = [(0, 1, text) for text in
                ("A co z tym?", "What would you say?", "OK", "Thank you very much.")]
        choose = select(rows, ["pl", "en"], lambda t: "en" if "you" in t else "pl")
        self.assertEqual(list(map(choose, range(4))), ["pl", "en", "en", "en"])
        self.assertIsNone(select(rows, ["de"])(0))
        self.assertEqual(select(rows, ["pl"])(1), "pl")

    def test_dominance_with_inexact_word_timing(self):
        label = worker["dominant"]
        self.assertEqual(label([2] * 24 + [-1], 0, 2000), 2)
        self.assertEqual(label([2] * 24 + [1] * 4, 0, 2240), 0)
        self.assertEqual(label([2] * 8 + [-1] * 4, 0, 960), 0)
        self.assertEqual(label([2] * 8, 1, 550), 0)
        self.assertEqual(label([2] * 8, 0, 550), 2)

    def test_silence_and_overlap(self):
        voice = worker["word_voice"]
        for frames, expected in [([1, 0, 1], 1), ([1, -1, 1], 0), ([1, 0, 2], 0)]:
            self.assertEqual(voice(frames, 85, 145, 0, 240), expected)
        self.assertEqual(voice([1, 0, 1], 85, 145, 80, 240), 0)
        self.assertEqual(voice([1, 2, 1], 10, 230, 0, 240), 1)
        self.assertEqual(voice([1, 2], 25, 155, 0, 160), 2)
        self.assertEqual(voice([1, 2], 0, 160, 0, 160), 0)


if __name__ == "__main__":
    unittest.main()
