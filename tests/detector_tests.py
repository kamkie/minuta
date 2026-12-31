"""Synthetic, stock-Python detector tests. No models or recordings required."""
import io
import json
import subprocess
from pathlib import Path
import sys
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import detectors as d
import detector_pacing as pacing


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

    def test_expired_offline_inference_does_not_delay_later_windows(self):
        for duration, expected in ((450, 10), (300, 16)):
            rows = [dict(end_ms=500 * i) for i in range(1, 21)]
            times = [0, 1900] + [0, duration] * 19
            with patch.object(d.load, "now", side_effect=times), \
                    patch.object(d.replay, "worker_read", return_value=fake_reply()):
                d.observe(True, dict(labels=LABELS), [(r, b"x") for r in rows])
            self.assertTrue(all(r["scores"] for r in rows))
            self.assertEqual([r.get("ready_ms") for r in rows[:3]], [2400, None, None])
            self.assertEqual(sum(r["status"] == "ok" for r in rows), expected)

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

    def test_pacing_order_brackets_each_direction_and_omits_warmup(self):
        order = list(pacing.schedule())
        self.assertEqual(order[0], ("warmup", "off"))
        self.assertEqual([i for i, (_, v) in enumerate(order) if v == "off"], [0, 1, 6, 7, 12])
        self.assertEqual([v for _, v in order[2:6]], list(pacing.VARIANTS))
        self.assertEqual([v for _, v in order[8:12]], list(reversed(pacing.VARIANTS)))

    def test_noise_and_workload_screens(self):
        def result(delay, ok=230, digest="same"):
            rows = [dict(final=i < 34, status="ok" if i < ok else "dropped") for i in range(230)]
            control = dict(cohere="cpu", cohere_threads=4, speaker_threads=8, packets=100,
                           captions_sha256=digest, speakers_sha256="same", stop_ms=30,
                           latency_ms=dict(preview=[delay] * 91, final=[delay] * 34))
            return dict(settings=dict(split="tune", harness_sha256={}, threads=2, max_age_ms=500),
                        fixture_sha256="f", controls=[control],
                        summary=dict(status={}, workload=d.workload(rows)))

        before = result(100)
        for observed, after, expected in ((200, 149, "pass"), (200, 150, "inconclusive"),
                                          (201, 102, "inconclusive"), (203, 102, "fail")):
            trial = pacing.compare(result(observed), before, result(after))
            self.assertEqual(trial["preview"]["outcome"], expected)
            self.assertEqual(trial["outcome"], expected)
        self.assertEqual(pacing.compare(result(100, 1), before, before)["outcome"],
                         "insufficient detector work")
        self.assertEqual(pacing.compare(result(100), before, result(100, digest="other"))["outcome"],
                         "output mismatch")
        failed = result(100)
        failed["settings"]["failure"] = "RuntimeError"
        self.assertEqual(pacing.compare(failed, before, before)["outcome"], "detector failed")

    def test_pacing_recovers_only_a_reported_detector_failure(self):
        failure = subprocess.CalledProcessError(1, ["python"])
        output = Path("unused")
        case = dict(settings=dict(failure="RuntimeError"), controls=[{}])
        for index, exists, doc, recover in ((4, True, case, True), (4, False, case, False),
                                            (4, True, dict(settings={}), False), (1, True, case, False)):
            with patch.object(d.replay, "load_fixture", return_value=[span()]), \
                    patch.object(Path, "mkdir"), patch.object(Path, "is_file", return_value=exists), \
                    patch.object(d.replay, "read_json", return_value=doc), \
                    patch.object(d.replay, "write_json") as save, patch("builtins.print"), \
                    patch.object(pacing, "compare", return_value={}), \
                    patch.object(subprocess, "CREATE_NO_WINDOW", 0, create=True), \
                    patch.object(subprocess, "run", side_effect=[None]*index + [failure] + [None]*12) as launch:
                if recover:
                    report = pacing.run(None, output, None, None, "tune")
                    self.assertEqual(launch.call_count, 13)
                    self.assertEqual(set(report["reverse"]), set(pacing.VARIANTS))
                    save.assert_called_once_with(output / "summary.json", report)
                else:
                    with self.assertRaises(subprocess.CalledProcessError):
                        pacing.run(None, output, None, None, "tune")
                    self.assertEqual(launch.call_count, index + 1)
                    save.assert_not_called()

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
