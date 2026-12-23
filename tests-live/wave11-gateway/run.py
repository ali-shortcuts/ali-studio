#!/usr/bin/env python3
"""Wave-11 gateway live proof (lane 5: parity + bug hunt).

Real processes, real HTTP, in this environment:

1. Case-sensitive keys: a virtual key works verbatim and the same
   key with its hex part uppercased is rejected (gateway-serve used
   to lowercase the whole Authorization line, which would have
   silently "repaired" the uppercased key back to the valid one and
   mangled any case-sensitive caller key).
2. OpenAI client -> Anthropic upstream: `user`, `metadata`,
   `service_tier`, and json_schema `response_format` cross-translate
   (metadata.user_id / standard_only / output_config.format), and
   Anthropic cache usage returns as correct OpenAI totals
   (20 uncached + 12 cache-read + 3 cache-creation = prompt 35).
3. Anthropic client -> Anthropic upstream: `top_k`, `metadata`,
   `service_tier`, `output_config` survive.
4. Streaming fragmented tool name + late id (OpenAI upstream ->
   Anthropic client): block start carries the full name and real id.
5. Quota race: quota of 2 requests/hour, 6 concurrent slow chats on
   one key -> exactly 2 admitted, 4 rejected 429 (in-flight
   reservations; before wave 11 all 6 passed pre-flight).
6. Framing hardening: conflicting duplicate Content-Length and
   Transfer-Encoding requests get 400, not a guess.

Usage:  python3 run.py [--skip-build]
"""

import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", str(ROOT / "target")))
ADMIN = "wave11-admin-token"
procs = []
seen = []          # (path, parsed body) the mock upstream received
seen_lock = threading.Lock()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def check(cond, label, detail=""):
    print(("PASS " if cond else "FAIL ") + label +
          (f" :: {detail}" if detail else ""), flush=True)
    if not cond:
        raise AssertionError(label + " " + detail)


class MockUpstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length) or b"{}")
        with seen_lock:
            seen.append((self.path, body))
        model = body.get("model", "")
        if model == "slow-1":
            time.sleep(0.8)
        if self.path.endswith("/chat/completions"):
            # OpenAI upstream: fragmented tool name, late id, stream.
            frames = [
                {"id": "chatcmpl-1", "object": "chat.completion.chunk",
                 "created": 1, "model": model,
                 "choices": [{"index": 0, "delta": {"role": "assistant"},
                              "finish_reason": None}]},
                {"id": "chatcmpl-1", "object": "chat.completion.chunk",
                 "created": 1, "model": model,
                 "choices": [{"index": 0, "finish_reason": None, "delta": {
                     "tool_calls": [{"index": 0, "type": "function",
                                     "function": {"name": "get_",
                                                  "arguments": ""}}]}}]},
                {"id": "chatcmpl-1", "object": "chat.completion.chunk",
                 "created": 1, "model": model,
                 "choices": [{"index": 0, "finish_reason": None, "delta": {
                     "tool_calls": [{"index": 0, "type": "function",
                                     "function": {"name": "weather",
                                                  "arguments": ""}}]}}]},
                {"id": "chatcmpl-1", "object": "chat.completion.chunk",
                 "created": 1, "model": model,
                 "choices": [{"index": 0, "finish_reason": None, "delta": {
                     "tool_calls": [{"index": 0, "id": "call_9",
                                     "type": "function",
                                     "function": {"arguments":
                                                  "{\"city\":\"Kabul\"}"}}]}}]},
                {"id": "chatcmpl-1", "object": "chat.completion.chunk",
                 "created": 1, "model": model,
                 "choices": [{"index": 0, "delta": {},
                              "finish_reason": "tool_calls"}]},
            ]
            payload = "".join(f"data: {json.dumps(f)}\n\n" for f in frames)
            payload += "data: [DONE]\n\n"
            data = payload.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        # Anthropic upstream reply with cache usage.
        reply = {
            "id": "msg_1", "type": "message", "role": "assistant",
            "model": model,
            "content": [{"type": "text", "text": "mock-ok"}],
            "stop_reason": "end_turn", "stop_sequence": None,
            "usage": {"input_tokens": 20, "output_tokens": 9,
                      "cache_read_input_tokens": 12,
                      "cache_creation_input_tokens": 3},
        }
        data = json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def request(port, method, path, body=None, headers=None, timeout=20):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    payload = json.dumps(body) if body is not None else None
    hdrs = {"Content-Type": "application/json"}
    hdrs.update(headers or {})
    conn.request(method, path, payload, hdrs)
    resp = conn.getresponse()
    data = resp.read().decode()
    result = (resp.status, {k.lower(): v for k, v in resp.getheaders()}, data)
    conn.close()
    return result


def raw_request(port, raw):
    with socket.create_connection(("127.0.0.1", port), timeout=10) as s:
        s.sendall(raw.encode())
        chunks = []
        while True:
            data = s.recv(65536)
            if not data:
                break
            chunks.append(data)
    return b"".join(chunks).decode(errors="replace")


def build():
    env = dict(os.environ)
    env["CARGO_BUILD_JOBS"] = os.environ.get("CARGO_BUILD_JOBS", "2")
    env["CARGO_TARGET_DIR"] = str(TARGET)
    cargo = str(Path.home() / ".cargo/bin/cargo")
    if not Path(cargo).exists():
        cargo = "cargo"
    cmd = [cargo, "build", "-p", "unified-gateway", "--bin", "gateway-serve"]
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=ROOT, env=env, check=True)


def start_gateway(work, name, mock_port, extra_env=None):
    port = free_port()
    keys = work / f"keys-{name}.json"
    config = {
        "providers": [
            {"id": "anth", "kind": "anthropic",
             "base_url": f"http://127.0.0.1:{mock_port}",
             "models": ["m1", "slow-1"], "priority": 10, "enabled": True},
            {"id": "oai", "kind": "openai",
             "base_url": f"http://127.0.0.1:{mock_port}",
             "models": ["m2"], "priority": 10, "enabled": True},
        ],
        "virtual_keys": {"file": str(keys), "required": True},
    }
    cfg_path = work / f"config-{name}.json"
    cfg_path.write_text(json.dumps(config))
    env = dict(os.environ, UNIFIED_CONFIG=str(cfg_path),
               GATEWAY_PORT=str(port),
               UNIFIED_GATEWAY_ADMIN_TOKEN=ADMIN,
               UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE=str(keys),
               UNIFIED_GATEWAY_REQUIRE_VIRTUAL_KEY="1",
               UNIFIED_USAGE_FILE=str(work / f"usage-{name}.jsonl"),
               UNIFIED_BUG_FILE=str(work / f"bugs-{name}.jsonl"),
               GATEWAY_RATE_BURST="1000", GATEWAY_RATE_PER_SEC="1000")
    env.update(extra_env or {})
    log = open(work / f"gw-{name}.out", "ab")
    p = subprocess.Popen([str(TARGET / "debug/gateway-serve")],
                         env=env, stdout=log, stderr=subprocess.STDOUT)
    procs.append(p)
    deadline = time.time() + 20
    while time.time() < deadline:
        try:
            status, _, _ = request(port, "GET", "/health", timeout=2)
            if status == 200:
                return port
        except OSError:
            time.sleep(0.1)
    raise RuntimeError(f"gateway {name} did not start")


def create_key(port):
    for _ in range(20):
        status, _, data = request(port, "POST", "/admin/virtual-keys",
                                  {"label": "wave11"},
                                  {"x-unified-token": ADMIN})
        assert status == 201, (status, data)
        key = json.loads(data)["key"]
        # Need at least one a-f letter so uppercasing changes the key.
        if any(c in "abcdef" for c in key):
            return key
    raise RuntimeError("could not mint a key with hex letters")


def main():
    if "--skip-build" not in sys.argv:
        build()
    work = Path(tempfile.mkdtemp(prefix="wave11-gateway-"))
    print("workdir", work, flush=True)
    mock = ThreadingHTTPServer(("127.0.0.1", 0), MockUpstream)
    mock_port = mock.server_address[1]
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        gw = start_gateway(work, "main", mock_port)
        key = create_key(gw)
        auth = {"Authorization": f"Bearer {key}"}

        # 1. Case-sensitive key.
        body = {"model": "m1", "max_tokens": 64,
                "messages": [{"role": "user", "content": "hi"}]}
        status, _, data = request(gw, "POST", "/v1/chat/completions",
                                  body, auth)
        check(status == 200, "virtual key works verbatim", data[:200])
        upper = "sk-" + key[3:].upper()
        assert upper != key
        status, _, data = request(
            gw, "POST", "/v1/chat/completions", body,
            {"Authorization": f"Bearer {upper}"})
        check(status in (401, 403),
              "uppercased-hex key is rejected (case preserved)",
              f"status={status} {data[:200]}")

        # 2. OpenAI -> Anthropic field translation + cache usage.
        schema = {"type": "object",
                  "properties": {"city": {"type": "string"}},
                  "required": ["city"], "additionalProperties": False}
        with seen_lock:
            seen.clear()
        status, _, data = request(gw, "POST", "/v1/chat/completions", {
            "model": "m1", "max_tokens": 64,
            "messages": [{"role": "user", "content": "weather?"}],
            "user": "user-42",
            "metadata": {"trace": "t1"},
            "service_tier": "default",
            "response_format": {"type": "json_schema",
                                "json_schema": {"name": "weather",
                                                "strict": True,
                                                "schema": schema}},
        }, auth)
        check(status == 200, "openai->anthropic structured request", data[:300])
        usage = json.loads(data)["usage"]
        check(usage["prompt_tokens"] == 35 and usage["total_tokens"] == 44
              and usage["prompt_tokens_details"]["cached_tokens"] == 12,
              "cache tokens counted in prompt/total", json.dumps(usage))
        with seen_lock:
            upstream = [b for p, b in seen if p.endswith("/messages")][-1]
        check(upstream.get("metadata", {}).get("user_id") == "user-42",
              "user -> metadata.user_id", json.dumps(upstream)[:300])
        check(upstream.get("service_tier") == "standard_only",
              "service_tier default -> standard_only",
              json.dumps(upstream)[:300])
        fmt = upstream.get("output_config", {}).get("format", {})
        check(fmt.get("type") == "json_schema" and fmt.get("schema") == schema,
              "json_schema -> output_config.format", json.dumps(fmt)[:300])

        # 3. Anthropic -> Anthropic preservation.
        with seen_lock:
            seen.clear()
        status, _, data = request(gw, "POST", "/v1/messages", {
            "model": "m1", "max_tokens": 64, "top_k": 40,
            "metadata": {"user_id": "user-7"},
            "service_tier": "standard_only",
            "output_config": {"format": {"type": "json_schema",
                                         "schema": schema}},
            "messages": [{"role": "user", "content": "hi"}],
        }, {"x-api-key": key, "anthropic-version": "2023-06-01"})
        check(status == 200, "anthropic preservation request", data[:300])
        with seen_lock:
            upstream = [b for p, b in seen if p.endswith("/messages")][-1]
        check(upstream.get("top_k") == 40
              and upstream.get("metadata", {}).get("user_id") == "user-7"
              and upstream.get("service_tier") == "standard_only"
              and upstream.get("output_config", {}).get("format", {})
                  .get("schema") == schema,
              "top_k/metadata/service_tier/output_config preserved",
              json.dumps(upstream)[:400])

        # 4. Fragmented streaming tool name + late id.
        raw = raw_request(gw, (
            "POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1\r\n"
            "Content-Type: application/json\r\n"
            f"x-api-key: {key}\r\n"
            "Content-Length: {len}\r\nConnection: close\r\n\r\n{body}"
        ).format(body=json.dumps({
            "model": "m2", "max_tokens": 64, "stream": True,
            "messages": [{"role": "user", "content": "weather in Kabul?"}],
            "tools": [{"name": "get_weather",
                       "input_schema": {"type": "object"}}],
        }), len=len(json.dumps({
            "model": "m2", "max_tokens": 64, "stream": True,
            "messages": [{"role": "user", "content": "weather in Kabul?"}],
            "tools": [{"name": "get_weather",
                       "input_schema": {"type": "object"}}],
        }))))
        check('"name":"get_weather"' in raw.replace(" ", "")
              or '"name": "get_weather"' in raw,
              "streamed tool block has full name", raw[:600])
        check("call_9" in raw, "streamed tool block has real id", raw[:600])
        check('"name":"get_"' not in raw.replace(" ", ""),
              "no partial-name tool block", raw[:600])

        # 6. Framing hardening.
        raw = raw_request(gw, (
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
            "Content-Type: application/json\r\n"
            "Content-Length: 2\r\nContent-Length: 999\r\n"
            "Connection: close\r\n\r\n{}"))
        check(" 400 " in raw.split("\r\n")[0],
              "conflicting Content-Length -> 400", raw[:200])
        raw = raw_request(gw, (
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
            "Content-Type: application/json\r\n"
            "Transfer-Encoding: chunked\r\n"
            "Connection: close\r\n\r\n2\r\n{}\r\n0\r\n\r\n"))
        check(" 400 " in raw.split("\r\n")[0],
              "Transfer-Encoding -> 400 (explicit, not guessed)", raw[:200])

        # 5. Quota race on a quota-capped gateway.
        gwq = start_gateway(work, "quota", mock_port,
                            {"GATEWAY_QUOTA_REQUESTS": "2"})
        qkey = create_key(gwq)
        results = []

        def slow_chat():
            status, _, _ = request(
                gwq, "POST", "/v1/chat/completions",
                {"model": "slow-1", "max_tokens": 16,
                 "messages": [{"role": "user", "content": "hi"}]},
                {"Authorization": f"Bearer {qkey}"}, timeout=30)
            results.append(status)

        threads = [threading.Thread(target=slow_chat) for _ in range(6)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        check(results.count(200) == 2 and results.count(429) == 4,
              "quota race: exactly 2 of 6 concurrent admitted",
              str(sorted(results)))
        print("ALL WAVE11 GATEWAY LIVE CHECKS PASSED", flush=True)
    finally:
        for p in procs:
            p.terminate()
        mock.shutdown()


if __name__ == "__main__":
    main()
