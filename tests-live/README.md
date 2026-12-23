# tests-live — live fault-injection harness

Real-HTTP tests of the unified gateway against local mock providers.
No mocks inside the Rust code, no simulated transport: the harness
starts the actual `unified serve` binary, points its provider config at
a local mock, injects faults, and asserts what a client (and the bug
monitor) actually sees. Python 3 standard library only.

## Run

```sh
cd tests-live
./run.sh                 # build (CARGO_BUILD_JOBS=2) + full harness
./run.sh --long          # + ~2min scenarios: 60s upstream timeout
                         #   failover, breaker recovery after cooldown
./run.sh --strict        # GAPs also fail the exit code
./run.sh --only breaker  # only scenarios whose name contains "breaker"
python3 harness.py       # skip the build, use target/debug/unified
python3 streaming_wave6.py --strict   # timed incremental-streaming proof
```

Admin auth: `/admin/*` requires the per-install token. Both harnesses
read it from `<data_dir>/admin-token.txt` (each scenario gateway's
`UNIFIED_HOME`, where `serve` generates it on first run) and send it
as the `X-Unified-Token` header. Setting `UNIFIED_ADMIN_TOKEN` in the
harness environment seeds that value into the data dir (0600) before
launch instead; the token value is never printed or reported.

Exit code: `1` if any FAIL (or any GAP with `--strict`), else `0`.
Each run writes artifacts (gateway configs, logs, per-scenario
`bugs.jsonl`, `report.json`) to `tests-live/.run/<timestamp>/` — safe
to delete.

If the build fails (e.g. another lane is mid-edit), the failure is
recorded as a FAIL and the harness still runs against the previous
binary, labelled `STALE` in the header and in `report.json`. A green
run against a stale binary proves that binary, not current `crates/`.

## Result tiers

| tier | meaning |
|---|---|
| PASS | behaviour holds live |
| FAIL | behaviour that should hold does not |
| GAP  | desired behaviour not wired yet; observed reality printed, run still exits 0 unless `--strict` |
| SKIP | not run (the `--long` scenarios) |

## Pieces

- `mock_provider.py` — one process, many virtual providers by path
  prefix (`base_url = http://127.0.0.1:<port>/p/mock-a`), serving both
  `POST /v1/chat/completions` (OpenAI shape) and `POST /v1/messages`
  (Anthropic shape). Faults switch at runtime via
  `POST /__control__/set {"provider": "mock-a", "mode": "429"}`:
  `ok`, any of `400 401 402 404 409 413 422 429 500 503 529`,
  `malformed`, `truncated`, `empty`, `sse` (correct OpenAI/Anthropic
  SSE stream), `slow`, `timeout`, `reset` (TCP RST, no response).
  Also per-provider `sequence` (one mode consumed per hit, for
  breaker-reset tests), `delay`, `reply`, `usage`, `retry_after`.
  `GET /__control__/stats` exposes hit counts and a request log
  (auth headers + body) so the harness can assert exactly which
  provider was tried, in what order, with what credentials.
  Usable standalone too: `python3 mock_provider.py --port 8799`.
- `harness.py` — orchestrates everything. Every scenario gets a
  **fresh gateway process** (fresh breaker/rate-limiter state, fresh
  `bugs.jsonl` under a temp `UNIFIED_HOME`) so scenarios cannot leak
  into each other. Standard topology: `mock-a` (openai, priority 10)
  → `mock-b` (openai, 20) → `mock-c` (anthropic, 30), all serving
  model `live-1`, each with distinct reply text and distinct usage
  numbers (111/22, 222/33, 333/44) so the serving provider and usage
  passthrough are unambiguous.
- `streaming_wave6.py` — timed-mock incremental streaming proof
  (first-content latency, chunk spread, disconnect cancellation,
  mid-stream errors, cross-protocol streaming, `/admin/usage` delta).
- `run.sh` — build + harness, args pass through.

## What is asserted (31 scenarios, ~70 checks)

- **Failover**: 429 / 500 / 503 / 401 / malformed JSON / truncated
  body / empty content / connection reset on the first provider all
  fail over to the next, exactly one attempt each; cross-protocol
  failover (OpenAI ingress → Anthropic provider and back, usage and
  auth headers translated); upstream 400 does **not** fail over.
- **All-down shapes**: all-500 → 502 in both protocol error shapes;
  all-429 → 429 + `Retry-After`; unknown model → 404; invalid request
  → 400 with zero upstream hits.
- **Circuit breaker**: opens after 3 consecutive failures (4th request
  skips the provider entirely), success resets the counter, all-open
  → 503 (529 on Anthropic ingress) without retrying upstream,
  recovery after the 60s cooldown (`--long`).
- **Rotation / ordering**: priority beats config order, disabled
  providers are never tried, equal-priority rotation is probed (GAP,
  see below).
- **Usage**: exact upstream numbers pass through in both protocols
  and both directions; streaming `include_usage` chunk carries them.
- **Streaming**: client-facing SSE for both protocols (event sequence,
  `[DONE]`, content type); upstream-SSE-only provider is consumed and
  serves (exact concatenated delta text, incl. trailing space).
- **Slow / hung upstream**: 2s response completes; hung upstream
  times out at the gateway's 60s limit and fails over (`--long`).
- **Bug monitor**: `bugs.jsonl` lines all parse, `seq` contiguous
  (also under 12-way concurrency), one `provider_failed` event per
  failed attempt naming the provider, gateway op start/finish/error
  pairs, `GATEWAY_HTTP_502` on failed requests, and **no API key,
  admin token or prompt text anywhere in the file**.
- **Admin**: `/health`, `/v1/models`, `/admin/usage` (401 without the
  admin token, exact aggregate totals with it), `/admin/monitor`.

## Known GAP / FAIL (live-proven 2026-12-21, binary built 20:03 UTC)

`streaming_wave6.py --strict`: **39 PASS, 0 FAIL, 0 GAP**.
`harness.py`: **70 PASS, 0 FAIL, 1 GAP, 2 SKIP** (the `--long` pair;
run separately: timeout failover 2 PASS, breaker recovery 1 PASS +
1 FAIL below). Sources were being edited by other lanes during the
run, so these numbers prove that binary, not later sources.

1. **No rotation (GAP).** 8 requests across two equal-priority
   healthy providers: mock-a served 8, mock-b 0 (strict priority).
2. **Breaker recovery (FAIL, `--long`).** After 3 failures and a 62s
   wait past the 60s breaker cooldown, mock-a still did not serve
   (mock-b answered). Retest after integration; a longer credential
   cooldown may be overriding breaker half-open recovery.
3. Fixed since the wave-5 list: upstream SSE is consumed (serves
   from the SSE-only provider, exact concatenated text), upstream
   `Retry-After: 17` propagates, and `/admin/usage` aggregate totals
   are exact.

## Notes for whoever wires the gaps

- Breaker constants in the live loop: 3 consecutive failures → open
  60s (`crates/gateway/src/lib.rs`, `Breaker`). Upstream timeout is a
  hardcoded 60s in `call_provider`. The `--long` scenarios are sized
  to those numbers; if they become configurable, shrink the waits.
- The monitor assertions pin the current event vocabulary
  (`provider_failed`, `openai_chat`, `GATEWAY_HTTP_<status>`). If the
  vocabulary changes, update `sc_monitor_events` in the same commit.
- Adding a scenario: append to `SCENARIOS` in `harness.py`; use
  `ctx.gateway(ctx.std3())` for a fresh gateway and `ctx.mock.set(...)`
  to inject faults. Use `res.check` for behaviour that must hold and
  `res.probe` for desired-but-unwired behaviour.
