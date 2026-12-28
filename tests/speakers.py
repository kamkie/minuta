"""Exercise the local worker's decisions without installing speech models."""
from pathlib import Path
import runpy
import unittest

worker = runpy.run_path(str(Path(__file__).resolve().parents[1] / "src" / "nemotron.py"))


class SpeakerRules(unittest.TestCase):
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
