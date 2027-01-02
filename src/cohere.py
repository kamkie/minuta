"""One local transcribe.cpp session shared by both audio sources."""

import json
import os
from pathlib import Path
import struct
import sys
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack

import numpy as np


def leading_word(audio, speech, words):
    """Check for speech skipped before the first timestamp of a full window."""
    if len(words) < 2 or words[0][1] < 1000:
        return None
    # Look for at least two active 50 ms packets before the first word.
    packets = audio[:12800].reshape(-1, 800)
    if np.count_nonzero(np.mean(packets ** 2, axis=1) > (115 / 32768) ** 2) < 2:
        return None
    # Give the onset 400 ms of silent pre-roll and less trailing context.
    # Accept only one earlier word, anchored by the same two following
    # words at the same times. Keep all original words and their timings.
    try:
        retry = speech.run(np.pad(audio[:6 * 16000], (6400, 0)), timestamps="word")
    except RuntimeError:
        # A failed optional decode must not discard the successful full one.
        return None
    if len(retry.words) < 3:
        return None
    for (word, start, _), other in zip(words[:2], retry.words[1:3]):
        if (word.strip().casefold() != other.text.strip().casefold()
                or abs(start - (other.t0_ms - 400)) > 50):
            return None
    first = retry.words[0]
    start, end = first.t0_ms - 400, first.t1_ms - 400
    if 0 <= start < end <= words[0][1] and len(first.text.split()) == 1:
        return [first.text.strip(), start, end]
    return None


def answer(pipe, header, speech, turn, pool=None):
    """Read and decode one phrase. Its words and audio go away with this call."""
    count, flags = struct.unpack("<IB", header)
    assess, remote_final = flags & 1, flags & 2
    second_pass = flags == 4
    valid = 20 * 24000 <= count <= 30 * 24000 if second_pass else 0 < count <= 8 * 24000
    if not valid or flags > 4:
        raise ValueError("Invalid sample count")
    pcm = np.frombuffer(pipe.read(count * 2), dtype="<i2", count=count)
    a, b, c = pcm[:count // 3 * 3].astype(np.int32).reshape(-1, 3).T
    pairs = np.stack((2 * a + b, b + 2 * c), axis=1)
    audio = (pairs / 3).astype(np.int16).ravel().astype(np.float32) / 32768
    if len(audio) < 16000:
        audio = np.pad(audio, (0, 16000 - len(audio)))
    # Full windows already need timing for sentence carry on either input.
    full = count == 8 * 24000
    timed = full or remote_final or second_pass
    # On Vulkan, overlap the independent Smart Turn session with the timed
    # decode. Full windows need that session for sentence gaps first.
    pending = None
    if pool is not None and assess and remote_final and not full:
        pending = pool.submit(turn.run, audio)
    result = speech.run(audio, timestamps="word" if timed else "none")
    text = result.text
    words = [[w.text, w.t0_ms, w.t1_ms] for w in result.words] if timed else []
    if full and (extra := leading_word(audio, speech, words)):
        words.insert(0, extra)
        text = extra[0] + " " + text.lstrip()
    # A brief gap after a title or a short sentence can look the
    # same on paper. Ask Smart Turn about the audio up to the gap.
    continuations = []
    gaps = zip(words, words[1:]) if full else ()
    for i, ((word, _, end), (following, start, _)) in enumerate(gaps):
        token = word.strip().rstrip('"”»)]')
        if (3000 <= end <= start <= 7950 and start - end < 250
                and token.endswith(".") and not token.endswith("...")
                and (len(token) <= 5 or "." in token[:-1]
                     or not following.lstrip()[:1].isupper())):
            if not turn.run(audio[:(end + start) * 8]).ended:
                continuations.append(i)
    ended = pending.result().ended if pending else not assess or turn.run(audio).ended
    print(json.dumps({"text": text, "ended": bool(ended), "words": words,
                      "continuations": continuations}), flush=True)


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
        # Join any outstanding assessment before closing either model. Keep
        # the CPU backend within its existing four-thread budget.
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=1)) if backend == "vulkan" else None
        # Compile shaders before reporting ready. Capture is already running and
        # its first phrases wait in the packet queue.
        silence = np.zeros(16000, dtype=np.float32)
        speech.run(silence, timestamps="none")
        turn.run(silence)
        print(backend, flush=True)
        pipe = sys.stdin.buffer
        while header := pipe.read(5):
            answer(pipe, header, speech, turn, pool)


if __name__ == "__main__":
    main()
