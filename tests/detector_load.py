"""Wall-clock contention control for the fixed-span detector replay."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
from hashlib import sha256
import json
import os
import struct
import subprocess
import threading
import time

import bilingual as replay


def now():
    return time.perf_counter() * 1000


def wait_until(target):
    delay = target - now()
    if delay > 0:
        time.sleep(delay / 1000)


@contextmanager
def process(root, script, *args):
    with subprocess.Popen([root / "env/Scripts/python.exe", "-I", "-B", "-u", script, *args],
                          cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW) as child:
        try:
            yield child
        finally:
            try:
                child.stdin.close()
                child.wait(timeout=2)
            except (OSError, subprocess.TimeoutExpired):
                child.kill()


def spoken(span):
    return not any(span.get(k) or k in span.get("tags", ())
                   for k in ("private_dictation", "muted", "command"))


def caption_requests(spans):
    requests = []
    for span in spans:
        if not spoken(span) or span["language"] == "silence":
            continue
        data = replay.pcm24(span)
        start, end = span["start_ms"], span["end_ms"]
        for at in range(start + 1000, end, 1000):
            requests.append((at, "preview", span["id"], data[:48 * (at - start)]))
        requests.append((end, "final", span["id"], data))
    return sorted(requests, key=lambda r: (r[0], r[1], r[2]))


def captions(child, requests, clock):
    latency = dict(preview=[], final=[])
    digest = sha256()
    for at, kind, key, data in requests:
        wait_until(clock + at)
        line = replay.worker_read(child, 30, data, assess=kind == "final")
        latency[kind].append(max(0, now() - clock - at))
        if not isinstance(json.loads(line)["text"], str):
            raise ValueError("invalid caption")
        digest.update(json.dumps([at, kind, key]).encode() + line)
    return now(), latency, digest.hexdigest()


def system_packets(spans):
    # Keep adjacent fragments together even when boundaries fall inside a 50 ms packet.
    packets = {}
    for span in spans:
        if not spoken(span) or span["channel"] != "system":
            continue
        data = replay.pcm24(span)
        pos = span["start_ms"]
        while pos < span["end_ms"]:
            base = pos - pos % 50
            packet = packets.setdefault(base, bytearray(2400))
            count = min(span["end_ms"], base + 50) - pos
            offset = 48 * (pos - span["start_ms"])
            packet[48 * (pos - base):48 * (pos - base + count)] = data[offset:offset + 48 * count]
            pos += count
    # Keep Nemotron running through mic turns and gaps. No unannotated PCM is read.
    start = min(s["start_ms"] for s in spans)
    stop = max(s["end_ms"] for s in spans)
    silence = bytes(2400)
    return [(at, packets.get(at, silence)) for at in range(start - start % 50, stop, 50)]


def speakers(child, packets, clock):
    # Drain concurrently. Nemotron emits zero or multiple lines per packet.
    digest = sha256()

    def drain():
        for line in child.stdout:
            digest.update(line)

    reader = threading.Thread(target=drain)
    reader.start()
    alarm = threading.Timer((clock + packets[-1][0] - now()) / 1000 + 30, child.kill)
    alarm.start()
    try:
        for at, data in packets:
            wait_until(clock + at + 50)
            child.stdin.write(struct.pack("<Q", at) + data)
            child.stdin.flush()
        child.stdin.close()
        if child.wait(timeout=30):
            raise RuntimeError("speaker worker failed")
        reader.join()
        return now(), digest.hexdigest()
    finally:
        alarm.cancel()


def run(home, spans, observe):
    requests = caption_requests(spans)
    packets = system_packets(spans)
    with ExitStack() as stack:
        asr = stack.enter_context(process(home / "cohere", replay.ROOT / "src/cohere.py"))
        voice = stack.enter_context(process(home / "speakers", replay.ROOT / "src/nemotron.py"))
        backend = replay.worker_read(asr, 90).decode()
        if backend not in ("vulkan", "cpu") or replay.worker_read(voice, 90) != b"ready":
            raise RuntimeError("control startup failed")
        with ThreadPoolExecutor(2) as pool:
            clock = now() + 50 - min(s["start_ms"] for s in spans)
            stop = clock + max(s["end_ms"] for s in spans)
            preview = pool.submit(captions, asr, requests, clock)
            labels = pool.submit(speakers, voice, packets, clock)
            observe(clock)
            detector_end = now()
            wait_until(stop)
            caption_end, latency, caption_hash = preview.result()
            speaker_end, speaker_hash = labels.result()
    return dict(cohere=backend, cohere_threads=4, speaker_threads=min(8, os.cpu_count() or 1),
                packets=len(packets), captions_sha256=caption_hash, speakers_sha256=speaker_hash,
                latency_ms=latency, control_stop_ms=max(0, max(caption_end, speaker_end) - stop),
                detector_stop_ms=max(0, detector_end - stop),
                stop_ms=max(0, max(caption_end, speaker_end, detector_end) - stop))
