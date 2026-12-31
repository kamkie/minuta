"""Run the recognizer's worker loop without installing its models."""
import contextlib
import gc
import io
from pathlib import Path
import runpy
import struct
import sys
import unittest
from unittest.mock import MagicMock, patch
import weakref

SOURCE = Path(__file__).resolve().parents[1] / "src" / "cohere.py"


class Word(str):
    pass


class Phrase:
    def __init__(self, *words):
        self.text = Word(" ".join(words))
        self.words = [MagicMock(text=Word(w), t0_ms=3000 * i, t1_ms=3000 * i + 2900)
                      for i, w in enumerate(words)]


class Cleanup(unittest.TestCase):
    def test_a_silent_check_forgets_the_phrase_before_it(self):
        numpy, tc = MagicMock(), MagicMock()
        samples = numpy.frombuffer.return_value.__getitem__.return_value
        samples.astype.return_value.reshape.return_value.T = (1, 2, 3)
        model = tc.Model.return_value.__enter__.return_value
        speech = model.session.return_value.__enter__.return_value
        turn = model.turn_session.return_value.__enter__.return_value
        spoken = []

        def recognize(_, timestamps):
            if timestamps == "none":
                return Phrase()
            phrase = Phrase("See", "Dr.", "Lee")
            spoken.extend(weakref.ref(w) for w in [phrase.text, *(w.text for w in phrase.words)])
            return phrase

        speech.run.side_effect = recognize
        timed, second = 8 * 24000, 24000
        frames = [struct.pack("<IB", timed, 0), bytes(2 * timed),
                  struct.pack("<IB", second, 1), bytes(2 * second)]
        calls = {}

        def read(_):
            if frames:
                calls.setdefault("turn", turn.run.call_count)
                return frames.pop(0)
            # The worker now waits for the next recording.
            gc.collect()
            calls["left"] = [ref() for ref in spoken if ref() is not None]
            return b""

        stdin = MagicMock()
        stdin.buffer.read.side_effect = read
        output = io.StringIO()
        with (patch.dict(sys.modules, {"numpy": numpy, "transcribe_cpp": tc}),
              patch("os.add_dll_directory", create=True, return_value=MagicMock()),
              patch.dict("os.environ"), patch("sys.stdin", stdin),
              contextlib.redirect_stdout(output)):
            runpy.run_path(str(SOURCE))["main"]()
        self.assertIn("See Dr. Lee", output.getvalue())
        self.assertEqual(len(spoken), 4)
        self.assertEqual(calls["left"], [])
        # Smart Turn heard the brief gap, then the silence.
        self.assertEqual(turn.run.call_count - calls["turn"], 2)


if __name__ == "__main__":
    unittest.main()
