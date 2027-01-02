"""Run the recognizer's worker loop without installing its models."""
import contextlib
import gc
import io
import json
from pathlib import Path
import runpy
import struct
import sys
import unittest
from unittest.mock import MagicMock, call, patch
import weakref

SOURCE = Path(__file__).resolve().parents[1] / "src" / "cohere.py"


class Word(str):
    pass


class Phrase:
    def __init__(self, *words):
        self.text = Word(" ".join(words))
        self.words = [MagicMock(text=Word(w), t0_ms=3000 * i, t1_ms=3000 * i + 2900)
                      for i, w in enumerate(words)]


class Boundary(unittest.TestCase):
    def setUp(self):
        self.np = MagicMock()
        with patch.dict(sys.modules, {"numpy": self.np}):
            self.leading_word = runpy.run_path(str(SOURCE))["leading_word"]
        self.audio = MagicMock()
        self.speech = MagicMock()
        self.words = [["Once", 1100, 1700], ["more", 1700, 2000]]
        self.np.mean.return_value = 0.1
        self.np.count_nonzero.return_value = 3
        self.retry = [
            MagicMock(text=" Again", t0_ms=550, t1_ms=1100),
            MagicMock(text=" once", t0_ms=1500, t1_ms=2100),
            MagicMock(text=" more", t0_ms=2100, t1_ms=2400),
        ]
        self.speech.run.return_value.words = self.retry

    def test_only_a_late_start_with_early_activity_needs_a_retry(self):
        for words in [[], [["early", 0, 500], *self.words]]:
            self.assertIsNone(self.leading_word(self.audio, self.speech, words))
        self.np.count_nonzero.return_value = 1
        self.assertIsNone(self.leading_word(self.audio, self.speech, self.words))
        self.speech.run.assert_not_called()

    def test_onset_energy_and_retry_window_at_16_khz(self):
        early, context = MagicMock(), MagicMock()
        self.audio.__getitem__.side_effect = [early, context]
        packets = early.reshape.return_value
        power = MagicMock()
        power.__gt__.return_value = [True, True] + [False] * 14
        self.np.mean.return_value = power
        self.np.count_nonzero.return_value = 2
        self.assertIsNotNone(self.leading_word(self.audio, self.speech, self.words))
        self.assertEqual(self.audio.__getitem__.call_args_list,
                         [call(slice(None, 12800)), call(slice(None, 96000))])
        early.reshape.assert_called_once_with(-1, 800)
        packets.__pow__.assert_called_once_with(2)
        self.np.mean.assert_called_once_with(packets.__pow__.return_value, axis=1)
        power.__gt__.assert_called_once_with((115 / 32768) ** 2)
        self.np.count_nonzero.assert_called_once_with(power.__gt__.return_value)
        self.np.pad.assert_called_once_with(context, (6400, 0))
        self.speech.run.assert_called_once_with(self.np.pad.return_value, timestamps="word")

    def test_a_failed_retry_keeps_the_first_decode(self):
        self.speech.run.side_effect = RuntimeError("decoder failed")
        self.assertIsNone(self.leading_word(self.audio, self.speech, self.words))

    def test_a_missing_word_needs_a_matching_timed_suffix(self):
        self.assertEqual(self.leading_word(self.audio, self.speech, self.words),
                         ["Again", 150, 700])
        self.speech.run.assert_called_once_with(self.np.pad.return_value, timestamps="word")
        for index, field, value in [(0, "t0_ms", 300), (0, "t1_ms", 1600),
                                    (1, "t0_ms", 1650), (2, "text", "else")]:
            with self.subTest(field=field, value=value), patch.object(self.retry[index], field, value):
                self.assertIsNone(self.leading_word(self.audio, self.speech, self.words))


class Cleanup(unittest.TestCase):
    def test_only_the_stop_request_accepts_long_audio_and_never_uses_smart_turn(self):
        numpy, speech, turn = MagicMock(), MagicMock(), MagicMock()
        samples = numpy.frombuffer.return_value.__getitem__.return_value
        samples.astype.return_value.reshape.return_value.T = (1, 2, 3)
        speech.run.return_value = Phrase("Tak.", "Yes!")
        with patch.dict(sys.modules, {"numpy": numpy}):
            answer = runpy.run_path(str(SOURCE))["answer"]
        for seconds in (20, 25, 30):
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                answer(io.BytesIO(bytes(48000 * seconds)), struct.pack("<IB", 24000 * seconds, 4),
                       speech, turn)
            self.assertEqual(speech.run.call_args.kwargs, {"timestamps": "word"})
            self.assertEqual(json.loads(output.getvalue())["words"],
                             [["Tak.", 0, 2900], ["Yes!", 3000, 5900]])
        turn.run.assert_not_called()
        for seconds, flags in [(9, 0), (25, 2), (25, 5), (19, 4), (31, 4)]:
            with self.assertRaises(ValueError):
                answer(io.BytesIO(), struct.pack("<IB", 24000 * seconds, flags), speech, turn)
        self.assertEqual(speech.run.call_count, 3)

    def test_remote_final_timing_is_independent_of_turn_assessment(self):
        numpy, speech, turn = MagicMock(), MagicMock(), MagicMock()
        samples = numpy.frombuffer.return_value.__getitem__.return_value
        samples.astype.return_value.reshape.return_value.T = (1, 2, 3)
        speech.run.return_value = Phrase("See", "Dr.", "Lee")
        turn.run.return_value.ended = False
        pool = MagicMock()
        pool.submit.return_value.result.return_value.ended = False
        with patch.dict(sys.modules, {"numpy": numpy}):
            answer = runpy.run_path(str(SOURCE))["answer"]
        for flags, executor in [(0, pool), (1, pool), (2, pool), (3, pool), (3, None)]:
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                answer(io.BytesIO(bytes(48000 * 7)), struct.pack("<IB", 24000 * 7, flags),
                       speech, turn, executor)
            reply = json.loads(output.getvalue())
            self.assertEqual(speech.run.call_args.kwargs["timestamps"], "word" if flags & 2 else "none")
            self.assertEqual(len(reply["words"]), 3 if flags & 2 else 0)
            self.assertEqual(reply["ended"], not flags & 1)
            self.assertEqual(reply["continuations"], [])
        pool.submit.assert_called_once_with(turn.run, speech.run.call_args_list[3].args[0])
        self.assertEqual(turn.run.call_count, 2)
        self.assertEqual(speech.run.call_count, 5)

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
