# Gateway wave 11 — parity + adversarial bug hunt

Scope: `crates/gateway/**`, `tests-live/wave11-gateway/**`, this file.
Local only, v0.1, no GitHub. English-only shipped strings.

Method (monitor cycle): each bug below was first written as a
regression test against correct behaviour
(`crates/gateway/tests/wave11_regression.rs`, 16 tests) and checked
against the wave-10 code by execution and code reading; root causes
were fixed in the gateway, then the same scenarios were re-proven
live with real processes (`tests-live/wave11-gateway/run.py`:
gateway-serve + mock Anthropic/OpenAI upstreams). Where the monitor
could not see a failure class, a monitor record was added
(`failover_budget_exhausted` with attempt count; quota warnings now
include in-flight reservations, so the monitor's quota picture
matches admission reality).

## Bugs found and fixed

1. **Cache tokens miscounted in usage (quota/TPM/billing wrong).**
   `Usage.prompt_tokens` meant "uncached input" for Anthropic and
   "total including cache" for OpenAI. Anthropic→OpenAI rendering
   undercounted prompt/total (cached could exceed prompt);
   OpenAI→Anthropic double-counted cached tokens; virtual-key
   settle priced prompt as uncached input, so Anthropic cache
   tokens were never charged and OpenAI cached tokens were charged
   at full input price. Fix: one semantics — `prompt_tokens` is the
   total, cache read/creation are subsets — across parse/render,
   both streaming translators, the pump tracker, ledger
   normalization, and cache-aware settle pricing
   (`ledger::normalize_tokens` split). Existing tests that encoded
   the wrong totals were corrected (e.g. input 13 + cache-read 6 now
   renders `prompt_tokens: 19`, not 13).

2. **Validated request fields silently dropped.** `frequency_penalty`,
   `presence_penalty`, `logit_bias`, `user`, `metadata` (OpenAI) and
   `top_k`, `metadata` (Anthropic) passed validation, then vanished
   in `NormalizedRequest` — even same-protocol passthrough lost
   them. `service_tier` was neither validated nor carried. Fix: all
   carried, parsed, rendered, and included in the exact-cache key.
   Cross-mapping: OpenAI `user` ↔ Anthropic `metadata.user_id`;
   `service_tier` auto↔auto, default↔standard_only, other tiers
   fail closed cross-dialect. Non-zero penalties / `logit_bias`
   fail closed to Anthropic (no twin; silently dropping changes
   sampling); zero penalties (provider default) pass.

3. **Structured outputs did not cross-translate.** OpenAI
   `response_format: json_schema` failed closed to Anthropic;
   Anthropic `output_config.format` was ignored. Fix: both
   directions translate (json_schema ↔ output_config.format);
   `json_object` without a schema still fails closed (no twin).
   Validation accepts `output_config` and rejects malformed forms.

4. **Validation rejected what the translator supports** (dead code
   on the real ingress path): OpenAI `tool_choice: allowed_tools`,
   Anthropic `thinking: {type: "adaptive"}`, and dotted/slashed MCP
   tool names (`mcp.server/get_weather`) — `NameMap` sanitization
   existed precisely for those names but validation rejected them
   first. Fix: validation accepts them (whitespace/control still
   rejected); names sanitize upstream and restore on responses.
   Conversely, Anthropic server tools and legacy `functions` /
   `function_call` are now validated consistently with the parser.

5. **Unknown `reasoning_effort` silently mapped** to a medium
   thinking budget (e.g. `"ultra"` → 8192). Fix: rejected in
   validation and parse; accepted set is
   `none|minimal|low|medium|high|xhigh`.

6. **Streaming tool identity corruption.** The incremental
   OpenAI→Anthropic translators emitted the `tool_use` block start
   on the first delta, so fragmented tool names (`"get_"` +
   `"weather"`) and late-arriving ids produced a block with an
   empty/partial name and a synthesized id; later fragments were
   ignored. (The buffered accumulator was already correct.) Fix:
   defer the block start until arguments begin (or another block /
   terminal forces it), accumulating name fragments, id, and
   argument fragments; flush in first-seen order so block indices
   stay sequential. Applied to both translators. This also makes
   NameMap restoration work for fragmented sanitized names.

7. **Quota race.** Per-key/per-provider quota was check-then-record
   after completion with no reservation: N concurrent requests all
   passed a quota of 1, then all recorded usage. Fix: atomic
   in-flight reservations (`RateLimiter::try_reserve_quota` /
   `try_reserve_provider_quota` / `release_quota_reservation`),
   counted in quota warnings/status, wired into buffered,
   streaming, and embeddings paths (cache hits stay uncharged).
   Admission semantics match the old pre-flight check; a burst can
   no longer overshoot beyond the first wave's estimates. Proven
   live: quota 2/hour, 6 concurrent slow chats → exactly 2 admitted,
   4 × 429. `gateway-serve` gained `GATEWAY_QUOTA_REQUESTS` /
   `GATEWAY_QUOTA_TOKENS` env caps.

8. **Failover storm.** No cap on total upstream attempts per
   request: N providers × M pooled credentials × 60 s timeout could
   hang/storm unboundedly. Fix: per-request attempt budget
   (default 16, `Gateway::with_max_failover_attempts`), claimed
   before each upstream attempt including credential rotations;
   on exhaustion the request stops, returns the best error so far,
   and records `failover_budget_exhausted attempts=<n> limit=<n>`
   in the monitor (ids/codes only).

9. **`gateway-serve` mangled case-sensitive API keys.**
   `extract_api_key` lowercased the whole header line: case-sensitive
   caller keys were mangled (wrong rate-limit/quota identity), and
   an uppercased virtual key would have been silently "repaired"
   back to the valid lowercase-hex key. Fix: case-insensitive
   header-name/scheme matching, key preserved verbatim. Proven live
   (verbatim key 200, uppercased-hex key rejected).

10. **`gateway-serve` framing/header hardening.** Response header
    names/values were written verbatim (CR/LF = response splitting);
    duplicate differing `Content-Length` silently last-won;
    unparseable `Content-Length` became 0; `Transfer-Encoding` was
    ignored (body read as empty). Fix: unsafe response headers are
    dropped; conflicting/invalid Content-Length and any
    Transfer-Encoding get an explicit 400; body is exactly
    Content-Length bytes.

11. **Server tools handed to clients.** Anthropic `server_tool_use`
    stream blocks were translated into OpenAI client tool calls,
    inviting the client to execute an upstream-side tool. Fix:
    dropped with a counter (`dropped_server_tools`), argument
    deltas for the block suppressed.

12. **File/image edge cases.** OpenAI `file_id`-only parts became a
    bogus `file:<id>` document URL sent to Anthropic upstreams;
    `data:` URIs with parameters or uppercase scheme/`;BASE64`
    were not split and passed through as URL sources Anthropic
    rejects; image `detail: "original"` was rejected. Fix:
    `file_id` is preserved for OpenAI renders and fails closed
    cross-protocol; data-URI splitting accepts parameters and any
    case; `detail: "original"` validates.

## Capability count (measurable)

Counted capabilities = individually testable gateway behaviours on
the checklist below. Before = wave-10 code; after = this lane.

| # | Capability | Before | After |
|---|------------|--------|-------|
| 1 | Cache-correct usage totals, both dialects | no | yes |
| 2 | Cache-aware virtual-key settle pricing | no | yes |
| 3 | `top_k` preserved | no | yes |
| 4 | `frequency_penalty`/`presence_penalty` preserved + fail-closed cross-protocol | no | yes |
| 5 | `logit_bias` preserved + fail-closed cross-protocol | no | yes |
| 6 | `metadata`/`user` preserved + cross-mapped | no | yes |
| 7 | `service_tier` validated + preserved + mapped | no | yes |
| 8 | Structured-output json_schema cross-translation, both ways | no | yes |
| 9 | `allowed_tools` tool_choice accepted at ingress | no | yes |
| 10 | Adaptive thinking accepted at ingress | no | yes |
| 11 | Dotted MCP tool names accepted + sanitized/restored | no | yes |
| 12 | Unknown `reasoning_effort` rejected, not silently mapped | no | yes |
| 13 | Fragmented/late streaming tool name+id | no | yes |
| 14 | Quota reservation (concurrent overshoot blocked) | no | yes |
| 15 | Failover attempt budget + monitor record | no | yes |
| 16 | Case-sensitive API keys in gateway-serve | no | yes |
| 17 | HTTP framing hardening (dup CL / TE / header injection) | no | yes |
| 18 | `file_id` preserved / fail-closed; data-URI parameters | no | yes |
| 19 | `server_tool_use` stream blocks not handed to client as tool calls | no | yes |

**Delta: +19 counted capabilities (0/19 → 19/19 on this checklist).**
This is a checklist delta, not a whole-gateway percentage; the
wave-10 estimate (logic ~92% / live ~88%) is not re-based here.

## Tests

- Baseline (wave 10): `cargo test -p unified-gateway` → 332 passed.
- After: **351 passed, 0 failed** (333 lib + 2 gateway-serve bin +
  16 wave11 regression), `CARGO_BUILD_JOBS=2 cargo test -p
  unified-gateway`. Two pre-existing tests that encoded the old
  wrong cache totals were corrected, not deleted.
- New: 16 adversarial regression tests
  (`crates/gateway/tests/wave11_regression.rs`), 1 failover-budget
  unit test with a counting mock upstream + monitor-file assertion,
  2 gateway-serve unit tests (key case, header safety).
- Live: `tests-live/wave11-gateway/run.py` — all checks passed
  (case-sensitive key, both translation directions with cache
  usage 35/44, fragmented streaming tool name/id, framing 400s,
  quota race exactly 2 of 6 admitted).

## Unproven / honest caps

- Real third-party providers (OpenAI/Anthropic production APIs):
  all proof is against local mock upstreams in this environment.
- Gemini/Ollama protocol surfaces and ≥20 provider types from the
  wave-10 10x roadmap: not attempted this lane; correctness fixes
  above took priority.
- Anthropic `metadata` keys other than `user_id`, OpenAI arbitrary
  `metadata` keys cross-protocol: observability data with no twin;
  only `user_id` crosses (documented in code).
- `top_k` rendered to OpenAI upstreams for OpenAI-compat providers;
  a strict OpenAI upstream may reject unknown parameters (same
  existing risk class as `reasoning_effort`).
- Providers that repeat the full tool name in every streaming delta
  (non-standard) would still duplicate under fragment-append.
- Quota reservation estimates use prompt estimate + `max_tokens`
  (256 default); admission can still overshoot by the first wave's
  estimate error, by design (matches pre-flight semantics).
- Real Windows run of gateway-serve: not proven.
