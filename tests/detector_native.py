"""One disposable, offline detector process. Binary input uses cohere.py framing."""
from contextlib import ExitStack
import ctypes as c
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import struct
import sys
import time

TINY_DLL = "8148805b4410dc052d521073465ed523bc8ed1d886c4c5977774844b8c42df38"
TINY_MODEL = "fd4535843d26625a3267b5ca269e145007c62188da718672930bb409653e64bc"
ECAPA_DLL = "5b6e946a852b995b1e2454c105bc418a5af30628e203d83e57ab4e6a55b852e7"
ECAPA_MODEL = "1f4f1a8279a3bf6eef63ff1fe2b6e5328adb184d43cacab55557592b6197530e"


def verified(path, digest):
    with path.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != digest:
            raise ValueError("asset digest")
    return path


def tiny(stack, assets, threads, digest):
    root = assets / "tinyasr/bin"
    data = verified(root / "tinylid.bin", TINY_MODEL).read_bytes()
    dll = c.CDLL(str(verified(root / "tinyasr.dll", digest)))
    ptr = c.c_void_p
    dll.tinylid_load.argtypes = [c.c_char_p, c.c_size_t]
    dll.tinylid_load.restype = ptr
    dll.tinylid_free.argtypes = [ptr]
    dll.tinylid_free.restype = None
    dll.tinylid_num_languages.argtypes = [ptr]
    dll.tinylid_num_languages.restype = c.c_uint32
    dll.tinylid_language.argtypes = [ptr, c.c_uint32]
    dll.tinylid_language.restype = c.c_char_p
    dll.tinylid_set_threads.argtypes = [ptr, c.c_uint32]
    dll.tinylid_set_threads.restype = None
    dll.tinylid_predict_parallel.argtypes = [ptr, ptr, c.c_size_t, c.c_uint32, c.c_int32, ptr]
    handle = dll.tinylid_load(data, len(data))
    if not handle:
        raise RuntimeError("tinylid_load")
    stack.callback(dll.tinylid_free, handle)
    dll.tinylid_set_threads(handle, threads)
    labels = [dll.tinylid_language(handle, i).decode() for i in range(dll.tinylid_num_languages(handle))]

    def predict(audio):
        scores = (c.c_float * len(labels))()
        if dll.tinylid_predict_parallel(handle, audio.ctypes.data, len(audio), 16000, 0, scores):
            raise RuntimeError("tinylid_predict_parallel")
        return list(scores)

    return labels, predict, dict(runtime_sha256=digest, model_sha256=TINY_MODEL, mode="fast")


def ecapa(stack, assets, threads):
    model = verified(assets / "ecapa/lang-id-voxlingua107-ecapa-F16.gguf", ECAPA_MODEL)
    native = Path.cwd() / "transcribe-native-windows-x86_64-cpu-vulkan"
    os.environ["TRANSCRIBE_LIBRARY"] = str(verified(native / "transcribe.dll", ECAPA_DLL))
    stack.enter_context(os.add_dll_directory(str(native)))
    version = importlib.metadata.version("transcribe_cpp")
    if version != "0.6.0":
        raise ValueError("transcribe_cpp version")
    import transcribe_cpp as tc

    tc.set_log_callback(lambda *_: None)
    net = stack.enter_context(tc.Model(model, backend="cpu"))
    info = net.langid_info
    if (info.sample_rate, info.min_audio_ms, info.max_audio_ms) != (16000, 500, 30000):
        raise ValueError("ECAPA input contract")
    labels = [code for code, _ in net.langid_labels]
    session = stack.enter_context(net.langid_session(n_threads=threads))

    def predict(audio):
        scores = [None] * len(labels)
        for candidate in session.run(audio).candidates:
            if labels[candidate.index] != candidate.code:
                raise ValueError("label order")
            scores[candidate.index] = candidate.p
        return scores

    return labels, predict, dict(runtime_sha256=ECAPA_DLL, model_sha256=ECAPA_MODEL,
                                 transcribe_cpp=version, mode="F16")


def peak_working_set():
    class Memory(c.Structure):
        _fields_ = [("cb", c.c_uint32), ("faults", c.c_uint32),
                    ("peak", c.c_size_t), ("rest", c.c_size_t * 7)]

    counters = Memory()
    counters.cb = c.sizeof(counters)
    kernel = c.WinDLL("kernel32")
    kernel.GetCurrentProcess.restype = c.c_void_p
    kernel.K32GetProcessMemoryInfo.argtypes = [c.c_void_p, c.c_void_p, c.c_uint32]
    if not kernel.K32GetProcessMemoryInfo(kernel.GetCurrentProcess(), c.byref(counters), counters.cb):
        raise OSError("working set")
    return counters.peak


def serve(backend, folder, count, digest):
    import numpy as np

    if np.__version__ != "2.4.3":
        raise ValueError("numpy version")
    with ExitStack() as stack:
        args = stack, Path(folder), int(count)
        labels, predict, settings = tiny(*args, digest) if backend == "tiny" else ecapa(*args)
        print(json.dumps(dict(labels=labels, numpy=np.__version__, python=sys.version,
                              startup_cpu_ms=time.process_time() * 1000, **settings)), flush=True)
        pipe = sys.stdin.buffer
        while header := pipe.read(5):
            n, _ = struct.unpack("<IB", header)
            if not 8000 <= n <= 128000:
                raise ValueError("input length")
            audio = np.frombuffer(pipe.read(n * 2), dtype="<i2", count=n).astype(np.float32) / 32768
            start = time.perf_counter()
            scores = predict(audio)
            print(json.dumps(dict(scores=scores, inference_ms=(time.perf_counter() - start) * 1000,
                                  cpu_ms=time.process_time() * 1000, peak_bytes=peak_working_set()),
                             allow_nan=False), flush=True)


if __name__ == "__main__":
    try:
        serve(*sys.argv[1:])
    except Exception as error:
        print(json.dumps(dict(error=type(error).__name__)), flush=True)
        sys.exit(1)
