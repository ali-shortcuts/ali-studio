# tests-live/wave11-perf — performance / load regression (wave 11, lane 13)

Repeatable real-HTTP load harness for the unified gateway against a local
mock provider. Python 3 standard library only; no mocks inside the Rust
code. Successor to `tests-live/wave10-perf` (same core scenario
names/shapes, so rows compare 1:1); interpretation of the wave-11 run is
in `docs/perf-wave11.md`.

## Run

```sh
cd tests-live/wave11-perf
python3 perf.py                 # target/release/unified if present,
                                # else dist tarball binary, else debug
python3 perf.py --binary /path/to/unified
python3 perf.py --quick         # core subset (harness smoke, ~10 s)
```

Writes `results.json` (incrementally, per scenario) and `SUMMARY-EN.md`
next to this file. Per-scenario gateway homes/logs go to
`.run/<timestamp>/` — safe to delete. A full run takes ~1.5–3 min on the
shared box (15 s of that is the paced sustained scenario).

The harness does **not** build the binary. `results.json:meta` records
the binary path/sha256/mtime and how many crate `.rs` files are newer
than it, so a stale binary is visible in the evidence instead of silent.

## Pieces

- `mock_perf.py` — separate-process mock (from wave 10): OpenAI chat
  (optional fixed delay), timed SSE streaming (N chunks every M ms),
  embeddings (deterministic 384-dim vectors). Knobs via
  `POST /__control__/set`.
- `perf.py` — orchestrator + load generator. Every scenario gets a
  **fresh `unified serve` process** so rate-limiter buckets, breaker and
  monitor state never leak between scenarios (exception:
  `monitor_growth_*`, which deliberately reuses one gateway).

## What is measured

- Direct-to-mock baselines (asyncio and threaded clients) to separate
  client/mock cost from gateway overhead.
- Chat latency/throughput/error-rate at concurrency 1/10/50/100, mock
  delay 0 and 50 ms, 100 requests per scenario (inside the rate burst);
  chat c50 repeated 3× for variance; one threaded-client row as a
  methodology bridge to wave 10.
- Local echo ceiling: `/health` at c10/c50/c100 (n=500–1000) and
  `/v1/models` c50 — no provider, no rate limit.
- Mixed endpoints c60 (chat/messages/embeddings/models/health/metrics,
  per-endpoint status + latency breakdown).
- Sustained open-loop 20 req/s for 15 s on one provider, and a
  400-request burst across 5 same-model providers (rate-cap evidence:
  expect fast 429s, see below).
- Streaming under load (c1/c10/c50): TTFT (first content chunk), chunk
  inter-arrival, total time, chunk count, `[DONE]`; plus a stream+chat
  mix (25 streams + 75 chats at c50).
- Embeddings (dim 384, batch 1 and 16) at c10/c50.
- Large prompt: ~32 KiB chat at c10, the same with guardrails off
  (`UNIFIED_GATEWAY_GUARDRAILS=off`) as an A/B, and a 1/8/32/128 KiB
  prompt-size sweep at c1 with gateway CPU ms/req per size.
- Error path: unknown model (404) latency at c10.
- Virtual-key auth overhead A/B ×2; monitor write overhead A/B ×2 at c50
  (`bugs.jsonl` real file vs `/dev/null`).
- Monitor growth/seq: 1000 health + 100 chat on one gateway —
  events/bytes per request, `seq` contiguity, unparseable lines,
  rotation files, state after clean shutdown; `usage.jsonl` size.
- Per scenario: p50/p95/p99, throughput and ok-throughput, error rate
  split (429 / other 4xx / 5xx / connection errors), gateway
  RSS/threads/fds/CPU-seconds delta (from `/proc/<pid>`), loadavg.
- Auto regression flags vs `../wave10-perf/results.json` for same-name
  rows: throughput < 0.8× wave 10, p95 > 1.25× wave 10 (+20 ms), or any
  5xx/connection errors. Flags are printed and stored in
  `results.json:regression_flags`; they are evidence to inspect, not
  verdicts (shared machine, see below).

## Honesty constraints

- **Rate limiter:** gateway default burst=120, refill=10/s, per-key
  *and* per-provider; `unified serve` exposes no config/env knob.
  Sustained chat on one provider (or one anonymous key, any provider
  count) is capped at 10 req/s after the burst — by design. Latency
  scenarios stay inside the burst; sustained/burst scenarios measure
  the cap itself. A 429 in those rows is the cap working, not an error
  regression; 5xx/connection errors would be.
- **Machine:** shared box, ~1.5 CPU quota, other lanes may be
  compiling/testing in parallel — loadavg is recorded per scenario and
  run-to-run variance is large (chat c50 repeats in one run spanned
  ~150–340 req/s). Absolute numbers are not the product's ceiling;
  relative comparisons (baseline vs gateway, A/B rows, wave-10 deltas,
  gateway CPU ms/req) are the signal. Load generator and mock run on
  the same box.
- **Client change vs wave 10:** asyncio raw sockets instead of Python
  threads (fresh TCP per request either way; the server sends
  `Connection: close`). Threaded bridge rows are included so the
  methodology change is measurable, not hidden.
- **Binary freshness:** if other lanes edited crate sources after the
  binary was built, numbers describe that binary, not the current
  source tree. `meta.crate_rs_newer_than_binary` says how stale; rerun
  after the coordinator's integrated build before quoting numbers as
  current-source performance.
