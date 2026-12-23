# Performance / load regression — wave 11 (lane 13)

Harness: `tests-live/wave11-perf/` (`perf.py`, `mock_perf.py`, `README.md`).
Evidence: `tests-live/wave11-perf/results.json` + `perf-run.log` (run 2),
`results-run1-0523.json` + `perf-run1-0523.log` (run 1),
`SUMMARY-EN.md` / `SUMMARY-run1-0523.md`. Baseline:
`tests-live/wave10-perf/results.json`. No code was changed in this lane;
bugs below are for the coordinator.

## Setup and caveats (read before quoting numbers)

- Binary: existing `target/release/unified`, **not rebuilt**
  (sha256 `976269d96c886c04…`, 84,150,024 bytes, built
  2026-12-22T04:58:16Z). At run 1 start 0 crate `.rs` files were newer
  than it; other lanes then edited sources during the runs (15 newer at
  run 1 meta capture, 50 at run 2, including
  `crates/core/src/bug_monitor.rs`). **Numbers describe the 04:58
  binary (wave-10-integrated), not the current source tree.** Rerun
  after the coordinator's integrated build.
- Two full runs, 2026-12-22 05:23Z and 05:27Z, on the shared box
  (~1.5 CPU quota, 4 visible CPUs) while other lanes compiled/tested:
  loadavg 1m at start 4.23 (run 1) and 16.37 (run 2). Load generator
  (asyncio, fresh TCP per request) and Python mock ran on the same box.
  Run-to-run variance is therefore large; A/B rows inside one run,
  gateway CPU ms/req, and wave-10 deltas are the reliable signal.
- Client changed vs wave 10 (asyncio instead of Python threads; fresh
  TCP either way). Threaded bridge rows are included.
- Rate limiter default burst=120, refill=10/s, per-key **and**
  per-provider, no knob in `unified serve`. Latency scenarios stay
  inside the burst; sustained/burst rows measure the cap.

## Headline verdict

**No regression vs wave 10 in any same-name scenario; the monitor
group-commit fix holds.** Auto regression flags (throughput < 0.8×
wave 10, p95 > 1.25× + 20 ms, any 5xx/connection error): **none in
either run**. Zero 5xx and zero connection errors across all scenarios
in both runs. Chat that wave 10 measured at ~8–10 req/s now runs at
~110–340 req/s at c50 (variance = machine contention; see repeats).
Even with the wave-10 threaded client, chat c50 with the real monitor
file is 139–142 req/s — above wave 10's `/dev/null` rows (102–104) and
~15× its real-file rows (8.6–9.4).

The claimed wave-10 local-echo range (~894–1282 req/s) was reproduced
once: `/health` c100 n=1000 hit **946 req/s** in run 1 (425 in run 2
under loadavg 16). It is real but not stable under contention, and it
is an echo ceiling, not a chat ceiling: chat is bounded by the
mock/client chain (direct-to-mock baseline c50 ≈ 195–205 req/s) while
gateway CPU for a small chat is only ~0.9 ms/req
(0.08–0.09 CPU-s per 100 requests).

## Core comparison (req/s; p50/p95/p99 ms for run 2)

| scenario | wave 10 | run 1 | run 2 | run 2 statuses | run 2 p50/p95/p99 |
|---|---|---|---|---|---|
| baseline direct mock c10 | 139.5 | 228.2 | 188.8 | 200×100 | 28.9/83.3/85.1 |
| chat delay0 c1 | 5.4 | 65.3 | 31.9 | 200×100 | 11.8/92.2/118.8 |
| chat delay0 c10 | 8.9 | 282.2 | 153.5 | 200×100 | 53.9/96.7/108.2 |
| chat delay0 c50 | 8.1 | 341.1 | 181.8 | 200×100 | 201.9/322.7/328.4 |
| chat delay0 c100 | 8.2 | 232.8 | 158.9 | 200×100 | 314.0/507.5/524.5 |
| chat delay50ms c10 | 8.9 | 79.9 | 79.2 | 200×100 | 101.2/183.6/193.6 |
| chat delay50ms c50 | 9.9 | 186.6 | 134.8 | 200×100 | 294.2/380.1/402.8 |
| chat delay50ms c100 | 10.1 | 230.2 | 132.8 | 200×100 | 391.2/676.3/676.7 |
| chat c50 repeats (×3 incl. above) | — | 341/153/214 | 182/219/108 | all 200 | — |
| chat threaded client c50 | (real-file 8.6–9.4) | 141.7 | 139.2 | 200×100 | 98.4/194.1/215.4 |
| health echo c10 / c50 / c100 | — | 336/552/946 | 241/153/425 | all 200 | c100: 190.1/400.8/469.1 |
| models echo c50 | — | 677.6 | 318.6 | 200×500 | 110.1/255.7/279.3 |
| mixed endpoints c60 (n=180) | — | 465.3 | 211.5 | 200×180 | 200.8/491.4/593.5 |
| sustained paced 20/s × 15 s | 10.5 (300×200, queued) | 20.1, ok 17.9 | 20.0, ok 18.0 | 200×269, 429×31 | ok: 15.0/86.4/100.7 |
| burst 400 c50, 5 providers | 8.7 (400×200) | 317.2, ok 103.9 | 217.3, ok 72.8 | 200×134, 429×266 | ok: 260.2/401.4/477.7 |
| embeddings batch1 c10 / c50 | 7.4 / 7.1 | 85.2 / 157.2 | 74.4 / 106.8 | all 200 | c50: 379.3/519.6/599.1 |
| embeddings batch16 c10 | 6.7 | 49.0 | 31.5 | 200×100 | 284.4/485.3/494.7 |
| vk off c10 (2 rounds) | 9.4 / 10.4 | 118.5 / 160.5 | 151.8 / 162.4 | all 200 | — |
| vk on c10 (2 rounds) | 8.9 / 8.4 | 121.6 / 103.7 | 107.2 / 105.9 | all 200 | — |
| monitor /dev/null c50 (2 rounds) | 101.6 / 103.8 | 184.4 / 198.7 | 146.3 / 135.6 | all 200 | — |
| monitor real file c50 (2 rounds) | 9.4 / 8.6 | 116.5 / 149.1 | 93.1 / 155.0 | all 200 | — |
| fsync probe append+fsync p50 | 64.97 ms | 17.86 ms | 18.95 ms | — | nosync p50 ≈ 0.01 ms |

Mixed endpoints (chat×72, health×36, models/embeddings/messages/
metrics×18 each) were 180/180 HTTP 200 in both runs; per-endpoint
latencies are in `results.json` (`mixed_endpoints_c60.per_endpoint`).
Embeddings were the slowest mixed component (run 1 p50 185.7 ms),
health the fastest (36.0 ms).

## Streaming

20 chunks every 25 ms from the mock (ideal ≈475 ms). All streams in
both runs delivered exactly 20 content chunks and `[DONE]`, including
the stream+chat mix (25 streams + 75 chats at c50, 100/100 HTTP 200).

| scenario | wave 10 TTFT p50 | run 1 TTFT p50/p95 | run 2 total p50/p95 | gap p50 (mock 25 ms) |
|---|---|---|---|---|
| stream c1 n=20 | 198.1 ms | 11.7/71.1 ms | 799.7/983.2 ms | 27.5 ms (run 1) |
| stream c10 n=50 | 1421.5 ms | 57.8/96.1 ms | 736.7/955.1 ms | 32.9 ms (run 1) |
| stream c50 n=50 | 8780.9 ms | 234.1/412.0 ms | 1099.7/1222.9 ms | 39.2 ms (run 1) |
| stream+chat mix c50 | — | TTFT 211.1/416.1 ms | total 304.6/1247.5 ms | — |

TTFT under load improved ~37× at c50 vs wave 10; remaining gap stretch
is mock/client scheduling on the contended box, not chunk loss.

## Monitor, usage file, resources

- Monitor growth (one gateway, 1000 health c100 + 100 chat c50, both
  runs): exactly **2.0 events/req** for health and chat,
  **430.7 bytes/req** (health) and **452.4–452.7 bytes/req** (chat);
  final file 2205 lines / ~477.5 KB, **0 unparseable, `seq`
  contiguous 1..2205**, unchanged after clean shutdown (group-commit
  flush works), no rotation files (16 MiB cap not reached:
  ~39k requests per rotation at this event size). At a sustained
  1000 req/s of health checks the monitor alone would write
  ~0.43 MB/s — health/models are monitored like chat, worth a
  coordinator decision (sample or skip echo endpoints?).
- `usage.jsonl`: 46,911–46,942 bytes per 100 chats ≈ **469 bytes/chat**.
- Gateway RSS after scenarios: 11.7–15.3 MB normally (wave 10:
  11.7–14.6 MB); large-prompt rows are the exception (below).
  Threads after drain 1–5, fds 4–5 — no leak evidence. Gateway CPU
  delta per 100 small chats 0.08–0.09 CPU-s; per 1000 health
  0.28 CPU-s (run 1).

## Findings for the coordinator (no code changed here)

### F1 — Guardrails prompt scan is ~0.8 ms CPU per KiB of prompt (high)

Large-context agent prompts pay a heavy, linear CPU tax before routing:

| prompt | gateway CPU ms/req (c1 sweep, run 2) | p50 latency |
|---|---|---|
| 1 KiB | 3.0 | 27.2 ms |
| 8 KiB | 6.0 | 81.4 ms |
| 32 KiB | 28.0 | 219.6 ms |
| 128 KiB | 103.0 | 722.0 ms |

A/B at 32 KiB c10 (run 2): guardrails on **15.3 req/s, p50 626.7 ms,
RSS after 26.3 MB** vs `UNIFIED_GATEWAY_GUARDRAILS=off` **113.7 req/s
(7.4×), p50 30.3 ms, RSS 15.2 MB**. Run 1 (guardrails on) was
25.8 req/s, RSS 28.7 MB. Likely root cause in
`crates/gateway/src/guardrails.rs`: `detect()` calls `find_phrase()`
once per injection pattern (~30) plus deny phrases, and each call
re-normalizes the whole text (`normalize_for_phrase` builds a String
plus a `Vec<(usize, usize)>` byte map, 16 bytes per input byte), on
top of `CharMap` and the secret/PII scanners. Scan cap is 256 KiB, so
worst case ≈200 ms gateway CPU per request. Suggested fix: normalize
once and search all patterns in the single normalized text (or a
multi-pattern matcher), reuse the byte map; keep semantics identical
and re-run `chat_prompt_size_sweep_c1` +
`chat_large_prompt32k_*` to prove it.

### F2 — Rate cap is now the binding limit and has no knob (decision)

With the fsync bottleneck gone, the default burst=120/refill=10/s cap
is exactly what sustained traffic hits: paced 20 req/s × 15 s →
268–269 admitted, 31–32 fast 429s (burst 120 + 10/s×15 s ≈ 270
tokens), admitted p50 9.6–15.0 ms (wave 10: all 300 eventually 200
with p50 4171 ms of queueing — the new behavior is healthier).
Burst 400 across 5 providers → only 131–134 admitted: the **per-key**
bucket caps a single anonymous key regardless of provider count.
`unified serve` still exposes no config/env knob for burst/refill.
Coordinator decision: expose it and/or revisit the default before
real multi-agent load; document that one key = 10 req/s sustained.

### F3 — Error path serializes on monitor fsync (~75–88 req/s ceiling)

Unknown-model 404 at c10: 87.7 req/s (run 1), 75.2 req/s (run 2),
p50 ≈99 ms both runs, while the monitor's own `duration_ms` for those
requests is 0–2 ms. Cause: `sync_on_error` defaults on in
`crates/core/src/bug_monitor.rs`, so every error-phase event does an
urgent `sync_data()` (fsync probe p50 ≈18–19 ms on this filesystem)
and concurrent errors queue behind it. By design for durability, but
an upstream error storm (404/429 mapping failures) is throttled to
tens of req/s and adds ~100 ms to every error response at c10.
Consider group-committing error events on a short interval or syncing
outside the append lock, and re-run `error_unknown_model_c10`.

### F4 — Virtual-key overhead suspected ~30% (needs a quiet rerun)

Four A/B rounds across both runs: vk-off c10 = 118.5/160.5/151.8/162.4
req/s (median ≈156), vk-on = 121.6/103.7/107.2/105.9 (median ≈107).
Direction is consistent but machine noise is the same order; settle
persistence is already group-committed (wave 10), so if real, the cost
is elsewhere (auth/budget accounting). Harness now records gateway CPU
delta for these rows; confirm on a quiet box before optimizing.

### F5 — Residual monitor-file overhead suspected ~20% (needs quiet rerun)

Four A/B rounds: `/dev/null` median ≈165 req/s vs real file ≈133 req/s
at chat c50, with one round inverted. Two orders of magnitude better
than wave 10's 11× gap; remaining cost is plausibly lock + write +
group-commit sync. Same quiet-rerun advice as F4.

### F6 — Minor: companion fixed port pollutes monitor on second instance

Every harness gateway logged 2 monitor error events at startup
(`COMPANION_SERVE_FAILED`, `COMPANION_BIND_FAILED`) because another
lane's `unified` instance held the fixed companion port 127.0.0.1:17321;
the gateway correctly continued without the companion. Observed
behavior is graceful, but a second instance always starts with error
events (and their urgent fsyncs, F3). Consider a configurable/disableable
companion port for multi-instance and test setups.

## Unproven / not covered

- Current source tree performance (binary predates wave-11 lane edits;
  see caveats) — rerun `python3 tests-live/wave11-perf/perf.py` after
  the integrated build, ideally on a quiet box, and compare against
  `results-run1-0523.json`.
- Quiet-machine ceilings: every absolute number here is contention-
  limited; the mock/client chain caps chat measurement at ~200 req/s
  at c50 on this box.
- Real providers (TLS, HTTP/2, WAN latency, provider 429s), Windows
  binary, keep-alive clients (server sends `Connection: close`),
  exact-cache enabled, guardrails with operator deny phrases,
  many-virtual-key scaling (per-key buckets in parallel), monitor
  rotation under sustained load (16 MiB not reached), long soak /
  memory growth beyond ~2 minutes, and streaming with a slow consumer.
