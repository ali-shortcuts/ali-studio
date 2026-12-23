#!/usr/bin/env python3
"""Wave-11 performance / load regression harness for the unified gateway.

Real HTTP against the real `unified serve` binary + a local mock provider
(mock_perf.py, separate process). Stdlib only, no mocks inside Rust code.

What changed vs tests-live/wave10-perf/perf.py:
* Load generator is asyncio raw sockets (fresh TCP per request, same as
  wave 10) instead of Python threads, so the client stops being the
  ceiling now that the monitor group-commit fix removed the ~9 req/s
  serial fsync bottleneck. One threaded-client scenario
  (chat_threaded_client_c50) plus a threaded direct-to-mock baseline are
  kept as a methodology bridge to the wave-10 numbers.
* Same scenario names/shapes as wave 10 for the core set, so results.json
  rows compare 1:1. Extra wave-11 scenarios: health/models echo ceiling,
  mixed endpoints (chat/messages/embeddings/models/health/metrics),
  stream+chat mix, large prompt, error path, monitor growth/seq under a
  1000-request health load, chat c50 repeated x3 for variance.
* Per scenario: p50/p95/p99, throughput, ok throughput, error rate
  (non-200 split into 429 / other-4xx / 5xx / connection errors),
  gateway RSS/threads/fds/CPU-seconds delta, loadavg before/after.
* Auto regression flags vs ../wave10-perf/results.json (same-name rows):
  throughput < 0.8x wave10, or p95 > 1.25x wave10 with >20 ms absolute
  growth. Flags are evidence to inspect, not verdicts: the box is shared
  (~1.5 CPU quota) and other lanes may be building in parallel.

Honesty constraints (unchanged from wave 10):
* Default rate limiter burst=120, refill=10/s, per-key AND per-provider;
  `unified serve` exposes no knob. Latency scenarios stay inside the
  burst (<=~110 provider requests per fresh gateway); sustained/burst
  scenarios measure the cap itself (expect fast 429s now that requests
  no longer queue for seconds behind monitor fsync).
* Every scenario gets a fresh gateway process (fresh buckets/breaker/
  monitor), except monitor_growth which deliberately reuses one.
* Each request is a fresh TCP connection (server sends Connection: close).

Writes results.json (incrementally) + SUMMARY-EN.md next to this file.
Usage: python3 perf.py [--binary PATH] [--quick]
  default binary: target/release/unified, else dist tarball, else debug.
  --quick: core subset only (smoke the harness itself).
"""
import argparse
import asyncio
import hashlib
import http.client
import json
import os
import platform
import socket
import subprocess
import sys
import tarfile
import threading
import time
from collections import Counter, defaultdict
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
MODEL = "perf-1"
EMBED_MODEL = "perf-embed"
RESULTS = {"scenarios": [], "notes": [], "regression_flags": []}
CLK_TCK = os.sysconf("SC_CLK_TCK")


# ---------------------------------------------------------------- stats
def pct(sorted_vals, q):
    if not sorted_vals:
        return None
    i = min(len(sorted_vals) - 1, max(0, int(round(q * (len(sorted_vals) - 1)))))
    return sorted_vals[i]


def stats_ms(vals):
    if not vals:
        return None
    s = sorted(vals)
    return {"n": len(s), "min": round(s[0], 2), "p50": round(pct(s, 0.50), 2),
            "p95": round(pct(s, 0.95), 2), "p99": round(pct(s, 0.99), 2),
            "max": round(s[-1], 2), "mean": round(sum(s) / len(s), 2)}


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# ------------------------------------------------------------- sync client
def req(port, method, path, body=None, headers=None, timeout=30):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    payload = json.dumps(body) if body is not None else None
    hdrs = {"Content-Type": "application/json"}
    hdrs.update(headers or {})
    t0 = time.monotonic()
    try:
        conn.request(method, path, body=payload, headers=hdrs)
        r = conn.getresponse()
        text = r.read().decode("utf-8", "replace")
        return r.status, text, (time.monotonic() - t0) * 1000
    except Exception as e:
        return f"ERR:{type(e).__name__}", str(e), (time.monotonic() - t0) * 1000
    finally:
        conn.close()


def chat_body(stream=False, content="salam, yek jomle begoo"):
    b = {"model": MODEL, "messages": [{"role": "user", "content": content}]}
    if stream:
        b["stream"] = True
    return b


# ------------------------------------------------------------ async client
def request_bytes(method, path, body=None, headers=None):
    payload = json.dumps(body).encode() if body is not None else b""
    hdrs = {"Host": "127.0.0.1", "Content-Type": "application/json",
            "Content-Length": str(len(payload)), "Connection": "close"}
    hdrs.update(headers or {})
    head = (f"{method} {path} HTTP/1.1\r\n"
            + "".join(f"{k}: {v}\r\n" for k, v in hdrs.items()) + "\r\n")
    return head.encode() + payload


async def async_once(port, raw, timeout=30):
    """One fresh-TCP request; returns (status, latency_ms, nbytes)."""
    t0 = time.monotonic()
    try:
        reader, writer = await asyncio.wait_for(
            asyncio.open_connection("127.0.0.1", port), timeout)
        try:
            writer.write(raw)
            await writer.drain()
            data = await asyncio.wait_for(reader.read(), timeout)
        finally:
            writer.close()
        status = int(data.split(b" ", 2)[1]) if data.startswith(b"HTTP/") \
            else "ERR:NoResponse"
        return status, (time.monotonic() - t0) * 1000, len(data)
    except Exception as e:
        return f"ERR:{type(e).__name__}", (time.monotonic() - t0) * 1000, 0


async def async_stream_once(port, headers=None, timeout=30):
    """SSE read: TTFT (first content chunk), inter-arrival gaps, total."""
    raw = request_bytes("POST", "/v1/chat/completions",
                        chat_body(stream=True), headers)
    t0 = time.monotonic()
    status, first, arrivals, chunks, done = None, None, [], 0, False
    try:
        reader, writer = await asyncio.wait_for(
            asyncio.open_connection("127.0.0.1", port), timeout)
        try:
            writer.write(raw)
            await writer.drain()
            while True:
                line = await asyncio.wait_for(reader.readline(), timeout)
                if not line:
                    break
                now = (time.monotonic() - t0) * 1000
                line = line.strip()
                if status is None and line.startswith(b"HTTP/"):
                    status = int(line.split()[1])
                elif line.startswith(b"data:"):
                    payload = line[5:].strip()
                    if payload == b"[DONE]":
                        done = True
                        continue
                    try:
                        obj = json.loads(payload)
                    except ValueError:
                        continue
                    for ch in obj.get("choices", []):
                        if (ch.get("delta") or {}).get("content"):
                            chunks += 1
                            arrivals.append(now)
                            if first is None:
                                first = now
        finally:
            writer.close()
    except Exception as e:
        status = f"ERR:{type(e).__name__}"
    total = (time.monotonic() - t0) * 1000
    gaps = [b - a for a, b in zip(arrivals, arrivals[1:])]
    return status, total, {"ttft_ms": first, "chunks": chunks,
                           "done": done, "gaps_ms": gaps}


def summarize(results, n, conc, wall):
    """results: list of (status, latency_ms, extra)."""
    statuses = Counter(str(r[0]) for r in results)
    lat = [r[1] for r in results]
    ok_lat = [r[1] for r in results if r[0] == 200]
    n_ok = statuses.get("200", 0)
    n_429 = statuses.get("429", 0)
    n_5xx = sum(v for k, v in statuses.items()
                if k.isdigit() and 500 <= int(k) < 600)
    n_conn = sum(v for k, v in statuses.items() if k.startswith("ERR"))
    out = {"n": n, "concurrency": conc, "wall_s": round(wall, 3),
           "throughput_rps": round(n / wall, 1) if wall else None,
           "ok_rps": round(n_ok / wall, 1) if wall else None,
           "statuses": dict(statuses),
           "error_rate_pct": round(100.0 * (n - n_ok) / n, 2) if n else None,
           "errors": {"http_429": n_429, "http_5xx": n_5xx,
                      "conn_errors": n_conn,
                      "other_non200": n - n_ok - n_429 - n_5xx - n_conn},
           "latency_ms_all": stats_ms(lat)}
    if ok_lat:
        out["latency_ms_ok"] = stats_ms(ok_lat)
    return out


async def _run_async(make_coro, n, conc, pace_rps=None):
    sem = asyncio.Semaphore(conc)
    gate = asyncio.Event()
    results = [None] * n
    t_start = [None]

    async def worker(i):
        if pace_rps:
            delay = t_start[0] + i / pace_rps - time.monotonic()
            if delay > 0:
                await asyncio.sleep(delay)
        else:
            await gate.wait()
        async with sem:
            results[i] = await make_coro(i)

    t_start[0] = time.monotonic() + 0.05
    tasks = [asyncio.create_task(worker(i)) for i in range(n)]
    await asyncio.sleep(0.05)  # let tasks park on the gate / pace timer
    gate.set()
    await asyncio.gather(*tasks)
    return results, time.monotonic() - t_start[0]


def run_load(make_coro, n, conc, pace_rps=None):
    """make_coro(i) -> awaitable (status, latency_ms, extra)."""
    results, wall = asyncio.run(_run_async(make_coro, n, conc, pace_rps))
    return summarize(results, n, conc, wall), results


def run_load_threaded(fn, n, conc):
    """Wave-10 style threaded client (methodology bridge)."""
    results = [None] * n
    sem = threading.Semaphore(conc)
    barrier = threading.Barrier(min(conc, n) + 1)

    def worker(i):
        if i < conc:
            barrier.wait()
        with sem:
            results[i] = fn(i)

    threads = [threading.Thread(target=worker, args=(i,)) for i in range(n)]
    t0 = time.monotonic()
    for t in threads:
        t.start()
    barrier.wait()
    for t in threads:
        t.join()
    wall = time.monotonic() - t0
    return summarize(results, n, conc, wall), results


# ---------------------------------------------------------------- processes
class Mock:
    def __init__(self):
        self.proc = subprocess.Popen(
            [sys.executable, str(HERE / "mock_perf.py"), "--port", "0"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        line = self.proc.stdout.readline().strip()
        assert line.startswith("PORT="), line
        self.port = int(line.split("=", 1)[1])

    def set(self, **kw):
        st, text, _ = req(self.port, "POST", "/__control__/set", kw)
        assert st == 200, text

    def stop(self):
        self.proc.terminate()
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()


class Gateway:
    """Fresh `unified serve` per scenario."""

    def __init__(self, binary, run_dir, mock_port, name, providers=1,
                 virtual_keys=False, bug_file=None, extra_env=None):
        self.port = free_port()
        self.dir = run_dir / name
        self.dir.mkdir(parents=True, exist_ok=True)
        self.bugs_path = Path(bug_file) if bug_file else self.dir / "bugs.jsonl"
        provs = [{"id": f"mock-{i}", "kind": "openai",
                  "base_url": f"http://127.0.0.1:{mock_port}/p/mock-{i}",
                  "api_key_env": "PERF_MOCK_KEY",
                  "models": [MODEL, EMBED_MODEL],
                  "priority": 10 + i, "enabled": True}
                 for i in range(providers)]
        config = {"port": self.port, "providers": provs, "news_feeds": [],
                  "tls": {"enabled": False},
                  "embedding_models": [{"provider": "mock-0",
                                        "model": EMBED_MODEL}]}
        if virtual_keys:
            config["virtual_keys"] = {"file": str(self.dir / "keys.json"),
                                      "required": True}
        cfg_path = self.dir / "unified.json"
        cfg_path.write_text(json.dumps(config, indent=2))
        env = dict(os.environ)
        env.update({"UNIFIED_HOME": str(self.dir),
                    "UNIFIED_BUG_FILE": str(self.bugs_path),
                    "UNIFIED_CONFIG": str(cfg_path),
                    "PERF_MOCK_KEY": "sk-perf-mock"})
        env.update(extra_env or {})
        self._log = open(self.dir / "gateway.log", "w")
        self.proc = subprocess.Popen(
            [str(binary), "serve", f"--config={cfg_path}",
             f"--port={self.port}"],
            cwd=self.dir, env=env, stdout=self._log, stderr=subprocess.STDOUT)
        deadline = time.time() + 20
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"gateway exited: {(self.dir / 'gateway.log').read_text()[-600:]}")
            if req(self.port, "GET", "/health", timeout=2)[0] == 200:
                break
            time.sleep(0.05)
        else:
            raise RuntimeError("gateway not healthy")
        tok = self.dir / "admin-token.txt"
        self.admin_token = tok.read_text().strip() if tok.exists() else None
        self.vk = None
        if virtual_keys:
            st, text, _ = req(
                self.port, "POST", "/admin/virtual-keys",
                {"label": "perf", "models": [MODEL, EMBED_MODEL]},
                {"X-Unified-Token": self.admin_token})
            assert st == 201, f"create vk: {st} {text[:200]}"
            self.vk = json.loads(text)["key"]

    def resources(self):
        """RSS / threads / fds / CPU-seconds of the gateway process."""
        out = {}
        try:
            for line in Path(f"/proc/{self.proc.pid}/status").read_text().splitlines():
                if line.startswith("VmRSS:"):
                    out["rss_mb"] = round(int(line.split()[1]) / 1024, 1)
                elif line.startswith("Threads:"):
                    out["threads"] = int(line.split()[1])
            stat = Path(f"/proc/{self.proc.pid}/stat").read_text().split()
            out["cpu_s"] = round((int(stat[13]) + int(stat[14])) / CLK_TCK, 3)
            out["fds"] = len(os.listdir(f"/proc/{self.proc.pid}/fd"))
        except OSError:
            pass
        return out

    def bugs_stats(self):
        if str(self.bugs_path) == "/dev/null" or not self.bugs_path.exists():
            return None
        raw = self.bugs_path.read_bytes()
        seqs, kinds, ops, bad = [], Counter(), Counter(), 0
        for line in raw.decode("utf-8", "replace").splitlines():
            if not line.strip():
                continue
            try:
                ev = json.loads(line)
                seqs.append(ev.get("seq"))
                kinds[ev.get("kind") or "?"] += 1
                ops[ev.get("operation") or "?"] += 1
            except ValueError:
                bad += 1
        contiguous = bool(seqs) and seqs == list(range(seqs[0], seqs[0] + len(seqs)))
        return {"lines": len(seqs), "bytes": len(raw), "unparseable": bad,
                "seq_first": seqs[0] if seqs else None,
                "seq_last": seqs[-1] if seqs else None,
                "seq_contiguous": contiguous, "kinds": dict(kinds),
                "operations": dict(ops),
                "rotated_files": sorted(p.name for p in self.dir.glob("bugs.jsonl.*"))}

    def usage_bytes(self):
        p = self.dir / "usage.jsonl"
        return p.stat().st_size if p.exists() else None

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        self._log.close()


def record(name, data, gw=None, res_before=None, load_before=None, **extra):
    row = {"name": name, **data, **extra}
    if load_before is not None:
        row["loadavg_1m_before"] = load_before
    row["loadavg_1m"] = round(os.getloadavg()[0], 2)
    if gw is not None:
        after = gw.resources()
        row["rss_mb_after"] = after.get("rss_mb")
        row["threads_after"] = after.get("threads")
        row["fds_after"] = after.get("fds")
        if res_before:
            row["rss_mb_before"] = res_before.get("rss_mb")
            if "cpu_s" in after and "cpu_s" in res_before:
                row["gateway_cpu_s_delta"] = round(
                    after["cpu_s"] - res_before["cpu_s"], 3)
    RESULTS["scenarios"].append(row)
    (HERE / "results.json").write_text(
        json.dumps(RESULTS, indent=2, ensure_ascii=False))
    lat = data.get("latency_ms_ok") or data.get("latency_ms_all") or {}
    print(f"{name:44s} n={data.get('n')} conc={data.get('concurrency')} "
          f"rps={data.get('throughput_rps')} ok_rps={data.get('ok_rps')} "
          f"st={data.get('statuses')} p50={lat.get('p50')}ms "
          f"p95={lat.get('p95')}ms p99={lat.get('p99')}ms", flush=True)
    return row


def resolve_binary(arg, run_dir):
    if arg:
        return Path(arg), "explicit --binary"
    rel = ROOT / "target" / "release" / "unified"
    if rel.exists():
        return rel, "target/release/unified (existing build, not rebuilt)"
    tar = ROOT / "dist" / "unified-v0.1-linux-x86_64.tar.gz"
    if tar.exists():
        dest = run_dir / "bin"
        dest.mkdir(parents=True, exist_ok=True)
        with tarfile.open(tar) as tf:
            member = next(m for m in tf.getmembers()
                          if m.name.endswith("/unified"))
            out = dest / "unified"
            out.write_bytes(tf.extractfile(member).read())
            out.chmod(0o755)
        return out, f"release binary from {tar.relative_to(ROOT)}"
    return ROOT / "target" / "debug" / "unified", "target/debug/unified (debug build)"


def binary_freshness(binary):
    """Is any crate source newer than the binary? (staleness evidence)"""
    b_mtime = binary.stat().st_mtime
    newer = [str(p.relative_to(ROOT)) for p in (ROOT / "crates").rglob("*.rs")
             if p.stat().st_mtime > b_mtime]
    return {"binary_mtime_utc": datetime.fromtimestamp(b_mtime, timezone.utc).isoformat(),
            "crate_rs_newer_than_binary": len(newer),
            "newer_examples": newer[:5]}


# ------------------------------------------------------------------- main
def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary")
    ap.add_argument("--quick", action="store_true",
                    help="core subset only (harness smoke)")
    args = ap.parse_args()
    run_dir = HERE / ".run" / datetime.now().strftime("%Y%m%d-%H%M%S")
    run_dir.mkdir(parents=True, exist_ok=True)
    binary, binary_src = resolve_binary(args.binary, run_dir)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    RESULTS["meta"] = {
        "when_utc": datetime.now(timezone.utc).isoformat(),
        "binary": str(binary), "binary_source": binary_src,
        "binary_sha256": sha, "binary_bytes": binary.stat().st_size,
        **binary_freshness(binary),
        "machine": {"platform": platform.platform(),
                    "cpu_count_visible": os.cpu_count(),
                    "loadavg_at_start": [round(x, 2) for x in os.getloadavg()],
                    "caveat": "shared box, ~1.5 CPU quota; load generator "
                              "and mock on same box; other lanes may build "
                              "in parallel"},
        "client": "asyncio raw sockets, fresh TCP per request "
                  "(threaded http.client kept for bridge scenarios)",
        "rate_limiter_default": "burst=120 refill=10/s per-key and "
                                "per-provider; unified serve exposes no knob",
        "wave10_baseline": "../wave10-perf/results.json",
        "quick": args.quick,
    }
    print(f"binary: {binary} ({binary_src}) sha256={sha[:16]}… "
          f"newer_rs={RESULTS['meta']['crate_rs_newer_than_binary']}", flush=True)
    mock = Mock()
    counter = [0]

    def fresh_gw(**kw):
        counter[0] += 1
        return Gateway(binary, run_dir, mock.port, f"gw{counter[0]:02d}", **kw)

    def chat_coro(gw, headers=None, content=None):
        raw = request_bytes("POST", "/v1/chat/completions",
                            chat_body(content=content) if content else chat_body(),
                            headers)
        return lambda i: async_once(gw.port, raw)

    def warm_chat(gw, headers=None, k=3):
        for _ in range(k):
            req(gw.port, "POST", "/v1/chat/completions", chat_body(), headers)

    try:
        # ---- baselines: same clients straight at the mock ---------------
        mock.set(delay_ms=0, chunks=20, chunk_ms=25)
        raw = request_bytes("POST", "/p/mock-0/v1/chat/completions", chat_body())
        data, _ = run_load(lambda i: async_once(mock.port, raw), 100, 10)
        record("baseline_direct_mock_chat_c10", data)
        data, _ = run_load(lambda i: async_once(mock.port, raw), 200, 50)
        record("baseline_direct_mock_chat_c50", data)
        data, _ = run_load_threaded(
            lambda i: (lambda r: (r[0], r[2], {}))(
                req(mock.port, "POST", "/p/mock-0/v1/chat/completions",
                    chat_body())), 100, 10)
        record("baseline_direct_mock_chat_threaded_c10", data)

        # ---- chat latency inside the burst (wave-10 names) --------------
        for delay in (0, 50):
            mock.set(delay_ms=delay)
            for conc in (1, 10, 50, 100):
                if delay == 50 and conc == 1:
                    continue
                if args.quick and not (delay == 0 and conc in (10, 50)):
                    continue
                gw = fresh_gw()
                warm_chat(gw)
                res0, load0 = gw.resources(), round(os.getloadavg()[0], 2)
                data, _ = run_load(chat_coro(gw), 100, conc)
                extra = {"mock_delay_ms": delay}
                if conc == 100 and delay == 0:
                    extra["bugs"] = gw.bugs_stats()
                    extra["usage_jsonl_bytes"] = gw.usage_bytes()
                record(f"chat_delay{delay}ms_c{conc}", data, gw=gw,
                       res_before=res0, load_before=load0, **extra)
                gw.stop()

        if not args.quick:
            # variance: c50 twice more, fresh gateway each
            mock.set(delay_ms=0)
            for rnd in (2, 3):
                gw = fresh_gw()
                warm_chat(gw)
                res0 = gw.resources()
                data, _ = run_load(chat_coro(gw), 100, 50)
                record(f"chat_delay0ms_c50_repeat{rnd}", data, gw=gw,
                       res_before=res0)
                gw.stop()

            # threaded-client bridge (wave-10 client, wave-11 binary)
            gw = fresh_gw()
            warm_chat(gw)
            data, _ = run_load_threaded(
                lambda i: (lambda r: (r[0], r[2], {}))(
                    req(gw.port, "POST", "/v1/chat/completions", chat_body())),
                100, 50)
            record("chat_threaded_client_c50", data, gw=gw)
            gw.stop()

            # ---- local echo ceiling (no provider, no rate limit) --------
            for name, path, n, conc in (
                    ("health_echo_c10", "/health", 500, 10),
                    ("health_echo_c50", "/health", 500, 50),
                    ("health_echo_c100", "/health", 1000, 100),
                    ("models_echo_c50", "/v1/models", 500, 50)):
                gw = fresh_gw()
                req(gw.port, "GET", path)
                res0 = gw.resources()
                raw = request_bytes("GET", path)
                data, _ = run_load(lambda i, r=raw, g=gw: async_once(g.port, r),
                                   n, conc)
                record(name, data, gw=gw, res_before=res0,
                       bugs=gw.bugs_stats())
                gw.stop()

            # ---- mixed endpoints ----------------------------------------
            # pattern/10: chat x4, health x2, models, embeddings,
            # messages, metrics(admin). Provider reqs = 6/10 of 180 = 108
            # (+3 warmup <= burst 120).
            gw = fresh_gw()
            warm_chat(gw)
            endpoints = [
                ("chat", "POST", "/v1/chat/completions", chat_body(), None),
                ("chat", "POST", "/v1/chat/completions", chat_body(), None),
                ("chat", "POST", "/v1/chat/completions", chat_body(), None),
                ("chat", "POST", "/v1/chat/completions", chat_body(), None),
                ("health", "GET", "/health", None, None),
                ("health", "GET", "/health", None, None),
                ("models", "GET", "/v1/models", None, None),
                ("embeddings", "POST", "/v1/embeddings",
                 {"model": EMBED_MODEL, "input": "salam donya"}, None),
                ("messages", "POST", "/v1/messages",
                 {"model": MODEL, "max_tokens": 64,
                  "messages": [{"role": "user", "content": "hi"}]}, None),
                ("metrics", "GET", "/metrics", None,
                 {"X-Unified-Token": gw.admin_token}),
            ]
            raws = [(label, request_bytes(m, p, b, h))
                    for label, m, p, b, h in endpoints]
            labels = [raws[i % len(raws)][0] for i in range(180)]
            res0 = gw.resources()
            data, results = run_load(
                lambda i: async_once(gw.port, raws[i % len(raws)][1]), 180, 60)
            per_ep = {}
            by_label = defaultdict(list)
            for label, r in zip(labels, results):
                by_label[label].append(r)
            for label, rs in sorted(by_label.items()):
                per_ep[label] = {
                    "n": len(rs),
                    "statuses": dict(Counter(str(r[0]) for r in rs)),
                    "latency_ms": stats_ms([r[1] for r in rs])}
            record("mixed_endpoints_c60", data, gw=gw, res_before=res0,
                   per_endpoint=per_ep, bugs=gw.bugs_stats())
            gw.stop()

        # ---- sustained / burst: the rate cap, measured ------------------
        mock.set(delay_ms=0)
        if not args.quick:
            gw = fresh_gw()
            res0 = gw.resources()
            data, _ = run_load(chat_coro(gw), 300, 50, pace_rps=20)
            record("sustained_paced20rps_15s_1provider", data, gw=gw,
                   res_before=res0, bugs=gw.bugs_stats())
            gw.stop()

            gw = fresh_gw(providers=5)
            res0 = gw.resources()
            data, _ = run_load(chat_coro(gw), 400, 50)
            record("burst400_c50_5providers", data, gw=gw, res_before=res0)
            gw.stop()

        # ---- streaming under load (wave-10 names) -----------------------
        mock.set(delay_ms=0, chunks=20, chunk_ms=25)
        for conc, n in ((1, 20), (10, 50), (50, 50)):
            if args.quick and conc != 10:
                continue
            gw = fresh_gw()
            req(gw.port, "POST", "/v1/chat/completions", chat_body(True))
            res0 = gw.resources()
            data, results = run_load(lambda i: async_stream_once(gw.port),
                                     n, conc)
            ttfts = [r[2]["ttft_ms"] for r in results if r[2]["ttft_ms"]]
            gaps = [g for r in results for g in r[2]["gaps_ms"]]
            record(f"stream_20chunks25ms_c{conc}", data, gw=gw,
                   res_before=res0,
                   ttft_ms=stats_ms(ttfts),
                   chunk_interarrival_ms=stats_ms(gaps),
                   chunks_per_req=sorted({r[2]["chunks"] for r in results}),
                   done_all=all(r[2]["done"] for r in results))
            gw.stop()

        if not args.quick:
            # stream + chat mixed: 25 streams + 75 chats, all at once
            gw = fresh_gw()
            warm_chat(gw)
            chat_raw = request_bytes("POST", "/v1/chat/completions", chat_body())

            def mixed_coro(i):
                if i % 4 == 0:
                    return async_stream_once(gw.port)
                return async_once(gw.port, chat_raw)
            res0 = gw.resources()
            data, results = run_load(mixed_coro, 100, 50)
            streams = [r for i, r in enumerate(results) if i % 4 == 0]
            record("stream_chat_mix_c50", data, gw=gw, res_before=res0,
                   stream_statuses=dict(Counter(str(r[0]) for r in streams)),
                   stream_chunks_per_req=sorted({r[2]["chunks"] for r in streams}),
                   stream_done_all=all(r[2]["done"] for r in streams),
                   stream_ttft_ms=stats_ms(
                       [r[2]["ttft_ms"] for r in streams if r[2]["ttft_ms"]]))
            gw.stop()

            # ---- embeddings (wave-10 names) -----------------------------
            mock.set(delay_ms=0)
            for conc, batch in ((10, 1), (50, 1), (10, 16)):
                gw = fresh_gw()
                body = {"model": EMBED_MODEL,
                        "input": "salam donya" if batch == 1
                        else [f"matn {i}" for i in range(batch)]}
                req(gw.port, "POST", "/v1/embeddings", body)
                raw = request_bytes("POST", "/v1/embeddings", body)
                res0 = gw.resources()
                data, _ = run_load(lambda i, r=raw, g=gw: async_once(g.port, r),
                                   100, conc)
                record(f"embeddings_dim384_batch{batch}_c{conc}", data, gw=gw,
                       res_before=res0)
                gw.stop()

            # ---- large prompt (~32 KiB content) -------------------------
            gw = fresh_gw()
            warm_chat(gw)
            big = "salam " * 5500  # ~33 KB
            res0 = gw.resources()
            data, _ = run_load(chat_coro(gw, content=big), 50, 10)
            record("chat_large_prompt32k_c10", data, gw=gw, res_before=res0,
                   prompt_bytes=len(big.encode()))
            gw.stop()

            # A/B: same 32 KiB prompt with guardrails disabled by env.
            # Isolates prompt-scan cost (guardrails.rs detect/find_phrase)
            # from JSON/transport/upstream cost.
            gw = fresh_gw(extra_env={"UNIFIED_GATEWAY_GUARDRAILS": "off"})
            warm_chat(gw)
            res0 = gw.resources()
            data, _ = run_load(chat_coro(gw, content=big), 50, 10)
            record("chat_large_prompt32k_guardrails_off_c10", data, gw=gw,
                   res_before=res0, prompt_bytes=len(big.encode()))
            gw.stop()

            # Prompt-size sweep at c1: gateway CPU ms/req per size.
            gw = fresh_gw()
            warm_chat(gw)
            sweep = {}
            for kb in (1, 8, 32, 128):
                content = "salam " * ((kb * 1024) // 6)
                raw = request_bytes("POST", "/v1/chat/completions",
                                    chat_body(content=content))
                cpu0 = gw.resources().get("cpu_s", 0)
                d, _ = run_load(lambda i, r=raw: async_once(gw.port, r),
                                10, 1)
                cpu1 = gw.resources().get("cpu_s", 0)
                sweep[f"{kb}KiB"] = {
                    "statuses": d["statuses"],
                    "throughput_rps": d["throughput_rps"],
                    "latency_ms": d.get("latency_ms_ok"),
                    "gateway_cpu_ms_per_req": round((cpu1 - cpu0) * 100, 1)}
            record("chat_prompt_size_sweep_c1",
                   {"n": 40, "concurrency": 1, "throughput_rps": None,
                    "ok_rps": None, "statuses": {}, "error_rate_pct": None,
                    "latency_ms_all": None},
                   gw=gw, sweep=sweep)
            gw.stop()

            # ---- error path: unknown model ------------------------------
            gw = fresh_gw()
            raw = request_bytes("POST", "/v1/chat/completions",
                                {"model": "no-such-model",
                                 "messages": [{"role": "user",
                                               "content": "hi"}]})
            res0 = gw.resources()
            data, _ = run_load(lambda i: async_once(gw.port, raw), 50, 10)
            record("error_unknown_model_c10", data, gw=gw, res_before=res0,
                   bugs=gw.bugs_stats())
            gw.stop()

            # ---- virtual-key overhead A/B x2 (wave-10 names) ------------
            for rnd in (1, 2):
                gw = fresh_gw()
                warm_chat(gw)
                res0 = gw.resources()
                data, _ = run_load(chat_coro(gw), 100, 10)
                record(f"vk_off_round{rnd}_c10", data, gw=gw, res_before=res0)
                gw.stop()
                gw = fresh_gw(virtual_keys=True)
                hdr = {"Authorization": f"Bearer {gw.vk}"}
                warm_chat(gw, hdr)
                res0 = gw.resources()
                data, _ = run_load(chat_coro(gw, hdr), 100, 10)
                record(f"vk_on_round{rnd}_c10", data, gw=gw, res_before=res0,
                       keys_file_bytes=(gw.dir / "keys.json").stat().st_size
                       if (gw.dir / "keys.json").exists() else None)
                gw.stop()

            # ---- monitor A/B x2 (wave-10 names) -------------------------
            for rnd in (1, 2):
                gw = fresh_gw(bug_file="/dev/null")
                warm_chat(gw)
                res0 = gw.resources()
                data, _ = run_load(chat_coro(gw), 100, 50)
                record(f"monitor_devnull_round{rnd}_c50", data, gw=gw,
                       res_before=res0)
                gw.stop()
                gw = fresh_gw()
                warm_chat(gw)
                res0 = gw.resources()
                data, _ = run_load(chat_coro(gw), 100, 50)
                record(f"monitor_realfile_round{rnd}_c50", data, gw=gw,
                       res_before=res0,
                       bugs=gw.bugs_stats())
                gw.stop()

            # ---- monitor growth + seq continuity under load -------------
            # One gateway: 1000 health (no rate limit) then 100 chat.
            # Snapshot monitor file before/after each phase and after a
            # clean shutdown (group-commit flush check).
            gw = fresh_gw()
            time.sleep(0.3)
            snap0 = gw.bugs_stats()
            raw = request_bytes("GET", "/health")
            data, _ = run_load(lambda i: async_once(gw.port, raw), 1000, 100)
            time.sleep(0.4)  # > group-commit interval (250 ms default)
            snap1 = gw.bugs_stats()
            res_mid = gw.resources()
            data2, _ = run_load(chat_coro(gw), 100, 50)
            time.sleep(0.4)
            snap2 = gw.bugs_stats()
            usage = gw.usage_bytes()
            gw.stop()
            snap3 = gw.bugs_stats()
            record("monitor_growth_health1000_chat100", data, gw=None,
                   phase_health=data, phase_chat=data2,
                   bugs_at_start=snap0, bugs_after_health=snap1,
                   bugs_after_chat=snap2, bugs_after_shutdown=snap3,
                   usage_jsonl_bytes=usage,
                   rss_mb_mid=res_mid.get("rss_mb"),
                   growth={
                       "health_events_per_req": round(
                           (snap1["lines"] - snap0["lines"]) / 1000, 3),
                       "health_bytes_per_req": round(
                           (snap1["bytes"] - snap0["bytes"]) / 1000, 1),
                       "chat_events_per_req": round(
                           (snap2["lines"] - snap1["lines"]) / 100, 3),
                       "chat_bytes_per_req": round(
                           (snap2["bytes"] - snap1["bytes"]) / 100, 1),
                   })

            # ---- raw fsync cost on this filesystem (wave-10 bridge) -----
            probe = run_dir / "fsync-probe.log"
            for label, do_sync in (("append_fsync", True),
                                   ("append_nosync", False)):
                ts = []
                with open(probe, "ab") as f:
                    for _ in range(50):
                        t0 = time.monotonic()
                        f.write(b"x" * 220 + b"\n")
                        f.flush()
                        if do_sync:
                            os.fsync(f.fileno())
                        ts.append((time.monotonic() - t0) * 1000)
                record(f"fsync_probe_{label}",
                       {"n": 50, "concurrency": 1,
                        "throughput_rps": None, "ok_rps": None,
                        "statuses": {}, "latency_ms_ok": stats_ms(ts)})
    finally:
        mock.stop()

    RESULTS["regression_flags"] = compare_wave10()
    (HERE / "results.json").write_text(
        json.dumps(RESULTS, indent=2, ensure_ascii=False))
    write_summary()
    print(f"\nwrote {HERE / 'results.json'} and {HERE / 'SUMMARY-EN.md'}")
    for f in RESULTS["regression_flags"]:
        print("FLAG:", f)


def compare_wave10():
    """Same-name comparison vs wave-10 results.json; returns flag strings
    and annotates each scenario row with a wave10 delta block."""
    path = HERE.parent / "wave10-perf" / "results.json"
    if not path.exists():
        return ["wave10 results.json not found; no comparison"]
    w10 = {s["name"]: s for s in json.loads(path.read_text())["scenarios"]}
    flags = []
    for s in RESULTS["scenarios"]:
        old = w10.get(s["name"])
        if not old:
            continue
        delta = {}
        if old.get("throughput_rps") and s.get("throughput_rps"):
            delta["rps_wave10"] = old["throughput_rps"]
            delta["rps_ratio"] = round(
                s["throughput_rps"] / old["throughput_rps"], 2)
        if old.get("ok_rps") is not None and s.get("ok_rps") is not None:
            delta["ok_rps_wave10"] = old["ok_rps"]
        lo = (old.get("latency_ms_ok") or {}).get("p95")
        ln = (s.get("latency_ms_ok") or {}).get("p95")
        if lo and ln:
            delta["p95_wave10_ms"] = lo
            delta["p95_ratio"] = round(ln / lo, 3)
        s["wave10"] = delta
        if delta.get("rps_ratio") is not None and delta["rps_ratio"] < 0.8:
            flags.append(f"{s['name']}: throughput {s['throughput_rps']} "
                         f"vs wave10 {old['throughput_rps']} req/s "
                         f"(ratio {delta['rps_ratio']})")
        if lo and ln and ln > 1.25 * lo and (ln - lo) > 20:
            flags.append(f"{s['name']}: p95 {ln}ms vs wave10 {lo}ms")
        errs = s.get("errors") or {}
        if errs.get("http_5xx") or errs.get("conn_errors"):
            flags.append(f"{s['name']}: {errs['http_5xx']} 5xx + "
                         f"{errs['conn_errors']} connection errors "
                         f"(wave10 had none in this scenario)")
    return flags


def get(name):
    return next((s for s in RESULTS["scenarios"] if s["name"] == name), {})


def write_summary():
    m = RESULTS["meta"]
    lines = [
        "# Wave 11 — performance / load regression (lane 13)",
        "",
        f"Run (UTC): {m['when_utc']}",
        f"Binary: {m['binary_source']} — sha256 `{m['binary_sha256'][:16]}…` "
        f"({m['binary_bytes']} bytes, mtime {m['binary_mtime_utc']}, "
        f"crate .rs newer than binary: {m['crate_rs_newer_than_binary']})",
        f"Load at start (1/5/15m): {m['machine']['loadavg_at_start']}",
        "",
        "> Shared box (~1.5 CPU quota); load generator + mock on the same "
        "machine, other lanes may build in parallel. Absolute numbers are "
        "not the product ceiling; wave-10 deltas, A/B rows and the "
        "direct-to-mock baseline are the signal. Client changed to asyncio "
        "(fresh TCP per request, as wave 10); threaded bridge rows included.",
        "> Rate limiter default burst=120 refill=10/s per-key and "
        "per-provider, no knob in `unified serve`: sustained/burst rows "
        "measure that cap (fast 429s expected).",
        "",
        "| scenario | n | conc | req/s | ok/s | statuses | err% | p50 ms | "
        "p95 ms | p99 ms | wave10 req/s | ratio | load1m |",
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|",
    ]
    for s in RESULTS["scenarios"]:
        lat = s.get("latency_ms_ok") or s.get("latency_ms_all") or {}
        w = s.get("wave10") or {}
        lines.append(
            f"| {s['name']} | {s.get('n')} | {s.get('concurrency')} | "
            f"{s.get('throughput_rps')} | {s.get('ok_rps')} | "
            f"{s.get('statuses')} | {s.get('error_rate_pct')} | "
            f"{lat.get('p50')} | {lat.get('p95')} | {lat.get('p99')} | "
            f"{w.get('rps_wave10', '—')} | {w.get('rps_ratio', '—')} | "
            f"{s.get('loadavg_1m')} |")
    lines += ["", "## Streaming", "",
              "| scenario | TTFT p50/p95 ms | gap p50/p95 ms | chunks/req | "
              "all [DONE] |", "|---|---|---|---|---|"]
    for s in RESULTS["scenarios"]:
        if s["name"].startswith("stream_20"):
            tt, gap = s.get("ttft_ms") or {}, s.get("chunk_interarrival_ms") or {}
            lines.append(f"| {s['name']} | {tt.get('p50')} / {tt.get('p95')} | "
                         f"{gap.get('p50')} / {gap.get('p95')} | "
                         f"{s.get('chunks_per_req')} | {s.get('done_all')} |")
    rss = [s["rss_mb_after"] for s in RESULTS["scenarios"]
           if s.get("rss_mb_after")]
    lines += ["", "## Resources / monitor", "",
              f"- Gateway RSS after scenarios: "
              f"{min(rss) if rss else '?'}–{max(rss) if rss else '?'} MB.",
              f"- Monitor growth: {json.dumps(get('monitor_growth_health1000_chat100').get('growth'))}",
              f"- Monitor after growth run: "
              f"{json.dumps({k: (get('monitor_growth_health1000_chat100').get('bugs_after_shutdown') or {}).get(k) for k in ('lines', 'bytes', 'unparseable', 'seq_contiguous', 'seq_last')})}",
              "", "## Regression flags (auto, vs wave 10)", ""]
    flags = RESULTS["regression_flags"]
    lines += [f"- {f}" for f in flags] or ["- none"]
    lines += ["", "Full per-scenario detail in `results.json`; method in "
              "`README.md`; interpretation in `docs/perf-wave11.md`."]
    (HERE / "SUMMARY-EN.md").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
