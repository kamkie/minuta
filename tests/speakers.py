"""Exercise the local worker's decisions without installing speech models."""
from pathlib import Path
import runpy
import unittest

worker = runpy.run_path(str(Path(__file__).resolve().parents[1] / "src" / "nemotron.py"))


class SpeakerRules(unittest.TestCase):
    def test_only_complete_unambiguous_phrases_get_reconsidered(self):
        closed = worker["closed_phrases"]
        speech = [2]*20 + [-1]*4 + [2]*16
        self.assertEqual(closed([0, 0] + speech + [0, 0], 800), {(960, 4160, 2)})
        self.assertFalse(closed(speech + [0, 0], 0))
        self.assertFalse(closed([0, 0] + speech, 0))
        self.assertFalse(closed([0, 0] + [1]*10 + speech + [0, 0], 0))
        self.assertFalse(closed([0, 0] + [2]*10 + [-1]*8 + [2]*8 + [0, 0], 0))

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
