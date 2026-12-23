#!/usr/bin/env python3
"""Live fault-injection harness for the unified gateway (stdlib only).

Starts the real `unified serve` binary against local mock providers
(mock_provider.py: OpenAI + Anthropic shapes, switchable faults), sends
real HTTP requests, and asserts failover / rotation / circuit-breaker /
usage / streaming / bug-monitor behaviour end to end.

Result tiers:
    PASS  behaviour holds live
    FAIL  behaviour that should hold does not (exit code 1)
    GAP   desired behaviour not wired yet; reported honestly with the
          observed reality, does not fail the run unless --strict
    SKIP  not run (e.g. --long scenarios)

Usage:
    python3 harness.py [--build] [--long] [--strict] [--only SUBSTR]
                       [--binary PATH] [--json-out PATH]

--build   cargo build -p unified --bin unified first (CARGO_BUILD_JOBS=2);
          if the build fails, the failure is recorded and the harness
          still runs against the previous binary, clearly labelled stale.
--long    also run the ~60s scenarios (upstream timeout failover,
          circuit-breaker recovery after its 60s cooldown).

Admin auth: /admin/* requires the per-install token (wave 6 lane D).
The harness reads it from <data_dir>/admin-token.txt (the gateway's
UNIFIED_HOME, where serve generates it on first run) and sends it as
the X-Unified-Token header on /admin/* calls. If UNIFIED_ADMIN_TOKEN
is set in the harness environment, that value is seeded into the data
dir before launch (0600) so the product loads exactly it; the token
value is never printed or written to the report.
"""

import argparse
import concurrent.futures
import http.client
import json
import os
import socket
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
MODEL = "live-1"
PROMPT_MARKER = "PROMPT-MARKER-7f3a"
USAGE = {"mock-a": [111, 22], "mock-b": [222, 33], "mock-c": [333, 44]}


# --------------------------------------------------------------------------
# small HTTP client
# --------------------------------------------------------------------------
class Resp:
    def __init__(self, status, headers, text, elapsed):
        self.status = status
        self.headers = {k.lower(): v for k, v in headers}
        self.text = text
        self.elapsed = elapsed
        try:
            self.json = json.loads(text)
        except ValueError:
            self.json = None

    def brief(self):
        body = self.text.replace("\n", " ")[:160]
        return f"status={self.status} body={body!r}"


def http_req(port, method, path, body=None, headers=None, timeout=20):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    payload = json.dumps(body) if body is not None else None
    hdrs = {"Content-Type": "application/json"}
    hdrs.update(headers or {})
    start = time.time()
    try:
        conn.request(method, path, body=payload, headers=hdrs)
        r = conn.getresponse()
        text = r.read().decode("utf-8", "replace")
        return Resp(r.status, r.getheaders(), text, time.time() - start)
    finally:
        conn.close()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# --------------------------------------------------------------------------
# results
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
        if detail and status != "PASS":
            line += f"  -- {detail}"
        print(line, flush=True)
        return status == "PASS"

    def check(self, name, cond, detail=""):
        return self._add("PASS" if cond else "FAIL", name, detail)

    def probe(self, name, cond, detail=""):
        """Desired-but-maybe-unwired behaviour: GAP instead of FAIL."""
        return self._add("PASS" if cond else "GAP", name, detail)

    def skip(self, name, detail=""):
        return self._add("SKIP", name, detail)

    def counts(self):
        out = {}
        for r in self.rows:
            out[r["status"]] = out.get(r["status"], 0) + 1
        return out


# --------------------------------------------------------------------------
# mock + gateway processes
# --------------------------------------------------------------------------
class Mock:
    def __init__(self):
        self.proc = subprocess.Popen(
            [sys.executable, str(HERE / "mock_provider.py"), "--port", "0"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        line = self.proc.stdout.readline().strip()
        if not line.startswith("PORT="):
            raise RuntimeError(f"mock did not start: {line!r}")
        self.port = int(line.split("=", 1)[1])

    def set(self, provider, **kw):
        body = {"provider": provider}
        body.update(kw)
        r = http_req(self.port, "POST", "/__control__/set", body)
        assert r.status == 200, f"mock set {provider} {kw}: {r.brief()}"

    def reset(self):
        http_req(self.port, "POST", "/__control__/reset", {})
        for name, usage in USAGE.items():
            self.set(name, mode="ok", usage=usage, reply=f"hello from {name}",
                     delay=0, retry_after=None, sequence=[])

    def stats(self):
        r = http_req(self.port, "GET", "/__control__/stats")
        return r.json["providers"]

    def hits(self, provider):
        return self.stats().get(provider, {}).get("hits", 0)

    def log(self, provider):
        return self.stats().get(provider, {}).get("log", [])

    def stop(self):
        self.proc.terminate()
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()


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
    """One fresh `unified serve` process: fresh breaker/limiter state and
    a fresh bugs.jsonl, so scenarios cannot leak into each other."""

    def __init__(self, ctx, providers):
        self.ctx = ctx
        self.port = free_port()
        self.dir = ctx.run_dir / f"gw-{self.port}"
        self.dir.mkdir(parents=True, exist_ok=True)
        self.bugs_path = self.dir / "bugs.jsonl"
        config = {"port": self.port, "providers": providers,
                  "news_feeds": [], "tls": {"enabled": False}}
        cfg_path = self.dir / "unified.json"
        cfg_path.write_text(json.dumps(config, indent=2))
        env = dict(os.environ)
        env["UNIFIED_HOME"] = str(self.dir)
        env["UNIFIED_BUG_FILE"] = str(self.bugs_path)
        for p in providers:
            if p.get("api_key_env"):
                env[p["api_key_env"]] = f"sk-live-secret-{p['id']}"
        seed_admin_token_from_env(self.dir)
        self.admin_token = None
        self.log_path = self.dir / "gateway.log"
        self._log = open(self.log_path, "w")
        self.proc = subprocess.Popen(
            [str(ctx.binary), "serve", f"--config={cfg_path}",
             f"--port={self.port}"],
            cwd=self.dir, env=env, stdout=self._log, stderr=subprocess.STDOUT)
        ctx.bugs_files.append(self.bugs_path)
        deadline = time.time() + 15
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"gateway exited early; log: {self.log_path.read_text()[-800:]}")
            try:
                if http_req(self.port, "GET", "/health", timeout=2).status == 200:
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

    def get(self, path, timeout=20, auth=True):
        headers = {}
        if auth and self.admin_token and \
                (path == "/admin" or path.startswith("/admin/")):
            headers["X-Unified-Token"] = self.admin_token
        return http_req(self.port, "GET", path, headers=headers,
                        timeout=timeout)

    def chat(self, model=MODEL, protocol="openai", stream=False,
             prompt=f"{PROMPT_MARKER} please reply", timeout=20, extra=None):
        if protocol == "anthropic":
            body = {"model": model, "max_tokens": 256,
                    "messages": [{"role": "user", "content": prompt}]}
            path = "/v1/messages"
        else:
            body = {"model": model,
                    "messages": [{"role": "user", "content": prompt}]}
            path = "/v1/chat/completions"
        if stream:
            body["stream"] = True
        body.update(extra or {})
        return http_req(self.port, "POST", path, body, timeout=timeout)

    def bugs_raw(self):
        return self.bugs_path.read_text() if self.bugs_path.exists() else ""

    def events(self):
        out = []
        for line in self.bugs_raw().splitlines():
            if line.strip():
                out.append(json.loads(line))
        return out


class Ctx:
    def __init__(self, binary, run_dir, results, long):
        self.binary = binary
        self.run_dir = run_dir
        self.res = results
        self.long = long
        self.mock = Mock()
        self.bugs_files = []

    def prov(self, pid, kind, priority, models=None, enabled=True):
        env = "MOCK_" + pid.replace("mock-", "").replace("-", "_").upper() + "_KEY"
        return {"id": pid, "kind": kind,
                "base_url": f"http://127.0.0.1:{self.mock.port}/p/{pid}",
                "api_key_env": env, "models": models or [MODEL],
                "priority": priority, "enabled": enabled}

    def std3(self):
        """mock-a (openai, prio 10) -> mock-b (openai, 20) -> mock-c
        (anthropic, 30), all serving MODEL."""
        return [self.prov("mock-a", "openai", 10),
                self.prov("mock-b", "openai", 20),
                self.prov("mock-c", "anthropic", 30)]

    def gateway(self, providers):
        self.mock.reset()
        return Gateway(self, providers)


def text_of(resp, protocol="openai"):
    if not resp.json:
        return ""
    if protocol == "anthropic":
        return "".join(b.get("text", "") for b in resp.json.get("content", [])
                       if isinstance(b, dict))
    choices = resp.json.get("choices") or [{}]
    return (choices[0].get("message") or {}).get("content") or ""


# --------------------------------------------------------------------------
# scenarios
# --------------------------------------------------------------------------
def sc_health_models(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        h = gw.get("/health")
        r.check("GET /health ok", h.status == 200 and h.json.get("ok") is True,
                h.brief())
        m = gw.get("/v1/models")
        ids = [(d["id"], d["owned_by"]) for d in (m.json or {}).get("data", [])]
        r.check("GET /v1/models lists model per provider",
                sorted(ids) == [(MODEL, "mock-a"), (MODEL, "mock-b"),
                                (MODEL, "mock-c")], f"got {ids}")


def sc_openai_happy_usage_auth(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        resp = gw.chat()
        r.check("200 via highest-priority provider",
                resp.status == 200 and text_of(resp) == "hello from mock-a",
                resp.brief())
        r.check("x-provider header names the serving provider",
                resp.headers.get("x-provider") == "mock-a",
                f"headers={resp.headers}")
        usage = (resp.json or {}).get("usage", {})
        r.check("usage passthrough is upstream's exact numbers",
                usage == {"prompt_tokens": 111, "completion_tokens": 22,
                          "total_tokens": 133}, f"usage={usage}")
        log = ctx.mock.log("mock-a")
        r.check("upstream saw Bearer key from api_key_env",
                log and log[0]["authorization"] == "Bearer sk-live-secret-mock-a",
                f"log={log}")
        r.check("only mock-a was tried",
                ctx.mock.hits("mock-b") == 0 and ctx.mock.hits("mock-c") == 0,
                f"stats={ctx.mock.stats()}")


def sc_anthropic_ingress(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        resp = gw.chat(protocol="anthropic")
        r.check("anthropic ingress 200, message shape",
                resp.status == 200 and resp.json.get("type") == "message"
                and text_of(resp, "anthropic") == "hello from mock-a",
                resp.brief())
        usage = (resp.json or {}).get("usage", {})
        r.check("usage mapped to input/output_tokens",
                usage == {"input_tokens": 111, "output_tokens": 22},
                f"usage={usage}")
        r.check("stop_reason end_turn",
                resp.json.get("stop_reason") == "end_turn", resp.brief())


def sc_cross_protocol_failover(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        ctx.mock.set("mock-a", mode="500")
        ctx.mock.set("mock-b", mode="500")
        resp = gw.chat()  # openai ingress, only anthropic provider left
        r.check("fails over to anthropic provider, openai shape back",
                resp.status == 200 and text_of(resp) == "hello from mock-c",
                resp.brief())
        usage = (resp.json or {}).get("usage", {})
        r.check("anthropic usage mapped to prompt/completion",
                usage.get("prompt_tokens") == 333
                and usage.get("completion_tokens") == 44, f"usage={usage}")
        log = ctx.mock.log("mock-c")
        r.check("anthropic upstream saw x-api-key + anthropic-version",
                log and log[0]["x_api_key"] == "sk-live-secret-mock-c"
                and log[0]["anthropic_version"] == "2023-06-01", f"log={log}")


def make_failover_scenario(mode, label):
    def scenario(ctx):
        r = ctx.res
        with ctx.gateway(ctx.std3()) as gw:
            ctx.mock.set("mock-a", mode=mode)
            resp = gw.chat()
            r.check(f"mock-a {label} -> served by mock-b",
                    resp.status == 200 and text_of(resp) == "hello from mock-b"
                    and resp.headers.get("x-provider") == "mock-b",
                    resp.brief())
            r.check("mock-a tried exactly once, mock-c untouched",
                    ctx.mock.hits("mock-a") == 1 and ctx.mock.hits("mock-c") == 0,
                    f"a={ctx.mock.hits('mock-a')} c={ctx.mock.hits('mock-c')}")
    return scenario


def sc_upstream_400_no_failover(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        ctx.mock.set("mock-a", mode="400")
        resp = gw.chat()
        r.check("upstream 400 returns 400 immediately",
                resp.status == 400, resp.brief())
        r.check("no failover on 400 (mock-b/c untouched)",
                ctx.mock.hits("mock-b") == 0 and ctx.mock.hits("mock-c") == 0,
                f"b={ctx.mock.hits('mock-b')} c={ctx.mock.hits('mock-c')}")


def sc_all_500(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        for p in ("mock-a", "mock-b", "mock-c"):
            ctx.mock.set(p, mode="500")
        resp = gw.chat()
        err = (resp.json or {}).get("error", {})
        r.check("all 500 -> 502 openai error shape",
                resp.status == 502 and err.get("type") == "api_error"
                and bool(err.get("message")), resp.brief())
        resp2 = gw.chat(protocol="anthropic")
        err2 = (resp2.json or {})
        r.check("all 500 -> 502 anthropic error shape",
                resp2.status == 502 and err2.get("type") == "error"
                and err2.get("error", {}).get("type") == "api_error",
                resp2.brief())


def sc_all_429(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        for p in ("mock-a", "mock-b", "mock-c"):
            ctx.mock.set(p, mode="429", retry_after=17)
        resp = gw.chat()
        r.check("all 429 -> 429 to client", resp.status == 429, resp.brief())
        r.check("Retry-After header present",
                "retry-after" in resp.headers, f"headers={resp.headers}")
        r.probe("Retry-After propagates upstream value (17)",
                resp.headers.get("retry-after") == "17",
                f"got Retry-After={resp.headers.get('retry-after')!r} "
                "(gateway hardcodes its own value)")


def sc_breaker_opens_and_skips(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        ctx.mock.set("mock-a", mode="500")
        for i in range(3):
            resp = gw.chat()
            assert resp.status == 200, resp.brief()
        r.check("3 failures: each request still served by mock-b",
                ctx.mock.hits("mock-a") == 3 and ctx.mock.hits("mock-b") == 3,
                f"a={ctx.mock.hits('mock-a')} b={ctx.mock.hits('mock-b')}")
        resp = gw.chat()
        r.check("4th request: circuit open, mock-a skipped entirely",
                resp.status == 200 and ctx.mock.hits("mock-a") == 3
                and text_of(resp) == "hello from mock-b",
                f"{resp.brief()} a_hits={ctx.mock.hits('mock-a')}")


def sc_breaker_success_resets(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        # fail, fail, succeed (reset), fail, fail, fail (opens), skip
        ctx.mock.set("mock-a", sequence=["500", "500", "ok", "500", "500", "500"])
        served = [text_of(gw.chat()) for _ in range(6)]
        r.check("sequence served b,b,a,b,b,b",
                served == ["hello from mock-b"] * 2 + ["hello from mock-a"]
                + ["hello from mock-b"] * 3, f"served={served}")
        resp = gw.chat()
        r.check("breaker opened only after 3 consecutive failures",
                resp.status == 200 and ctx.mock.hits("mock-a") == 6,
                f"a_hits={ctx.mock.hits('mock-a')} (7th request must skip a)")


def sc_breaker_all_open_status(ctx):
    r = ctx.res
    providers = [ctx.prov("mock-a", "openai", 10)]
    with ctx.gateway(providers) as gw:
        ctx.mock.set("mock-a", mode="500")
        codes = [gw.chat().status for _ in range(3)]
        r.check("single provider 500 x3 -> 502 each", codes == [502] * 3,
                f"codes={codes}")
        resp = gw.chat()
        r.check("circuit open -> 503 overloaded, upstream not retried",
                resp.status == 503 and ctx.mock.hits("mock-a") == 3,
                f"{resp.brief()} a_hits={ctx.mock.hits('mock-a')}")
        resp2 = gw.chat(protocol="anthropic")
        r.check("circuit open -> 529 on anthropic ingress",
                resp2.status == 529, resp2.brief())


def sc_rotation_equal_priority(ctx):
    r = ctx.res
    providers = [ctx.prov("mock-a", "openai", 10),
                 ctx.prov("mock-b", "openai", 10)]
    with ctx.gateway(providers) as gw:
        codes = [gw.chat().status for _ in range(8)]
        a, b = ctx.mock.hits("mock-a"), ctx.mock.hits("mock-b")
        r.check("8 requests all 200", codes == [200] * 8, f"codes={codes}")
        r.probe("equal-priority providers rotate (both serve)",
                a > 0 and b > 0,
                f"mock-a served {a}, mock-b served {b} of 8 "
                "(observed: strict priority order, no rotation)")


def sc_priority_beats_config_order(ctx):
    r = ctx.res
    providers = [ctx.prov("mock-b", "openai", 20),
                 ctx.prov("mock-a", "openai", 10)]
    with ctx.gateway(providers) as gw:
        resp = gw.chat()
        r.check("lower priority number wins regardless of config order",
                text_of(resp) == "hello from mock-a", resp.brief())


def sc_disabled_provider_skipped(ctx):
    r = ctx.res
    providers = [ctx.prov("mock-a", "openai", 10, enabled=False),
                 ctx.prov("mock-b", "openai", 20)]
    with ctx.gateway(providers) as gw:
        resp = gw.chat()
        r.check("disabled provider never tried",
                text_of(resp) == "hello from mock-b"
                and ctx.mock.hits("mock-a") == 0, resp.brief())


def sc_streaming_openai(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        resp = gw.chat(stream=True, extra={"stream_options": {"include_usage": True}})
        r.check("stream:true -> text/event-stream",
                resp.status == 200
                and "text/event-stream" in resp.headers.get("content-type", ""),
                f"{resp.brief()} ct={resp.headers.get('content-type')}")
        r.check("SSE chunks carry the reply and end with [DONE]",
                "hello from mock-a" in resp.text
                and resp.text.rstrip().endswith("data: [DONE]"),
                resp.text[:300])
        r.check("include_usage adds usage chunk with upstream numbers",
                '"prompt_tokens":111' in resp.text.replace(" ", ""),
                resp.text[-300:])


def sc_streaming_anthropic(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        resp = gw.chat(protocol="anthropic", stream=True)
        r.check("anthropic SSE event sequence",
                resp.status == 200
                and "event: message_start" in resp.text
                and "event: content_block_delta" in resp.text
                and "event: message_stop" in resp.text
                and "hello from mock-a" in resp.text,
                resp.text[:300])


def sc_upstream_sse_only(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        ctx.mock.set("mock-a", mode="sse")
        resp = gw.chat()
        r.check("SSE-only upstream does not break the request (failover)",
                resp.status == 200, resp.brief())
        # The mock's SSE deltas are "word " each, so faithful
        # concatenation ends with a trailing space.
        r.probe("gateway consumes upstream SSE and serves from mock-a",
                text_of(resp) == "hello from mock-a "
                and resp.headers.get("x-provider") == "mock-a",
                f"served by {resp.headers.get('x-provider')!r} "
                f"text={text_of(resp)!r}")
    providers = [ctx.prov("mock-a", "openai", 10)]
    with ctx.gateway(providers) as gw:
        ctx.mock.set("mock-a", mode="sse")
        resp = gw.chat()
        r.probe("SSE-only sole provider still answers 200",
                resp.status == 200 and text_of(resp) == "hello from mock-a ",
                resp.brief())


def sc_slow_upstream(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        ctx.mock.set("mock-a", mode="slow", delay=2)
        resp = gw.chat(timeout=15)
        r.check("2s upstream completes via mock-a (no premature timeout)",
                resp.status == 200 and text_of(resp) == "hello from mock-a"
                and resp.elapsed >= 1.9,
                f"{resp.brief()} elapsed={resp.elapsed:.2f}s")


def sc_unknown_model_and_invalid(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        resp = gw.chat(model="no-such-model")
        r.check("unknown model -> 404", resp.status == 404, resp.brief())
        bad = http_req(gw.port, "POST", "/v1/chat/completions",
                       {"model": MODEL})
        r.check("missing messages -> 400", bad.status == 400, bad.brief())
        total = sum(ctx.mock.hits(p) for p in USAGE)
        r.check("neither bad request reached an upstream", total == 0,
                f"upstream hits={total}")


def sc_admin_usage(ctx):
    r = ctx.res
    with ctx.gateway(ctx.std3()) as gw:
        gw.chat()
        gw.chat()
        unauth = gw.get("/admin/usage", auth=False)
        r.check("GET /admin/usage without admin token -> 401",
                unauth.status == 401, unauth.brief())
        resp = gw.get("/admin/usage")
        r.check("GET /admin/usage answers 200 with token_usage block",
                resp.status == 200 and "token_usage" in (resp.json or {}),
                resp.brief())
        usage = (resp.json or {}).get("token_usage", {})
        r.probe("aggregate token usage counter totals both chats",
                usage.get("available") is True
                and usage.get("prompt_tokens") == 222
                and usage.get("completion_tokens") == 44
                and usage.get("total_tokens") == 266,
                f"token_usage={usage!r} after 2 chats of 111/22 "
                "(want available, prompt=222, completion=44, total=266)")
        mon = gw.get("/admin/monitor")
        r.check("GET /admin/monitor answers 200", mon.status == 200,
                mon.brief())


def sc_monitor_events(ctx):
    r = ctx.res
    gw = ctx.gateway(ctx.std3())
    try:
        ctx.mock.set("mock-a", mode="500")
        ok = gw.chat()                       # fails over to mock-b
        assert ok.status == 200, ok.brief()
        ctx.mock.set("mock-b", mode="500")
        ctx.mock.set("mock-c", mode="500")
        bad = gw.chat()                      # all fail -> 502
        assert bad.status == 502, bad.brief()
    finally:
        gw.stop()
    raw = gw.bugs_raw()
    try:
        events = gw.events()
        parse_ok = True
    except ValueError:
        events, parse_ok = [], False
    r.check("bugs.jsonl exists, every line valid JSON",
            parse_ok and len(events) > 0, f"lines={len(raw.splitlines())}")
    seqs = [e.get("seq") for e in events]
    r.check("seq contiguous from 1, no gaps/dupes",
            seqs == list(range(1, len(seqs) + 1)), f"seqs={seqs}")
    failed = [e for e in events if e.get("operation") == "provider_failed"]
    details = " ".join((e.get("cause") or {}).get("detail", "") for e in failed)
    r.check("provider_failed event per failed attempt (1 + 3)",
            len(failed) == 4 and all(e.get("section") == "gateway"
                                     for e in failed),
            f"provider_failed={len(failed)}")
    r.check("provider_failed details name the providers",
            all(p in details for p in ("mock-a", "mock-b", "mock-c")),
            f"details={details[:200]!r}")
    ops = [e for e in events if e.get("operation") == "openai_chat"]
    phases = [e.get("phase") for e in ops]
    r.check("gateway op start/finish+error pairs recorded",
            phases.count("start") == 2 and "finish" in phases
            and "error" in phases, f"phases={phases}")
    codes = [(e.get("cause") or {}).get("code") for e in events]
    r.check("failed request recorded as GATEWAY_HTTP_502",
            "GATEWAY_HTTP_502" in codes, f"codes={codes}")
    r.check("no API key, admin token or prompt text leaked into bugs.jsonl",
            "sk-live-secret" not in raw and PROMPT_MARKER not in raw
            and not (gw.admin_token and gw.admin_token in raw),
            "secret/prompt marker found in monitor file")


def sc_concurrent_load_monitor(ctx):
    r = ctx.res
    gw = ctx.gateway(ctx.std3())
    try:
        with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
            resps = list(pool.map(lambda _: gw.chat(), range(12)))
    finally:
        gw.stop()
    r.check("12 concurrent chats all 200",
            all(x.status == 200 for x in resps),
            f"codes={[x.status for x in resps]}")
    events = gw.events()
    seqs = [e.get("seq") for e in events]
    r.check("monitor seq still contiguous under concurrency",
            seqs == list(range(1, len(seqs) + 1)),
            f"events={len(seqs)} seqs={seqs[:30]}")


def sc_timeout_failover_long(ctx):
    r = ctx.res
    if not ctx.long:
        r.skip("upstream timeout (60s) fails over", "run with --long")
        return
    with ctx.gateway(ctx.std3()) as gw:
        ctx.mock.set("mock-a", mode="timeout", delay=75)
        resp = gw.chat(timeout=100)
        r.check("hung upstream times out and fails over to mock-b",
                resp.status == 200 and text_of(resp) == "hello from mock-b",
                f"{resp.brief()} elapsed={resp.elapsed:.1f}s")
        r.check("timeout fired near the gateway's 60s upstream limit",
                50 <= resp.elapsed <= 80, f"elapsed={resp.elapsed:.1f}s")


def sc_breaker_recovery_long(ctx):
    r = ctx.res
    if not ctx.long:
        r.skip("breaker recovers after 60s cooldown", "run with --long")
        return
    with ctx.gateway(ctx.std3()) as gw:
        ctx.mock.set("mock-a", mode="500")
        for _ in range(3):
            gw.chat()
        ctx.mock.set("mock-a", mode="ok")
        resp = gw.chat()
        r.check("during cooldown mock-a still skipped",
                text_of(resp) == "hello from mock-b"
                and ctx.mock.hits("mock-a") == 3, resp.brief())
        print("       waiting 62s for breaker cooldown...", flush=True)
        time.sleep(62)
        resp = gw.chat()
        r.check("after cooldown mock-a serves again",
                text_of(resp) == "hello from mock-a", resp.brief())


SCENARIOS = [
    ("health/models", sc_health_models),
    ("openai happy+usage+auth", sc_openai_happy_usage_auth),
    ("anthropic ingress", sc_anthropic_ingress),
    ("cross-protocol failover", sc_cross_protocol_failover),
    ("failover 429", make_failover_scenario("429", "429")),
    ("failover 500", make_failover_scenario("500", "500")),
    ("failover 503", make_failover_scenario("503", "503")),
    ("failover 401", make_failover_scenario("401", "401 (bad key)")),
    ("failover malformed", make_failover_scenario("malformed", "malformed JSON")),
    ("failover truncated", make_failover_scenario("truncated", "truncated body")),
    ("failover empty", make_failover_scenario("empty", "empty content")),
    ("failover reset", make_failover_scenario("reset", "connection reset")),
    ("upstream 400", sc_upstream_400_no_failover),
    ("all providers 500", sc_all_500),
    ("all providers 429", sc_all_429),
    ("breaker opens", sc_breaker_opens_and_skips),
    ("breaker reset on success", sc_breaker_success_resets),
    ("breaker all-open status", sc_breaker_all_open_status),
    ("rotation", sc_rotation_equal_priority),
    ("priority order", sc_priority_beats_config_order),
    ("disabled provider", sc_disabled_provider_skipped),
    ("streaming openai", sc_streaming_openai),
    ("streaming anthropic", sc_streaming_anthropic),
    ("upstream SSE", sc_upstream_sse_only),
    ("slow upstream", sc_slow_upstream),
    ("unknown model/invalid", sc_unknown_model_and_invalid),
    ("admin usage", sc_admin_usage),
    ("monitor events", sc_monitor_events),
    ("concurrent load", sc_concurrent_load_monitor),
    ("timeout failover (long)", sc_timeout_failover_long),
    ("breaker recovery (long)", sc_breaker_recovery_long),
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
    ap.add_argument("--long", action="store_true")
    ap.add_argument("--strict", action="store_true",
                    help="count GAP as failure for the exit code")
    ap.add_argument("--only", default="", help="run scenarios containing SUBSTR")
    ap.add_argument("--binary", default=str(ROOT / "target/debug/unified"))
    ap.add_argument("--json-out", default="")
    args = ap.parse_args()

    res = Results()
    binary = Path(args.binary)
    if args.build:
        build_binary(res)
    if not binary.exists():
        print(f"binary not found: {binary} (run with --build)", file=sys.stderr)
        return 2
    newest_src = max((p.stat().st_mtime for p in (ROOT / "crates").rglob("*.rs")),
                     default=0)
    stale = binary.stat().st_mtime < newest_src
    print(f"binary: {binary} (mtime {datetime.fromtimestamp(binary.stat().st_mtime):%H:%M:%S}"
          f"{', STALE vs crates/ sources' if stale else ''})", flush=True)

    run_dir = HERE / ".run" / datetime.now().strftime("%Y%m%d-%H%M%S")
    run_dir.mkdir(parents=True, exist_ok=True)
    ctx = Ctx(binary, run_dir, res, args.long)
    print(f"mock providers on 127.0.0.1:{ctx.mock.port}; artifacts: {run_dir}",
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
    print("\n=== summary ===")
    for status in ("PASS", "FAIL", "GAP", "SKIP"):
        if counts.get(status):
            print(f"{status}: {counts[status]}")
    for row in res.rows:
        if row["status"] in ("FAIL", "GAP"):
            print(f"  {row['status']} {row['group']}: {row['name']}"
                  f" -- {row['detail']}")
    report = {"binary": str(binary), "binary_stale": stale,
              "run_dir": str(run_dir), "counts": counts, "results": res.rows}
    out = Path(args.json_out) if args.json_out else run_dir / "report.json"
    out.write_text(json.dumps(report, indent=2))
    print(f"report: {out}")
    failed = counts.get("FAIL", 0) + (counts.get("GAP", 0) if args.strict else 0)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
