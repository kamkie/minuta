"""Offline contract and schedule tests. Run with python -I -B tests/mai_review.py."""
import base64
import contextlib
import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch
import wave

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mai_probe as probe


def span(i, **options):
    row = dict(id=f"s{i}", meeting="demo", channel="system", start_ms=9000 + i * 500,
               end_ms=9500 + i * 500, kind="synthetic", split="eval", origin_ms=9000,
               wav="demo.wav", track=1)
    return row | options


def response(generation="a", **fields):
    reply = dict(text="Tak sure", usage=dict(seconds=0.5, cost=0.000014),
                 words=[dict(word="Tak", start=0, end=0.25, speaker=0),
                        dict(word="sure", start=0.25, end=0.5, speaker=1)])
    return 200, generation, json.dumps(reply | fields).encode()


def decode(body):
    data = json.loads(body)["input_audio"]["data"]
    with wave.open(io.BytesIO(base64.b64decode(data, validate=True))) as wav:
        return wav.getparams()[:3], wav.readframes(wav.getnframes())


KEYS = {"MINUTA_OPENROUTER_PERSONAL": "p", "MINUTA_OPENROUTER_WORK": "w"}
PCM = b"\x01\x00" * 12000
REPLAY = Path(__file__).with_name("bilingual.py")
if "--replay" in sys.argv:
    index = sys.argv.index("--replay")
    REPLAY = Path(sys.argv[index + 1])
    del sys.argv[index:index + 2]


class Probe(unittest.TestCase):
    def setUp(self):
        self.first = {f"s{i}": dict(id=f"s{i}", text="old", speaker="Me" if i == 0 else "A")
                      for i in range(5)}
        self.session = probe.Session("personal", enabled=True, stopped=True)
        self.review = probe.Review(self.first, self.session)
        self.batch = [(span(i), PCM) for i in range(5)]

    def run_batch(self, send, n=5):
        probe.evaluate(self.review, self.batch[:n], send, KEYS)

    def test_wire_and_profile_isolation(self):
        for profile, key in [("personal", "p"), ("work", "w")]:
            session = probe.Session(profile, enabled=True, stopped=True)
            review = probe.Review(self.first, session)
            with patch.object(probe.http.client, "HTTPSConnection") as https:
                connection = https.return_value
                reply = connection.getresponse.return_value
                reply.status, reply.getheader.return_value, reply.read.return_value = response()
                review.submit(span(0), PCM, probe.post, KEYS)
                https.assert_called_once_with("openrouter.ai", timeout=65)
                method, route, body, headers = connection.request.call_args.args
                self.assertEqual((method, route), ("POST", "/api/v1/audio/transcriptions"))
                self.assertEqual(headers, {"Authorization": "Bearer " + key, "Content-Type": "application/json"})
                data = json.loads(body)
                self.assertEqual(data.pop("input_audio")["format"], "wav")
                self.assertEqual(data, {
                    "model": "microsoft/mai-transcribe-2.5", "response_format": "verbose_json",
                    "timestamp_granularities": ["word", "segment"],
                    "provider": {"options": {"azure": {"diarization": {"enabled": True}}}},
                })
                self.assertEqual(decode(body), ((1, 2, 24000), PCM))
                self.assertEqual(review.attempts[0]["generation"], "a")
                connection.close.assert_called_once()
        with self.assertRaises(ValueError):
            self.review.submit(span(0), PCM, Mock(), {"MINUTA_OPENROUTER_WORK": "w"})

    def test_cap_and_binding(self):
        self.assertLess(len(probe.request_body(bytes(8000 * 48))), 513000)
        for size in (0, 47, 8001 * 48):
            with self.assertRaises(ValueError):
                probe.request_body(bytes(size))
        with self.assertRaises(ValueError):
            self.review.submit(span(0), PCM[:-48], Mock(), KEYS)
        original = probe.preview(self.batch, "hash", "work")
        for changed in (probe.preview(self.batch, "hash", "personal"),
                        probe.preview(self.batch, "other", "work"),
                        probe.preview([(span(0), bytes(len(PCM)))] + self.batch[1:], "hash", "work")):
            self.assertNotEqual(changed["approval"], original["approval"])
        self.assertAlmostEqual(original["estimate_usd"], 2.5 * 0.1 / 3600)

    def test_off_private_reopen_resume_and_recording(self):
        send = Mock()
        for state in [probe.Session("personal", stopped=True),
                      probe.Session("personal", enabled=True),
                      probe.Session("personal", enabled=True, stopped=True, private=True)]:
            for stopped in (False, True):
                if state.enabled and not state.private and stopped:
                    continue
                state.revision += 1
                state.stopped = stopped
                probe.Review(self.first, state).submit(span(0), PCM, send, {})
        send.assert_not_called()
        self.session.cancelled = True
        self.run_batch(send)
        send.assert_not_called()

    def test_no_protected_pcm_or_aliases(self):
        rows = [span(0), span(1, tags=["private"]), span(2, muted=True), span(3),
                span(4, meeting="alias", origin_ms=10500)]
        self.first["s3"]["manual_edit"] = True
        markers = {s["id"]: bytes([i + 1, 0]) * 12000 for i, s in enumerate(rows)}
        batch = probe.plan(rows, self.first, [], None, lambda s: markers[s["id"]])
        send = Mock(return_value=response())
        probe.evaluate(self.review, batch, send, KEYS)
        send.assert_called_once()
        self.assertEqual(decode(send.call_args.args[1])[1], PCM)
        self.assertEqual(self.review.predictions()[3], self.first["s3"])
        for row in [span(0, kind="cropped"), span(0, kind="natural"), span(0, split="tune")]:
            with self.assertRaises(ValueError):
                probe.plan([row], self.first, [], None, Mock())
        self.assertFalse(probe.eligible([span(0), span(1, start_ms=9499, private=True)], self.first, []))

    def test_adjacent_words_and_request_local_speakers(self):
        self.run_batch(Mock(side_effect=[response(), response("b")]), 2)
        a, b = self.review.predictions()[:2]
        self.assertEqual(a["words"], [["Tak", 9000, 9250], ["sure", 9250, 9500]])
        self.assertEqual(b["words"][0], ["Tak", 9500, 9750])
        self.assertEqual(a["local_speakers"], [[1, 0], [1, 1]])
        self.assertEqual(b["local_speakers"], [[2, 0], [2, 1]])
        self.assertEqual((a["speaker"], b["speaker"]), ("Me", "A"))
        self.assertEqual(self.first["s0"]["text"], "old")
        self.review.changes.clear()
        self.assertEqual(self.review.predictions(), list(self.first.values()))

    def test_missing_speakers_and_incomplete_usage(self):
        self.run_batch(Mock(return_value=response(text="old", words=[dict(word="old", start=0, end=.5)],
                                                  usage={"seconds": 0.5})), 1)
        self.assertEqual(self.review.predictions()[0]["local_speakers"], [None])
        totals = self.review.totals([s for s, _ in self.batch])
        self.assertEqual((totals["accepted"], totals["corrections"]), (1, 0))
        self.assertEqual(totals["accounting"], "partial")
        self.assertIsNone(self.review.attempts[0]["usd"])

    def test_diagnostics_preserve_contract_evidence_without_echoed_credentials(self):
        secret = "synthetic-credential"
        words = [dict(word="Tak", start=0, end=.25, speaker="A"),
                 dict(word="sure", start=.25, end=.5)]
        error = dict(code=400, message="unknown option " + secret, metadata={"Authorization": "hidden"})
        send = Mock(side_effect=[response(duration=.51), response("b", words=[dict(words[0], end=.501)]),
                                 response("c", words=words), (200, "d", b"{"),
                                 (400, secret, json.dumps({"error": error}).encode())])
        probe.evaluate(self.review, self.batch, send, {"MINUTA_OPENROUTER_PERSONAL": secret})
        duration, cut, labels, malformed, rejected = self.review.attempts
        self.assertIn("duration", duration["reason"])
        self.assertEqual(duration["response"]["duration"], .51)
        self.assertIn("out-of-cut", cut["reason"])
        self.assertEqual(cut["response"]["words"][0]["end"], .501)
        self.assertEqual(labels["response"]["words"][0]["speaker"], "A")
        self.assertEqual(self.review.changes["s2"]["local_speakers"], [None, None])
        self.assertEqual(self.review.changes["s2"]["unrecognized_speakers"], [0])
        self.assertIn("JSON", malformed["reason"])
        self.assertEqual(rejected["response"]["error"], dict(code=400, message="unknown option [redacted]"))
        evidence = json.dumps(self.review.attempts, allow_nan=False)
        self.assertNotIn(secret, evidence)
        self.assertNotIn("Authorization", evidence)

    def test_provider_errors_redact_before_truncating_excerpts(self):
        secret = "synthetic-credential"
        reason = "unsupported parameter: diarization"
        prefix = reason.ljust(probe.EXCERPT_LIMIT - 10, ".")
        echoed = prefix + secret + "tail"
        metadata = dict(raw=echoed, provider_name="Azure", provider_code="Unsupported",
                        headers={"Authorization": secret}, internal="unrelated")
        error = dict(code=400, message="Provider returned error", metadata=metadata)
        keys = {"MINUTA_OPENROUTER_PERSONAL": secret}
        for i, body in enumerate((json.dumps({"error": error}).encode(), echoed.encode())):
            self.review.submit(span(i), PCM, Mock(return_value=(400, None, body)), keys)
        structured, plain = self.review.attempts
        details = structured["response"]["error"]["metadata"]
        self.assertEqual(details, dict(raw=prefix + "[redacted]", provider_name="Azure", provider_code="Unsupported"))
        self.assertEqual(plain["response_excerpt"], prefix + "[redacted]")
        self.assertEqual(plain["response_bytes"], len(echoed))
        evidence = json.dumps(self.review.attempts)
        for excluded in ("synthetic-", "Authorization", "unrelated"):
            self.assertNotIn(excluded, evidence)

    def test_unexpected_fields_and_nested_speakers_are_diagnostic_only(self):
        words = [dict(word="Tak", start=0, end=.25, speaker={"id": 1}),
                 dict(word="sure", start=.25, end=.5, speaker=["Guest"], speaker_id="Guest-1")]
        alternate = [dict(word="Tak", start_time=0, end_time=.25)]
        send = Mock(side_effect=[response(words=words), response("b", words=alternate),
                                 response("c", text={"hidden": 1}, words=[dict(word={}, start=0, end=.5)])])
        probe.evaluate(self.review, self.batch[:3], send, {"MINUTA_OPENROUTER_PERSONAL": "fake-key"})
        labels, timing, malformed = self.review.attempts
        saved = labels["response"]["words"]
        self.assertEqual([row["speaker"] for row in saved], [{"type": "object"}, {"type": "array"}])
        self.assertEqual(saved[1]["dropped_fields"], ["speaker_id"])
        self.assertNotIn("Guest", json.dumps(saved))
        self.assertEqual(self.review.changes["s0"]["unrecognized_speakers"], [0, 1])
        self.assertEqual(self.review.changes["s0"]["local_speakers"], [None, None])
        self.assertEqual(timing["response"]["words"][0]["dropped_fields"], ["start_time", "end_time"])
        self.assertEqual((timing["status"], malformed["status"]), ("invalid", "invalid"))

    def test_partial_timeout_and_rate_limit(self):
        send = Mock(side_effect=[response(), TimeoutError(), response("b", words=[]), (429, None, b"")])
        self.run_batch(send)
        self.assertEqual([e["status"] for e in self.review.attempts],
                         ["changed", "timeout", "invalid", "http-429"])
        self.assertEqual(self.review.predictions()[1:], list(self.first.values())[1:])
        totals = self.review.totals([s for s, _ in self.batch])
        self.assertEqual((totals["requests"], totals["known_paid"], totals["corrections"]), (4, 2, 1))
        self.assertEqual((totals["accounting"], totals["known_seconds"]), ("partial", 1))
        self.assertAlmostEqual(totals["known_usd"], 0.000028)
        self.assertEqual(totals["remaining"], ["s1", "s2", "s3", "s4"])
        self.review.submit(span(1), PCM, send, KEYS)
        self.assertEqual(send.call_count, 4)

    def test_cut_crossing_duplicate_and_partial_words(self):
        with self.assertRaises(ValueError):
            probe.reading(json.loads(response(duration=.25)[2]), span(0), 1)
        for words in ([dict(word="Tak sure", start=-0.1, end=0.5)],
                      [dict(word="Tak sure", start=0, end=0.501)],
                      [dict(word="Tak", start=0, end=0.2)],
                      [dict(word="Tak", start=0, end=0.2), dict(word="sure", start=0, end=0.2)],
                      [dict(word="Tak sure", start=True, end=0.5)]):
            with self.assertRaises(ValueError):
                probe.reading(json.loads(response(words=words)[2]), span(0), 1)
        self.run_batch(Mock(side_effect=[(200, None, b"{"), response("a"), response("a")]), 3)
        self.assertEqual([e["status"] for e in self.review.attempts], ["invalid", "changed", "duplicate"])
        self.assertEqual(self.review.totals([s for s, _ in self.batch])["known_paid"], 1)

    def test_prior_coverage_including_other_reviewers(self):
        for provider in ("astra", "mai", "repair"):
            prior = [dict(probe.interval(span(0)), provider=provider)]
            rows = [span(0), span(1, start_ms=9499), span(2, channel="mic", track=0, start_ms=9000),
                    span(3, meeting="other", wav="other.wav", start_ms=9000)]
            self.assertEqual(probe.eligible(rows, self.first, prior), rows[2:])
        send = Mock(return_value=response())
        self.run_batch(send, 1)
        self.run_batch(send, 1)
        send.assert_called_once()
        report = dict(fixture_sha256="hash", attempts=self.review.attempts)
        with self.assertRaises(ValueError):
            probe.prior_intervals(report, "different")
        previous = probe.prior_intervals(report, "hash")
        self.assertEqual(probe.eligible([span(0), span(1)], self.first, previous), [span(1)])

    def test_prior_blocks_aliases_even_after_timeout(self):
        source = span(0)
        alias = span(1, meeting="alias", origin_ms=9500)
        partial = span(2, meeting="partial", origin_ms=9750)
        other_track = span(3, meeting="other", origin_ms=10500, track=0)
        rows = [source, alias, partial]
        batch = probe.plan(rows, self.first, [], None, lambda _: PCM)
        self.assertEqual(batch, [(source, PCM)])
        send = Mock(side_effect=TimeoutError())
        probe.evaluate(self.review, batch, send, KEYS)
        prior = probe.prior_intervals(dict(fixture_sha256="hash", attempts=self.review.attempts), "hash")
        self.assertEqual(probe.eligible([alias, partial, source, other_track], self.first, prior), [other_track])
        with self.assertRaisesRegex(ValueError, "No eligible"):
            probe.plan(rows, self.first, prior, "s1", Mock())
        send.assert_called_once()

    def test_preview_fails_closed_on_missing_or_stale_controls(self):
        data = dict(version=1, fixture_sha256="hash", predictions=[])
        shared = dict(read_json=lambda _: data, predictions_by_id=lambda spans, rows: {})
        for digest in ("hash", "changed"):
            with self.assertRaises(ValueError):
                probe.control(shared, [span(0)], digest, "first")
        for s in (span(0, private=True), span(0, tags=["muted"]), span(0, kind="natural")):
            with self.assertRaises(ValueError):
                probe.plan([s], self.first, [], s["id"], Mock())
        self.first["s0"]["manual_edit"] = ""
        self.assertFalse(probe.eligible([span(0)], self.first, []))

    def test_cancel_after_upload_and_late_success(self):
        self.run_batch(Mock(side_effect=KeyboardInterrupt))
        self.assertEqual(self.review.attempts[0]["status"], "cancelled")
        self.assertEqual(self.review.totals([s for s, _ in self.batch])["accounting"], "partial")
        self.session.cancelled = False
        with patch.object(probe.time, "monotonic", side_effect=[0, 66, 66]):
            self.review.submit(span(1), PCM, Mock(return_value=response()), KEYS)
        self.assertEqual(self.review.attempts[1]["status"], "late")
        self.assertEqual(self.review.totals([s for s, _ in self.batch])["known_paid"], 1)
        self.assertFalse(self.review.changes)

    def test_slow_after_stop_response_and_duplicate_stop(self):
        def finish(key, body):
            self.session.stopped = True
            self.review.submit(span(0), PCM, finish, KEYS)
            return response()

        with patch.object(probe.time, "monotonic", side_effect=[0, 16, 16]):
            self.review.submit(span(0), PCM, finish, KEYS)
        self.assertEqual(len(self.review.attempts), 1)
        self.assertEqual(self.review.attempts[0]["elapsed_ms"], 16000)
        self.assertEqual(self.review.attempts[0]["status"], "changed")

    def test_stale_after_upload_still_counts_cost(self):
        for field, value in [("revision", 2), ("private", True), ("cancelled", True),
                             ("stopped", False), ("enabled", False), ("profile", "work")]:
            session = probe.Session("personal", enabled=True, stopped=True)
            review = probe.Review(self.first, session)

            def finish(key, body):
                setattr(session, field, value)
                return response()

            review.submit(span(0), PCM, finish, KEYS)
            self.assertEqual(review.attempts[0]["status"], "stale")
            self.assertFalse(review.changes)
            self.assertEqual(review.totals([s for s, _ in self.batch])["accounting"], "complete")
            self.assertEqual(review.totals([s for s, _ in self.batch])["known_paid"], 1)

    def test_only_blank_text_allows_missing_or_null_words(self):
        for text in ("", "  ", "Sure."):
            for fields in ({}, {"words": None}, {"words": {}}, {"words": ""}, {"words": False},
                           {"words": 0}, {"words": [None]}):
                with self.subTest(text=text, fields=fields):
                    review = probe.Review(self.first, self.session)
                    reply = json.dumps(dict(text=text, **fields)).encode()
                    review.submit(span(0), PCM, Mock(return_value=(200, "a", reply)), KEYS)
                    event = review.attempts[0]
                    expected = not text.strip() and fields.get("words") is None
                    self.assertEqual(event["status"], "empty" if expected else "invalid")
                    self.assertEqual("s0" in review.readings, expected)
                    self.assertFalse(review.changes)
                    if "words" not in fields:
                        self.assertNotIn("words", event["response"])
                    elif fields["words"] is None:
                        self.assertIsNone(event["response"]["words"])
                    else:
                        self.assertIsNotNone(event["response"]["words"])

    @unittest.skipUnless(REPLAY.is_file(), "paired scoring needs #114 bilingual.py")
    def test_raw_empty_readings_and_conservative_overlay(self):
        shared = probe.runpy.run_path(str(REPLAY))
        rows = [span(0, speaker="A", language="silence", text=""),
                span(1, speaker="A", language="en", text="Sure.", first_reply=True),
                span(2, speaker="A", language="mixed", text="Tak sure"),
                span(3, speaker="A", language="pl", text="Tak")]
        self.first["s1"]["text"] = "Sure."
        self.run_batch(Mock(side_effect=[(200, "a", b'{"text":"","usage":{"seconds":0.5,"cost":0.000014}}'),
                                         response("b", text="", words=None), response("c"),
                                         response("d", text="missing words", words=[])]), 4)
        self.assertEqual([e["status"] for e in self.review.attempts], ["empty", "empty", "changed", "invalid"])
        self.assertEqual(self.review.predictions()[:2], list(self.first.values())[:2])
        self.assertEqual(list(self.review.readings), ["s0", "s1", "s2"])
        self.assertEqual(self.review.readings["s0"]["words"], [])
        self.assertEqual(self.review.readings["s1"]["words"], [])
        self.assertEqual(self.review.attempts[0]["usd"], .000014)
        controls = {"first": self.first, "astra": self.first}
        comparison = probe.compare(shared, rows, controls, self.review)
        raw = comparison["raw_scores"]["mai"]["eval/synthetic"]
        overlay = comparison["scores"]["mai"]["eval/synthetic"]
        self.assertEqual(raw["language/silence"]["full"]["errors"], 0)
        self.assertEqual(overlay["language/silence"]["full"]["errors"], 1)
        dropped = raw["first_reply"]["full"]
        self.assertEqual((dropped["errors"], dropped["omissions"], dropped["exact"]), (1, 1, 0))
        self.assertEqual(overlay["first_reply"]["full"]["exact"], 1)
        for group, n in (("scores", 4), ("raw_scores", 3), ("accepted_scores", 1)):
            for arm in ("first", "astra", "mai"):
                self.assertEqual(comparison[group][arm]["eval/synthetic"]["all"]["full"]["rows"], n)

    @unittest.skipUnless(REPLAY.is_file(), "paired scoring needs #114 bilingual.py")
    def test_switch_window_requires_timing_in_every_arm(self):
        shared = probe.runpy.run_path(str(REPLAY))
        cut = span(0, end_ms=13000, speaker="A", language="en", switch_from="pl",
                   text="Sure", words=[["Sure", 9000, 9200]])
        reply = response(text="old", words=[dict(word="old", start=0, end=.2)])
        self.review.submit(cut, PCM * 8, Mock(return_value=reply), KEYS)
        controls = {"first": self.first, "astra": self.review.changes}
        result = probe.compare(shared, [cut], controls, self.review)
        for group in ("scores", "raw_scores", "accepted_scores"):
            arms = {name: score["eval/synthetic"]["all"] for name, score in result[group].items()}
            for arm in arms.values():
                self.assertEqual(arm["full"]["errors"], 1)
            self.assertEqual(arms["first"]["first_3s"]["scored"], 0)
            if "common_support" in shared:
                self.assertEqual(result["word_support"], "common")
                for metric in ("first_3s", "first_3s_target"):
                    for arm in arms.values():
                        self.assertEqual(arm[metric]["scored"], 0)
                        self.assertIsNone(arm[metric]["wer"])
                    self.assertEqual(arms["mai"][metric]["excluded"], 1)
            else:
                self.assertEqual(result["word_support"], "independent")
                self.assertEqual(arms["mai"]["first_3s"]["scored"], 1)

    def test_recover_pending_and_finished_attempts_after_interruption(self):
        journal = io.StringIO()
        journal.fileno = lambda: 10
        prior = [probe.interval(span(4))]
        self.review.journal = journal
        path = Path("result.json.attempts.jsonl")

        def interrupted(key, body):
            self.assertEqual(json.loads(journal.getvalue().splitlines()[-1])["status"], "pending")
            self.assertEqual(sync.call_count, 4)
            raise KeyboardInterrupt

        with patch.object(probe.os, "fsync") as sync:
            probe.append_record(journal, dict(format="mai-attempts-v1", fixture_sha256="hash", prior=prior))
            self.run_batch(Mock(return_value=response()), 1)
            self.review.submit(span(1), PCM, interrupted, KEYS)
            self.assertEqual(sync.call_count, 5)
        lines = journal.getvalue().splitlines(keepends=True)
        interrupted_write = "".join(lines[:-1]) + lines[-1][:15]
        with patch.object(Path, "open", side_effect=lambda **kw: io.StringIO(interrupted_write)):
            recovered = probe.read_prior(path, "hash")
            with self.assertRaisesRegex(ValueError, "Mismatched"):
                probe.read_prior(path, "other")
        self.assertEqual(recovered[0], prior[0])
        self.assertEqual((recovered[1]["generation"], recovered[1]["usd"]), ("a", .000014))
        self.assertEqual(recovered[2]["status"], "pending")
        self.assertEqual(probe.eligible([s for s, _ in self.batch], self.first, recovered), [span(2), span(3)])

    @unittest.skipUnless(REPLAY.is_file(), "paired scoring needs #114 bilingual.py")
    def test_paired_cli_with_real_scorer(self):
        # A stereo recording with one eligible half-second on track 1.
        audio = io.BytesIO()
        with wave.open(audio, "wb") as wav:
            wav.setparams((2, 2, 24000, 0, "NONE", ""))
            wav.writeframes(b"\x03\x00\x01\x00" * 12000 + b"\x04\x00\x02\x00" * 12000)
        original_open = wave.open

        def open_audio(path, mode="rb"):
            return original_open(io.BytesIO(audio.getvalue()) if isinstance(path, str) else path, mode)

        fixture = Path("fixture.json")
        rows = [span(0, language="mixed", speaker="A", text="Tak sure"),
                span(1, language="en", speaker="B", text="old", tags=["muted"])]
        files = {fixture: dict(version=1, spans=rows)}
        args = ["mai_probe.py", str(fixture), "auto", "--profile", "work",
                "--astra", "astra", "--replay", str(REPLAY)]
        shared = probe.runpy.run_path(str(REPLAY))
        with (patch.object(wave, "open", side_effect=open_audio),
              patch.object(Path, "read_text", lambda path, **kw: json.dumps(files[path])),
              patch.object(probe, "post", return_value=response()) as send,
              patch.dict(probe.os.environ, KEYS, clear=True), patch.object(sys, "argv", args)):
            digest = shared["fixture_sha256"](shared["load_fixture"](fixture))
            for name, text in [("auto", "old"), ("astra", "Tak")]:
                files[Path(name)] = dict(version=1, fixture_sha256=digest,
                                         predictions=[dict(id="s0", text=text), self.first["s1"]])
            with contextlib.redirect_stdout(io.StringIO()) as out:
                probe.main()
            send.assert_not_called()
            details = json.loads(out.getvalue())
            self.assertEqual(details["seconds"], 0.5)
            args.extend(["--upload-after-stop", details["approval"], "--output", "result.json"])
            output, journal = io.StringIO(), io.StringIO()
            journal.fileno = lambda: 10
            streams = [contextlib.nullcontext(output), contextlib.nullcontext(journal)]
            with patch.object(Path, "open", side_effect=streams) as new, patch.object(probe.os, "fsync"):
                probe.main()
                self.assertEqual(new.call_count, 2)
                self.assertTrue(all(call.args == ("x",) for call in new.call_args_list))
            send.assert_called_once()
            self.assertEqual(decode(send.call_args.args[1])[1], PCM)
            result = json.loads(output.getvalue())
            self.assertEqual(result["fixture_sha256"], digest)
            self.assertEqual(result["predictions"][1], self.first["s1"])
            self.assertEqual(result["totals"]["remaining"], [])
            self.assertEqual([score["eval/synthetic"]["all"]["full"]["errors"]
                              for score in result["scores"].values()], [2, 1, 0])
            self.assertEqual(shared["score"](shared["load_fixture"](fixture), result["predictions"])
                             ["eval/synthetic"]["all"]["full"]["errors"], 0)

            # Both an unencodable provider string and a failure after the
            # last paid request must leave durable, parseable evidence.
            send.return_value = response(text="\ud800", words=[dict(word="\ud800", start=0, end=.5)])
            for fail in (False, True):
                output, journal = io.StringIO(), io.StringIO()
                journal.fileno = lambda: 10
                streams = [contextlib.nullcontext(output), contextlib.nullcontext(journal)]
                with patch.object(Path, "open", side_effect=streams), patch.object(probe.os, "fsync"):
                    if fail:
                        with patch.object(probe, "compare", side_effect=RuntimeError("scoring failed")):
                            with self.assertRaisesRegex(RuntimeError, "scoring failed"):
                                probe.main()
                    else:
                        probe.main()
                        saved = json.loads(output.getvalue().encode("utf-8"))
                        self.assertEqual(saved["attempts"][0]["generation"], "a")
                with patch.object(Path, "open", return_value=io.StringIO(journal.getvalue())):
                    prior = probe.read_prior(Path("result.json.attempts.jsonl"), digest)
                self.assertEqual((prior[0]["generation"], prior[0]["usd"]), ("a", .000014))


if __name__ == "__main__":
    unittest.main()
