"""Minuta's local speaker worker. Input: timestamp + 50 ms of mono 24 kHz PCM16."""
import json
import struct
import sys

# Report a fixed stage rather than sending exception text from local libraries.
stage = "imports"
sys.excepthook = lambda *_: print(stage, flush=True)

import numpy as np
import onnxruntime as ort
import sherpa_onnx

stage = "models"
options = ort.SessionOptions()
options.intra_op_num_threads = 2
options.inter_op_num_threads = 1
segment = ort.InferenceSession("model.onnx", options, providers=["CPUExecutionProvider"])
extractor = sherpa_onnx.SpeakerEmbeddingExtractor(
    sherpa_onnx.SpeakerEmbeddingExtractorConfig(model="embedding.onnx", num_threads=2)
)
centers = []
full_track = "--full" in sys.argv
embeddings = []
windows = []


def identify(samples):
    # The pyannote output slots are local to one window. Compare clean speech
    # with a running centroid for each voice across windows in this recording.
    if len(samples) < 12000:
        return 0
    stream = extractor.create_stream()
    stream.accept_waveform(16000, samples)
    stream.input_finished()
    if not extractor.is_ready(stream):
        return 0
    vector = np.array(extractor.compute(stream))
    norm = np.linalg.norm(vector)
    if not np.isfinite(norm) or norm < 1e-8:
        return 0
    vector /= norm
    if full_track:
        embeddings.append(vector)
        return len(embeddings)
    if centers:
        scores = np.dot(centers, vector)
        best = int(scores.argmax())
        # With one voice there is no runner-up for the margin test. Require
        # stronger evidence before blending a possible second voice into it.
        threshold = 0.55 if len(centers) == 1 else 0.44
        if scores[best] >= threshold:
            if len(scores) > 1 and scores[best] - np.partition(scores, -2)[-2] < 0.06:
                return 0
            mean = centers[best] * 0.8 + vector * 0.2
            centers[best] = mean / np.linalg.norm(mean)
            return best + 1
    if len(samples) < 20000 or len(centers) >= 64:
        return 0
    centers.append(vector)
    return len(centers)


def analyze(audio, base, start, end):
    # Segmentation 3.0 has a 991-sample receptive field and 270-sample hop.
    # Class 0 is silence, 1..3 are single voices, 4..6 are overlaps.
    padded = np.pad(audio, (0, 160000 - len(audio)))
    classes = segment.run(None, {"x": padded[None, None, :]})[0][0].argmax(axis=1)
    edges = np.clip(np.arange(len(classes) + 1) * 270 + 360, 0, len(audio))
    left = base + edges[:-1] // 16
    right = base + edges[1:] // 16
    use = (right > start) & (left < end) & (right > left)
    ids = np.zeros(len(classes), dtype=int)
    for slot in (1, 2, 3):
        # A slot can be reused after a pause. Embedding the whole window
        # would mix the preceding voice into the next speaker's first turn.
        frames = np.flatnonzero((classes == slot) & (right > left))
        for group in np.split(frames, np.flatnonzero(np.diff(frames) > 36) + 1):
            if not use[group].any():
                continue
            clean = np.concatenate([audio[edges[i]:edges[i+1]] for i in group])
            ids[group] = identify(clean)
    spans = []
    for frame in np.flatnonzero(use & (classes != 0)):
        a, b = max(start, int(left[frame])), min(end, int(right[frame]))
        voice = int(ids[frame])
        if spans and spans[-1][1] == a and spans[-1][2] == voice:
            spans[-1][1] = b
        else:
            spans.append([a, b, voice])
    if full_track:
        windows.append((end, spans))
    else:
        print(json.dumps([end, spans]), flush=True)


def recluster():
    # Seed with distinct embeddings, then refine using both earlier and
    # later speech. A weak or ambiguous match stays unattributed.
    labels = [0]
    if embeddings:
        matrix = np.stack(embeddings)
        seeds = [matrix[0]]
        for vector in matrix[1:]:
            if len(seeds) < 64 and np.max(np.dot(seeds, vector)) < 0.44:
                seeds.append(vector)
        means = np.stack(seeds)
        for _ in range(8):
            scores = matrix @ means.T
            best = scores.argmax(axis=1)
            updated = means.copy()
            for i in range(len(means)):
                cluster = matrix[best == i]
                if cluster.size:
                    center = cluster.sum(axis=0)
                    updated[i] = center / max(np.linalg.norm(center), 1e-8)
            if np.allclose(updated, means):
                break
            means = updated
        for scores in matrix @ means.T:
            i = int(scores.argmax())
            ambiguous = len(scores) > 1 and scores[i] - np.partition(scores, -2)[-2] < 0.08
            labels.append(0 if ambiguous or scores[i] < 0.44 else i + 1)
    for end, spans in windows:
        print(json.dumps([end, [[a, b, labels[v]] for a, b, v in spans]]), flush=True)


def run():
    # Keep one second of right context. Only emit the newly settled part.
    print("ready", flush=True)
    audio = np.empty(0, dtype=np.float32)
    cursor = end = 0
    while packet := sys.stdin.buffer.read(2408):
        ms, = struct.unpack_from("<Q", packet)
        if ms != end:
            if end > cursor:
                analyze(audio, end - len(audio) // 16, cursor, end)
            audio = audio[:0]
            if ms == 2**64 - 1:  # Pause or disabled computer audio.
                cursor = end = 0
                continue
            cursor = ms
        pcm = np.frombuffer(packet, dtype="<i2", offset=8).astype(np.float32).reshape(-1, 3)
        samples = (2 * pcm[:, ::2] + pcm[:, 1:2]) / (3 * 32768)
        audio = np.concatenate((audio[-159200:], samples.ravel()))
        end = ms + 50
        if end - cursor >= (9000 if full_track else 3000):
            analyze(audio, end - len(audio) // 16, cursor, end - 1000)
            cursor = end - 1000
    if end > cursor:
        analyze(audio, end - len(audio) // 16, cursor, end)


if __name__ == "__main__":
    stage = "inference"
    run()
    if full_track:
        recluster()
