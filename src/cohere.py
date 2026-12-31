"""One local transcribe.cpp session shared by both audio sources."""

import json
import os
from pathlib import Path
import struct
import sys
from contextlib import ExitStack

import numpy as np


def main():
    root = Path.cwd()
    native = root / "transcribe-native-windows-x86_64-cpu-vulkan"
    os.environ["TRANSCRIBE_LIBRARY"] = str(native / "transcribe.dll")
    with ExitStack() as stack:
        stack.enter_context(os.add_dll_directory(str(native)))
        import transcribe_cpp as tc

        tc.set_log_callback(lambda *_: None)
        backend = "vulkan" if any(d.kind == "vulkan" for d in tc.backends()) else "cpu"
        model = stack.enter_context(tc.Model(root / "cohere.gguf", backend=backend))
        speech = stack.enter_context(model.session(n_threads=4))
        turn_model = stack.enter_context(tc.Model(root / "turn.gguf", backend=backend))
        turn = stack.enter_context(turn_model.turn_session(n_threads=4))
        # Compile shaders before reporting ready. Capture is already running and
        # its first phrases wait in the packet queue.
        silence = np.zeros(16000, dtype=np.float32)
        speech.run(silence, timestamps="none")
        turn.run(silence)
        print(backend, flush=True)
        pipe = sys.stdin.buffer
        while header := pipe.read(5):
            count, assess = struct.unpack("<IB", header)
            if not 0 < count <= 8 * 24000:
                raise ValueError("Invalid sample count")
            pcm = np.frombuffer(pipe.read(count * 2), dtype="<i2", count=count)
            a, b, c = pcm[:count // 3 * 3].astype(np.int32).reshape(-1, 3).T
            pairs = np.stack((2 * a + b, b + 2 * c), axis=1)
            audio = (pairs / 3).astype(np.int16).ravel().astype(np.float32) / 32768
            if len(audio) < 16000:
                audio = np.pad(audio, (0, 16000 - len(audio)))
            # Only a forced split needs timing. Keep draft decoding light.
            timed = count == 8 * 24000
            result = speech.run(audio, timestamps="word" if timed else "none")
            text = result.text
            words = [[w.text, w.t0_ms, w.t1_ms] for w in result.words] if timed else []
            # A brief gap after a title or a short sentence can look the
            # same on paper. Ask Smart Turn about the audio up to the gap.
            continuations = []
            for i, ((word, _, end), (following, start, _)) in enumerate(zip(words, words[1:])):
                token = word.strip().rstrip('"”»)]')
                if (3000 <= end <= start <= 7950 and start - end < 250
                        and token.endswith(".") and not token.endswith("...")
                        and (len(token) <= 5 or "." in token[:-1]
                             or not following.lstrip()[:1].isupper())):
                    if not turn.run(audio[:(end + start) * 8]).ended:
                        continuations.append(i)
            ended = not assess or turn.run(audio).ended
            print(json.dumps({"text": text, "ended": bool(ended), "words": words,
                              "continuations": continuations}), flush=True)


if __name__ == "__main__":
    main()
