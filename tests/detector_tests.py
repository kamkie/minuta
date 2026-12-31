"""Synthetic, stock-Python detector tests. No models or recordings required."""
import io
import json
from pathlib import Path
import sys
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import detectors as d


def span(**changes):
    return dict(dict(id="s", meeting="m", split="tune", kind="synthetic", channel="system",
                     speaker="a", start_ms=100, end_ms=600, language="en"), **changes)


def fake_reply():
    return json.dumps(dict(scores=[0.6, 0.3, 0.1] + [0.] * 12,
                           cpu_ms=100, peak_bytes=512, inference_ms=12))


LABELS = ["uk", "en", "pl"] + [k for k in d.COHERE if k not in d.PAIR]


class DetectorTests(unittest.TestCase):
    def test_common_input_and_skips(self):
        audio = bytes(range(64)) * 250
        spans = [span(), span(end_ms=599), span(language="silence"), span(tags=["muted"]),
                 span(private_dictation=True), span(command=True), span(id="zero")]
        with patch.object(d.replay, "pcm16", side_effect=[audio, bytes(16000)]) as read:
            batch = list(d.jobs(spans, False))
        self.assertEqual(read.call_count, 2)
        self.assertEqual(batch[0][1], audio)
        self.assertEqual([r["status"] for r, _ in batch[1:]],
                         ["short", "silence", "excluded", "excluded", "excluded", "silence"])

    def test_sliding_is_causal_and_ends_on_exact_last_sample(self):
        audio = bytes(range(256)) * 313
        with patch.object(d.replay, "pcm16", return_value=audio):
            batch = list(d.jobs([span(end_ms=2601)], True))
        self.assertEqual([r["end_ms"] for r, _ in batch], [600, 1100, 1600, 2100, 2600, 2601])
        self.assertEqual(batch[0][1], audio[:16000])
        self.assertEqual(batch[-1][1], audio[501 * 32:2501 * 32])
        self.assertEqual(sum(r["final"] for r, _ in batch), 1)

    def test_distributions_and_meeting_clock(self):
        row = dict(id="s", end_ms=600, final=True)
        with patch.object(d.load, "now", side_effect=[1, 21.1]), \
                patch.object(d.replay, "worker_read", return_value=fake_reply()):
            d.observe(True, dict(labels=LABELS), [(row, b"x")])
        self.assertEqual((row["full"], row["cohere"], row["pair"]), ("uk", "en", "en"))
        self.assertAlmostEqual(row["outside_pl_en"], 0.6)
        self.assertEqual(row["ready_ms"], 621)
        self.assertEqual(list(d.predictions([row], "pair"))[0]["detected_ms"], 621)
        self.assertEqual(d.replay.score([span()], list(d.predictions([row], "pair")))
                         ["tune/synthetic"]["all"]["correct"], 1)
        for scores in ([0.1], [float("nan"), 1], [0.2, 0.2], [-1, 2]):
            with self.assertRaises(ValueError):
                d.distribution(d.PAIR, scores)

    def test_stale_and_failure_do_not_advance(self):
        row = dict(id="s", end_ms=600, final=True)
        with patch.object(d.load, "now", side_effect=[1, 502]), \
                patch.object(d.replay, "worker_read", return_value=fake_reply()):
            d.observe(True, dict(labels=LABELS), [(row, b"x")])
        self.assertEqual(row["status"], "stale")
        self.assertEqual(row["scores"], json.loads(fake_reply())["scores"])
        self.assertEqual(row["pair"], "en")
        self.assertIsNone(next(d.predictions([row], "pair"))["language"])
        self.assertNotIn("detected_ms", next(d.predictions([row], "pair")))
        rows = [dict(end_ms=100), dict(end_ms=200)]
        with patch.object(d.replay, "worker_read", side_effect=RuntimeError) as infer:
            d.observe(True, {}, [(r, b"x") for r in rows])
        self.assertEqual(infer.call_count, 1)
        self.assertEqual([r["status"] for r in rows], ["failed", "unavailable"])

    def test_offline_completes_backlog_but_paced_replay_skips_expired_work(self):
        rows = [dict(end_ms=1000), dict(end_ms=1000)]
        with patch.object(d.load, "now", side_effect=[0, 501, 501, 510]), \
                patch.object(d.replay, "worker_read", return_value=fake_reply()):
            d.observe(True, dict(labels=LABELS), [(r, b"x") for r in rows])
        self.assertTrue(all(r["status"] == "stale" and r["scores"] for r in rows))
        expired = dict(end_ms=1000)
        with patch.object(d.load, "now", return_value=1501), patch.object(d.replay, "worker_read") as call:
            d.observe(True, dict(labels=LABELS), [(expired, b"x")], 0)
        call.assert_not_called()
        self.assertEqual(expired, dict(end_ms=1000, status="stale"))

    def test_nonblocking_capacity(self):
        # Release inference only after submission of the third job.
        release = threading.Event()
        rows = [dict(end_ms=100) for _ in range(3)]

        def batch():
            for row in rows:
                yield row, b"x"
            release.set()

        with patch.object(d.load, "now", return_value=100), \
                patch.object(d.replay, "worker_read", side_effect=lambda *_: release.wait(5) and fake_reply()):
            d.observe(True, dict(labels=LABELS), batch(), 0)
        self.assertEqual([r["status"] for r in rows], ["ok", "ok", "dropped"])

    def test_unavailable_startup_and_off_have_no_transcript(self):
        args = SimpleNamespace(backend="off", home=Path("."), assets=Path("."), threads=2,
                               tiny_dll_sha256="", fixture=None, split="tune", sliding=False, load=False)
        with patch.object(d.replay, "load_fixture", return_value=[span(text="sensitive"), span(split="eval")]), \
                patch.object(d.replay, "fixture_sha256", return_value="digest"), \
                patch.object(d.replay, "pcm16", return_value=b"x" * 16000), \
                patch.object(d.load, "process", side_effect=FileNotFoundError) as launch:
            result = d.run(args)
            launch.assert_not_called()
            self.assertEqual(result["summary"]["status"], {"disabled": 1})
            self.assertNotIn("sensitive", json.dumps(result))
            args.backend = "tiny"
            result = d.run(args)
        self.assertEqual(result["summary"]["status"], {"unavailable": 1})
        self.assertEqual(result["settings"]["failure"], "FileNotFoundError")

    def test_pacing_requires_both_window_and_final_work(self):
        rows = [dict(final=i < 10, status="ok") for i in range(100)]
        for i in range(10, 20):
            rows[i]["status"] = "dropped"
        rows.append(dict(final=True, status="silence"))
        self.assertTrue(d.workload(rows)["sufficient"])
        rows[20]["status"] = "stale"
        self.assertFalse(d.workload(rows)["sufficient"])
        for i in range(10, 21):
            rows[i]["status"] = "ok"
        rows[0]["status"] = "stale"
        self.assertTrue(d.workload(rows)["sufficient"])
        rows[1]["status"] = "dropped"
        stats = d.workload(rows)
        self.assertEqual(stats["finals"], dict(eligible=10, on_time=8, fraction=.8))
        self.assertEqual(stats["windows"]["fraction"], .98)
        self.assertFalse(stats["sufficient"])
        self.assertFalse(d.workload([])["sufficient"])

    def test_control_inputs_are_independent(self):
        spans = [span(end_ms=1125), span(start_ms=1125, end_ms=1150, id="t")]
        with patch.object(d.replay, "pcm24", side_effect=lambda s: s["id"].encode() * 48 *
                          (s["end_ms"] - s["start_ms"])):
            requests = d.load.caption_requests(spans)
            packets = d.load.system_packets(spans)
        self.assertEqual([(t, k, len(p)) for t, k, _, p in requests],
                         [(1100, "preview", 48000), (1125, "final", 49200), (1150, "final", 1200)])
        self.assertEqual(packets[-1], (1100, b"s" * 1200 + b"t" * 1200))
        worker = SimpleNamespace(stdin=io.BytesIO(), stdout=io.BytesIO(b'{"text":"private"}\n' * 3),
                                 kill=lambda: self.fail("unexpected timeout"))
        with patch.object(d.load, "now", return_value=1200):
            _, latency, digest = d.load.captions(worker, requests, 0)
        payload = worker.stdin.getvalue()
        self.assertEqual([payload[i] for i in (4, 48009, 97214)], [0, 1, 1])
        self.assertEqual(latency, {"preview": [100], "final": [75, 50]})
        self.assertEqual(len(digest), 64)

    def test_speaker_clock_covers_gaps_and_excluded_or_mic_only_intervals(self):
        spans = [span(channel="mic", start_ms=12, end_ms=97), span(start_ms=125, end_ms=175),
                 span(muted=True, start_ms=175, end_ms=201)]
        with patch.object(d.replay, "pcm24", return_value=b"x" * 2400) as read:
            packets = d.load.system_packets(spans)
        read.assert_called_once_with(spans[1])
        self.assertEqual([t for t, _ in packets], [0, 50, 100, 150, 200])
        self.assertEqual(b"".join(p for _, p in packets), bytes(6000) + b"x" * 2400 + bytes(3600))


if __name__ == "__main__":
    unittest.main()
