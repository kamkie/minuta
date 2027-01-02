"""Local speaker worker. Live input uses the same packets as voices.py.
The offline pass receives measured turn times and continuous computer audio.
"""
import contextlib
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import struct
import sys

if __name__ == "__main__" and "--turns" not in sys.argv:
    stage = "imports"
    sys.excepthook = lambda *_: print(stage, flush=True)
    import numpy as np
    import onnxruntime as ort

    # Load only the pinned streaming front end, without adding the working directory
    # to Python's module search path. The recording folder is never an import root.
    stage = "models"
    driver = Path("sortformer_stream.py").resolve()
    if hashlib.sha256(driver.read_bytes()).hexdigest() != "15a93a8d7c85ad0f8c6091d8550f087e2e1a3e995b762f1110a798d6e324f625":
        raise ValueError("driver")
    spec = importlib.util.spec_from_file_location("sortformer_stream", driver)
    sf = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = sf
    spec.loader.exec_module(sf)
    options = ort.SessionOptions()
    options.intra_op_num_threads = min(8, os.cpu_count() or 1)
    options.inter_op_num_threads = 1
    model = ort.InferenceSession("sortformer.onnx", options, providers=["CPUExecutionProvider"])
    cfg = sf.SortformerConfig.from_meta(model.get_modelmeta().custom_metadata_map[sf.META_KEY])
    names = [x.name for x in model.get_inputs()]
FRAME = 1280  # one 80 ms output at 16 kHz


def step(*args):
    return model.run(None, dict(zip(names, args)))


def resample(raw):
    x = np.frombuffer(raw, dtype="<i2").astype(np.float32).reshape(-1, 3)
    return ((2 * x[:, ::2] + x[:, 1:2]) / (3 * 32768)).ravel()


def decisions(prob):
    # A five-frame median per voice. Keep a distinct overlap mask for alignment.
    padded = np.pad(prob > 0.5, ((2, 2), (0, 0)))
    active = np.lib.stride_tricks.sliding_window_view(padded, 5, axis=0).sum(axis=2) >= 3
    return np.where(active.sum(axis=1) == 1, active.argmax(axis=1) + 1, 0), active


def single_voice(frames):
    """One sustained voice, possibly with a brief interruption inside it."""
    if len(frames) < 20 or frames[0] <= 0 or frames[-1] != frames[0]:
        return 0
    voice = frames[0]
    if any(v > 0 and v != voice for v in frames):
        return 0
    other = sum(v != voice for v in frames)
    return int(voice) if other <= 8 and other * 100 <= len(frames) * 15 else 0


class Stream:
    """Hold only the current chunk, STFT margins and the bounded speaker cache."""
    def __init__(self, base, state):
        self.base = self.sent = base
        self.end = base
        self.history = np.empty(0, dtype=np.float32)
        self.samples = np.empty(0, dtype=np.float32)
        self.prob = np.empty((0, cfg.n_spk), dtype=np.float32)
        self.index = 0
        self.runner = sf.SortformerStreamer(step, cfg)
        empty = np.zeros((0, cfg.emb_dim), dtype=np.float32)
        self.state = state or sf.StreamState(empty, None, empty, None)

    def advance(self, final=False):
        while self.samples.size:
            # 9 frames + 4 frames of right context = 1.04 s, plus STFT padding.
            take = (cfg.chunk_len + cfg.chunk_right_context) * FRAME
            if not final and len(self.samples) < take + 256:
                return
            x = np.concatenate((self.history, self.samples[:take + 256]))
            features = sf.log_mel(x, cfg)[len(self.history)//160:][:take//160]
            if not len(features):
                break
            st = self.state
            size = lambda x: np.array([len(x)], dtype=np.int64)
            pred, emb, _ = step(features[None], size(features), st.spkcache[None],
                                size(st.spkcache), st.fifo[None], size(st.fifo))
            frames = (len(features) + 7) // 8
            used = min(frames, cfg.chunk_len)
            self.state, part = self.runner._update(st, emb[0], pred[0], 0, frames - used)
            self.prob = np.concatenate((self.prob, part))
            self.index += used
            n = used * FRAME
            self.history = self.samples[max(0, n - 320):n].copy()
            self.samples = self.samples[n:]
            self.emit(False)
        if final:
            self.emit(True)

    def emit(self, final):
        count = self.index if final else max(0, self.index - 2)
        until = self.end if final else min(self.end, self.base + 80 * count)
        if until <= self.sent:
            return
        ids, active = decisions(self.prob)
        first = self.index - len(ids)
        spans = []
        for j in range((self.sent - self.base)//80, count):
            i = j - first
            if not active[i].any():
                continue
            start = self.base + 80 * j
            end = min(start + 80, until)
            voice = int(ids[i])
            if spans and spans[-1][1] == start and spans[-1][2] == voice:
                spans[-1][1] = end
            elif start < end:
                spans.append([start, end, voice])
        # Each inference also rescores the FIFO. Keep the low latency of the
        # initial prediction. Rust checks agreement across successive windows.
        revisions = None
        if not final and self.state.fifo_preds is not None:
            recent = self.state.fifo_preds[-self.index:]
            labels, mask = decisions(recent)
            labels[mask.sum(axis=1) > 1] = -1
            revisions = [self.base + 80*(self.index-len(labels)), labels.tolist()]
        print(json.dumps([until, spans, revisions]), flush=True)
        self.sent = until
        self.prob = self.prob[-4:]


def live():
    cfg.chunk_len, cfg.chunk_right_context = 9, 4
    cfg.fifo_len, cfg.spkcache_update_period = 264, 222
    print("ready", flush=True)
    stream = None
    state = None
    while packet := sys.stdin.buffer.read(2408):
        ms, = struct.unpack_from("<Q", packet)
        if stream is not None and ms != stream.end:
            stream.advance(True)
            # Retain voice identities, but start a new audio clock after a gap.
            state = stream.state
            stream = None
        if ms == 2**64 - 1:
            continue
        if stream is None:
            stream = Stream(ms, state)
        stream.samples = np.concatenate((stream.samples, resample(packet[8:])))
        stream.end = ms + 50
        stream.advance()
    if stream is not None:
        stream.advance(True)


def offline_activity(audio):
    # Give the model context on the far side of the 27.2 s chunk boundary.
    # The offline worker has the entire recording and need not bound live lag.
    cfg.chunk_right_context = 128
    runner = sf.SortformerStreamer(step, cfg)
    probs = runner.run(audio)
    _, active = decisions(probs)
    for col in active.T:
        last = None
        for a, b in np.flatnonzero(np.diff(np.r_[0, col, 0])).reshape(-1, 2):
            if b - a < 4:
                col[a:b] = False
                continue
            if last is not None and a - last <= 3:
                col[last:a] = True
            last = b
    return active


def word_voice(frames, a, b, start, end):
    """Vote by milliseconds of exclusive speech. -1 is overlap, 0 is silence."""
    a, b = max(a, start), min(b, end, len(frames) * 80)
    if b <= a:
        return 0
    mid = (a + b) // 160
    if frames[mid] < 0:
        return 0
    if frames[mid] == 0:
        # Bridge short dropouts only within one speaker's uninterrupted turn.
        def nearby(direction):
            for step in range(1, 5):
                i = mid + direction * step
                if i < start // 80 or i * 80 >= end or i >= len(frames):
                    break
                if frames[i]:
                    return int(frames[i])
            return 0
        left = nearby(-1)
        return left if left > 0 and left == nearby(1) else 0
    votes = {}
    for i in range(a // 80, (b + 79) // 80):
        voice = int(frames[i])
        if voice > 0:
            ms = min(b, (i + 1) * 80) - max(a, i * 80)
            votes[voice] = votes.get(voice, 0) + ms
    best = max(votes.values())
    return max(votes, key=votes.get) if list(votes.values()).count(best) == 1 else 0


def dominant(frames, start, end):
    """Same confidence thresholds as the live Timeline for untimed words."""
    totals = {}
    voiced = 0
    for i in range(start // 80, min(len(frames), (end + 79) // 80)):
        voice = int(frames[i])
        ms = min(end, (i + 1) * 80) - max(start, i * 80)
        if voice:
            voiced += ms
        if voice > 0:
            totals[voice] = totals.get(voice, 0) + ms
    if not totals or sum(ms >= 320 for ms in totals.values()) > 1:
        return 0
    best = max(totals, key=totals.get)
    ms = totals[best]
    return best if ms >= 550 and ms * 10 >= voiced * 7 else 0


def language_selector(rows, languages, detect=None):
    allowed = [lang for lang in languages if lang in ("pl", "en")]
    if languages and len(allowed) <= 1:
        return lambda i: allowed[0] if allowed else None
    if detect is None:
        try:
            from lingua import Language, LanguageDetectorBuilder
        except ImportError:
            return lambda i: None
        detector = LanguageDetectorBuilder.from_languages(Language.POLISH, Language.ENGLISH).build()

        def detect(text):
            return "pl" if detector.detect_language_of(text) == Language.POLISH else "en"

    def choose(i):
        text = rows[i][2]
        if len(text.split()) < 4:
            text = " ".join(row[2] for row in rows[max(0, i-1):i+2])
        return detect(text)
    return choose


def load_aligner(lang):
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["TRANSFORMERS_OFFLINE"] = "1"
    os.environ["NLTK_DATA"] = str(Path("nltk").resolve())
    import torch
    import nltk
    import whisperx.alignment as wx
    torch.set_num_threads(min(8, os.cpu_count() or 1))
    nltk.data.path[:] = [os.environ["NLTK_DATA"]]
    nltk.data.load("tokenizers/punkt_tab/" + wx.PUNKT_LANGUAGES[lang] + ".pickle")
    if lang == "en":
        weights = "wav2vec2_fairseq_base_ls960_asr_ls960.pth"
        if not Path(weights).is_file():
            raise FileNotFoundError(weights)
        model, meta = wx.load_align_model(lang, "cpu", model_dir=str(Path.cwd()))
    else:
        model, meta = wx.load_align_model(lang, "cpu", model_name=str(Path("pl").resolve()),
                                          model_cache_only=True)
    return wx, model, meta


def align_words(aligner, text, audio, start, end, ids, origin=0):
    """Time the exact saved words. A live clip starts at origin on the frame clock."""
    wx, net, meta = aligner
    words = text.split()
    segment = {"text": " ".join(words), "start": (start-origin)/1000, "end": (end-origin)/1000}
    aligned = wx.align([segment], net, meta, audio, "cpu")["word_segments"]
    if [w["word"] for w in aligned] != words:
        return []
    labels = []
    for word in aligned:
        last = labels[-1][0] if labels else start
        if "start" not in word or "end" not in word:
            labels.append([last, 0])
            continue
        a = origin + round(1000 * word["start"])
        b = origin + round(1000 * word["end"])
        labels.append([max(last, min(end - 1, a)), word_voice(ids, a, b, start, end)])
    return labels


def turn_labels(aligners, lang, req, audio, loader=load_aligner):
    # One missing language pack or malformed segment must not end the stream.
    try:
        if lang not in aligners:
            aligners[lang] = loader(lang)
        shift = req["shift"]
        labels = align_words(aligners[lang], req["text"], audio, shift, shift + req["duration"],
                             req["frames"], shift)
        return [[ms - shift, voice] for ms, voice in labels]
    except (ImportError, RuntimeError, ValueError, OSError, LookupError):
        return None


class VoiceEncoder:
    """Optional WeSpeaker comparison, local to the alignment worker."""
    def __init__(self):
        self.net = None
        self.disabled = False

    def encode(self, audio):
        if self.disabled or not 12000 <= len(audio) <= 192000:
            return None
        try:
            if self.net is None:
                weights = next((p for p in (Path("embedding.onnx"), Path("../pyannote/embedding.onnx"))
                                if p.is_file()), None)
                if weights is None or hashlib.sha256(weights.read_bytes()).hexdigest() != (
                        "ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b"):
                    self.disabled = True
                    return None
                import onnxruntime as runtime
                import torch
                torch.set_num_threads(min(4, os.cpu_count() or 1))
                options = runtime.SessionOptions()
                options.intra_op_num_threads = 2
                options.inter_op_num_threads = 1
                self.net = runtime.InferenceSession(str(weights), options,
                                                    providers=["CPUExecutionProvider"])
            import torch
            from torchaudio.compliance import kaldi
            samples = torch.from_numpy(audio * 32768).view(1, -1)
            feats = kaldi.fbank(samples, num_mel_bins=80, sample_frequency=16000, dither=0.).numpy()
            feats -= feats.mean(axis=0)
            vector = self.net.run(None, {"feats": feats[None]})[0][0]
            norm = np.linalg.norm(vector)
            if np.isfinite(norm) and norm > 1e-8:
                return (vector / norm).tolist()
        except Exception:
            # A missing optional runtime must not take down word alignment.
            self.disabled = True
        return None


def timed_labels(req):
    """Clip-relative Cohere words, with the first frame starting before the clip."""
    shift = req["shift"]
    return [[a, word_voice(req["frames"], shift + a, shift + b, shift, shift + req["duration"])]
            for _, a, b in req["words"]]


def turns():
    # Separate process so loading and running WhisperX cannot block Nemotron.
    global np
    source, output = sys.stdin.buffer, sys.stdout
    with contextlib.redirect_stdout(sys.stderr):
        languages = json.loads(source.readline())
        aligners = {}
        encoder = VoiceEncoder()
        # A null startup request defers WhisperX until an untimed caption arrives.
        if languages is not None:
            first = next((lang for lang in languages if lang in ("pl", "en")), "en")
            try:
                aligners[first] = load_aligner(first)
            except (ImportError, RuntimeError, ValueError, OSError, LookupError):
                pass
        print("ready", file=output, flush=True)
        for line in source:
            req = json.loads(line)
            if "words" in req:
                print(json.dumps(timed_labels(req)), file=output, flush=True)
                continue
            import numpy as np
            size = req["duration"]
            audio = resample(source.read(48 * size))
            if req.get("embedding"):
                print(json.dumps(encoder.encode(audio)), file=output, flush=True)
                continue
            text = req["text"]
            rows = [(0, 0, req["previous"]), (0, 0, text)]
            lang = language_selector(rows, req["languages"])(1)
            labels = []
            if lang:
                if lang not in aligners:
                    print("loading", file=output, flush=True)
                labels = turn_labels(aligners, lang, req, audio)
            print(json.dumps(labels), file=output, flush=True)


def offline_labels(aligners, lang, text, audio, start, end, ids, loader=load_aligner):
    if lang not in aligners:
        try:
            aligners[lang] = loader(lang)
        except (ImportError, RuntimeError, ValueError, OSError, LookupError):
            aligners[lang] = None
    if aligners[lang] is not None:
        try:
            labels = align_words(aligners[lang], text, audio, start, end, ids)
            if any(v for _, v in labels):
                return labels
        except (RuntimeError, ValueError, OSError, LookupError):
            pass
    return None


def offline():
    request = json.loads(sys.stdin.buffer.readline())
    rows = request["rows"]
    # Read the active computer channel in blocks. Keep no audio files.
    blocks = []
    while chunk := sys.stdin.buffer.read(24 * 2 * 30000):
        blocks.append(resample(chunk))
    audio = np.concatenate(blocks)
    del blocks
    active = offline_activity(audio)
    ids = np.where(active.sum(axis=1) == 1, active.argmax(axis=1) + 1,
                   np.where(active.any(axis=1), -1, 0))
    aligners = {}
    choose = None
    results = []
    fallback = []
    encoder = VoiceEncoder()
    vectors = []
    live = []
    for i, (start, end, text) in enumerate(rows):
        vectors.append(encoder.encode(audio[start*16:end*16]) if text and request.get("frames") else None)
        if not text:
            results.append([[start, dominant(ids, start, end)]])
            continue
        mask = active[start//80:(end+79)//80]
        voices = np.flatnonzero(mask.any(axis=0))
        # A clipped reply can disappear from the second pass. Align its words
        # against the saved live activity when the offline pass lost a voice.
        prior = request.get("short", {}).get(str(i))
        if prior and len(voices) < 2:
            if choose is None:
                choose = language_selector(rows, request["languages"])
            lang = choose(i)
            labels = offline_labels(aligners, lang, text, audio[start*16:end*16],
                                    0, end-start, prior) if lang else None
            if labels and len({v for _, v in labels if v}) > 1:
                live.append(i)
                results.append([[start+ms, v] for ms, v in labels])
                continue
            if labels is None:
                fallback.append(i)
        # Word timing can only change the choice when there are competing voices.
        if len(voices) < 2:
            speaker = int(voices[0]+1) if len(voices) and mask.sum() >= 4 else 0
            results.append([[start, speaker]])
            continue
        voice = single_voice(np.trim_zeros(ids[start//80:(end+79)//80]).tolist())
        if voice:
            results.append([[start, voice]])
            continue
        if choose is None:
            choose = language_selector(rows, request["languages"])
        lang = choose(i)
        # Without word alignment, keep an existing live split in the archive.
        labels = offline_labels(aligners, lang, text, audio, start, end, ids) if lang else None
        if labels is None:
            fallback.append(i)
            labels = [[start, dominant(ids, start, end)]]
        results.append(labels)
    return {"language":list(aligners), "turns":results, "fallback":fallback,
            "vectors":vectors, "live":live,
            "frames":ids.tolist() if request.get("frames") else []}


if __name__ == "__main__":
    stage = "inference"
    if "--turns" in sys.argv:
        turns()
    elif "--full" in sys.argv:
        with contextlib.redirect_stdout(sys.stderr):
            reply = offline()
        print(json.dumps(reply), flush=True)
    else:
        live()
