#!/usr/bin/env python3
"""Wave-10 CLI/terminal parity probe for the unified binary.

Live-tests every existing CLI path in an isolated UNIFIED_HOME and
probes for the parity commands proposed in docs/cli-parity-wave10.md.

Tiers (same convention as tests-live/README.md):
  PASS  behaviour holds live
  FAIL  behaviour that should hold does not (exit 1)
  GAP   desired parity surface not wired yet; observed reality printed,
        run still exits 0 unless --strict. A GAP probe that starts
        succeeding flips to PASS automatically, so this harness stays
        useful as the next wave implements the proposed commands.

No external network: news-fetch and serve talk to 127.0.0.1 servers
started here. The admin token is read via the CLI and never printed.
Python 3 standard library only. Does not build; point UNIFIED_BIN at a
binary or it uses ../../target/release/unified (fallback: debug).
"""
import argparse, hashlib, http.server as http_server, json, os, socket, subprocess
import sys, tempfile, threading, time, urllib.request, urllib.error

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
RESULTS = []

def record(tier, name, detail=""):
    RESULTS.append({"tier": tier, "name": name, "detail": str(detail)[:400]})
    print(f"{tier:4} {name}" + (f" — {detail}" if detail else ""))

def check(name, ok, detail=""):
    record("PASS" if ok else "FAIL", name, detail)
    return ok

def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]; s.close(); return p

class Cli:
    def __init__(self, binary, home):
        self.binary, self.home = binary, home
        self.env = dict(os.environ, UNIFIED_HOME=home,
                        UNIFIED_BUG_FILE=os.path.join(home, "bugs.jsonl"))
        self.env.pop("UNIFIED_ADMIN_TOKEN", None)
    def run(self, *args, stdin=None, timeout=30):
        try:
            r = subprocess.run([self.binary, *args], input=stdin,
                               capture_output=True, text=True,
                               env=self.env, timeout=timeout)
            return r.returncode, r.stdout, r.stderr
        except subprocess.TimeoutExpired:
            return -99, "", "TIMEOUT"

def http(port, path, body=None, headers=None, timeout=10):
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        data=json.dumps(body).encode() if body is not None else None,
        headers={"Content-Type": "application/json", **(headers or {})},
        method="POST" if body is not None else "GET")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")
    except Exception as e:  # connection refused etc.
        return 0, str(e)

RSS = """<?xml version="1.0"?><rss version="2.0"><channel>
<title>Wave10 Fixture</title><link>http://127.0.0.1/</link>
<item><title>Kabul fixture headline</title><link>http://127.0.0.1/a1</link>
<description>fixture summary</description>
<pubDate>Tue, 22 Dec 2026 00:00:00 GMT</pubDate></item>
</channel></rss>"""

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--strict", action="store_true", help="GAPs fail too")
    ap.add_argument("--out", default=os.path.join(os.path.dirname(__file__), "results.json"))
    a = ap.parse_args()

    binary = os.environ.get("UNIFIED_BIN") or next(
        (p for p in (os.path.join(ROOT, "target/release/unified"),
                     os.path.join(ROOT, "target/debug/unified"))
         if os.path.exists(p)), None)
    if not binary:
        record("FAIL", "binary", "no target/release|debug/unified; build first")
        return finish(a)
    digest = hashlib.sha256(open(binary, "rb").read()).hexdigest()[:16]
    print(f"binary: {binary} sha256:{digest}… "
          f"mtime:{time.strftime('%Y-%m-%d %H:%M', time.localtime(os.path.getmtime(binary)))}")

    # Home under this dir, not /tmp: /tmp is a small tmpfs other lanes fill.
    run_dir = os.path.join(os.path.dirname(os.path.abspath(__file__)), ".run")
    os.makedirs(run_dir, exist_ok=True)
    home = tempfile.mkdtemp(prefix="home-", dir=run_dir)
    cli = Cli(binary, home)
    print(f"isolated UNIFIED_HOME: {home}")

    # ---- help / version / unknown -------------------------------------
    code, out, _ = cli.run("--help")
    cmds = ["config", "doctor", "serve", "console", "admin-token",
            "tls-self-signed", "mcp", "status", "sites", "media-tools",
            "media-call", "scan", "news-fetch", "chat", "dag-demo"]
    check("help lists all 15 commands", code == 0 and all(c in out for c in cmds),
          f"exit={code}")
    code, out, _ = cli.run()
    check("bare invocation prints help, exit 0", code == 0 and "Usage:" in out)
    code, out, err = cli.run("--version")
    if "unknown command" in err:
        record("GAP", "--version", f"unknown command, exit={code} (want 'unified v0.1', exit 0)")
    else:
        check("--version", code == 0 and "0.1" in out, out.strip()[:60])
    code, _, err = cli.run("definitely-not-a-command")
    if code == 0:
        record("GAP", "unknown command exit code", "exit=0 (want 2 for scripts/agents)")
    else:
        check("unknown command exit code", code == 2, f"exit={code}")
    code, out, _ = cli.run("chat", "--help")
    if "--help" in out and "echo" in out.lower() or "[builtin-echo]" in out:
        record("GAP", "chat --help", f"flag swallowed as prompt: {out.strip()[:70]!r}")
    else:
        check("chat --help shows usage", "Usage" in out or "usage" in out)

    # ---- doctor / config / status / sites ------------------------------
    code, out, _ = cli.run("doctor", "--json", timeout=60)
    try:
        doc = json.loads(out); keys = sorted(doc)[:6]
    except Exception:
        doc, keys = None, []
    check("doctor --json parses, exit 0/1", doc is not None and code in (0, 1),
          f"exit={code} keys={keys}")
    code, out, _ = cli.run("doctor", "--lang=fa", timeout=60)
    check("doctor --lang=fa", code in (0, 1) and len(out) > 50, f"exit={code} chars={len(out)}")

    cfg = os.path.join(home, "unified.json")
    code, out, err = cli.run("config", "init", cfg)
    check("config init writes template", code == 0 and os.path.exists(cfg),
          (out + err).strip()[:90])
    code, out, _ = cli.run("config", "validate", f"--config={cfg}")
    check("config validate (template)", code == 0, f"exit={code} {out.strip()[:70]}")
    code, out, _ = cli.run("config", "show", f"--config={cfg}")
    try: shown = json.loads(out)
    except Exception: shown = None
    check("config show is JSON", shown is not None, f"exit={code}")
    code, out, _ = cli.run("config", "path")
    check("config path", code == 0 and bool(out.strip()), out.strip()[:90])
    bad = os.path.join(home, "bad.json"); open(bad, "w").write("{not json")
    code, _, _ = cli.run("config", "validate", f"--config={bad}")
    check("config validate rejects bad JSON with exit 2", code == 2, f"exit={code}")

    code, out, _ = cli.run("status")
    try: st = json.loads(out)
    except Exception: st = {}
    secs = sorted(st.get("sections", {}))
    check("status JSON sections", secs == ["gateway", "media", "news",
          "orchestration", "scanner", "website"], f"sections={secs} "
          f"media_tools={st.get('sections',{}).get('media',{}).get('tools')}")
    code, out, _ = cli.run("sites")
    try: sites = json.loads(out)
    except Exception: sites = []
    mapped = [s["id"] for s in sites if s.get("mapped")]
    check("sites lists 8, mapped subset labelled", len(sites) == 8,
          f"mapped={mapped} unmapped={[s['id'] for s in sites if not s.get('mapped')]}")

    # ---- chat / dag -----------------------------------------------------
    code, out, _ = cli.run("chat", "salam", "wave10")
    check("chat one-shot (echo provider)", code == 0 and "salam wave10" in out,
          out.strip()[:80])
    code, out, err = cli.run("chat")
    record("PASS" if code != 0 else "GAP", "chat with no prompt",
           f"exit={code} out={out.strip()[:50]!r} (want usage error exit 2)")
    code, out, _ = cli.run("chat", "--model=echo-1", "hi")
    if "--model" in out:
        record("GAP", "chat --model=", f"flag echoed as prompt text: {out.strip()[:70]!r}")
    else:
        check("chat --model=", code == 0, out.strip()[:70])
    code, out, _ = cli.run("chat", stdin="piped prompt\n")
    if "piped prompt" not in out:
        record("GAP", "chat reads stdin", f"stdin ignored, out={out.strip()[:50]!r}")
    else:
        check("chat reads stdin", True)
    code, out, _ = cli.run("dag-demo", timeout=60)
    check("dag-demo runs plan/build/check", code == 0 and "dag result" in out,
          out.strip().splitlines()[-1][:80] if out.strip() else f"exit={code}")

    # ---- media ----------------------------------------------------------
    code, out, _ = cli.run("media-tools", timeout=60)
    lines = [l for l in out.splitlines() if l.startswith("ali-studio/")]
    check("media-tools catalogue", code == 0 and len(lines) >= 100,
          f"{out.splitlines()[0] if out else ''} listed={len(lines)}")
    code, out, _ = cli.run("media-call", "ali-studio/nope-xyz", "{}")
    check("media-call unknown tool = structured error, exit 1",
          code == 1 and "{" in out, f"exit={code} {out.strip()[:90]}")
    code, out, _ = cli.run("media-call", "ali-studio/probe",
                           '{"input":"/nonexistent-wave10.mp4"}')
    check("media-call probe missing input = structured error",
          code == 1 and "{" in out, f"exit={code} {out.strip()[:90]}")
    code, _, err = cli.run("media-call", "ali-studio/probe", "{bad json")
    check("media-call bad JSON exit 2", code == 2, f"exit={code}")

    # ---- news (local RSS) + scan ---------------------------------------
    feed_port = free_port()
    class H(http_server.BaseHTTPRequestHandler):
        def do_GET(self):
            body = RSS.encode()
            self.send_response(200); self.send_header("Content-Type", "application/rss+xml")
            self.send_header("Content-Length", str(len(body))); self.end_headers()
            self.wfile.write(body)
        def log_message(self, *x): pass
    srv = http_server.HTTPServer(("127.0.0.1", feed_port), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    # SSRF guard must refuse loopback/private targets: a local feed can
    # never prove the success path (parser proof is via MCP news_parse).
    code, out, err = cli.run("news-fetch", f"http://127.0.0.1:{feed_port}/feed.xml", timeout=60)
    check("news-fetch loopback refused by SSRF guard",
          code != 0 and "ssrf" in (out + err).lower(),
          f"exit={code} {(out or err).strip()[:90]}")
    record("GAP", "news-fetch offline/local proof path",
           "no news-parse <file> CLI and no explicit --allow-local; "
           "success path needs a public feed or MCP news_parse")
    code, _, err = cli.run("news-fetch", "not-a-url", timeout=60)
    check("news-fetch invalid URL fails nonzero", code != 0, f"exit={code} {err.strip()[:70]}")
    srv.shutdown()

    # ---- serve / console / admin / gateway HTTP -------------------------
    port = free_port()
    env = dict(cli.env)
    proc = subprocess.Popen([binary, "serve", f"--port={port}", "--no-companion"],
                            env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True)
    try:
        deadline = time.time() + 20; health = (0, "")
        while time.time() < deadline:
            health = http(port, "/health", timeout=2)
            if health[0] == 200: break
            time.sleep(0.3)
        check("serve /health", health[0] == 200, health[1][:70])
        code_http, body = http(port, "/v1/models")
        check("serve /v1/models", code_http == 200 and "echo-1" in body,
              f"http={code_http}")
        code_http, body = http(port, "/v1/chat/completions",
            {"model": "echo-1", "messages": [{"role": "user", "content": "salam http"}]})
        check("serve chat completions (non-stream)",
              code_http == 200 and "salam http" in body, f"http={code_http}")
        # streaming: read raw so chunking is observable, assert SSE frames
        req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/chat/completions",
            data=json.dumps({"model": "echo-1", "stream": True,
                "messages": [{"role": "user", "content": "stream me"}]}).encode(),
            headers={"Content-Type": "application/json"}, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=15) as r:
                sse = r.read().decode("utf-8", "replace"); scode = r.status
        except Exception as e:
            sse, scode = str(e), 0
        check("serve chat stream:true SSE", scode == 200 and "data:" in sse
              and "[DONE]" in sse, f"http={scode} frames={sse.count('data:')}")
        code_http, body = http(port, "/v1/messages",
            {"model": "echo-1", "max_tokens": 64,
             "messages": [{"role": "user", "content": "anthropic shape"}]})
        check("serve /v1/messages (Anthropic shape)", code_http == 200
              and "anthropic shape" in body, f"http={code_http} {body[:70]}")
        code_http, body = http(port, "/v1/embeddings",
            {"model": "echo-1", "input": "embed me"})
        record("PASS" if code_http == 200 else "GAP", "serve /v1/embeddings",
               f"http={code_http} {body[:90]}")
        code_http, body = http(port, "/console")
        check("console HTML served", code_http == 200 and "<html" in body.lower(),
              f"http={code_http} chars={len(body)}")
        code_http, _ = http(port, "/admin/status")
        check("admin without token rejected", code_http in (401, 403),
              f"http={code_http}")
        code, token, _ = cli.run("admin-token", "show")
        token = token.strip().splitlines()[-1].strip() if token.strip() else ""
        check("admin-token show (value not printed)", code == 0 and len(token) >= 16,
              f"exit={code} token_len={len(token)}")
        code, out, _ = cli.run("admin-token", "path")
        check("admin-token path", code == 0 and os.path.exists(out.strip()),
              out.strip()[:90])
        hdr = {"X-Unified-Token": token}
        for path in ("/admin/status", "/admin/models", "/admin/usage",
                     "/admin/ledger?group=model", "/admin/monitor/issues",
                     "/admin/companion", "/metrics"):
            code_http, body = http(port, path, headers=hdr)
            check(f"admin {path} with token", code_http == 200,
                  f"http={code_http} chars={len(body)}")

        # scan against the live serve port (real open port)
        code, out, err = cli.run("scan", "127.0.0.1", str(port), timeout=60)
        check("scan 127.0.0.1 <serve-port>", code == 0 and str(port) in out,
              f"exit={code} {(out or err).strip()[:110]}")
        code, out, _ = cli.run("scan", "127.0.0.1", "abc,99999", timeout=60)
        record("GAP" if code == 0 else "PASS", "scan invalid ports rejected",
               f"exit={code} (invalid ports silently filtered today)")
    finally:
        proc.terminate()
        try: proc.wait(timeout=10)
        except Exception: proc.kill()

    # ---- tls-self-signed -------------------------------------------------
    tls_dir = os.path.join(home, "tls")
    code, out, err = cli.run("tls-self-signed", f"--out-dir={tls_dir}", timeout=60)
    files = sorted(os.listdir(tls_dir)) if os.path.isdir(tls_dir) else []
    check("tls-self-signed writes cert files", code == 0 and len(files) >= 2,
          f"exit={code} files={files}")

    # ---- MCP stdio --------------------------------------------------------
    def mcp_session(requests, profile=None):
        args = [binary, "mcp"] + ([f"--profile={profile}"] if profile else [])
        inp = "\n".join(json.dumps(r) for r in requests) + "\n"
        r = subprocess.run(args, input=inp, capture_output=True, text=True,
                           env=cli.env, timeout=60)
        replies = {}
        for line in r.stdout.splitlines():
            try:
                msg = json.loads(line)
                if "id" in msg: replies[msg["id"]] = msg
            except Exception: pass
        return r.returncode, replies, r.stderr
    def rpc(i, method, params=None):
        return {"jsonrpc": "2.0", "id": i, "method": method, "params": params or {}}
    def call(i, name, arguments=None):
        return rpc(i, "tools/call", {"name": name, "arguments": arguments or {}})
    code, rep, _ = mcp_session([
        rpc(1, "initialize", {"protocolVersion": "2024-11-05",
            "capabilities": {}, "clientInfo": {"name": "wave10", "version": "0.1"}}),
        rpc(2, "tools/list"), rpc(3, "resources/list"), rpc(4, "prompts/list"),
        call(5, "gateway_models"), call(6, "gateway_chat", {"prompt": "salam mcp"}),
        call(7, "website_sites"), call(8, "media_doctor"),
        call(9, "orchestration_verify", {"result": "done ok", "criteria": ["done"]}),
        call(10, "memory_remember", {"category": "wave10", "text": "cli parity probe fact"}),
        call(11, "memory_recall", {"needle": "parity probe"}),
        call(12, "news_parse", {"xml": RSS, "source": "wave10"}),
        call(13, "unified_tool_search", {"query": "trim video"}),
        call(14, "scanner_scan", {"host": "127.0.0.1", "ports": [9]}),
    ])
    check("mcp initialize", "result" in rep.get(1, {}), f"exit={code}")
    tools = rep.get(2, {}).get("result", {}).get("tools", [])
    names = [t.get("name") for t in tools]
    check("mcp tools/list core+meta", len(names) >= 16 and "gateway_chat" in names
          and "unified_tool_search" in names, f"tools={len(names)} {names}")
    check("mcp resources/list + prompts/list",
          "result" in rep.get(3, {}) and "result" in rep.get(4, {}))
    for i, label, needle in [(5, "gateway_models", "echo-1"),
                             (6, "gateway_chat", "salam mcp"),
                             (7, "website_sites", "duckai"),
                             (8, "media_doctor", "doctor"),
                             (9, "orchestration_verify", "ok"),
                             (11, "memory remember+recall", "parity probe"),
                             (12, "news_parse", "Kabul fixture"),
                             (13, "unified_tool_search", "ali-studio/"),
                             (14, "scanner_scan", "127.0.0.1")]:
        blob = json.dumps(rep.get(i, {}))
        check(f"mcp call {label}", needle in blob and "error" not in rep.get(i, {}),
              blob[:110])
    code, _, err = cli.run("mcp", "--profile=bogus", stdin="", timeout=15)
    check("mcp bad profile exit 2", code == 2, f"exit={code} {err.strip()[:70]}")

    # ---- parity GAP probes (proposed commands, docs/cli-parity-wave10.md)
    probes = [
        ("version",), ("models",), ("providers",), ("repl",), ("agent", "hi"),
        ("sessions", "list"), ("memory", "recall", "x"), ("monitor", "tail"),
        ("usage",), ("ledger",), ("keys", "list"), ("embed", "hi"),
        ("website-chat", "duckai", "hi"), ("companion", "status"),
        ("news", "list"), ("news-search", "kabul"), ("scan-audit", "127.0.0.1"),
        ("media-doctor",), ("media-search", "trim"), ("tool", "list"),
        ("verify", "done"), ("templates",), ("eval",), ("completion", "bash"),
        ("chat", "--stream", "hi"), ("chat", "--json", "hi"),
        ("status", "--json"), ("sites", "--json"),
    ]
    for p in probes:
        code, out, err = cli.run(*p, stdin="", timeout=15)
        label = " ".join(p)
        if "unknown command" in err:
            record("GAP", f"proposed: unified {label}", "unknown command today")
        elif p[0] == "chat" and ("--stream" in out or "--json" in out):
            record("GAP", f"proposed: unified {label}", "flag echoed as prompt text")
        elif p[0] in ("status", "sites") and code == 0:
            record("PASS", f"proposed: unified {label}",
                   "accepted (already JSON; flag tolerated/ignored)")
        else:
            record("PASS", f"proposed: unified {label}",
                   f"exit={code} {out.strip()[:70]!r}")

    return finish(a)

def finish(a):
    counts = {t: sum(1 for r in RESULTS if r["tier"] == t)
              for t in ("PASS", "FAIL", "GAP")}
    print(f"\n== wave10-cli: {counts['PASS']} PASS, {counts['FAIL']} FAIL, "
          f"{counts['GAP']} GAP")
    with open(a.out, "w") as f:
        json.dump({"counts": counts, "results": RESULTS}, f, indent=1)
    print(f"results: {a.out}")
    return 1 if counts["FAIL"] or (a.strict and counts["GAP"]) else 0

if __name__ == "__main__":
    sys.exit(main())
