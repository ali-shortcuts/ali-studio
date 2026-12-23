#!/usr/bin/env python3
"""Wave-10 performance / load sanity for the unified gateway.

Real HTTP against the real `unified serve` binary + a local mock provider
(mock_perf.py, separate process). Stdlib only.

Honesty constraints baked into the design:
* The gateway's default rate limiter (crates/gateway ratelimit.rs:
  burst=120, refill=10/s, per-key AND per-provider; `unified serve`
  exposes no knob for it) caps sustained chat at ~10 req/s per provider.
  Latency scenarios therefore use <=100 requests per fresh gateway
  (inside the burst) and a separate sustained scenario measures the cap
  itself instead of hiding it.
* The load generator is Python threads on the same shared box
  (~1.5 CPU): a direct-to-mock baseline with the same client is
  measured so gateway overhead can be separated from client/mock cost.
* Every scenario gets a fresh gateway process (fresh buckets/breaker).

Writes results.json + SUMMARY-FA.md next to this file.
Usage: python3 perf.py [--binary PATH]   (default: dist tarball binary,
extracted under .run/, else target/debug/unified)
"""
import argparse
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
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
MODEL = "perf-1"
EMBED_MODEL = "perf-embed"
RESULTS = {"scenarios": [], "notes": []}


def pct(sorted_vals, q):
    if not sorted_vals:
        return None
    i = min(len(sorted_vals) - 1, max(0, int(round(q * (len(sorted_vals) - 1)))))
    return sorted_vals[i]


def stats_ms(vals):
    s = sorted(vals)
    return {"n": len(s), "min": round(s[0], 2), "p50": round(pct(s, 0.50), 2),
            "p95": round(pct(s, 0.95), 2), "p99": round(pct(s, 0.99), 2),
            "max": round(s[-1], 2),
            "mean": round(sum(s) / len(s), 2)}


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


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
    except Exception as e:  # connection refused/reset/timeout under load
        return f"ERR:{type(e).__name__}", str(e), (time.monotonic() - t0) * 1000
    finally:
        conn.close()


def chat_body(stream=False):
    b = {"model": MODEL,
         "messages": [{"role": "user", "content": "salam, yek jomle begoo"}]}
    if stream:
        b["stream"] = True
    return b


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
                 virtual_keys=False, bug_file=None):
        self.port = free_port()
        self.dir = run_dir / name
        self.dir.mkdir(parents=True, exist_ok=True)
        self.bugs_path = Path(bug_file) if bug_file else self.dir / "bugs.jsonl"
        provs = []
        for i in range(providers):
            provs.append({
                "id": f"mock-{i}", "kind": "openai",
                "base_url": f"http://127.0.0.1:{mock_port}/p/mock-{i}",
                "api_key_env": "PERF_MOCK_KEY",
                "models": [MODEL, EMBED_MODEL],
                "priority": 10 + i, "enabled": True})
        config = {"port": self.port, "providers": provs, "news_feeds": [],
                  "tls": {"enabled": False},
                  "embedding_models": [{"provider": "mock-0",
                                        "model": EMBED_MODEL}]}
        if virtual_keys:
            config["virtual_keys"] = {
                "file": str(self.dir / "keys.json"), "required": True}
        cfg_path = self.dir / "unified.json"
        cfg_path.write_text(json.dumps(config, indent=2))
        env = dict(os.environ)
        env.update({"UNIFIED_HOME": str(self.dir),
                    "UNIFIED_BUG_FILE": str(self.bugs_path),
                    "UNIFIED_CONFIG": str(cfg_path),
                    "PERF_MOCK_KEY": "sk-perf-mock"})
        self._log = open(self.dir / "gateway.log", "w")
        self.proc = subprocess.Popen(
            [str(binary), "serve", f"--config={cfg_path}",
             f"--port={self.port}"],
            cwd=self.dir, env=env, stdout=self._log,
            stderr=subprocess.STDOUT)
        deadline = time.time() + 20
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"gateway exited: {(self.dir / 'gateway.log').read_text()[-600:]}")
            try:
                if req(self.port, "GET", "/health", timeout=2)[0] == 200:
                    break
            except Exception:
                pass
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

    def rss_mb(self):
        try:
            for line in Path(f"/proc/{self.proc.pid}/status").read_text().splitlines():
                if line.startswith("VmRSS:"):
                    return round(int(line.split()[1]) / 1024, 1)
                if line.startswith("Threads:"):
                    self.threads = int(line.split()[1])
        except OSError:
            pass
        return None

    def bugs_stats(self):
        if not self.bugs_path.exists() or str(self.bugs_path) == "/dev/null":
            return None
        raw = self.bugs_path.read_bytes()
        seqs, kinds, bad = [], Counter(), 0
        for line in raw.decode("utf-8", "replace").splitlines():
            if not line.strip():
                continue
            try:
                ev = json.loads(line)
                seqs.append(ev.get("seq"))
                kinds[ev.get("kind") or ev.get("event") or "?"] += 1
            except ValueError:
                bad += 1
        contiguous = seqs == list(range(seqs[0], seqs[0] + len(seqs))) if seqs else None
        return {"lines": len(seqs), "bytes": len(raw), "unparseable": bad,
                "seq_contiguous": contiguous, "kinds": dict(kinds)}

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        self._log.close()


def run_load(fn, n, conc, pace_rps=None):
    """fn(i) -> (status, latency_ms, extra_dict). Barrier-synchronised
    closed loop (or open-loop paced when pace_rps set)."""
    results = [None] * n
    sem = threading.Semaphore(conc)
    barrier = threading.Barrier(min(conc, n) + 1) if not pace_rps else None

    def worker(i):
        if barrier and i < conc:
            barrier.wait()
        with sem:
            results[i] = fn(i)

    threads = [threading.Thread(target=worker, args=(i,)) for i in range(n)]
    t0 = time.monotonic()
    if pace_rps:
        for i, t in enumerate(threads):
            target = t0 + i / pace_rps
            wait = target - time.monotonic()
            if wait > 0:
                time.sleep(wait)
            t.start()
    else:
        for t in threads:
            t.start()
        barrier.wait()  # release the first wave together
    for t in threads:
        t.join()
    wall = time.monotonic() - t0
    statuses = Counter(str(r[0]) for r in results)
    lat = [r[1] for r in results]
    ok_lat = [r[1] for r in results if r[0] == 200]
    out = {"n": n, "concurrency": conc, "wall_s": round(wall, 3),
           "throughput_rps": round(n / wall, 1),
           "ok_rps": round(statuses.get("200", 0) / wall, 1),
           "statuses": dict(statuses),
           "latency_ms_all": stats_ms(lat)}
    if ok_lat:
        out["latency_ms_ok"] = stats_ms(ok_lat)
    return out, results


def record(name, data, **extra):
    row = {"name": name, **data, **extra,
           "loadavg_1m": round(os.getloadavg()[0], 2)}
    RESULTS["scenarios"].append(row)
    # Incremental save: a killed run still leaves its numbers behind.
    (HERE / "results.json").write_text(
        json.dumps(RESULTS, indent=2, ensure_ascii=False))
    lat = data.get("latency_ms_ok") or data.get("latency_ms_all") or {}
    print(f"{name:44s} n={data.get('n')} conc={data.get('concurrency')} "
          f"rps={data.get('throughput_rps')} ok={data.get('statuses')} "
          f"p50={lat.get('p50')}ms p95={lat.get('p95')}ms", flush=True)
    return row


def stream_once(port, headers=None):
    """Raw-socket SSE read: TTFT (first content), inter-arrival, total."""
    body = json.dumps(chat_body(stream=True)).encode()
    hdrs = {"Content-Type": "application/json",
            "Content-Length": str(len(body)), "Connection": "close"}
    hdrs.update(headers or {})
    head = ("POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n"
            + "".join(f"{k}: {v}\r\n" for k, v in hdrs.items()) + "\r\n")
    t0 = time.monotonic()
    status, first_content, arrivals, chunks, done = None, None, [], 0, False
    buf = b""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=30) as s:
            s.sendall(head.encode() + body)
            while True:
                data = s.recv(65536)
                if not data:
                    break
                now = (time.monotonic() - t0) * 1000
                buf += data
                while b"\n" in buf:
                    line, buf = buf.split(b"\n", 1)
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
                            content = (ch.get("delta") or {}).get("content")
                            if content:
                                chunks += 1
                                arrivals.append(now)
                                if first_content is None:
                                    first_content = now
    except Exception as e:
        status = f"ERR:{type(e).__name__}"
    total = (time.monotonic() - t0) * 1000
    gaps = [b - a for a, b in zip(arrivals, arrivals[1:])]
    return status, total, {"ttft_ms": first_content, "chunks": chunks,
                           "done": done, "gaps_ms": gaps}


def resolve_binary(arg, run_dir):
    if arg:
        return Path(arg), "explicit --binary"
    tar = ROOT / "dist" / "unified-v0.1-linux-x86_64.tar.gz"
    if tar.exists():
        dest = run_dir / "bin"
        dest.mkdir(parents=True, exist_ok=True)
        with tarfile.open(tar) as tf:
            member = next(m for m in tf.getmembers()
                          if m.name.endswith("/unified"))
            src = tf.extractfile(member)
            out = dest / "unified"
            out.write_bytes(src.read())
            out.chmod(0o755)
        return out, f"release binary from {tar.relative_to(ROOT)}"
    return ROOT / "target" / "debug" / "unified", "target/debug/unified (debug build)"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary")
    args = ap.parse_args()
    run_dir = HERE / ".run" / datetime.now().strftime("%Y%m%d-%H%M%S")
    run_dir.mkdir(parents=True, exist_ok=True)
    binary, binary_src = resolve_binary(args.binary, run_dir)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    RESULTS["meta"] = {
        "when_utc": datetime.now(timezone.utc).isoformat(),
        "binary": str(binary), "binary_source": binary_src,
        "binary_sha256": sha, "binary_bytes": binary.stat().st_size,
        "machine": {"platform": platform.platform(),
                    "cpu_count_visible": os.cpu_count(),
                    "caveat": "shared box, ~1.5 CPU quota; Python thread "
                              "load generator on same box"},
        "rate_limiter_default": "burst=120 refill=10/s per-key and "
                                "per-provider (ratelimit.rs); unified serve "
                                "exposes no knob",
    }
    print(f"binary: {binary} ({binary_src}) sha256={sha[:16]}…", flush=True)
    mock = Mock()
    gw_counter = [0]

    def fresh_gw(**kw):
        gw_counter[0] += 1
        return Gateway(binary, run_dir, mock.port,
                       f"gw{gw_counter[0]:02d}", **kw)

    def chat_fn(gw, headers=None):
        return lambda i: (lambda r: (r[0], r[2], {}))(
            req(gw.port, "POST", "/v1/chat/completions", chat_body(),
                headers))

    try:
        # ---- baseline: same client straight at the mock -----------------
        mock.set(delay_ms=0, chunks=20, chunk_ms=25)
        data, _ = run_load(
            lambda i: (lambda r: (r[0], r[2], {}))(
                req(mock.port, "POST", "/p/mock-0/v1/chat/completions",
                    chat_body())), 100, 10)
        record("baseline_direct_mock_chat_c10", data)

        # ---- chat latency inside the burst, delay 0 and 50ms ------------
        for delay in (0, 50):
            mock.set(delay_ms=delay)
            for conc in (1, 10, 50, 100):
                if delay == 50 and conc == 1:
                    continue
                gw = fresh_gw()
                rss0 = gw.rss_mb()
                for _ in range(3):  # warmup (counts against burst: 103<=120)
                    req(gw.port, "POST", "/v1/chat/completions", chat_body())
                data, _ = run_load(chat_fn(gw), 100, conc)
                extra = {"mock_delay_ms": delay, "rss_mb_before": rss0,
                         "rss_mb_after": gw.rss_mb(),
                         "threads_after": getattr(gw, "threads", None)}
                if conc == 100 and delay == 0:
                    extra["bugs"] = gw.bugs_stats()
                record(f"chat_delay{delay}ms_c{conc}", data, **extra)
                gw.stop()

        # ---- sustained throughput: the 10/s cap, measured ---------------
        mock.set(delay_ms=0)
        gw = fresh_gw()
        data, _ = run_load(chat_fn(gw), 300, 50, pace_rps=20)
        record("sustained_paced20rps_15s_1provider", data,
               rss_mb_after=gw.rss_mb(), bugs=gw.bugs_stats())
        gw.stop()

        gw = fresh_gw(providers=5)
        data, _ = run_load(chat_fn(gw), 400, 50)
        record("burst400_c50_5providers", data, rss_mb_after=gw.rss_mb())
        gw.stop()

        # ---- streaming under load ---------------------------------------
        mock.set(delay_ms=0, chunks=20, chunk_ms=25)
        for conc, n in ((1, 20), (10, 50), (50, 50)):
            gw = fresh_gw()
            req(gw.port, "POST", "/v1/chat/completions", chat_body(True))
            data, results = run_load(lambda i: stream_once(gw.port), n, conc)
            ttfts = [r[2]["ttft_ms"] for r in results if r[2]["ttft_ms"]]
            gaps = [g for r in results for g in r[2]["gaps_ms"]]
            record(f"stream_20chunks25ms_c{conc}", data,
                   ttft_ms=stats_ms(ttfts) if ttfts else None,
                   chunk_interarrival_ms=stats_ms(gaps) if gaps else None,
                   chunks_per_req=sorted({r[2]["chunks"] for r in results}),
                   done_all=all(r[2]["done"] for r in results),
                   rss_mb_after=gw.rss_mb())
            gw.stop()

        # ---- embeddings --------------------------------------------------
        mock.set(delay_ms=0)
        for conc, batch in ((10, 1), (50, 1), (10, 16)):
            gw = fresh_gw()
            body = {"model": EMBED_MODEL,
                    "input": "salam donya" if batch == 1
                    else [f"matn {i}" for i in range(batch)]}
            req(gw.port, "POST", "/v1/embeddings", body)
            data, _ = run_load(
                lambda i, b=body, g=gw: (lambda r: (r[0], r[2], {}))(
                    req(g.port, "POST", "/v1/embeddings", b)), 100, conc)
            record(f"embeddings_dim384_batch{batch}_c{conc}", data,
                   rss_mb_after=gw.rss_mb())
            gw.stop()

        # ---- virtual-key auth overhead (A/B x2) --------------------------
        mock.set(delay_ms=0)
        for rnd in (1, 2):
            gw = fresh_gw()
            for _ in range(3):
                req(gw.port, "POST", "/v1/chat/completions", chat_body())
            data, _ = run_load(chat_fn(gw), 100, 10)
            record(f"vk_off_round{rnd}_c10", data)
            gw.stop()
            gw = fresh_gw(virtual_keys=True)
            hdr = {"Authorization": f"Bearer {gw.vk}"}
            for _ in range(3):
                req(gw.port, "POST", "/v1/chat/completions", chat_body(), hdr)
            data, _ = run_load(chat_fn(gw, hdr), 100, 10)
            record(f"vk_on_round{rnd}_c10", data,
                   keys_file_bytes=(gw.dir / "keys.json").stat().st_size
                   if (gw.dir / "keys.json").exists() else None)
            gw.stop()

        # ---- monitor write overhead (A/B x2, conc 50) --------------------
        for rnd in (1, 2):
            gw = fresh_gw(bug_file="/dev/null")
            for _ in range(3):
                req(gw.port, "POST", "/v1/chat/completions", chat_body())
            data, _ = run_load(chat_fn(gw), 100, 50)
            record(f"monitor_devnull_round{rnd}_c50", data)
            gw.stop()
            gw = fresh_gw()
            for _ in range(3):
                req(gw.port, "POST", "/v1/chat/completions", chat_body())
            data, _ = run_load(chat_fn(gw), 100, 50)
            record(f"monitor_realfile_round{rnd}_c50", data,
                   bugs=gw.bugs_stats())
            gw.stop()
        # ---- raw fsync cost on this filesystem (monitor bottleneck) ----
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
                    "latency_ms_ok": stats_ms(ts)})
    finally:
        mock.stop()

    (HERE / "results.json").write_text(
        json.dumps(RESULTS, indent=2, ensure_ascii=False))
    write_summary()
    print(f"\nwrote {HERE / 'results.json'} and {HERE / 'SUMMARY-FA.md'}")


def get(name):
    return next((s for s in RESULTS["scenarios"] if s["name"] == name), {})


def line(name, label):
    s = get(name)
    lat = s.get("latency_ms_ok") or s.get("latency_ms_all") or {}
    return (f"| {label} | {s.get('n')} | {s.get('concurrency')} | "
            f"{s.get('throughput_rps')} | {s.get('statuses')} | "
            f"{lat.get('p50')} | {lat.get('p95')} | {lat.get('max')} |")


def write_summary():
    m = RESULTS["meta"]
    rows = "\n".join([
        line("baseline_direct_mock_chat_c10", "مستقیم به موک (خط مبنا)"),
        line("chat_delay0ms_c1", "چت، تأخیر موک ۰"),
        line("chat_delay0ms_c10", "چت، تأخیر موک ۰"),
        line("chat_delay0ms_c50", "چت، تأخیر موک ۰"),
        line("chat_delay0ms_c100", "چت، تأخیر موک ۰"),
        line("chat_delay50ms_c10", "چت، تأخیر موک ۵۰ms"),
        line("chat_delay50ms_c50", "چت، تأخیر موک ۵۰ms"),
        line("chat_delay50ms_c100", "چت، تأخیر موک ۵۰ms"),
        line("sustained_paced20rps_15s_1provider",
             "پایدار ۲۰ req/s به‌مدت ۱۵ ثانیه، ۱ پروایدر"),
        line("burst400_c50_5providers", "برست ۴۰۰ درخواست، ۵ پروایدر هم‌مدل"),
        line("embeddings_dim384_batch1_c10", "امبدینگ dim=384 تکی"),
        line("embeddings_dim384_batch1_c50", "امبدینگ dim=384 تکی"),
        line("embeddings_dim384_batch16_c10", "امبدینگ بچ ۱۶تایی"),
        line("vk_off_round1_c10", "بدون کلید مجازی (دور ۱)"),
        line("vk_on_round1_c10", "با کلید مجازی (دور ۱)"),
        line("vk_off_round2_c10", "بدون کلید مجازی (دور ۲)"),
        line("vk_on_round2_c10", "با کلید مجازی (دور ۲)"),
        line("monitor_devnull_round1_c50", "مانیتور روی /dev/null (دور ۱)"),
        line("monitor_realfile_round1_c50", "مانیتور روی فایل واقعی (دور ۱)"),
        line("monitor_devnull_round2_c50", "مانیتور روی /dev/null (دور ۲)"),
        line("monitor_realfile_round2_c50", "مانیتور روی فایل واقعی (دور ۲)"),
    ])
    stream_rows = []
    for conc in (1, 10, 50):
        s = get(f"stream_20chunks25ms_c{conc}")
        tt, gap = s.get("ttft_ms") or {}, s.get("chunk_interarrival_ms") or {}
        lat = s.get("latency_ms_ok") or {}
        stream_rows.append(
            f"| {conc} | {s.get('n')} | {s.get('statuses')} | "
            f"{tt.get('p50')} / {tt.get('p95')} | "
            f"{gap.get('p50')} / {gap.get('p95')} | {lat.get('p50')} | "
            f"{s.get('chunks_per_req')} | {s.get('done_all')} |")
    bugs = get("chat_delay0ms_c100").get("bugs") or {}
    rss = [s.get("rss_mb_after") for s in RESULTS["scenarios"]
           if s.get("rss_mb_after")]
    text = f"""# موج ۱۰ — سلامت عملکرد و بار (Lane 7)

تاریخ اجرا (UTC): {m['when_utc']}
باینری: {m['binary_source']} — sha256 `{m['binary_sha256'][:16]}…` ({m['binary_bytes']} بایت)

> **هشدار ماشین:** این اعداد روی ماشین اشتراکی با سهمیه تقریبی ۱٫۵ CPU گرفته شده‌اند و مولّد بار (پایتون، چندنخی) روی همان ماشین است؛ پس اعداد مطلق سقف توان واقعی نیستند و فقط برای مقایسه نسبی و پیدا کردن گلوگاه/نقص معتبرند. خط مبنای «مستقیم به موک» هزینه خودِ کلاینت+موک را نشان می‌دهد.

> **سقف نرخ پیش‌فرض:** محدودکننده نرخ گیت‌وی به‌صورت پیش‌فرض burst=120 و refill=10/s است (هم per-key و هم per-provider) و `unified serve` هیچ تنظیمی برای آن ندارد؛ یعنی چت پایدار روی یک پروایدر عملاً ~۱۰ درخواست/ثانیه سقف دارد. سناریوهای تأخیر داخل برست (۱۰۰ درخواست با گیت‌وی تازه) سنجیده شده‌اند و سناریوی «پایدار» خودِ سقف را اندازه می‌گیرد.

## چت / امبدینگ / سربارها

| سناریو | n | هم‌زمانی | throughput (req/s) | وضعیت‌ها | p50 (ms) | p95 (ms) | max (ms) |
|---|---|---|---|---|---|---|---|
{rows}

## استریم (۲۰ چانک، هر ۲۵ms از موک؛ مدت ایده‌آل ~۴۷۵ms)

| هم‌زمانی | n | وضعیت‌ها | TTFT p50/p95 (ms) | فاصله چانک p50/p95 (ms) | کل p50 (ms) | چانک در هر پاسخ | [DONE] همه |
|---|---|---|---|---|---|---|---|
{chr(10).join(stream_rows)}

## حافظه و مانیتور

- RSS گیت‌وی بعد از سناریوها: بین {min(rss) if rss else '؟'} تا {max(rss) if rss else '؟'} مگابایت.
- فایل مانیتور بعد از ۱۰۰ درخواست هم‌زمان (c100): {bugs.get('lines')} خط، {bugs.get('bytes')} بایت، خط خراب: {bugs.get('unparseable')}، پیوستگی seq: {bugs.get('seq_contiguous')}.

## یافته اصلی: fsync مانیتور، گلوگاه سریال کل گیت‌وی

(متن یافته‌ها بر اساس اجرای ۲۰۲۶-۱۲-۲۲ نوشته شده؛ جدول‌های بالا از اجرای جاری‌اند.)

توان عملیاتی چت در همه سناریوها روی ~۹ req/s قفل شد و تأخیر موک (۰ یا ۵۰ms) و هم‌زمانی (۱۰ تا ۱۰۰) اثری نداشت؛ یعنی یک مرحله سریال ~۱۱۰ms به‌ازای هر درخواست وجود دارد. A/B مانیتور آن را پیدا کرد: با `bugs.jsonl` روی `/dev/null` توان به ~۱۰۲ req/s رسید (حدود ۱۱ برابر)، با فایل واقعی ~۹ req/s ماند (هر دو دور، درهم‌تنیده).

علت دقیق در کد: هر درخواست چت ۲ رویداد مانیتور می‌نویسد (start/finish؛ در فایل c100: ‏۲۰۸ رویداد برای ۱۰۳ درخواست) و `append_locked` در `crates/core/src/bug_monitor.rs` هر append را زیر قفل سراسری مانیتور با `sync_data()` (fsync) انجام می‌دهد (`sync_on_write` پیش‌فرض روشن است و هیچ تنظیم env/config برای خاموش‌کردنش در `unified serve` نیست). پروب خام همین فایل‌سیستم: append+fsync ‏p50≈{get('fsync_probe_append_fsync').get('latency_ms_ok', {}).get('p50')}ms و p95≈{get('fsync_probe_append_fsync').get('latency_ms_ok', {}).get('p95')}ms، در برابر append بدون fsync ‏p50≈{get('fsync_probe_append_nosync').get('latency_ms_ok', {}).get('p50')}ms. پس سقف توان گیت‌وی عملاً = ۱ ÷ (۲ × هزینه fsync) است، مستقل از CPU و تعداد پروایدر (برست ۵ پروایدری هم ~۹ req/s ماند) و حتی از سقف نرخ ۱۰/s هم پایین‌تر/هم‌مرتبه است. در استریم هم TTFT زیر بار به‌همین دلیل ثانیه‌ای می‌شود، هرچند فاصله چانک‌ها بعد از شروع سالم است و هیچ چانکی گم نشد.

بازتولید: `python3 perf.py` و مقایسه ردیف‌های `monitor_devnull_*` با `monitor_realfile_*`؛ یا دستی: `UNIFIED_BUG_FILE=/dev/null unified serve …` در برابر مسیر واقعی، ۱۰۰ درخواست چت با هم‌زمانی ۵۰ به موک محلی.

پیشنهاد رفع (در این لین اعمال نشده): fsync را از مسیر داغ بردارید — مثلاً نویسنده پس‌زمینه با صف و fsync دوره‌ای/دسته‌ای (group commit)، یا `sync_on_write` قابل‌تنظیم با پیش‌فرض خاموش برای رویدادهای عادی و روشن فقط برای خطاها؛ قفل سراسری هم نباید در طول fsync نگه داشته شود.

## یافته دوم: سقف نرخ پیش‌فرض بدون تنظیم

burst=120 و refill=10/s (per-key و per-provider) و `unified serve` هیچ knobi برای آن ندارد (فقط باینری اثبات `gateway-serve` ‏`GATEWAY_RATE_*` دارد). در سناریوی پایدار ۲۰ req/s همه ۳۰۰ درخواست سرانجام ۲۰۰ گرفتند، ولی چون صف داخلی گیت‌وی (همان گلوگاه fsync) درخواست‌ها را ثانیه‌ها نگه داشت و باکت در همان مدت refill شد؛ p50 پاسخ ۴٫۲ ثانیه بود. اگر گلوگاه fsync رفع شود، این سقف ۱۰/s روی یک پروایدر خودش را به‌صورت 429 نشان خواهد داد و برای بار واقعی باید قابل‌تنظیم شود.

## بقیه نتایج

- هیچ خطایی (غیر از صف/تأخیر) دیده نشد: همه سناریوها ۱۰۰٪ وضعیت ۲۰۰، از جمله هم‌زمانی ۱۰۰ و برست ۴۰۰تایی؛ `seq` مانیتور زیر بار پیوسته و بدون خط خراب ماند.
- سربار کلید مجازی در سایه گلوگاه fsync قابل‌تفکیک دقیق نیست: دورها ~۸٫۴–۸٫۹ req/s با کلید در برابر ~۹٫۴–۱۰٫۴ بدون کلید (settle در هر درخواست فایل کلیدها را با fsync بازنویسی می‌کند، پس بعد از رفع گلوگاه مانیتور احتمالاً گلوگاه بعدی همین است؛ باید دوباره سنجیده شود).
- RSS گیت‌وی کوچک ماند (~۱۲–۱۵MB) و با هم‌زمانی ۱۰۰ رشد نگران‌کننده‌ای نداشت.

جزئیات کامل هر سناریو (از جمله loadavg لحظه‌ای هر سناریو) در `results.json` است. روش اجرا و تفسیر در `README.md`.
"""
    (HERE / "SUMMARY-FA.md").write_text(text)


if __name__ == "__main__":
    main()
