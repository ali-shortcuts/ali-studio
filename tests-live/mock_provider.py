#!/usr/bin/env python3
"""Local mock AI provider for live fault-injection tests (stdlib only).

One process hosts many virtual providers, addressed by path prefix so a
gateway config can point several providers at the same mock:

    base_url = http://127.0.0.1:<port>/p/mock-a
    -> POST /p/mock-a/v1/chat/completions   (OpenAI shape)
    -> POST /p/mock-a/v1/messages           (Anthropic shape)

Bare /v1/chat/completions and /v1/messages map to provider "default",
so the mock is also usable standalone.

Faults are switchable at runtime through the control API:

    POST /__control__/set    {"provider": "mock-a", "mode": "429"}
    POST /__control__/set    {"provider": "mock-a",
                              "sequence": ["500", "500", "ok"]}
    POST /__control__/reset  {}                      (all providers)
    GET  /__control__/stats                          (hits + request log)
    GET  /__control__/health

Modes:
    ok          200, correct shape, configured reply text + usage numbers
    400 401 402 404 409 413 422 429 500 503 529
                that HTTP status with a protocol-shaped error body
                (429/503 also send Retry-After when configured)
    malformed   200 with a non-JSON body
    truncated   200, Content-Length larger than the partial JSON sent,
                then the connection closes
    empty       200, valid JSON but no content/text at all
    sse         200 text/event-stream: a correct OpenAI or Anthropic
                SSE stream (for clients that ask to stream upstream)
    slow        sleep `delay` seconds, then answer ok
    timeout     sleep `delay` seconds (default 75, past the gateway's
                60s upstream timeout), then answer ok if still connected
    reset       close the socket with RST, no response at all

Per-provider knobs (via /__control__/set): mode, sequence (consumed one
entry per hit, then falls back to mode; entries may be "500" or
{"mode": "slow", "delay": 2}), delay, reply, usage [prompt, completion],
retry_after.

Every provider hit is logged (path, auth headers, parsed body, mode used)
and exposed via /__control__/stats so a harness can assert exactly which
provider was tried, in what order, with what credentials.

Usage:  python3 mock_provider.py [--host 127.0.0.1] [--port 0]
Prints "PORT=<n>" on stdout once listening (port 0 = ephemeral).
"""

import argparse
import json
import socket
import struct
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ERROR_MODES = {400, 401, 402, 404, 409, 413, 422, 429, 500, 503, 529}
MODES = {"ok", "malformed", "truncated", "empty", "sse", "slow",
         "timeout", "reset"} | {str(s) for s in ERROR_MODES}


class Provider:
    def __init__(self, name):
        self.name = name
        self.mode = "ok"
        self.sequence = []
        self.delay = 0.0
        self.reply = f"hello from {name}"
        self.usage = [11, 7]          # [prompt/input, completion/output]
        self.retry_after = None
        self.hits = 0
        self.log = []

    def next_mode(self):
        if self.sequence:
            entry = self.sequence.pop(0)
            if isinstance(entry, dict):
                return entry.get("mode", "ok"), float(entry.get("delay", self.delay))
            return str(entry), self.delay
        return self.mode, self.delay

    def stats(self):
        return {
            "hits": self.hits,
            "mode": self.mode,
            "sequence_left": list(self.sequence),
            "log": self.log,
        }


class State:
    def __init__(self):
        self.lock = threading.Lock()
        self.providers = {}

    def provider(self, name):
        with self.lock:
            if name not in self.providers:
                self.providers[name] = Provider(name)
            return self.providers[name]

    def reset(self):
        with self.lock:
            self.providers = {}


STATE = State()


def openai_ok(p, model):
    return {
        "id": f"chatcmpl-mock-{p.name}",
        "object": "chat.completion",
        "created": int(time.time()),
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": p.reply},
            "finish_reason": "stop",
        }],
        "usage": {
            "prompt_tokens": p.usage[0],
            "completion_tokens": p.usage[1],
            "total_tokens": p.usage[0] + p.usage[1],
        },
    }


def anthropic_ok(p, model):
    return {
        "id": f"msg_mock_{p.name}",
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [{"type": "text", "text": p.reply}],
        "stop_reason": "end_turn",
        "stop_sequence": None,
        "usage": {"input_tokens": p.usage[0], "output_tokens": p.usage[1]},
    }


def error_body(protocol, status, name):
    msg = f"mock {name} injected fault {status}"
    if protocol == "anthropic":
        kind = {400: "invalid_request_error", 401: "authentication_error",
                403: "permission_error", 404: "not_found_error",
                429: "rate_limit_error", 529: "overloaded_error"}.get(status, "api_error")
        return {"type": "error", "error": {"type": kind, "message": msg}}
    kind = {400: "invalid_request_error", 401: "authentication_error",
            404: "invalid_request_error", 429: "rate_limit_error"}.get(status, "api_error")
    return {"error": {"message": msg, "type": kind, "param": None,
                      "code": "mock_fault"}}


def openai_sse(p, model):
    def chunk(delta, finish=None, usage=None):
        obj = {"id": f"chatcmpl-mock-{p.name}", "object": "chat.completion.chunk",
               "created": int(time.time()), "model": model,
               "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
        if usage is not None:
            obj["choices"] = []
            obj["usage"] = usage
        return f"data: {json.dumps(obj)}\n\n"
    parts = [chunk({"role": "assistant", "content": ""})]
    for word in p.reply.split(" "):
        parts.append(chunk({"content": word + " "}))
    parts.append(chunk({}, finish="stop"))
    parts.append(chunk({}, usage={"prompt_tokens": p.usage[0],
                                  "completion_tokens": p.usage[1],
                                  "total_tokens": p.usage[0] + p.usage[1]}))
    parts.append("data: [DONE]\n\n")
    return "".join(parts)


def anthropic_sse(p, model):
    def ev(name, obj):
        return f"event: {name}\ndata: {json.dumps(obj)}\n\n"
    parts = [
        ev("message_start", {"type": "message_start", "message": {
            "id": f"msg_mock_{p.name}", "type": "message", "role": "assistant",
            "model": model, "content": [], "stop_reason": None,
            "usage": {"input_tokens": p.usage[0], "output_tokens": 1}}}),
        ev("content_block_start", {"type": "content_block_start", "index": 0,
           "content_block": {"type": "text", "text": ""}}),
    ]
    for word in p.reply.split(" "):
        parts.append(ev("content_block_delta", {
            "type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": word + " "}}))
    parts.append(ev("content_block_stop",
                    {"type": "content_block_stop", "index": 0}))
    parts.append(ev("message_delta", {"type": "message_delta",
                    "delta": {"stop_reason": "end_turn", "stop_sequence": None},
                    "usage": {"output_tokens": p.usage[1]}}))
    parts.append(ev("message_stop", {"type": "message_stop"}))
    return "".join(parts)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):  # keep stdout clean for the harness
        pass

    # -- helpers ---------------------------------------------------------
    def send_bytes(self, status, body, content_type="application/json",
                   extra_headers=None):
        if isinstance(body, str):
            body = body.encode()
        try:
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            for k, v in (extra_headers or {}).items():
                self.send_header(k, str(v))
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass  # client (gateway) already gave up: that is the point
        self.close_connection = True

    def read_json(self):
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {"_unparsed": raw.decode("utf-8", "replace")}

    # -- routing ---------------------------------------------------------
    def do_GET(self):
        if self.path == "/__control__/health":
            self.send_bytes(200, json.dumps({"ok": True}))
        elif self.path == "/__control__/stats":
            with STATE.lock:
                stats = {n: p.stats() for n, p in STATE.providers.items()}
            self.send_bytes(200, json.dumps({"providers": stats}))
        else:
            self.send_bytes(404, json.dumps({"error": "no such mock route"}))

    def do_POST(self):
        if self.path.startswith("/__control__/"):
            self.control()
            return
        name, protocol = self.route_provider()
        if name is None:
            self.send_bytes(404, json.dumps(
                {"error": f"no mock provider route for {self.path}"}))
            return
        self.serve_provider(name, protocol)

    def route_provider(self):
        path = self.path.split("?")[0]
        if path.endswith("/v1/chat/completions"):
            prefix = path[: -len("/v1/chat/completions")]
            protocol = "openai"
        elif path.endswith("/v1/messages"):
            prefix = path[: -len("/v1/messages")]
            protocol = "anthropic"
        else:
            return None, None
        if prefix in ("", "/"):
            return "default", protocol
        if prefix.startswith("/p/") and "/" not in prefix[3:]:
            return prefix[3:], protocol
        return None, None

    def control(self):
        body = self.read_json()
        if self.path == "/__control__/reset":
            STATE.reset()
            self.send_bytes(200, json.dumps({"ok": True}))
            return
        if self.path == "/__control__/set":
            name = body.get("provider", "default")
            p = STATE.provider(name)
            with STATE.lock:
                if "mode" in body:
                    mode = str(body["mode"])
                    if mode not in MODES:
                        self.send_bytes(400, json.dumps(
                            {"error": f"unknown mode {mode!r}",
                             "modes": sorted(MODES)}))
                        return
                    p.mode = mode
                if "sequence" in body:
                    p.sequence = list(body["sequence"])
                if "delay" in body:
                    p.delay = float(body["delay"])
                if "reply" in body:
                    p.reply = str(body["reply"])
                if "usage" in body:
                    p.usage = [int(body["usage"][0]), int(body["usage"][1])]
                if "retry_after" in body:
                    p.retry_after = body["retry_after"]
            self.send_bytes(200, json.dumps({"ok": True, "provider": name}))
            return
        self.send_bytes(404, json.dumps({"error": "no such control route"}))

    def serve_provider(self, name, protocol):
        body = self.read_json()
        p = STATE.provider(name)
        with STATE.lock:
            mode, delay = p.next_mode()
            p.hits += 1
            p.log.append({
                "ts": time.time(),
                "path": self.path,
                "protocol": protocol,
                "mode_used": mode,
                "authorization": self.headers.get("Authorization"),
                "x_api_key": self.headers.get("x-api-key"),
                "anthropic_version": self.headers.get("anthropic-version"),
                "body": body,
            })
        model = body.get("model", "mock-model") if isinstance(body, dict) else "mock-model"

        if mode == "reset":
            # RST: no response bytes at all, like a crashed upstream.
            try:
                self.connection.setsockopt(
                    socket.SOL_SOCKET, socket.SO_LINGER,
                    struct.pack("ii", 1, 0))
            except OSError:
                pass
            self.close_connection = True
            try:
                self.connection.close()
            except OSError:
                pass
            return

        if mode in ("slow", "timeout"):
            time.sleep(delay if delay > 0 else (75 if mode == "timeout" else 2))
            mode = "ok"

        if mode == "ok":
            payload = openai_ok(p, model) if protocol == "openai" \
                else anthropic_ok(p, model)
            self.send_bytes(200, json.dumps(payload))
        elif mode == "sse":
            payload = openai_sse(p, model) if protocol == "openai" \
                else anthropic_sse(p, model)
            self.send_bytes(200, payload, "text/event-stream",
                            {"Cache-Control": "no-cache"})
        elif mode == "malformed":
            self.send_bytes(200, "this is {not json at all")
        elif mode == "empty":
            payload = ({"id": "chatcmpl-mock", "object": "chat.completion",
                        "model": model, "choices": [{"index": 0, "message":
                        {"role": "assistant", "content": ""},
                        "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 1, "completion_tokens": 0,
                                  "total_tokens": 1}}
                       if protocol == "openai" else
                       {"id": "msg_mock", "type": "message", "role": "assistant",
                        "model": model, "content": [], "stop_reason": "end_turn",
                        "usage": {"input_tokens": 1, "output_tokens": 0}})
            self.send_bytes(200, json.dumps(payload))
        elif mode == "truncated":
            full = json.dumps(openai_ok(p, model) if protocol == "openai"
                              else anthropic_ok(p, model)).encode()
            try:
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(full)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(full[: len(full) // 2])
                self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError):
                pass
            self.close_connection = True
        elif mode.isdigit():
            status = int(mode)
            headers = {}
            if p.retry_after is not None and status in (429, 503, 529):
                headers["Retry-After"] = p.retry_after
            self.send_bytes(status,
                            json.dumps(error_body(protocol, status, name)),
                            extra_headers=headers)
        else:  # pragma: no cover - control API validates modes
            self.send_bytes(500, json.dumps({"error": f"bad mode {mode}"}))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=0)
    args = ap.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    server.daemon_threads = True
    print(f"PORT={server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
