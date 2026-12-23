# tests-live/wave10-perf — performance / load sanity (wave 10, lane 7)

Real-HTTP load sanity of the unified gateway against a local mock
provider. Python 3 standard library only; no mocks inside the Rust code.

## Run

```sh
cd tests-live/wave10-perf
python3 perf.py            # uses dist/unified-v0.1-linux-x86_64.tar.gz
                           # binary (extracted under .run/), else
                           # target/debug/unified
python3 perf.py --binary /path/to/unified
```

Writes `results.json` (incrementally, per scenario) and `SUMMARY-FA.md`
(Persian summary) next to this file. Per-scenario gateway homes/logs go
to `.run/<timestamp>/` — safe to delete.

## Pieces

- `mock_perf.py` — separate-process mock: OpenAI chat (optional fixed
  delay), timed SSE streaming (N chunks every M ms), embeddings
  (deterministic 384-dim vectors). Knobs via `POST /__control__/set`.
- `perf.py` — orchestrator + threaded load generator. Every scenario
  gets a **fresh `unified serve` process** so rate-limiter buckets,
  breaker and monitor state never leak between scenarios.

## What is measured

- Direct-to-mock baseline (same client) to separate client/mock cost
  from gateway overhead.
- Chat latency/throughput/errors at concurrency 1/10/50/100, mock
  delay 0 and 50 ms, 100 requests per scenario.
- Sustained open-loop 20 req/s for 15 s against one provider, and a
  400-request burst across 5 same-model providers.
- Streaming under load (concurrency 1/10/50): TTFT (first content
  chunk), chunk inter-arrival, total time, chunk count, `[DONE]`.
- Embeddings (dim 384, batch 1 and 16) at concurrency 10/50.
- Virtual-key auth overhead: A/B ×2 (anonymous vs required virtual key
  created via `/admin/virtual-keys`, settle persisting to keys.json).
- Monitor write overhead: A/B ×2 at concurrency 50, `bugs.jsonl` on a
  real file vs `/dev/null` (serialization+lock kept, disk+fsync removed;
  the monitor cannot be disabled, and `sync_on_write` defaults on).
- Gateway RSS (from `/proc/<pid>/status`) before/after scenarios, and
  `bugs.jsonl` line/byte counts + `seq` contiguity after concurrency 100.

## Honesty constraints

- **Rate limiter:** the gateway default is burst=120, refill=10/s,
  per-key *and* per-provider (`crates/gateway/src/ratelimit.rs`), and
  `unified serve` exposes no config/env knob for it (only the
  `gateway-serve` proof binary has `GATEWAY_RATE_*`). Sustained chat on
  one provider is therefore capped at ~10 req/s by design; latency
  scenarios stay inside the burst (100 requests, fresh gateway) and the
  sustained scenario measures the cap itself rather than hiding it.
- **Machine:** shared box, ~1.5 CPU quota, and other lanes may be
  building in parallel — `loadavg_1m` is recorded per scenario in
  `results.json`. Absolute numbers are not the product's ceiling;
  relative comparisons (baseline vs gateway, A/B overheads) are the
  signal. The load generator is Python threads on the same box.
- Each request uses a fresh TCP connection (no keep-alive reuse), so
  numbers include connection setup on both hops.
