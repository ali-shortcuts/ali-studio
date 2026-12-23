#!/usr/bin/env python3
"""Wave-11 perf mock provider (carried over from wave10-perf, queue 1024).

Perf mock provider (stdlib only, separate process from the load gen).

Endpoints (all under any optional /p/<name>/ prefix):
  POST .../v1/chat/completions   OpenAI shape; stream:true -> timed SSE
  POST .../v1/embeddings         OpenAI shape, deterministic 384-dim vectors
  POST /__control__/set          {delay_ms, chunk_ms, chunks, reply}
  GET  /__control__/stats        hit counts
Prints PORT=<n> once listening.
"""
import argparse
import json
import socket
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

CFG = {"delay_ms": 0, "chunk_ms": 25, "chunks": 20, "reply": "salam perf reply"}
LOCK = threading.Lock()
HITS = {"chat": 0, "stream": 0, "embeddings": 0}
DIM = 384
VECTOR = [round(((i * 37) % 100) / 100.0 - 0.5, 4) for i in range(DIM)]


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 1024
    allow_reuse_address = True


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _json(self, status, obj):
        body = json.dumps(obj).encode()
        try:
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)
        except OSError:
            pass
        self.close_connection = True

    def _read(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n) if n else b""
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def do_GET(self):
        if self.path == "/__control__/stats":
            with LOCK:
                self._json(200, {"hits": dict(HITS), "cfg": dict(CFG)})
        elif self.path == "/__control__/health":
            self._json(200, {"ok": True})
        else:
            self._json(404, {"error": "no route"})

    def do_POST(self):
        if self.path == "/__control__/set":
            body = self._read()
            with LOCK:
                for k in CFG:
                    if k in body:
                        CFG[k] = body[k]
                cfg = dict(CFG)
            self._json(200, {"ok": True, "cfg": cfg})
            return
        body = self._read()
        with LOCK:
            cfg = dict(CFG)
        if cfg["delay_ms"]:
            time.sleep(cfg["delay_ms"] / 1000.0)
        path = self.path.split("?")[0]
        if path.endswith("/v1/chat/completions"):
            model = body.get("model", "perf-1")
            if body.get("stream"):
                with LOCK:
                    HITS["stream"] += 1
                self._stream(model, cfg)
            else:
                with LOCK:
                    HITS["chat"] += 1
                self._json(200, {
                    "id": "chatcmpl-perf", "object": "chat.completion",
                    "created": int(time.time()), "model": model,
                    "choices": [{"index": 0, "finish_reason": "stop",
                                 "message": {"role": "assistant",
                                             "content": cfg["reply"]}}],
                    "usage": {"prompt_tokens": 11, "completion_tokens": 7,
                              "total_tokens": 18}})
        elif path.endswith("/v1/embeddings"):
            with LOCK:
                HITS["embeddings"] += 1
            inp = body.get("input", "")
            items = inp if isinstance(inp, list) else [inp]
            self._json(200, {
                "object": "list", "model": body.get("model", "perf-embed"),
                "data": [{"object": "embedding", "index": i,
                          "embedding": VECTOR} for i in range(len(items))],
                "usage": {"prompt_tokens": 3 * len(items),
                          "total_tokens": 3 * len(items)}})
        else:
            self._json(404, {"error": f"no mock route {path}"})

    def _stream(self, model, cfg):
        try:
            self.connection.setsockopt(socket.IPPROTO_TCP,
                                       socket.TCP_NODELAY, 1)
        except OSError:
            pass

        def chunk(delta, finish=None, usage=None):
            obj = {"id": "chatcmpl-perf", "object": "chat.completion.chunk",
                   "created": int(time.time()), "model": model,
                   "choices": [{"index": 0, "delta": delta,
                                "finish_reason": finish}]}
            if usage is not None:
                obj["choices"] = []
                obj["usage"] = usage
            return f"data: {json.dumps(obj)}\n\n".encode()

        try:
            head = ("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n"
                    "Cache-Control: no-cache\r\nConnection: close\r\n\r\n")
            self.wfile.write(head.encode())
            self.wfile.write(chunk({"role": "assistant", "content": ""}))
            self.wfile.flush()
            for i in range(cfg["chunks"]):
                if i:
                    time.sleep(cfg["chunk_ms"] / 1000.0)
                self.wfile.write(chunk({"content": f"tok{i} "}))
                self.wfile.flush()
            self.wfile.write(chunk({}, finish="stop"))
            self.wfile.write(chunk({}, usage={"prompt_tokens": 11,
                                              "completion_tokens": 7,
                                              "total_tokens": 18}))
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except OSError:
            pass
        self.close_connection = True


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=0)
    args = ap.parse_args()
    srv = Server(("127.0.0.1", args.port), Handler)
    print(f"PORT={srv.server_address[1]}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
