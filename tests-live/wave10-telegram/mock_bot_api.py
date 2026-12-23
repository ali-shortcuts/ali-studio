#!/usr/bin/env python3
"""Mock Telegram Bot API (getMe/getChat/getChatMemberCount) for lane 16.
Fake token only; the token path segment is never logged."""
import json, threading, urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass  # never log paths (they carry tokens)
    def do_GET(self):
        method = self.path.rsplit("/", 1)[-1].split("?")[0]
        data = {"getMe": {"id": 1, "is_bot": True, "username": "ali_test_bot"},
                "getChat": {"id": -100123, "type": "supergroup", "title": "Own group"},
                "getChatMemberCount": 128}.get(method)
        body = json.dumps({"ok": data is not None, "result": data}).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json")
        self.end_headers(); self.wfile.write(body)

srv = HTTPServer(("127.0.0.1", 0), H)
threading.Thread(target=srv.serve_forever, daemon=True).start()
base = f"http://127.0.0.1:{srv.server_port}/botFAKE-TOKEN-FOR-MOCK-ONLY"
for method in ("getMe", "getChat", "getChatMemberCount"):
    with urllib.request.urlopen(f"{base}/{method}", timeout=5) as r:
        out = json.load(r)
    assert out["ok"], method
    print(f"PASS mock Bot API {method}: {out['result']}")
srv.shutdown()
print("ALL PASS mock_bot_api")
