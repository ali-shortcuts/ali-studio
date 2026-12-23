# Unified monitor — wave 11 hardening (lane 10, core)

One `bugs.jsonl` for every section, unchanged on disk. Wave 11 adds a
runnable monitor-cycle suite and fixes the root causes it exposed.
Everything here is simulated/local: no network, no real accounts, no
real secrets (leak canaries are synthetic).

## Capability count

- Before wave 11: **28** monitor capabilities.
- After wave 11: **50** (`monitor_faults::MONITOR_CAPABILITIES`,
  `CAPABILITIES_BEFORE_WAVE11 = 28`; registry test asserts both counts
  and uniqueness).
- Delta: **+22** (fault/missing/classification/leak/grouping suites,
  grouping v2, redaction state machine, read-side leak barrier,
  last-activity staleness, correlation-reuse generations, phase-aware
  expected audit, new trace flags, depth re-rooting, waterfall query
  API, frontend flat-row data, scoped trace summary, registry).

## Monitor-cycle suite (`crates/core/src/monitor_faults.rs`)

`run_monitor_cycle(scratch_path)` returns a serializable report with
per-suite scenario/pass counts and named failures:

- **Fault injection vs ground truth** — 34 faults across all nine
  sections (gateway, orchestration, website, media, news, scanner,
  installer, core, MCP), written through the real `BugMonitor`, read
  back, and compared per fault (section, code, category, confidence,
  retryable), plus summary category totals and grouped error count.
- **Missing-event mutations** — a healthy slice mutated one fault at
  a time: dropped terminal/start/middle (seq gap), duplicate
  seq/terminal/start, orphan parent, dangling and future
  `caused_by_seq`, mismatched/missing-duration/duration-mismatch
  close, taxonomy violation, low-confidence cause, stream missing
  open/terminal, duplicate stream terminal, stale heartbeat,
  uncorrelated start, unknown phase, malformed line, out-of-order
  seq. Each must be detected by name. Also: a long but progressing
  stream is *not* stale, and a reused correlation id is visible as
  open in its second generation.
- **Classification corpus** — 40 cause codes with expected category,
  confidence and retryable, including conflict spellings
  (`CAPTCHA_HTTP_403` is verification, not auth; `CONNECTION_REFUSED`
  is network, not site-refused; `MALFORMED_FEED` is parse).
- **Leak corpus** — adversarial free text (cookie headers with a
  second pair, `Set-Cookie`, quoted passphrases spanning tokens,
  auth schemes `Token`/`Digest`, percent-encoded and zero-width
  secret names, IBAN/UUID/hex/phone/SSN shapes) plus a hand-edited
  file with canaries in operation/site/model/code/details/cause
  detail/next-step/correlation, checked against every read-side
  output: summary JSON/text, audit JSON, issues JSON, Prometheus
  metrics, trace waterfall JSON/text.
- **Grouping pairs** — merge/split quality pairs (volatile ids,
  HTTP prefix spellings, 5xx class, stream aliases, derived
  low-confidence, UUID operations vs different site/section/route/
  status/kind/operation).

Run it: `tests-live/wave11-monitor/run.sh` (cargo test, core only).

## Root-cause fixes

### Classification confidence
- New vocabulary: `TOO_MANY_REQUESTS`, `INVALID_API_KEY` /
  `TOKEN_EXPIRED` / `SESSION_EXPIRED` (auth), `PERMISSION_DENIED`,
  `CONTEXT_LENGTH_EXCEEDED`, `CONTENT_FILTERED`, `EMPTY_REPLY`,
  `BAD_GATEWAY` / `SERVICE_UNAVAILABLE` / `BROKEN_PIPE`,
  `MODEL_NOT_FOUND` / `ELEMENT_NOT_FOUND`, `DISK_FULL` /
  `OUT_OF_MEMORY`, `FILE_NOT_FOUND`, navigation/target browser faults.
- Captcha/verification walls outrank the HTTP status that carried
  them (`CAPTCHA_HTTP_403` → verification/high, not auth/medium).
- HTTP status spellings `HTTP429`, `HTTP-429`, `STATUS-503` parse;
  a bare trailing number is still never guessed.
- A caller retryable-only override is reported as
  `caller:retryable-override` at medium confidence instead of
  masquerading as a classifier verdict.
- `FEED` alone no longer forces network (`MALFORMED_FEED` is parse;
  `FEED_UNREACHABLE` is network via unreachable).

### Secret/PII leak barrier
- Redaction is a state machine: cookie-header mode redacts every
  `name=value` pair after `Cookie:`/`Set-Cookie:` (the second pair,
  e.g. `sessionid=…`, leaked before); quoted secret values redact
  until the closing quote, including `password="correct horse …"`;
  auth schemes `Bearer`/`Basic`/`Token`/`Digest`/`Hmac` and copulas
  (`password is: …`) keep the scheme word and redact the credential.
- Sensitive keys: concatenated forms (`mytoken`, `userpassword`),
  `sessionid`/`PHPSESSID`/`JSESSIONID`/`connect.sid`, `csrf`, `pwd`,
  camelCase and zero-width-split names. `author`, `keyboard`,
  `tokenizer`, `prompt_len`, `token_count` stay usable.
- Percent-encoded separators (`token%3D…`), semicolon-joined pairs
  in one token, IBAN, UUID, 24+ hex, padded base64, and ungrouped
  9–19 digit PII (phone/SSN/card) are redacted in free text.
- Read-side barrier: summary, audit chains, issues and trace copy
  identifiers only in safe-stored form (whitespace/`@`/secret-shaped
  values become `redacted-<hash8>`); correlation ids use
  `safe_correlation_id` so a UUID session id stays pairable without
  appearing. `MonitorSummary.last_error` is a structured view —
  `details`, cause detail and next-step text are never copied.
- Issue signatures hash-redact message-text ingredients; affected
  site/kind/operation/model sets and metric provider labels drop
  whitespace/`@` values instead of hyphenating them into view.

### Missing-event detection
- Staleness is judged by last activity (idle time), not start age:
  a long operation/stream that is still progressing is not hung.
- Correlation reuse after a close is a new generation: visible as
  open again, not a duplicate start hidden behind the first close.
- Orphan-parent check accepts any seen correlation, not only starts.
- `caused_by_seq` pointing at its own or a future seq is dangling.
- Uncorrelated start events and unknown phases are counted and fail
  audit health. Filtered summaries set `filtered=true` (seq gaps and
  orphan closes are then slice-local, not whole-file verdicts).
- `ExpectedEvent` can require phase, outcome and cause code, so a
  lone start no longer satisfies a terminal expectation;
  `audit_expected_detailed` reports found counts per expectation.

### Issue grouping (grouping v2)
- `GROUPING_VERSION` 1 → 2. Old `issues.json` entries become visibly
  orphaned (`orphaned_store_entries`) and are dropped on first triage
  write; fingerprints are `2-<32 hex>`.
- Route operations keep their tail: `chat/completions` and
  `chat/embeddings` no longer false-merge into `chat<path>`. URLs
  keep only the scheme, query strings become `<query>`, absolute
  paths become `<path>`, UUIDs become `<id>`.
- Cause codes canonicalise within a signature: HTTP prefix spellings
  merge (`SITE_REFUSED_HTTP_418` = `HTTP_418`), generic 4xx/5xx merge
  by class, specific statuses stay exact, stream-fault aliases merge.
  `CAPTCHA_HTTP_403` does not merge with `LOGIN_HTTP_403`.
- Low confidence is derived from the code when the file carries no
  confidence field, so legacy unknown codes group by category and
  status class instead of splitting per spelling.

### Trace waterfall data API (frontend)
- New span flags: `duplicate_start`, `parent_conflict`,
  `identity_conflict`, `event_after_terminal`, `duration_mismatch`,
  `unknown_phase`, `depth_capped`. Summary counts for duplicate
  starts, events after terminal, depth-capped spans, unknown phases
  and flagged spans.
- Depth is not a cycle: chains deeper than `MAX_DEPTH` (64) are
  re-rooted with `depth_capped` and their subtrees, so flat rows
  always contain every span in `summary.span_count`.
- Open child starting after its parent ended is `clock_skew`;
  `first_seq` is the minimum seq; `wall_ms` and `last_activity_ms`
  are exposed per span.
- `waterfall_query_json(&WaterfallQuery)` filters whole traces by
  section/site/only-errors/only-flagged/only-open/min-duration/search
  and paginates roots, reporting `total_roots`, `matched_roots`,
  `returned_roots` and `truncated_by_limit`.
- Flat rows carry `self_ms`, `child_count`, `subtree_span_count`,
  `subtree_error_count`, `has_error`, `offset_fraction`,
  `width_fraction`, `wall_ms`, `last_activity_ms`, `first_seq` —
  everything bar rendering needs without client tree walks.
- `trace_json` accepts the correlation id as written or in
  safe-stored form and adds a scoped `trace_summary`.

Integration note for the console/gateway lane (not wired here):
serve `trace::build_from_file(&bug_monitor_path)?.waterfall_query_json(&query)`
behind the same loopback + admin-token + Host/Origin gate as other
`/admin/*` routes; render bars from `flat` (`depth`, `offset_fraction`,
`width_fraction`, `self_ms`, `flags`), expand/collapse by
`correlation_id`/`parent_correlation_id`.

## Unproven

- Simulated only: no live site, signed-in session, Windows host or
  Ali's machine was exercised by this lane.
- Frontend/console wiring of the waterfall query API is not done in
  core; the API and JSON shape are tested, the UI is not.
- Redaction cannot recognise arbitrary message text in free-text
  fields that carry no secret shape or trigger word; the structural
  guards (sensitive keys, message-text detail guard, hash-only
  fingerprints, read-side identifier barrier) are the boundary.
- Cross-process append races remain narrowed, not closed (no
  inter-process lock); duplicate seqs from a race are detected by
  the audit, not prevented.
