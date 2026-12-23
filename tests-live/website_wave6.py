#!/usr/bin/env python3
"""Wave 6 lane J: live website guest-chat re-proof.

Launches ONE Chromium (Playwright cache build) with a persistent
profile + CDP on 127.0.0.1:9222, then drives Gemma guest chat (and
optionally Duck.ai) through the unified tool's native Rust CDP driver
(`website-chat` binary, same library path as the unified MCP
`website_chat` tool). Evidence JSON + screenshot land in
evidence/website-chat-wave6/.

One-browser rule: if a CDP endpoint already answers on 9222 it is
reused and no second browser is spawned. No fake accounts, no
CAPTCHA/human-verification bypass; login-gated sites stay fail-closed.

The sandbox egress proxy needs credentials Chromium cannot take in
--proxy-server, so the wave-2 forward-proxy harness
(evidence/website-chat/forward-proxy-harness.py) is run on
127.0.0.1:18080 and Chromium points at it. Credentials are never
printed or written to disk.
"""
import json
import os
import subprocess
import sys
import time
import urllib.request

ROOT = os.path.expanduser("~/workspace/projects/unified-rust")
EVIDENCE = os.path.join(ROOT, "evidence/website-chat-wave6")
PROFILE = os.path.join(EVIDENCE, "one-browser-profile")
CHROME = os.path.expanduser(
    "~/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome")
PROXY_HARNESS = os.path.join(
    ROOT, "evidence/website-chat/forward-proxy-harness.py")
BIN = os.path.join(ROOT, "target/debug/website-chat")
CDP_PORT = 9222
PROXY_PORT = 18080


def cdp_alive():
    try:
        with urllib.request.urlopen(
                f"http://127.0.0.1:{CDP_PORT}/json/version", timeout=2) as r:
            return json.loads(r.read())
    except Exception:
        return None


def wait_cdp(timeout=30):
    deadline = time.time() + timeout
    while time.time() < deadline:
        v = cdp_alive()
        if v:
            return v
        time.sleep(0.5)
    return None


def run_chat(site, prompt):
    cmd = [BIN, site, prompt,
           f"--debug-port={CDP_PORT}",
           f"--evidence-dir={EVIDENCE}",
           "--reply-timeout-secs=120"]
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=300)
    return {"site": site, "prompt": prompt, "exit": p.returncode,
            "stdout": p.stdout.strip(), "stderr": p.stderr.strip()}


def main():
    os.makedirs(EVIDENCE, exist_ok=True)
    summary = {"chrome": CHROME, "profile": PROFILE, "results": []}
    procs = []
    try:
        version = cdp_alive()
        if version:
            summary["browser"] = "reused existing CDP browser (no second spawned)"
        else:
            if "https_proxy" in os.environ:
                procs.append(subprocess.Popen(
                    [sys.executable, PROXY_HARNESS],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
                time.sleep(1)
            args = [CHROME, "--headless=new", "--no-sandbox",
                    "--disable-gpu", "--no-first-run",
                    "--no-default-browser-check",
                    f"--remote-debugging-port={CDP_PORT}",
                    "--remote-debugging-address=127.0.0.1",
                    f"--user-data-dir={PROFILE}"]
            if "https_proxy" in os.environ:
                args.append(f"--proxy-server=http://127.0.0.1:{PROXY_PORT}")
            args.append("about:blank")
            procs.append(subprocess.Popen(
                args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            summary["browser"] = "launched one Chromium, persistent profile"
            version = wait_cdp()
            if not version:
                summary["error"] = "CDP endpoint never came up on 9222"
                print(json.dumps(summary, indent=2))
                return 1
        summary["cdp_version"] = version.get("Browser")
        summary["results"].append(
            run_chat("gemma", "Reply with exactly: WAVE6-OK"))
        summary["results"].append(
            run_chat("duckai", "Reply with exactly: WAVE6-OK"))
    finally:
        for p in procs:
            p.terminate()
        for p in procs:
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                p.kill()
    out = os.path.join(EVIDENCE, "wave6-summary.json")
    with open(out, "w") as f:
        json.dump(summary, f, indent=2)
    print(json.dumps(summary, indent=2))
    gemma = summary["results"][0] if summary["results"] else {}
    return 0 if gemma.get("exit") == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
