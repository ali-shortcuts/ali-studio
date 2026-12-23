#!/usr/bin/env python3
"""Wave-11 CLI parity probe (lane 11).

Live-tests the wave-11 terminal surfaces against a built binary in an
isolated UNIFIED_HOME, plus the local serve/mock path (echo provider).
Tiers (tests-live convention): PASS holds live, FAIL should hold but
does not (exit 1), GAP = surface not wired into main.rs yet (observed
reality printed; exits 0 unless --strict). A GAP probe flips to PASS
automatically once the coordinator applies the patch points in
docs/cli-parity-wave11.md and rebuilds.

No external network: serve/news/scanner talk to 127.0.0.1 only.
Does not build; UNIFIED_BIN or ../../target/{release,debug}/unified.
"""
import argparse, json, os, socket, subprocess, sys, tempfile, time
import urllib.request, urllib.error

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
RESULTS = []

def record(tier, name, detail=""):
    RESULTS.append({"tier": tier, "name": name, "detail": str(detail)[:400]})
    print(f"{tier:4} {name}" + (f" — {detail}" if detail else ""))

def check(name, ok, detail=""):
    record("PASS" if ok else "FAIL", name, detail)
    return ok

def gap_or(name, ok, detail=""):
    record("PASS" if ok else "GAP", name, detail)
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
        self.env.pop("UNIFIED_TELEGRAM_BOT_TOKEN", None)
    def run(self, *args, stdin=None, timeout=30):
        try:
            r = subprocess.run([self.binary, *args], input=stdin,
                               capture_output=True, text=True,
                               env=self.env, timeout=timeout)
            return r.returncode, r.stdout, r.stderr
        except subprocess.TimeoutExpired:
            return -99, "", "TIMEOUT"

RSS = """<?xml version="1.0"?><rss version="2.0"><channel>
<title>Wave11 Fixture</title><link>http://127.0.0.1/</link>
<item><title>Kabul market opens</title><link>http://127.0.0.1/a1</link>
<description>trade summary</description></item>
<item><title>Football final</title><link>http://127.0.0.1/a2</link>
<description>sport summary</description></item>
</channel></rss>"""

OPML = """<?xml version="1.0"?><opml version="2.0"><head><title>Pack</title>
</head><body><outline text="World">
<outline text="Feed A" type="rss" xmlUrl="https://example.invalid/feed.xml"/>
</outline></body></opml>"""

def is_json(text):
    try:
        return json.loads(text)
    except Exception:
        return None

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--strict", action="store_true", help="GAPs fail too")
    ap.add_argument("--out", default=os.path.join(
        os.path.dirname(__file__), "results.json"))
    a = ap.parse_args()
    binary = os.environ.get("UNIFIED_BIN") or next(
        (p for p in [os.path.join(ROOT, "target/release/unified"),
                     os.path.join(ROOT, "target/debug/unified")]
         if os.path.exists(p)), None)
    if not binary:
        print("FAIL no unified binary found (build first or set UNIFIED_BIN)")
        return 1
    print(f"binary: {binary}")
    with tempfile.TemporaryDirectory(prefix="wave11-cli-") as home:
        cli = Cli(binary, home)
        feed = os.path.join(home, "feed.xml"); open(feed, "w").write(RSS)
        opml = os.path.join(home, "pack.opml"); open(opml, "w").write(OPML)
        hist = os.path.join(home, "history.json")

        # Baseline (wave 10, must keep passing).
        rc, out, _ = cli.run("--version")
        check("version v0.1", rc == 0 and "v0.1" in out and "v0.1.0" not in out, out.strip())
        rc, out, err = cli.run("chat", "--json", "hello baseline")
        v = is_json(out)
        check("chat --json echo", rc == 0 and v and "hello baseline" in v.get("text", ""), out[:120])
        rc, _, _ = cli.run("no-such-command-xyz")
        check("unknown command exits 2", rc == 2, f"rc={rc}")

        # Wave 11 surfaces: PASS when wired, GAP until main.rs patch.
        rc, out, err = cli.run("repl", "--json",
                               stdin="/models\nhello repl\n/history\n/exit\n")
        gap_or("repl interactive history + model list",
               rc == 0 and '"event":"ready"' in out.replace(" ", "")
               and "hello repl" in out, f"rc={rc} out={out[:160]!r} err={err[:120]!r}")
        rc, out, err = cli.run("repl", "--stream", "--json",
                               stdin="stream please\n/exit\n")
        gap_or("repl streaming NDJSON deltas",
               rc == 0 and '"event":"delta"' in out.replace(" ", ""), f"rc={rc}")
        rc, out, err = cli.run(
            "repl", stdin=f"/model website:arena\nhello\n/save {hist}\n/exit\n")
        gap_or("repl fail-closed site refused, history saved",
               rc == 0 and "fail-closed" in err and os.path.exists(hist),
               f"rc={rc} err={err[:160]!r}")
        rc, out, err = cli.run("chat", "--site=arena", "hello")
        gap_or("chat --site fail-closed exit 1", rc == 1 and "fail-closed" in err,
               f"rc={rc} err={err[:160]!r}")
        rc, out, _ = cli.run("studio", "search", "probe", "--json")
        v = is_json(out)
        gap_or("studio search --json", rc == 0 and v and v.get("count", 0) >= 1,
               f"rc={rc}")
        rc, out, _ = cli.run("studio", "describe", "probe", "--json")
        v = is_json(out)
        gap_or("studio describe schema", rc == 0 and v and "inputSchema" in v, f"rc={rc}")
        rc, out, _ = cli.run("studio", "doctor", "--json")
        v = is_json(out)
        gap_or("studio doctor --json", rc == 0 and v and v.get("tool_count", 0) > 0, f"rc={rc}")
        rc, out, _ = cli.run("news", "parse", feed, "--json")
        v = is_json(out)
        gap_or("news parse offline", rc == 0 and v and v.get("count") == 2, f"rc={rc}")
        rc, out, _ = cli.run("news", "search", "Kabul", f"--file={feed}", "--json")
        v = is_json(out)
        gap_or("news search offline", rc == 0 and v and v.get("count") == 1, f"rc={rc}")
        rc, out, _ = cli.run("news", "opml-import", opml, "--json")
        v = is_json(out)
        gap_or("news opml-import", rc == 0 and v and v.get("count") == 1, f"rc={rc}")
        rc, out, _ = cli.run("scanner", "catalog", "--category=headers", "--json")
        v = is_json(out)
        gap_or("scanner catalog --json", rc == 0 and v and v.get("count", 0) > 0, f"rc={rc}")
        rc, out, _ = cli.run("scanner", "checks", "headers.hsts", "--json")
        v = is_json(out)
        gap_or("scanner checks <id>", rc == 0 and v and v.get("id") == "headers.hsts", f"rc={rc}")
        rc, _, err = cli.run("scanner", "scan", "127.0.0.1", "--ports=abc,99999")
        gap_or("scanner invalid ports exit 2", rc == 2 and "invalid port" in err, f"rc={rc} err={err[:120]!r}")
        rc, out, _ = cli.run("telegram", "doctor", "--json")
        v = is_json(out)
        gap_or("telegram doctor offline", rc == 0 and v and "doctor" in v, f"rc={rc}")
        for shell in ["bash", "zsh", "fish", "powershell"]:
            rc, out, _ = cli.run("completion", shell)
            gap_or(f"completion {shell}", rc == 0 and "repl" in out and "studio" in out,
                   f"rc={rc}")
        rc, _, err = cli.run("completion", "tcsh")
        gap_or("completion unknown shell exit 2",
               rc == 2 and "unknown shell" in err, f"rc={rc}")
        rc, out, _ = cli.run("about", "--json")
        v = is_json(out)
        gap_or("about --json capability count",
               rc == 0 and v and v.get("capabilities", {}).get("top_level_commands") == 30,
               f"rc={rc}")
        rc, out, _ = cli.run("memory", "remember", "--category=test",
                             "wave11 probe memory", "--json")
        gap_or("memory remember", rc == 0, f"rc={rc}")
        rc, out, _ = cli.run("memory", "recall", "wave11", "--json")
        v = is_json(out)
        gap_or("memory recall", rc == 0 and v and v.get("count", 0) >= 1, f"rc={rc}")
        rc, _, _ = cli.run("verify", "--criteria=contains:hello;min_len:3",
                           "--json", "hello world")
        gap_or("verify pass exit 0", rc == 0, f"rc={rc}")
        rc, _, _ = cli.run("verify", "--criteria=contains:absent", "hello")
        gap_or("verify fail exit 1", rc == 1, f"rc={rc}")
        rc, out, _ = cli.run("templates", "list", "--json")
        v = is_json(out)
        gap_or("templates list", rc == 0 and v and v.get("count", 0) > 0, f"rc={rc}")
        rc, out, err = cli.run("embed", "--json", "hello")
        gap_or("embed honest failure without embedding model", rc == 1, f"rc={rc}")

        # Local serve/mock: gateway echo over HTTP, the same engine
        # the REPL streams from in-process.
        port = free_port()
        proc = subprocess.Popen(
            [binary, "serve", f"--port={port}", "--no-companion"],
            env=cli.env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True)
        try:
            body = None
            for _ in range(50):
                try:
                    req = urllib.request.Request(
                        f"http://127.0.0.1:{port}/v1/chat/completions",
                        data=json.dumps({
                            "model": "echo-1",
                            "messages": [{"role": "user",
                                          "content": "hello serve"}],
                        }).encode(),
                        headers={"Content-Type": "application/json"},
                        method="POST")
                    with urllib.request.urlopen(req, timeout=5) as r:
                        body = r.read().decode()
                    break
                except Exception:
                    time.sleep(0.2)
            check("serve mock chat completions (echo)",
                  bool(body) and "hello serve" in body, (body or "")[:160])
            rc, out, _ = cli.run("scanner", "scan", "127.0.0.1",
                                 f"--ports={port}", "--json")
            v = is_json(out)
            gap_or("scanner scan live serve port",
                   rc == 0 and v and v["ports"][0]["open"] is True, f"rc={rc}")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()

    counts = {t: sum(1 for r in RESULTS if r["tier"] == t)
              for t in ["PASS", "FAIL", "GAP"]}
    print(f"\n{counts['PASS']} PASS, {counts['FAIL']} FAIL, {counts['GAP']} GAP")
    with open(a.out, "w") as f:
        json.dump({"binary": binary, "counts": counts, "results": RESULTS},
                  f, indent=2)
    if counts["FAIL"] or (a.strict and counts["GAP"]):
        return 1
    return 0

if __name__ == "__main__":
    sys.exit(main())
