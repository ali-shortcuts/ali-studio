#!/usr/bin/env python3
"""Wave-10 gateway live proof (lane 1).

Proves, with real processes and real HTTP requests in this
environment:

1. Outbound HTTP/2: gateway -> HTTPS mock provider offering ALPN
   `h2` carries buffered chat AND incremental streaming chat over
   HTTP/2 (gateway reports `x-upstream-protocol: h2`; the mock logs
   the server-side negotiated protocol per connection).
2. Fallback: an HTTP/1.1-only provider, and a provider that
   negotiates `h2` but then speaks garbage, both end up served
   cleanly over HTTP/1.1.
3. Cross-process virtual-key revoke: two gateway processes share
   one keys file; a key created on A works on B, revoking on A
   makes B reject it (latency measured, bound 1 s).
4. Group-commit burst: 60 concurrent chats on one virtual key all
   succeed fast (no per-request settle/ledger fsync serialising
   them), and every settle + ledger record reaches disk shortly
   after (background group-commit flush).

Usage:  python3 run.py [--skip-build]
Env:    CARGO_TARGET_DIR (default <repo>/target; /tmp is tmpfs
        and too small for builds),
        CARGO_BUILD_JOBS (default 2)
"""

import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", str(ROOT / "target")))
ADMIN = "wave10-admin-token"
procs = []


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def build():
    env = dict(os.environ)
    env["CARGO_BUILD_JOBS"] = os.environ.get("CARGO_BUILD_JOBS", "2")
    env["CARGO_TARGET_DIR"] = str(TARGET)
    cargo = str(Path.home() / ".cargo/bin/cargo")
    if not Path(cargo).exists():
        cargo = "cargo"
    for cmd in (
        [cargo, "build", "-p", "unified-gateway", "--bin", "gateway-serve"],
        [cargo, "build", "--manifest-path",
         str(HERE / "mock-provider/Cargo.toml")],
    ):
        print("+", " ".join(cmd), flush=True)
        subprocess.run(cmd, cwd=ROOT, env=env, check=True)


def spawn(name, argv, env, log):
    p = subprocess.Popen(argv, env=env, stdout=open(log, "ab"),
                         stderr=subprocess.STDOUT)
    procs.append(p)
    print(f"started {name} pid={p.pid}", flush=True)
    return p


def wait_port(port, what, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=1):
                return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError(f"{what} did not listen on {port}")


def request(port, method, path, body=None, headers=None, timeout=15):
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


def chat(port, key, stream=False):
    return request(port, "POST", "/v1/chat/completions",
                   {"model": "mock-1", "stream": stream,
                    "messages": [{"role": "user", "content": "hi"}]},
                   {"Authorization": f"Bearer {key}"})


def chat_stream_timed(port, key):
    """Raw-socket streaming chat; returns (headers, body, t_first, t_done)."""
    body = json.dumps({"model": "mock-1", "stream": True,
                       "messages": [{"role": "user", "content": "hi"}]})
    req = (f"POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
           f"Content-Type: application/json\r\n"
           f"Authorization: Bearer {key}\r\n"
           f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n{body}")
    t0 = time.time()
    chunks = []
    t_first = None
    with socket.create_connection(("127.0.0.1", port), timeout=15) as s:
        s.sendall(req.encode())
        while True:
            data = s.recv(65536)
            if not data:
                break
            if t_first is None and b"data:" in data:
                t_first = time.time() - t0
            chunks.append(data)
    return b"".join(chunks).decode(errors="replace"), t_first, time.time() - t0


def start_stack(work, mode):
    """Mock provider (mode) + two gateway processes sharing keys."""
    mock_port, gw_a, gw_b = free_port(), free_port(), free_port()
    ca = work / f"ca-{mode}.pem"
    mock_log = work / f"mock-{mode}.log"
    env = dict(os.environ, MOCK_PORT=str(mock_port), MOCK_MODE=mode,
               MOCK_CA_OUT=str(ca), MOCK_LOG=str(mock_log))
    spawn(f"mock[{mode}]", [str(TARGET / "debug/wave10-mock-provider")],
          env, work / f"mock-{mode}.out")
    wait_port(mock_port, "mock")
    for _ in range(50):
        if ca.exists():
            break
        time.sleep(0.1)
    keys = work / f"keys-{mode}.json"
    config = {
        "providers": [{
            "id": "mock", "kind": "openai",
            "base_url": f"https://127.0.0.1:{mock_port}",
            "api_key_env": "MOCK_PROVIDER_KEY",
            "models": ["mock-1"], "priority": 10, "enabled": True,
        }],
        "tls": {"ca_cert_path": str(ca)},
        "virtual_keys": {"file": str(keys), "required": True},
    }
    cfg_path = work / f"config-{mode}.json"
    cfg_path.write_text(json.dumps(config))
    for name, port in (("gw-a", gw_a), ("gw-b", gw_b)):
        env = dict(os.environ, UNIFIED_CONFIG=str(cfg_path),
                   GATEWAY_PORT=str(port),
                   UNIFIED_GATEWAY_ADMIN_TOKEN=ADMIN,
                   UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE=str(keys),
                   UNIFIED_GATEWAY_REQUIRE_VIRTUAL_KEY="1",
                   UNIFIED_USAGE_FILE=str(work / f"usage-{mode}.jsonl"),
                   UNIFIED_BUG_FILE=str(work / f"bugs-{mode}.jsonl"),
                   GATEWAY_RATE_BURST="1000",
                   GATEWAY_RATE_PER_SEC="1000",
                   MOCK_PROVIDER_KEY="provider-secret")
        spawn(f"{name}[{mode}]", [str(TARGET / "debug/gateway-serve")],
              env, work / f"{name}-{mode}.out")
        wait_port(port, name)
        for _ in range(50):
            try:
                status, _, _ = request(port, "GET", "/health", timeout=2)
                if status == 200:
                    break
            except OSError:
                time.sleep(0.1)
    return gw_a, gw_b, mock_log, keys


def create_key(gw):
    status, _, data = request(gw, "POST", "/admin/virtual-keys",
                              {"label": "wave10"},
                              {"x-unified-token": ADMIN})
    assert status == 201, (status, data)
    row = json.loads(data)
    return row["id"], row["key"]


def check(cond, label, detail=""):
    print(("PASS " if cond else "FAIL ") + label +
          (f" :: {detail}" if detail else ""), flush=True)
    if not cond:
        raise AssertionError(label + " " + detail)


def main():
    if "--skip-build" not in sys.argv:
        build()
    work = Path(tempfile.mkdtemp(prefix="wave10-gateway-"))
    print("workdir", work, flush=True)
    try:
        # --- Phase 1: h2 provider + cross-process revoke ----------
        gw_a, gw_b, mock_log, keys = start_stack(work, "h2")
        key_id, key = create_key(gw_a)

        status, headers, data = chat(gw_b, key)
        check(status == 200, "h2 buffered chat via gw-b", data[:200])
        check(headers.get("x-upstream-protocol") == "h2",
              "gateway reports x-upstream-protocol: h2", str(headers))
        check("mock-ok" in data, "buffered content from mock", data[:200])

        raw, t_first, t_done = chat_stream_timed(gw_b, key)
        check("x-upstream-protocol: h2" in raw.lower(),
              "streaming head reports h2", raw[:300])
        check("mock-" in raw and "[DONE]" in raw,
              "streaming frames complete", raw[-300:])
        check(t_first is not None and t_done - t_first > 0.25,
              "streaming incremental over h2 (first frame early)",
              f"first={t_first:.3f}s done={t_done:.3f}s")

        # Revoke on A; B must reject within the 1 s bound.
        status, _, data = request(gw_a, "POST",
                                  "/admin/virtual-keys/revoke",
                                  {"id": key_id},
                                  {"x-unified-token": ADMIN})
        check(status == 200, "revoke on gw-a", data[:200])
        t0 = time.time()
        latency = None
        while time.time() - t0 < 5:
            status, _, data = chat(gw_b, key)
            if status == 401:
                latency = time.time() - t0
                break
            time.sleep(0.02)
        check(latency is not None, "gw-b rejects revoked key", data[:200])
        check("key_revoked" in data, "rejection code key_revoked", data[:200])
        check(latency < 1.0, "revoke propagation within 1s bound",
              f"latency={latency*1000:.0f}ms")

        server_side = mock_log.read_text() if mock_log.exists() else ""
        check(server_side.count("h2") >= 2,
              "mock saw h2 negotiated server-side", repr(server_side))

        # --- Phase 2: http/1.1-only provider fallback -------------
        gw_a, gw_b, mock_log, keys = start_stack(work, "http11")
        _, key = create_key(gw_a)
        status, headers, data = chat(gw_b, key)
        check(status == 200, "http11 fallback buffered chat", data[:200])
        check(headers.get("x-upstream-protocol") == "http/1.1",
              "gateway reports http/1.1 fallback", str(headers))
        raw, t_first, t_done = chat_stream_timed(gw_b, key)
        check("[DONE]" in raw and t_done - (t_first or 0) > 0.25,
              "streaming incremental over http/1.1",
              f"first={t_first} done={t_done:.3f}s")

        # --- Phase 3: broken h2 -> one safe http/1.1 retry --------
        gw_a, gw_b, mock_log, keys = start_stack(work, "broken-h2")
        _, key = create_key(gw_a)
        status, headers, data = chat(gw_b, key)
        check(status == 200, "broken-h2 retry buffered chat", data[:200])
        check(headers.get("x-upstream-protocol") == "http/1.1",
              "broken-h2 fell back to http/1.1", str(headers))
        server_side = mock_log.read_text() if mock_log.exists() else ""
        check("h2-broken" in server_side and "http/1.1" in server_side,
              "mock saw broken h2 then http/1.1 retry", repr(server_side))


        # --- Phase 4: group-commit burst (settle + ledger) --------
        # Fresh key on the broken-h2 stack (now serving http/1.1).
        burst_key_id, burst_key = create_key(gw_a)
        import threading
        results = []
        def one_chat():
            try:
                results.append(chat(gw_b, burst_key)[0])
            except Exception as e:  # noqa: BLE001
                results.append(str(e))
        threads = [threading.Thread(target=one_chat) for _ in range(60)]
        t0 = time.time()
        for th in threads:
            th.start()
        for th in threads:
            th.join()
        elapsed = time.time() - t0
        check(results.count(200) == 60, "burst 60/60 chats 200",
              f"results={ {r: results.count(r) for r in set(results)} }")
        check(elapsed < 20, "burst not fsync-serialised",
              f"elapsed={elapsed:.2f}s for 60 concurrent")
        # Every settle reaches keys.json and every record the ledger
        # within a few seconds (background group-commit flush).
        deadline = time.time() + 5
        settled = ledger_lines = 0
        while time.time() < deadline:
            try:
                data = json.loads(keys.read_text())
                settled = sum(1 for e in data.get("events", [])
                              if e.get("key_id") == burst_key_id)
            except Exception:  # noqa: BLE001
                settled = 0
            usage = work / "usage-broken-h2.jsonl"
            ledger_lines = (len(usage.read_text().splitlines())
                            if usage.exists() else 0)
            if settled >= 60 and ledger_lines >= 61:
                break
            time.sleep(0.1)
        check(settled >= 60, "all 60 settles persisted to keys.json",
              f"settled={settled}")
        check(ledger_lines >= 61, "ledger records persisted",
              f"ledger_lines={ledger_lines} (60 burst + phase-3 chat)")

        print("ALL WAVE10 GATEWAY LIVE CHECKS PASSED", flush=True)
    finally:
        for p in procs:
            p.terminate()
        for p in procs:
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()


if __name__ == "__main__":
    main()
