#!/usr/bin/env python3
"""Mock unified gateway + webchat static host for the wave10 webchat harness.

Serves the real webchat/ assets under /chat/ (the route the binary is
expected to use) and an OpenAI-shaped gateway:
  GET  /v1/models            gateway + website rows, one embedding-only row
  POST /v1/chat/completions  SSE stream: reasoning, content, usage, [DONE];
                             agent mode (tools present) first emits a
                             fragmented calculate tool call, then, once a
                             tool result comes back, a final answer.
Auth: "Bearer wrong-key" -> 401 (any other/no key accepted; mock only).
Stdlib only. Usage: mock_gateway.py [port]   (default 18787)
"""
import json
import os
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", "webchat"))
PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 18787

MODELS = {
    "object": "list",
    "data": [
        {"id": "openai/gpt-4o-mini", "object": "model", "owned_by": "openai",
         "capabilities": ["chat"]},
        {"id": "ollama/llama3.1:8b", "object": "model", "owned_by": "ollama",
         "capabilities": ["chat"]},
        {"id": "openai/text-embedding-3-small", "object": "model",
         "owned_by": "openai", "capabilities": ["embedding"],
         "embedding_dimensions": 1536},
        {"id": "duckai/gpt-4o-mini", "object": "model", "owned_by": "duckai",
         "capabilities": ["chat"]},
        {"id": "gemma/gemma-3-27b", "object": "model", "owned_by": "gemma",
         "capabilities": ["chat"]},
        {"id": "arena/claude-sonnet", "object": "model", "owned_by": "arena",
         "capabilities": ["chat"]},
    ],
}

CONTENT_TYPES = {".html": "text/html; charset=utf-8",
                 ".css": "text/css; charset=utf-8",
                 ".js": "text/javascript; charset=utf-8"}


def chunk(model, delta, finish=None, usage=None):
    obj = {"id": "chatcmpl-mock", "object": "chat.completion.chunk",
           "created": 1700000000, "model": model,
           "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
    if usage is not None:
        obj["choices"] = []
        obj["usage"] = usage
    return "data: " + json.dumps(obj) + "\n\n"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_json(self, status, obj):
        body = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def authed(self):
        if self.headers.get("Authorization") == "Bearer wrong-key":
            self.send_json(401, {"error": {"message": "invalid virtual key",
                                           "type": "authentication_error",
                                           "code": "virtual_key_invalid"}})
            return False
        return True

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/healthz":
            return self.send_json(200, {"ok": True})
        if path == "/v1/models":
            if self.authed():
                return self.send_json(200, MODELS)
            return
        if path in ("/chat", "/chat/"):
            path = "/chat/index.html"
        if path.startswith("/chat/"):
            name = os.path.basename(path)
            full = os.path.join(ROOT, name)
            if name and os.path.isfile(full):
                data = open(full, "rb").read()
                self.send_response(200)
                self.send_header("Content-Type",
                                 CONTENT_TYPES.get(os.path.splitext(name)[1],
                                                   "application/octet-stream"))
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return
        self.send_json(404, {"error": {"message": "not found"}})

    def do_POST(self):
        if self.path.split("?")[0] != "/v1/chat/completions":
            return self.send_json(404, {"error": {"message": "not found"}})
        if not self.authed():
            return
        length = int(self.headers.get("Content-Length") or 0)
        req = json.loads(self.rfile.read(length) or b"{}")
        model = req.get("model", "mock")
        messages = req.get("messages", [])
        has_tools = bool(req.get("tools"))
        tool_result = next((m for m in reversed(messages)
                            if m.get("role") == "tool"), None)
        images = sum(1 for m in messages if isinstance(m.get("content"), list)
                     for p in m["content"] if p.get("type") == "image_url")
        last_user = ""
        for m in reversed(messages):
            if m.get("role") == "user":
                c = m.get("content")
                last_user = c if isinstance(c, str) else " ".join(
                    p.get("text", "") for p in c if p.get("type") == "text")
                break

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()

        def emit(text):
            self.wfile.write(text.encode())
            self.wfile.flush()
            time.sleep(0.01)

        emit(chunk(model, {"role": "assistant", "reasoning_content": "thinking "}))
        emit(chunk(model, {"reasoning_content": "about it"}))
        if has_tools and tool_result is None:
            emit(chunk(model, {"tool_calls": [{
                "index": 0, "id": "call_mock_1", "type": "function",
                "function": {"name": "calculate",
                             "arguments": "{\"expression\": \"6*7"}}]}))
            emit(chunk(model, {"tool_calls": [{
                "index": 0, "function": {"arguments": "+2\"}"}}]}))
            emit(chunk(model, {}, finish="tool_calls"))
        else:
            if tool_result is not None:
                text = "Tool result received: %s. So 6*7+2 = 44." % tool_result.get("content", "")
            else:
                text = "Mock reply to: %s" % (last_user[:80] or "(empty)")
                if images:
                    text += " [saw %d image attachment(s)]" % images
            for i in range(0, len(text), 12):
                emit(chunk(model, {"content": text[i:i + 12]}))
            emit(chunk(model, {}, finish="stop"))
        emit(chunk(model, {}, usage={"prompt_tokens": 21, "completion_tokens": 9,
                                     "total_tokens": 30}))
        emit("data: [DONE]\n\n")


if __name__ == "__main__":
    print("mock gateway on http://127.0.0.1:%d/chat/ (assets: %s)" % (PORT, ROOT))
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
