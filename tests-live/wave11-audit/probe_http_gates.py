#!/usr/bin/env python3
"""Wave 11 adversarial audit probe (lane 14): HTTP auth/origin/framing gates.

Spawns the built unified binary on a scratch port with a scratch data dir,
sends raw HTTP/1.1 requests, prints one status line per case, and kills the
server. Read-only against the repo; all state lives in a temp dir.

Usage: python3 tests-live/wave11-audit/probe_http_gates.py [path-to-unified]
Default binary: target/release/unified (the wave-10 build at audit time).
"""
import json
import os
import socket
import subprocess
import sys
import tempfile
import time

PORT = 18787
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, "target/release/unified")


def req(raw: str) -> str:
    s = socket.create_connection(("127.0.0.1", PORT), timeout=5)
    s.sendall(raw.encode())
    out = b""
    try:
        while True:
            d = s.recv(65536)
            if not d:
                break
            out += d
    except OSError:
        pass
    s.close()
    return out.decode(errors="replace").split("\r\n")[0]


def main() -> int:
    with tempfile.TemporaryDirectory() as td:
        data = os.path.join(td, "data")
        os.makedirs(data)
        cfg = {
            "port": PORT,
            "data_dir": data,
            "bug_monitor_path": os.path.join(data, "bugs.jsonl"),
            "providers": [{
                "id": "builtin-echo", "kind": "echo", "base_url": "",
                "models": ["echo-1"], "priority": 1000, "enabled": True,
            }],
            "news_feeds": [],
        }
        cfg_path = os.path.join(td, "cfg.json")
        with open(cfg_path, "w") as f:
            json.dump(cfg, f)
        proc = subprocess.Popen(
            [BIN, "serve", f"--config={cfg_path}", "--no-companion"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            for _ in range(50):
                try:
                    if "200" in req("GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"):
                        break
                except OSError:
                    time.sleep(0.2)
            tok = open(os.path.join(data, "admin-token.txt")).read().strip()
            body = json.dumps({"model": "echo-1",
                               "messages": [{"role": "user", "content": "hi"}]})
            cases = [
                ("health ok", "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("health evil host", "GET /health HTTP/1.1\r\nHost: evil.example\r\n\r\n"),
                ("health no host", "GET /health HTTP/1.1\r\n\r\n"),
                ("dup host evil-first",
                 "GET /health HTTP/1.1\r\nHost: evil.example\r\nHost: 127.0.0.1\r\n\r\n"),
                ("dup host loop-first",
                 "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nHost: evil.example\r\n\r\n"),
                ("admin no token", "GET /admin/config HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("admin token",
                 f"GET /admin/config HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Unified-Token: {tok}\r\n\r\n"),
                ("admin encoded slash", "GET /admin%2fconfig HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("admin dotdot", "GET /chat/../admin/config HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("admin double slash", "GET //admin/config HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("chat traversal", "GET /chat/../../etc/passwd HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("chat unauthenticated",
                 f"POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 f"Content-Length: {len(body)}\r\n\r\n{body}"),
                ("chat cross-origin",
                 "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Origin: https://evil.example\r\nContent-Length: 2\r\n\r\n{}"),
                ("chat origin null",
                 "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Origin: null\r\nContent-Length: 2\r\n\r\n{}"),
                ("models cross-origin GET",
                 "GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Origin: https://evil.example\r\n\r\n"),
                ("metrics no token", "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("virtual-keys no token",
                 "GET /admin/virtual-keys HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                ("oversized content-length",
                 "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Content-Length: 99999999\r\n\r\n"),
                ("chunked rejected",
                 "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n"),
                ("duplicate content-length",
                 "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}"),
                ("origin userinfo trick",
                 "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Origin: http://127.0.0.1@evil.example\r\nContent-Length: 2\r\n\r\n{}"),
                ("origin *.localhost",
                 "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                 "Origin: http://evil.localhost:9999\r\nContent-Length: 2\r\n\r\n{}"),
            ]
            for name, raw in cases:
                try:
                    print(f"{name} => {req(raw)}")
                except OSError as e:
                    print(f"{name} ERR {e}")
            bugs = open(os.path.join(data, "bugs.jsonl")).read()
            print("admin token present in bugs.jsonl:", tok in bugs)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
    return 0


if __name__ == "__main__":
    sys.exit(main())
