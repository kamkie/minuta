"""Opt-in MAI after-Stop experiment for #114 synthetic fixtures. See docs/MAI_PROBE.md."""
import argparse
import base64
from dataclasses import dataclass
import hashlib
import http.client
import io
import json
import math
import os
from pathlib import Path
import runpy
import time
import wave

MODEL = "microsoft/mai-transcribe-2.5"
HOST = "openrouter.ai"
ROUTE = "/api/v1/audio/transcriptions"
TIMEOUT = 65  # seconds, allowing for the documented 60 s upstream timeout
EXCERPT_LIMIT = 1024
PROFILES = {"personal": "MINUTA_OPENROUTER_PERSONAL", "work": "MINUTA_OPENROUTER_WORK"}


def request_body(pcm):
    if not 0 < len(pcm) <= 8000 * 48 or len(pcm) % 48:
        raise ValueError("Expected 1–8000 ms of 24 kHz mono PCM16")
    data = io.BytesIO()
    with wave.open(data, "wb") as wav:
        wav.setparams((1, 2, 24000, 0, "NONE", ""))
        wav.writeframes(pcm)
    return json.dumps({
        "model": MODEL,
        "input_audio": {"format": "wav", "data": base64.b64encode(data.getvalue()).decode()},
        "response_format": "verbose_json",
        "timestamp_granularities": ["word", "segment"],
        "provider": {"options": {"azure": {"diarization": {"enabled": True}}}},
    }).encode()


def post(key, body):
    connection = http.client.HTTPSConnection(HOST, timeout=TIMEOUT)
    try:
        connection.request("POST", ROUTE, body, {
            "Content-Type": "application/json", "Authorization": "Bearer " + key,
        })
        response = connection.getresponse()
        return response.status, response.getheader("X-Generation-Id"), response.read(2_000_000)
    finally:
        connection.close()


def number(value):
    return type(value) in (float, int) and 0 <= value < math.inf


def decode_reply(raw, key, event):
    """Keep the contract fields, without copying headers or arbitrary provider metadata."""
    def excerpt(text):
        return text.replace(key, "[redacted]")[:EXCERPT_LIMIT]

    try:
        reply = json.loads(raw)
    except (ValueError, RecursionError):
        event["reason"] = "invalid JSON response"
        event["response_bytes"] = len(raw)
        event["response_excerpt"] = excerpt(raw.decode("utf-8", errors="replace"))
        return None
    if not isinstance(reply, dict):
        event["reason"] = "expected a JSON object"
        return None

    def fields(row, names, handled=(), *, metadata=False):
        if not isinstance(row, dict):
            return {}
        result = {}
        for name in names:
            if name in row:
                value = row[name]
                if isinstance(value, str):
                    value = excerpt(value) if metadata else value.replace(key, "[redacted]")
                elif isinstance(value, float) and not math.isfinite(value):
                    value = str(value)
                elif isinstance(value, (list, dict)):
                    # Preserve a non-scalar type so malformed words cannot be
                    # mistaken for ordinary text or absent speaker labels.
                    value = {"type": "object" if isinstance(value, dict) else "array"}
                result[name] = value
        if not metadata:
            dropped = [excerpt(name) for name in row if name not in names and name not in handled
                       and name.lower() not in ("headers", "authorization", "request_headers", "metadata")]
            if dropped:
                result["dropped_fields"] = dropped
        return result

    data = fields(reply, ("duration", "text", "language"), ("words", "segments", "error", "usage"))
    for name in ("words", "segments"):
        if isinstance(reply.get(name), list):
            data[name] = [fields(row, ("word", "text", "start", "end", "speaker", "speaker_label"))
                          for row in reply[name]]
        elif name in reply:
            value = reply[name]
            data[name] = None if value is None else {"type": type(value).__name__}
    if "error" in reply or event["http"] != 200:
        error = reply.get("error", reply)
        data["error"] = fields({"message": error} if isinstance(error, str) else error, ("code", "message"))
        if isinstance(error, dict):
            details = fields(error.get("metadata"), ("raw", "provider_name", "provider_code"), metadata=True)
            if details:
                data["error"]["metadata"] = details
    data["usage"] = fields(reply.get("usage"), ("seconds", "cost"))
    event["response"] = data
    return data


def reading(reply, span, attempt):
    """Use one clock per request. Never promote a provider index to a meeting identity."""
    text = reply.get("text")
    rows = reply.get("words")
    if isinstance(text, str) and not text.strip() and rows is None:
        rows = []
    if not isinstance(text, str) or not isinstance(rows, list):
        raise ValueError("expected text and word array")
    start = span["start_ms"]
    if "duration" in reply:
        duration = reply["duration"]
        if not number(duration) or round(duration * 1000) != span["end_ms"] - start:
            raise ValueError("duration differs from uploaded span")
    words, speakers, unrecognized = [], [], []
    for i, row in enumerate(rows):
        word, a, b = row.get("word"), row.get("start"), row.get("end")
        if not isinstance(word, str) or not word.strip() or not number(a) or not number(b):
            raise ValueError(f"word {i} has invalid text or timestamps")
        left, right = start + round(a * 1000), start + round(b * 1000)
        if not start <= left < right <= span["end_ms"]:
            raise ValueError(f"word {i} has empty or out-of-cut range")
        if words and left < words[-1][2]:
            raise ValueError(f"word {i} overlaps or precedes previous word")
        speaker = row.get("speaker")
        if type(speaker) is not int or speaker < 0:
            if speaker is not None or row.get("speaker_label") is not None:
                unrecognized.append(i)
            speaker = None
        words.append([word, left, right])
        speakers.append([attempt, speaker] if speaker is not None else None)
    if text.split() != " ".join(w[0] for w in words).split():
        raise ValueError("word text differs from transcript")
    return dict(id=span["id"], text=text, words=words, local_speakers=speakers,
                unrecognized_speakers=unrecognized)


def interval(span):
    return {k: span[k] for k in ("meeting", "channel", "start_ms", "end_ms")}


def overlaps(a, b):
    return (a["meeting"] == b["meeting"] and a["channel"] == b["channel"]
            and a["start_ms"] < b["end_ms"] and b["start_ms"] < a["end_ms"])


def excluded(span, control):
    flags = {"private", "muted", "manual_edit"}
    return (span["kind"] != "synthetic"
            or any(row.get(k) for row in (span, control) for k in flags)
            or any(row.get("manual_edit") == "" for row in (span, control))
            or not flags.isdisjoint(span.get("tags", [])))


def eligible(spans, controls, prior):
    """Reject the entire window on an intersection, including aliases of protected PCM."""
    # Resolve prior intervals before selection. Even a skipped span can have
    # aliases on another meeting clock that point at the same PCM.
    protected = [s for s in spans if excluded(s, controls[s["id"]])
                 or any(overlaps(s, p) for p in prior)]

    def source(s):
        return dict(meeting=s["wav"], channel=s["track"],
                    start_ms=s["start_ms"] - s["origin_ms"], end_ms=s["end_ms"] - s["origin_ms"])

    selected = []
    for span in spans:
        if any(overlaps(span, p) or overlaps(source(span), source(p)) for p in protected):
            continue
        if any(overlaps(span, s) or overlaps(source(span), source(s)) for s in selected):
            continue
        selected.append(span)
    return selected


@dataclass
class Session:
    profile: str
    enabled: bool = False
    private: bool = False
    stopped: bool = False
    cancelled: bool = False
    revision: int = 0

    def allowed(self):
        return self.enabled and not self.private and self.stopped and not self.cancelled


class Review:
    """A disposable overlay. Controls, confirmed identities and the first pass stay intact."""
    def __init__(self, first, session, prior=(), journal=None):
        self.first = first
        self.session = session
        self.journal = journal
        self.prior = list(prior)
        self.attempts = []
        self.readings = {}
        self.changes = {}

    def predictions(self):
        return [self.changes.get(k, v) for k, v in self.first.items()]

    def submit(self, span, pcm, send, keys):
        session = self.session
        if not session.allowed() or not eligible([span], self.first, self.prior + self.attempts):
            return
        profile, revision = session.profile, session.revision
        key = keys.get(PROFILES[profile])
        if not key:
            raise ValueError("Missing selected OpenRouter profile key")
        if len(pcm) != (span["end_ms"] - span["start_ms"]) * 48:
            raise ValueError("Audio length mismatch")
        body = request_body(pcm)
        event = dict(interval(span), id=span["id"], provider="mai", status="pending",
                     seconds=None, usd=None, attempt=len(self.attempts) + 1)
        self.attempts.append(event)
        if self.journal is not None:
            append_record(self.journal, event)
        started = time.monotonic()
        try:
            status, generation, raw = send(key, body)
            if generation:
                generation = generation.replace(key, "[redacted]")
            event.update(http=status, generation=generation)
            reply = decode_reply(raw, key, event)
            if status != 200:
                event["status"] = f"http-{status}"
                return
            if reply is None:
                event["status"] = "invalid"
                return
            if generation and any(e.get("generation") == generation for e in self.attempts[:-1]):
                event["status"] = "duplicate"
                return
            usage = reply["usage"]
            for name, field in (("cost", "usd"), ("seconds", "seconds")):
                if number(usage.get(name)):
                    event[field] = usage[name]
            if not session.allowed() or (profile, revision) != (session.profile, session.revision):
                event["status"] = "stale"
                return
            if time.monotonic() - started > TIMEOUT:
                event["status"] = "late"
                return
            if "error" in reply:
                event.update(status="invalid", reason="provider error")
                return
            try:
                result = reading(reply, span, event["attempt"])
            except ValueError as error:
                event.update(status="invalid", reason=str(error))
                return
            self.readings[span["id"]] = result
            if not result["words"]:
                # Count a dropped reply or correctly recognized silence, but
                # never erase a first-pass caption on this evidence alone.
                event["status"] = "empty"
                return
            previous = self.first[span["id"]]
            identity = {k: previous[k] for k in ("speaker", "confirmed") if k in previous}
            self.changes[span["id"]] = result | identity
            event["status"] = "changed" if result["text"] != previous["text"] else "unchanged"
        except KeyboardInterrupt:
            session.cancelled = True
            event["status"] = "cancelled"
        except TimeoutError:
            event["status"] = "timeout"
        except (OSError, http.client.HTTPException):
            event["status"] = "transport"
        except (ValueError, OverflowError):
            event.update(status="invalid", reason="invalid request or numeric range")
        finally:
            event["elapsed_ms"] = round((time.monotonic() - started) * 1000)
            if self.journal is not None:
                append_record(self.journal, event)

    def totals(self, selected):
        complete = all(e["usd"] is not None and e["seconds"] is not None for e in self.attempts)
        return dict(requests=len(self.attempts), accepted=len(self.changes),
                    corrections=sum(e["status"] == "changed" for e in self.attempts),
                    known_paid=sum((e["usd"] or 0) > 0 for e in self.attempts),
                    known_usd=sum(e["usd"] or 0 for e in self.attempts),
                    known_seconds=sum(e["seconds"] or 0 for e in self.attempts),
                    accounting="complete" if complete else "partial",
                    remaining=[s["id"] for s in selected if s["id"] not in self.changes])


def control(shared, spans, digest, path):
    data = shared["read_json"](path)
    if data["version"] != 1 or data["fixture_sha256"] != digest:
        raise ValueError("Mismatched control fixture")
    rows = shared["predictions_by_id"](spans, data["predictions"])
    if len(rows) != len(spans) or any("text" not in p for p in rows.values()):
        raise ValueError("Expected text for every span in the control")
    return rows


def plan(spans, first, prior, smoke, pcm24):
    candidates = eligible(spans, first, prior)
    selected = [s for s in candidates if (s["id"] == smoke if smoke is not None else s["split"] == "eval")]
    if not selected:
        raise ValueError("No eligible synthetic spans")
    return [(s, pcm24(s)) for s in selected]


def prior_intervals(data, digest):
    if isinstance(data, dict):
        if data["fixture_sha256"] != digest:
            raise ValueError("Mismatched prior review fixture")
        data = data.get("prior", []) + data["attempts"]
    if not isinstance(data, list):
        raise ValueError("Expected prior review intervals")
    for row in data:
        if (row["channel"] not in ("mic", "system") or not row["meeting"]
                or not 0 <= row["start_ms"] < row["end_ms"]):
            raise ValueError("Invalid prior interval")
    return data


def append_record(journal, record):
    journal.write(json.dumps(record, ensure_ascii=True, allow_nan=False) + "\n")
    journal.flush()
    os.fsync(journal.fileno())


def read_prior(path, digest):
    if path.suffix != ".jsonl":
        return prior_intervals(json.loads(path.read_text(encoding="utf-8-sig")), digest)
    with path.open(encoding="utf-8") as journal:
        header = json.loads(journal.readline())
        if header.get("format") != "mai-attempts-v1":
            raise ValueError("Unknown attempt journal")
        latest = {}
        for line in journal:
            # An interrupted final write leaves the already synced pending
            # record intact, or an unfinished intent that was never sent.
            if not line.endswith("\n"):
                break
            event = json.loads(line)
            latest[event["attempt"]] = event
    return prior_intervals(dict(header, attempts=list(latest.values())), digest)


def preview(batch, digest, profile):
    rows = [dict(interval(s), id=s["id"], pcm_sha256=hashlib.sha256(pcm).hexdigest())
            for s, pcm in batch]
    seconds = sum(len(pcm) for _, pcm in batch) / 48000
    details = dict(host=HOST, model=MODEL, profile=profile, fixture_sha256=digest,
                   seconds=seconds, estimate_usd=seconds * 0.10 / 3600, uploads=rows)
    details["approval"] = hashlib.sha256(json.dumps(details, sort_keys=True).encode()).hexdigest()
    return details


def evaluate(review, batch, send, keys):
    started = time.monotonic()
    profile, revision = review.session.profile, review.session.revision
    for span, pcm in batch:
        if not review.session.allowed() or (profile, revision) != (review.session.profile, review.session.revision):
            break
        review.submit(span, pcm, send, keys)
        if review.attempts and review.attempts[-1].get("http") in (400, 401, 402, 403, 429):
            break
    return round((time.monotonic() - started) * 1000)


def compare(shared, selected, controls, review):
    common = shared.get("common_support")

    def paired(mai):
        spans = [s for s in selected if s["id"] in mai]
        arms = {name: [rows[s["id"]] for s in spans]
                for name, rows in (controls | {"mai": mai}).items()}
        if common:
            return common(spans, arms)
        return {name: shared["score"](spans, rows) for name, rows in arms.items()}

    return dict(word_support="common" if common else "independent",
                scores=paired(review.first | review.changes),
                raw_scores=paired(review.readings), accepted_scores=paired(review.changes))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("first", type=Path)
    parser.add_argument("--replay", type=Path, default=Path(__file__).with_name("bilingual.py"),
                        help="location of the #114 bilingual.py scorer")
    parser.add_argument("--astra", type=Path, help="independent matched Astra control")
    parser.add_argument("--prior", type=Path, help="previous result, attempt journal or JSON list of intervals")
    parser.add_argument("--smoke", help="single synthetic span ID, instead of the eval split")
    parser.add_argument("--profile", choices=PROFILES, required=True)
    parser.add_argument("--upload-after-stop", metavar="APPROVAL", help="send exactly the previewed audio")
    parser.add_argument("--output", type=Path, help="new local result JSON for a paid run")
    args = parser.parse_args()
    if bool(args.output) != bool(args.upload_after_stop):
        parser.error("Use --output and --upload-after-stop together")
    shared = runpy.run_path(str(args.replay))
    manifest = shared["read_json"](args.fixture)
    if manifest.get("private") or manifest.get("muted"):
        parser.error("Ineligible fixture")
    spans = shared["load_fixture"](args.fixture)
    digest = shared["fixture_sha256"](spans)
    first = control(shared, spans, digest, args.first)
    controls = {"first": first}
    if args.astra:
        controls["astra"] = control(shared, spans, digest, args.astra)
    prior = read_prior(args.prior, digest) if args.prior else []
    batch = plan(spans, first, prior, args.smoke, shared["pcm24"])
    details = preview(batch, digest, args.profile)
    if not args.upload_after_stop:
        print(json.dumps(details, indent=2))
        return
    if args.upload_after_stop != details["approval"]:
        parser.error("Preview changed")
    if not os.environ.get(PROFILES[args.profile]):
        parser.error("Missing selected OpenRouter profile key")
    session = Session(args.profile, enabled=True, stopped=True)
    selected = [s for s, _ in batch]
    journal_path = Path(str(args.output) + ".attempts.jsonl")
    with args.output.open("x", encoding="utf-8") as output, journal_path.open("x", encoding="utf-8") as journal:
        append_record(journal, dict(format="mai-attempts-v1", fixture_sha256=digest, prior=prior))
        review = Review(first, session, prior, journal)
        elapsed = evaluate(review, batch, post, os.environ)
        report = dict(version=1, fixture_sha256=digest, variant="mai-after-stop",
                      settings=details, predictions=review.predictions(), raw_predictions=list(review.readings.values()),
                      **compare(shared, selected, controls, review),
                      prior=prior, attempts=review.attempts, totals=review.totals(selected), review_ms=elapsed)
        output.write(json.dumps(report, ensure_ascii=True, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
