#!/usr/bin/env python3
"""Wave-6 live streaming harness for the unified gateway (stdlib only).

Proves (or honestly refutes) *incremental* streaming end to end: the
real `unified serve` binary runs against an embedded timed mock
provider that emits SSE content chunks on a known schedule, and a raw
socket client timestamps every SSE event as it arrives.

The mock behaves like a real provider:
  * upstream request with `stream: true`  -> SSE chunks, one per
    `interval`, flushed as they are produced;
  * upstream request without it           -> one buffered JSON reply
    after the full generation time (chunks x interval).
So a gateway that buffers upstream and synthesizes client SSE from the
finished reply (the wave-5 behaviour) shows first-content latency
~= total duration and zero inter-chunk spread, and FAILS here; a
gateway that truly forwards the upstream stream passes. That is the
point: this harness is the acceptance test for the streaming lane,
not a GAP probe. FAILs exit 1.

Checked, per protocol (OpenAI and Anthropic, same-protocol upstream):
  * first-content latency vs total duration + inter-chunk spread
    (incremental proof, with the numbers printed either way)
  * content chunk count and order (concatenation == upstream text)
  * SSE shape (event sequence, finish/stop, [DONE], usage chunk)
  * gateway asks upstream for `stream: true`
  * usage accounting after the stream (/admin/usage delta == the
    upstream usage numbers, exactly)
  * client disconnect mid-stream -> mock observes the upstream
    connection close and stops sending (cancellation propagates)
  * mid-stream upstream error -> partial content, then a terminal
    error event; no fake success terminal, no hang
Cross-protocol streaming (OpenAI client <-> Anthropic upstream and
back) is probed as GAP: reported honestly, fails the run only with
--strict, so it cannot block same-protocol streaming acceptance.

The timed mock is embedded in this file on purpose: wave-6 lanes own
disjoint files, and mock_provider.py (wave 5) has no timed/chunked
mode. Nothing else in tests-live/ is read or written except run
artifacts under .run/streaming-wave6-<timestamp>/.

Usage:
    python3 streaming_wave6.py [--build] [--strict] [--only SUBSTR]
                               [--binary PATH] [--json-out PATH]
                               [--scale FLOAT]

--build   cargo build -p unified --bin unified first
          (PATH=$HOME/.cargo/bin:$PATH, CARGO_BUILD_JOBS=2); on build
          failure the previous binary is used and labelled stale.
--scale   multiply all mock intervals (default 1.0; >1 on a loaded
          machine, thresholds scale with it).
Default binary: target/debug/unified if present, else
target/release/unified. A binary older than crates/**/*.rs is
labelled STALE in the header and report: results then prove that
binary, not current sources.

Admin auth: /admin/* requires the per-install token (wave 6 lane D).
The harness reads it from <data_dir>/admin-token.txt (the gateway's
UNIFIED_HOME, where serve generates it on first run) and sends it as
the X-Unified-Token header. If UNIFIED_ADMIN_TOKEN is set in the
harness environment, that value is seeded into the data dir before
launch (0600) so the product loads exactly it; the token value is
never printed or written to the report.
"""

import argparse
import http.client
import json
import os
import select
import socket
import subprocess
import sys
import threading
import time
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
MODEL = "live-1"
ERROR_MARKER = "MOCK-MIDSTREAM-ERROR-9c41"


# --------------------------------------------------------------------------
# results (PASS / FAIL / GAP / SKIP, like harness.py)
# --------------------------------------------------------------------------
class Results:
    def __init__(self):
        self.rows = []
        self.group = "?"

    def _add(self, status, name, detail=""):
        self.rows.append({"group": self.group, "name": name,
                          "status": status, "detail": detail})
        mark = {"PASS": "ok  ", "FAIL": "FAIL", "GAP": "GAP ", "SKIP": "skip"}[status]
        line = f"[{mark}] {self.group}: {name}"
        if detail:
            line += f"  -- {detail}"
        print(line, flush=True)
        return status == "PASS"

    def check(self, name, cond, detail=""):
        return self._add("PASS" if cond else "FAIL", name, detail)

    def probe(self, name, cond, detail=""):
        return self._add("PASS" if cond else "GAP", name, detail)

    def counts(self):
        out = {}
        for r in self.rows:
            out[r["status"]] = out.get(r["status"], 0) + 1
        return out


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# --------------------------------------------------------------------------
# timed mock provider (embedded; see module docstring for why)
# --------------------------------------------------------------------------
class TimedMock:
    """One virtual provider per path prefix /p/<name>/v1/... .

    Behaviour per name: tokens (content chunks, in order), interval
    (seconds between chunks), usage [prompt, completion],
    error_after (emit that many content chunks, then a mid-stream
    error event and close; None = finish normally).
    Every request is recorded: stream flag seen upstream, chunks
    sent, whether the peer's close was observed, whether it ran to
    completion. That record is how disconnect cancellation is judged.
    """

    def __init__(self):
        self.lock = threading.Lock()
        self.behaviour = {}   # name -> dict
        self.requests = {}    # name -> [record, ...]
        outer = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):
                pass

            def do_POST(self):
                outer.handle(self)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def set(self, name, tokens, interval, usage, error_after=None):
        with self.lock:
            self.behaviour[name] = {"tokens": list(tokens),
                                    "interval": float(interval),
                                    "usage": list(usage),
                                    "error_after": error_after}
            self.requests[name] = []

    def last_request(self, name):
        with self.lock:
            reqs = self.requests.get(name, [])
            return dict(reqs[-1]) if reqs else None

    def stop(self):
        self.server.shutdown()

    # -- request handling --------------------------------------------------
    def handle(self, h):
        path = h.path.split("?")[0]
        if path.endswith("/v1/chat/completions"):
            protocol, prefix = "openai", path[: -len("/v1/chat/completions")]
        elif path.endswith("/v1/messages"):
            protocol, prefix = "anthropic", path[: -len("/v1/messages")]
        else:
            return self._send_json(h, 404, {"error": "no such mock route"})
        name = prefix[3:] if prefix.startswith("/p/") else "default"
        length = int(h.headers.get("Content-Length") or 0)
        raw = h.rfile.read(length) if length else b""
        try:
            body = json.loads(raw) if raw else {}
        except ValueError:
            body = {}
        with self.lock:
            beh = dict(self.behaviour.get(name) or
                       {"tokens": ["hi "], "interval": 0.1,
                        "usage": [11, 7], "error_after": None})
            rec = {"protocol": protocol, "stream_flag": body.get("stream"),
                   "include_usage": (body.get("stream_options") or {}).get(
                       "include_usage") if isinstance(body, dict) else None,
                   "chunks_sent": 0, "closed_observed_at": None,
                   "completed": False, "error_sent": False,
                   "started_at": time.monotonic()}
            self.requests.setdefault(name, []).append(rec)
        model = body.get("model", MODEL) if isinstance(body, dict) else MODEL
        if body.get("stream") is True:
            self._stream(h, protocol, name, model, beh, rec)
        else:
            self._buffered(h, protocol, name, model, beh, rec)

    def _buffered(self, h, protocol, name, model, beh, rec):
        """Non-streaming upstream: the whole generation takes
        chunks x interval, then one JSON reply (or, for the error
        scenario, an HTTP 500 after the partial generation time)."""
        tokens, interval = beh["tokens"], beh["interval"]
        if beh["error_after"] is not None:
            time.sleep(beh["error_after"] * interval)
            rec["error_sent"] = True
            return self._send_json(h, 500, _error_body(protocol, name))
        time.sleep(len(tokens) * interval)
        text = "".join(tokens)
        if protocol == "openai":
            payload = {"id": f"chatcmpl-mock-{name}",
                       "object": "chat.completion", "model": model,
                       "choices": [{"index": 0, "finish_reason": "stop",
                                    "message": {"role": "assistant",
                                                "content": text}}],
                       "usage": {"prompt_tokens": beh["usage"][0],
                                 "completion_tokens": beh["usage"][1],
                                 "total_tokens": sum(beh["usage"])}}
        else:
            payload = {"id": f"msg_mock_{name}", "type": "message",
                       "role": "assistant", "model": model,
                       "content": [{"type": "text", "text": text}],
                       "stop_reason": "end_turn", "stop_sequence": None,
                       "usage": {"input_tokens": beh["usage"][0],
                                 "output_tokens": beh["usage"][1]}}
        if self._send_json(h, 200, payload):
            rec["chunks_sent"] = len(tokens)
            rec["completed"] = True
        else:
            rec["closed_observed_at"] = time.monotonic()

    def _stream(self, h, protocol, name, model, beh, rec):
        tokens, interval, usage = beh["tokens"], beh["interval"], beh["usage"]
        try:
            h.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        except OSError:
            pass
        head = ("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n"
                "Cache-Control: no-cache\r\nConnection: close\r\n\r\n")
        if not self._write(h, head.encode(), rec):
            return
        if protocol == "anthropic":
            if not self._write(h, _anth_event("message_start", {
                    "type": "message_start", "message": {
                        "id": f"msg_mock_{name}", "type": "message",
                        "role": "assistant", "model": model, "content": [],
                        "stop_reason": None,
                        "usage": {"input_tokens": usage[0],
                                  "output_tokens": 1}}}), rec):
                return
            if not self._write(h, _anth_event("content_block_start", {
                    "type": "content_block_start", "index": 0,
                    "content_block": {"type": "text", "text": ""}}), rec):
                return
        else:
            if not self._write(h, _openai_chunk(name, model,
                                                {"role": "assistant",
                                                 "content": ""}), rec):
                return
        limit = beh["error_after"] if beh["error_after"] is not None \
            else len(tokens)
        for i in range(limit):
            if i > 0:
                time.sleep(interval)
                if self._peer_closed(h):
                    rec["closed_observed_at"] = time.monotonic()
                    h.close_connection = True
                    return
            if protocol == "anthropic":
                data = _anth_event("content_block_delta", {
                    "type": "content_block_delta", "index": 0,
                    "delta": {"type": "text_delta", "text": tokens[i]}})
            else:
                data = _openai_chunk(name, model, {"content": tokens[i]})
            if not self._write(h, data, rec):
                return
            rec["chunks_sent"] += 1
        if beh["error_after"] is not None:
            time.sleep(interval)
            if protocol == "anthropic":
                data = _anth_event("error", {
                    "type": "error",
                    "error": {"type": "api_error", "message": ERROR_MARKER}})
            else:
                data = ("data: " + json.dumps({"error": {
                    "message": ERROR_MARKER, "type": "api_error",
                    "param": None, "code": "mock_midstream"}}) + "\n\n").encode()
            if self._write(h, data, rec):
                rec["error_sent"] = True
            h.close_connection = True
            return
        time.sleep(interval)
        if protocol == "anthropic":
            tail = b"".join([
                _anth_event("content_block_stop",
                            {"type": "content_block_stop", "index": 0}),
                _anth_event("message_delta", {
                    "type": "message_delta",
                    "delta": {"stop_reason": "end_turn",
                              "stop_sequence": None},
                    "usage": {"output_tokens": usage[1]}}),
                _anth_event("message_stop", {"type": "message_stop"})])
        else:
            # Final usage chunk is always emitted (some providers do
            # this unasked); whether the gateway *asked* for it via
            # stream_options.include_usage is recorded separately.
            tail = b"".join([
                _openai_chunk(name, model, {}, finish="stop"),
                _openai_chunk(name, model, None, usage={
                    "prompt_tokens": usage[0],
                    "completion_tokens": usage[1],
                    "total_tokens": sum(usage)}),
                b"data: [DONE]\n\n"])
        if self._write(h, tail, rec):
            rec["completed"] = True
        h.close_connection = True

    @staticmethod
    def _peer_closed(h):
        try:
            readable, _, _ = select.select([h.connection], [], [], 0)
            if not readable:
                return False
            return h.connection.recv(1, socket.MSG_PEEK) == b""
        except OSError:
            return True

    @staticmethod
    def _write(h, data, rec):
        try:
            h.wfile.write(data)
            h.wfile.flush()
            return True
        except (BrokenPipeError, ConnectionResetError, OSError):
            rec["closed_observed_at"] = time.monotonic()
            h.close_connection = True
            return False

    def _send_json(self, h, status, payload):
        body = json.dumps(payload).encode()
        head = (f"HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n"
                f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n")
        try:
            h.wfile.write(head.encode() + body)
            h.wfile.flush()
            ok = True
        except (BrokenPipeError, ConnectionResetError, OSError):
            ok = False
        h.close_connection = True
        return ok


def _error_body(protocol, name):
    msg = f"mock {name} injected fault 500 {ERROR_MARKER}"
    if protocol == "anthropic":
        return {"type": "error",
                "error": {"type": "api_error", "message": msg}}
    return {"error": {"message": msg, "type": "api_error",
                      "param": None, "code": "mock_fault"}}


def _openai_chunk(name, model, delta, finish=None, usage=None):
    obj = {"id": f"chatcmpl-mock-{name}", "object": "chat.completion.chunk",
           "created": int(time.time()), "model": model,
           "choices": [{"index": 0, "delta": delta or {},
                        "finish_reason": finish}]}
    if usage is not None:
        obj["choices"] = []
        obj["usage"] = usage
    return f"data: {json.dumps(obj)}\n\n".encode()


def _anth_event(event, obj):
    return f"event: {event}\ndata: {json.dumps(obj)}\n\n".encode()


# --------------------------------------------------------------------------
# gateway process (same launch contract as harness.py)
# --------------------------------------------------------------------------
def seed_admin_token_from_env(data_dir):
    """If UNIFIED_ADMIN_TOKEN is set, write it (0600) where serve will
    load it from, so harness and product agree on the token. A
    malformed value is seeded as-is: the product then fails /admin/*
    closed (503) and the checks FAIL honestly instead of passing."""
    token = os.environ.get("UNIFIED_ADMIN_TOKEN", "").strip()
    if token:
        fd = os.open(data_dir / "admin-token.txt",
                     os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            f.write(token + "\n")
    return token or None


def read_admin_token(data_dir):
    """Env override first, else the file serve generated in the data
    dir. Returns None (admin calls then go unauthenticated and fail
    honestly) if neither is readable. Never logged."""
    token = os.environ.get("UNIFIED_ADMIN_TOKEN", "").strip()
    if token:
        return token
    try:
        return (data_dir / "admin-token.txt").read_text().strip() or None
    except OSError:
        return None


class Gateway:
    def __init__(self, ctx, provider):
        self.port = free_port()
        self.dir = ctx.run_dir / f"gw-{self.port}"
        self.dir.mkdir(parents=True, exist_ok=True)
        config = {"port": self.port, "providers": [provider],
                  "news_feeds": [], "tls": {"enabled": False}}
        cfg_path = self.dir / "unified.json"
        cfg_path.write_text(json.dumps(config, indent=2))
        env = dict(os.environ)
        env["UNIFIED_HOME"] = str(self.dir)
        env["UNIFIED_BUG_FILE"] = str(self.dir / "bugs.jsonl")
        env[provider["api_key_env"]] = "sk-streaming-secret"
        seed_admin_token_from_env(self.dir)
        self.admin_token = None
        self.log_path = self.dir / "gateway.log"
        self._log = open(self.log_path, "w")
        self.proc = subprocess.Popen(
            [str(ctx.binary), "serve", f"--config={cfg_path}",
             f"--port={self.port}"],
            cwd=self.dir, env=env, stdout=self._log, stderr=subprocess.STDOUT)
        deadline = time.time() + 15
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"gateway exited early; log: {self.log_path.read_text()[-800:]}")
            try:
                if self.get_json("/health", timeout=2)[0] == 200:
                    # serve generated/loaded the admin token before
                    # binding, so it is readable once healthy.
                    self.admin_token = read_admin_token(self.dir)
                    return
            except OSError:
                time.sleep(0.05)
        raise RuntimeError(f"gateway did not become healthy; log: "
                           f"{self.log_path.read_text()[-800:]}")

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.stop()

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        self._log.close()

    def get_json(self, path, timeout=10, auth=True):
        headers = {}
        if auth and self.admin_token and \
                (path == "/admin" or path.startswith("/admin/")):
            headers["X-Unified-Token"] = self.admin_token
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=timeout)
        try:
            conn.request("GET", path, headers=headers)
            r = conn.getresponse()
            text = r.read().decode("utf-8", "replace")
            try:
                return r.status, json.loads(text)
            except ValueError:
                return r.status, None
        finally:
            conn.close()

    def token_usage(self):
        status, body = self.get_json("/admin/usage")
        if status != 200 or not body:
            return None
        return body.get("token_usage")


class Ctx:
    def __init__(self, binary, run_dir, res, scale):
        self.binary = binary
        self.run_dir = run_dir
        self.res = res
        self.scale = scale
        self.mock = TimedMock()
        self.measurements = {}

    def provider(self, name, kind):
        return {"id": name, "kind": kind,
                "base_url": f"http://127.0.0.1:{self.mock.port}/p/{name}",
                "api_key_env": "STREAMING_MOCK_KEY", "models": [MODEL],
                "priority": 10, "enabled": True}

    def gateway(self, name, kind, tokens, interval, usage, error_after=None):
        self.mock.set(name, tokens, interval * self.scale, usage,
                      error_after=error_after)
        return Gateway(self, self.provider(name, kind))


# --------------------------------------------------------------------------
# raw-socket SSE client: timestamps every event as it completes
# --------------------------------------------------------------------------
class ChunkedDecoder:
    def __init__(self):
        self.buf = b""
        self.remaining = None   # None = expecting a size line
        self.done = False

    def feed(self, data):
        self.buf += data
        out = b""
        while not self.done:
            if self.remaining is None:
                idx = self.buf.find(b"\r\n")
                if idx < 0:
                    break
                size = int(self.buf[:idx].split(b";")[0].strip() or b"0", 16)
                self.buf = self.buf[idx + 2:]
                if size == 0:
                    self.done = True
                    break
                self.remaining = size
            take = min(self.remaining, len(self.buf))
            out += self.buf[:take]
            self.buf = self.buf[take:]
            self.remaining -= take
            if self.remaining == 0:
                if len(self.buf) < 2:
                    break
                self.buf = self.buf[2:]     # trailing CRLF
                self.remaining = None
        return out


class StreamResult:
    def __init__(self):
        self.status = None
        self.headers = {}
        self.events = []        # {t, event, data, json}
        self.raw = ""
        self.t_first_byte = None
        self.t_end = None
        self.ended = "?"        # eof | timeout | closed_by_us | length

    def content_events(self, protocol):
        out = []
        for e in self.events:
            text = _event_text(e, protocol)
            if text:
                out.append((e["t"], text))
        return out

    def text(self, protocol):
        return "".join(t for _, t in self.content_events(protocol))


def _event_text(event, protocol):
    obj = event["json"]
    if not isinstance(obj, dict):
        return ""
    if protocol == "anthropic":
        delta = obj.get("delta") or {}
        return delta.get("text", "") if delta.get("type") == "text_delta" else ""
    choices = obj.get("choices") or []
    if not choices:
        return ""
    return (choices[0].get("delta") or {}).get("content") or ""


def stream_request(port, protocol, deadline_s, stop_after_content=None):
    """POST a stream:true chat; return a StreamResult with per-event
    arrival times (seconds from just before the request was sent).
    With stop_after_content=N, close the socket as soon as N content
    events have arrived (the disconnect scenario)."""
    if protocol == "anthropic":
        path = "/v1/messages"
        body = {"model": MODEL, "max_tokens": 256, "stream": True,
                "messages": [{"role": "user", "content": "stream please"}]}
    else:
        path = "/v1/chat/completions"
        body = {"model": MODEL, "stream": True,
                "stream_options": {"include_usage": True},
                "messages": [{"role": "user", "content": "stream please"}]}
    payload = json.dumps(body).encode()
    req = (f"POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
           f"Content-Type: application/json\r\n"
           f"Content-Length: {len(payload)}\r\nConnection: close\r\n\r\n"
           ).encode() + payload
    res = StreamResult()
    sock = socket.create_connection(("127.0.0.1", port), timeout=5)
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    t0 = time.monotonic()
    sock.sendall(req)
    buf = b""
    head_done = False
    decoder = None
    content_length = None
    body_seen = 0
    sse_buf = b""
    try:
        while True:
            remaining = deadline_s - (time.monotonic() - t0)
            if remaining <= 0:
                res.ended = "timeout"
                break
            sock.settimeout(remaining)
            try:
                data = sock.recv(65536)
            except socket.timeout:
                res.ended = "timeout"
                break
            now = time.monotonic() - t0
            if not data:
                res.ended = "eof"
                break
            if res.t_first_byte is None:
                res.t_first_byte = now
            buf += data
            if not head_done:
                idx = buf.find(b"\r\n\r\n")
                if idx < 0:
                    continue
                head, buf = buf[:idx].decode("utf-8", "replace"), buf[idx + 4:]
                lines = head.split("\r\n")
                res.status = int(lines[0].split()[1])
                for line in lines[1:]:
                    if ":" in line:
                        k, v = line.split(":", 1)
                        res.headers[k.strip().lower()] = v.strip()
                head_done = True
                if "chunked" in res.headers.get("transfer-encoding", ""):
                    decoder = ChunkedDecoder()
                elif res.headers.get("content-length"):
                    content_length = int(res.headers["content-length"])
            if not buf:
                continue
            body_seen += len(buf) if decoder is None else 0
            decoded = decoder.feed(buf) if decoder else buf
            buf = b""
            res.raw += decoded.decode("utf-8", "replace")
            sse_buf += decoded
            while b"\n\n" in sse_buf.replace(b"\r\n", b"\n"):
                norm = sse_buf.replace(b"\r\n", b"\n")
                block, sse_buf = norm.split(b"\n\n", 1)
                event = {"t": now, "event": None, "data": "", "json": None}
                for line in block.decode("utf-8", "replace").split("\n"):
                    if line.startswith("event:"):
                        event["event"] = line[6:].strip()
                    elif line.startswith("data:"):
                        event["data"] += line[5:].strip()
                if event["data"] and event["data"] != "[DONE]":
                    try:
                        event["json"] = json.loads(event["data"])
                    except ValueError:
                        pass
                if event["data"] or event["event"]:
                    res.events.append(event)
            if stop_after_content is not None and \
                    len(res.content_events(protocol)) >= stop_after_content:
                res.ended = "closed_by_us"
                break
            if content_length is not None and body_seen >= content_length:
                res.ended = "length"
                break
            if decoder is not None and decoder.done:
                res.ended = "eof"
                break
    finally:
        res.t_end = time.monotonic() - t0
        try:
            sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        sock.close()
    return res


# --------------------------------------------------------------------------
# shared assertions
# --------------------------------------------------------------------------
def assert_incremental(ctx, label, protocol, res, tokens, interval, tier="check"):
    """The core proof. Returns the measurement dict."""
    r = ctx.res
    fn = r.check if tier == "check" else r.probe
    content = res.content_events(protocol)
    total = res.t_end or 0.0
    first = content[0][0] if content else None
    last = content[-1][0] if content else None
    spread = (last - first) if content else 0.0
    upstream_span = (len(tokens) - 1) * interval * ctx.scale
    gaps = [content[i + 1][0] - content[i][0]
            for i in range(len(content) - 1)]
    big_gaps = sum(1 for g in gaps if g > 0.4 * interval * ctx.scale)
    meas = {"first_content_s": None if first is None else round(first, 3),
            "last_content_s": None if last is None else round(last, 3),
            "total_s": round(total, 3),
            "first_over_total": None if first is None or not total
            else round(first / total, 3),
            "spread_s": round(spread, 3),
            "upstream_span_s": round(upstream_span, 3),
            "content_chunks": len(content),
            "upstream_chunks": len(tokens),
            "status": res.status, "ended": res.ended}
    ctx.measurements[label] = meas
    detail = (f"first={meas['first_content_s']}s total={meas['total_s']}s "
              f"ratio={meas['first_over_total']} spread={meas['spread_s']}s "
              f"(upstream span {meas['upstream_span_s']}s) "
              f"chunks={len(content)}/{len(tokens)} ended={res.ended}")
    fn("incremental: first content well before total, chunks spread out",
       first is not None and total > 0 and first < 0.5 * total
       and spread >= 0.6 * upstream_span and big_gaps >= 3,
       detail + ("  [buffered behaviour: everything arrives at the end]"
                 if first is not None and first >= 0.5 * total else ""))
    fn("content chunk count tracks upstream chunks (>= n-1)",
       len(content) >= len(tokens) - 1,
       f"client content events={len(content)} upstream chunks={len(tokens)}")
    fn("content order: concatenation == upstream text exactly",
       res.text(protocol) == "".join(tokens),
       f"got {res.text(protocol)!r} want {''.join(tokens)!r}")
    return meas


def assert_usage_accounting(ctx, gw, before, usage):
    """Poll /admin/usage: the stream's usage must land in the totals."""
    r = ctx.res
    deadline = time.time() + 3
    after = None
    while time.time() < deadline:
        after = gw.token_usage()
        if after and before and \
                after.get("prompt_tokens", 0) - before.get("prompt_tokens", 0) \
                == usage[0]:
            break
        time.sleep(0.1)
    if not before or not after:
        r.check("usage accounting: /admin/usage readable before/after",
                False, f"before={before} after={after}")
        return
    delta = {k: (after.get(k) or 0) - (before.get(k) or 0)
             for k in ("prompt_tokens", "completion_tokens", "total_tokens",
                       "usage_responses", "usage_missing_responses")}
    r.check("usage accounting: /admin/usage delta == upstream usage",
            delta["prompt_tokens"] == usage[0]
            and delta["completion_tokens"] == usage[1]
            and delta["total_tokens"] == sum(usage)
            and delta["usage_responses"] == 1
            and delta["usage_missing_responses"] == 0,
            f"delta={delta} want prompt={usage[0]} completion={usage[1]}")


def assert_upstream_stream_flag(ctx, name, tier="check"):
    rec = ctx.mock.last_request(name)
    fn = ctx.res.check if tier == "check" else ctx.res.probe
    fn("gateway asked upstream for stream:true",
       bool(rec) and rec["stream_flag"] is True,
       f"upstream stream flag={None if not rec else rec['stream_flag']!r} "
       f"include_usage={None if not rec else rec['include_usage']!r}")


# --------------------------------------------------------------------------
# scenarios
# --------------------------------------------------------------------------
TOKENS6 = [f"w{i} " for i in range(6)]     # 18 chars: a synthesizer that
                                           # re-chunks at 24 chars emits 1
INTERVAL = 0.35                            # upstream span 1.75s, total ~2.1s


def sc_stream_same_protocol(ctx, protocol, usage):
    name = f"timed-{protocol}"
    with ctx.gateway(name, protocol, TOKENS6, INTERVAL, usage) as gw:
        before = gw.token_usage()
        res = stream_request(gw.port, protocol, deadline_s=15 * ctx.scale + 5)
        r = ctx.res
        r.check("200 + text/event-stream",
                res.status == 200 and "text/event-stream" in
                res.headers.get("content-type", ""),
                f"status={res.status} ct={res.headers.get('content-type')!r} "
                f"x-provider={res.headers.get('x-provider')!r}")
        assert_incremental(ctx, f"{protocol}->{protocol}", protocol, res,
                           TOKENS6, INTERVAL)
        if protocol == "openai":
            objs = [e["json"] for e in res.events if isinstance(e["json"], dict)]
            r.check("openai shape: chunk objects, finish stop, [DONE] last",
                    bool(objs) and all(
                        o.get("object") == "chat.completion.chunk"
                        for o in objs)
                    and any((o.get("choices") or [{}])[0].get("finish_reason")
                            == "stop" for o in objs)
                    and bool(res.events)
                    and res.events[-1]["data"] == "[DONE]",
                    f"events={len(res.events)} last="
                    f"{res.events[-1]['data'][:40] if res.events else None!r}")
            usage_chunks = [o["usage"] for o in objs if o.get("usage")]
            r.check("openai shape: include_usage chunk == upstream usage",
                    usage_chunks == [{"prompt_tokens": usage[0],
                                      "completion_tokens": usage[1],
                                      "total_tokens": sum(usage)}],
                    f"usage_chunks={usage_chunks}")
        else:
            kinds = [e["event"] or (e["json"] or {}).get("type")
                     for e in res.events]
            delta_usage = [(e["json"] or {}).get("usage") for e in res.events
                           if (e["json"] or {}).get("type") == "message_delta"]
            r.check("anthropic shape: message_start..deltas..message_stop",
                    bool(kinds) and kinds[0] == "message_start"
                    and kinds[-1] == "message_stop"
                    and "content_block_delta" in kinds
                    and kinds.index("message_start")
                    < kinds.index("content_block_delta")
                    < kinds.index("message_stop"),
                    f"kinds={kinds}")
            r.check("anthropic shape: message_delta usage == upstream",
                    delta_usage == [{"output_tokens": usage[1]}],
                    f"message_delta usage={delta_usage}")
        assert_upstream_stream_flag(ctx, name)
        assert_usage_accounting(ctx, gw, before, usage)


def sc_stream_cross_protocol(ctx, client_protocol, upstream_kind, usage):
    tokens = [f"c{i} " for i in range(4)]
    interval = 0.3
    name = f"timed-x-{client_protocol}"
    with ctx.gateway(name, upstream_kind, tokens, interval, usage) as gw:
        res = stream_request(gw.port, client_protocol,
                             deadline_s=15 * ctx.scale + 5)
        ctx.res.probe("cross-protocol stream answers 200 SSE in client shape",
                      res.status == 200 and "text/event-stream" in
                      res.headers.get("content-type", "")
                      and res.text(client_protocol) == "".join(tokens),
                      f"status={res.status} text={res.text(client_protocol)!r}")
        assert_incremental(ctx, f"{client_protocol}->{upstream_kind}",
                           client_protocol, res, tokens, interval,
                           tier="probe")
        assert_upstream_stream_flag(ctx, name, tier="probe")


def sc_disconnect_cancels_upstream(ctx):
    tokens = [f"d{i:02d} " for i in range(20)]
    interval = 0.25                      # full stream would take ~5s
    name = "timed-disconnect"
    with ctx.gateway(name, "openai", tokens, interval, [10, 5]) as gw:
        r = ctx.res
        t0 = time.monotonic()
        res = stream_request(gw.port, "openai",
                             deadline_s=2.5 * ctx.scale + 1,
                             stop_after_content=2)
        closed_at = time.monotonic()
        got = len(res.content_events("openai"))
        r.check("client received content before disconnecting (incremental)",
                got >= 2,
                f"content events before close={got} status={res.status} "
                f"ended={res.ended} after {closed_at - t0:.2f}s")
        # Poll the mock: cancellation = it observes the upstream close
        # and stops well before sending all 20 chunks.
        deadline = closed_at + 7 * ctx.scale + 2
        rec = None
        while time.monotonic() < deadline:
            rec = ctx.mock.last_request(name)
            if rec and (rec["closed_observed_at"] or rec["completed"]):
                break
            time.sleep(0.05)
        rec = rec or {}
        observed = rec.get("closed_observed_at")
        within = None if observed is None else round(observed - closed_at, 3)
        ctx.measurements["disconnect"] = {
            "content_before_close": got,
            "mock_chunks_sent": rec.get("chunks_sent"),
            "mock_chunks_total": len(tokens),
            "mock_completed": rec.get("completed"),
            "close_observed_after_client_close_s": within}
        r.check("disconnect cancels upstream: mock sees close, stops sending",
                observed is not None and not rec.get("completed")
                and (rec.get("chunks_sent") or 0) < len(tokens)
                and within is not None and within <= 2.5 * ctx.scale + 0.5,
                f"mock chunks_sent={rec.get('chunks_sent')}/{len(tokens)} "
                f"completed={rec.get('completed')} "
                f"close_observed_after={within}s "
                f"upstream_stream_flag={rec.get('stream_flag')!r}")
        status, _ = gw.get_json("/health")
        r.check("gateway healthy after client disconnect", status == 200,
                f"/health status={status}")


def sc_midstream_error(ctx, protocol, usage):
    tokens = [f"e{i} " for i in range(6)]
    error_after = 3
    name = f"timed-err-{protocol}"
    with ctx.gateway(name, protocol, tokens, INTERVAL, usage,
                     error_after=error_after) as gw:
        r = ctx.res
        res = stream_request(gw.port, protocol, deadline_s=10 * ctx.scale + 5)
        content = res.content_events(protocol)
        want_text = "".join(tokens[:error_after])
        r.check("mid-stream error: stream starts 200 SSE (not buffered 502)",
                res.status == 200 and "text/event-stream" in
                res.headers.get("content-type", ""),
                f"status={res.status} ct={res.headers.get('content-type')!r} "
                f"body_head={res.raw[:120]!r}")
        r.check("mid-stream error: partial content delivered, in order",
                res.text(protocol) == want_text and len(content) >= 2,
                f"got {res.text(protocol)!r} in {len(content)} chunks, "
                f"want {want_text!r}")
        error_idx = [i for i, e in enumerate(res.events)
                     if ERROR_MARKER in e["data"]
                     and ((e["json"] or {}).get("error") is not None
                          or e["event"] == "error")]
        last_content_idx = max(
            (i for i, e in enumerate(res.events)
             if _event_text(e, protocol)), default=-1)
        r.check("mid-stream error: terminal error event after the content",
                bool(error_idx) and error_idx[-1] > last_content_idx,
                f"error_events_at={error_idx} events={len(res.events)} "
                f"ended={res.ended} total={res.t_end:.2f}s")
        if protocol == "openai":
            fake_success = any(
                ((e["json"] or {}).get("choices") or [{}])[0].get(
                    "finish_reason") == "stop" for e in res.events)
        else:
            fake_success = any(e["event"] == "message_stop"
                               or (e["json"] or {}).get("type")
                               == "message_stop" for e in res.events)
        r.check("mid-stream error: no fake success terminal, stream ends",
                not fake_success and res.ended in ("eof", "length"),
                f"fake_success={fake_success} ended={res.ended} "
                f"total={res.t_end:.2f}s")
        assert_upstream_stream_flag(ctx, name)


SCENARIOS = [
    ("stream openai->openai", lambda c: sc_stream_same_protocol(c, "openai", [111, 22])),
    ("stream anthropic->anthropic", lambda c: sc_stream_same_protocol(c, "anthropic", [333, 44])),
    ("stream cross openai->anthropic", lambda c: sc_stream_cross_protocol(c, "openai", "anthropic", [222, 33])),
    ("stream cross anthropic->openai", lambda c: sc_stream_cross_protocol(c, "anthropic", "openai", [444, 55])),
    ("disconnect cancels upstream", sc_disconnect_cancels_upstream),
    ("mid-stream error openai", lambda c: sc_midstream_error(c, "openai", [10, 5])),
    ("mid-stream error anthropic", lambda c: sc_midstream_error(c, "anthropic", [10, 5])),
]


# --------------------------------------------------------------------------
def build_binary(res):
    res.group = "build"
    env = dict(os.environ)
    env["PATH"] = f"{Path.home()}/.cargo/bin:" + env.get("PATH", "")
    env["CARGO_BUILD_JOBS"] = "2"
    print("building: CARGO_BUILD_JOBS=2 cargo build -p unified --bin unified",
          flush=True)
    proc = subprocess.run(
        ["cargo", "build", "-p", "unified", "--bin", "unified"],
        cwd=ROOT, env=env, capture_output=True, text=True, timeout=900)
    ok = proc.returncode == 0
    tail = (proc.stdout + proc.stderr).strip().splitlines()[-3:]
    res.check("cargo build -p unified --bin unified", ok,
              " | ".join(tail) if not ok else "")
    if not ok:
        print("WARNING: build failed; running against the previous binary, "
              "which may be stale relative to crates/", flush=True)
    return ok


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--build", action="store_true")
    ap.add_argument("--strict", action="store_true",
                    help="count GAP (cross-protocol probes) as failure")
    ap.add_argument("--only", default="", help="run scenarios containing SUBSTR")
    ap.add_argument("--binary", default="")
    ap.add_argument("--json-out", default="")
    ap.add_argument("--scale", type=float, default=1.0)
    args = ap.parse_args()

    res = Results()
    if args.binary:
        binary = Path(args.binary)
    elif (ROOT / "target/debug/unified").exists():
        binary = ROOT / "target/debug/unified"
    else:
        binary = ROOT / "target/release/unified"
    if args.build:
        build_binary(res)
        if not args.binary and (ROOT / "target/debug/unified").exists():
            binary = ROOT / "target/debug/unified"
    if not binary.exists():
        print(f"binary not found: {binary} (run with --build)", file=sys.stderr)
        return 2
    newest_src = max((p.stat().st_mtime for p in (ROOT / "crates").rglob("*.rs")),
                     default=0)
    stale = binary.stat().st_mtime < newest_src
    print(f"binary: {binary} (mtime "
          f"{datetime.fromtimestamp(binary.stat().st_mtime):%H:%M:%S}"
          f"{', STALE vs crates/ sources' if stale else ''})", flush=True)

    run_dir = HERE / ".run" / ("streaming-wave6-"
                              + datetime.now().strftime("%Y%m%d-%H%M%S"))
    run_dir.mkdir(parents=True, exist_ok=True)
    ctx = Ctx(binary, run_dir, res, args.scale)
    print(f"timed mock on 127.0.0.1:{ctx.mock.port}; artifacts: {run_dir}",
          flush=True)
    try:
        for name, fn in SCENARIOS:
            if args.only and args.only not in name:
                continue
            res.group = name
            try:
                fn(ctx)
            except Exception as exc:  # harness/scenario crash = honest FAIL
                res.check("scenario completed without harness error", False,
                          f"{type(exc).__name__}: {exc}")
    finally:
        ctx.mock.stop()

    counts = res.counts()
    print("\n=== measurements ===")
    for label, meas in ctx.measurements.items():
        print(f"{label}: {json.dumps(meas)}")
    print("\n=== summary ===")
    for status in ("PASS", "FAIL", "GAP", "SKIP"):
        if counts.get(status):
            print(f"{status}: {counts[status]}")
    for row in res.rows:
        if row["status"] in ("FAIL", "GAP"):
            print(f"  {row['status']} {row['group']}: {row['name']}"
                  f" -- {row['detail']}")
    report = {"binary": str(binary), "binary_stale": stale,
              "run_dir": str(run_dir), "counts": counts,
              "measurements": ctx.measurements, "results": res.rows}
    out = Path(args.json_out) if args.json_out else run_dir / "report.json"
    out.write_text(json.dumps(report, indent=2))
    print(f"report: {out}")
    failed = counts.get("FAIL", 0) + (counts.get("GAP", 0) if args.strict else 0)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
