# Unified monitor — wave 16 adversarial audit (lane J, core)

One `bugs.jsonl` for every section, unchanged on disk. Wave 16 hunted
leaks, missing events and self-lies across every read view of the same
file: summary, audit verdict/chains, issue grouping, Prometheus
metrics, trace waterfall, log lines and alerts. Everything is
simulated/local: no network, no real accounts, no real secrets
(canaries are synthetic).

## Capability count

- Before wave 16: **60** monitor capabilities.
- After wave 16: **65** (`monitor_faults::MONITOR_CAPABILITIES`;
  registry test asserts the count and uniqueness).
- Delta: **+5** (concatenated-key/grouped-phone/digest-nonce
  redaction; read-side cause-code/signature/affected/log-section leak
  barrier; cross-view error agreement; particle-field malformed
  detection and outcome-vocabulary consistency; verdict/blind-spot
  completeness plus representative/retryable/stream-generation
  truth).

## Adversarial suite

`monitor_faults::run_wave16_suite` (47 scenarios) is wired into
`run_monitor_cycle` and its `all_passed` verdict, so it cannot fail
silently. Before the fixes it failed 36 scenarios; each failure was a
real leak or a view disagreeing with another view of the same file.

## Root-cause fixes

### Leaks

- Sensitive keys: concatenated prefix forms (`tokenvalue`,
  `passwordvalue`, `secretdata`, `cookieheader`, `authheader`,
  `apikeyvalue`, `credentialvalue`, `bearervalue`, `sessionvalue`,
  `privatekeyvalue`) and named keys (`masterkey`, `signingkey`,
  `encryptionkey`, `accesskey`, `cnonce`) are refused like their
  separated spellings. `tokenizer`, `keyboard`, `author`, `monkey`,
  `keyvalue`, `token_count` and `prompt_len` stay usable.
- Grouped phone numbers without `+` or a leading `0` (`202 555 0147`,
  `70 123 4567`) redact; dates and versions survive. Digest-auth
  `cnonce=` redacts with `username=`/`response=`.
- Hand-edited cause codes: anything the write-side sanitizer refuses
  whole (secret assignment/shape, address, sentence, absolute path)
  enters issue grouping and the Prometheus cause label only as a
  hash. `token=<value>` previously normalized to `TOKEN_<value>` in
  both.
- Issue signatures strip every URL scheme (`ftp://`, `postgres://`,
  …), not only http(s); affected site/kind/operation/model sets drop
  URL values instead of copying them.
- Log sections go through the identifier sanitizer: a secret
  assignment hash-redacts and brackets cannot forge a second
  `[LEVEL]` prefix. Unknown log levels no longer echo the input.
- Alert validation errors and rendered meta lines carry rule/channel
  ids, section and cause in safe-stored form; issue triage rejects a
  bad fingerprint without echoing it.

### Missing events / particle fields

- A phased event missing `seq` or `ts_ms` is malformed, not healthy
  by omission (legacy phaseless lines stay exempt).
- Wrong-typed particle fields (`duration_ms`, `caused_by_seq`,
  `account_slot`, `attempt`, section/site/kind/operation/phase/
  outcome/code/model/correlation ids, `cause`/`next_step`/`details`)
  count as malformed lines instead of being silently ignored.
- Outcome vocabulary is checked: an unknown outcome, a cause on a
  successful finish, a cause on a start, and a progress failure
  without a cause are outcome inconsistencies. A stream-stall
  progress carrying its fault cause stays honest.
- `last_error` copies only real account slots (1..=5), as on the
  write side.

### Cross-view truthfulness (one error definition)

- `SummaryFilter::only_errors` now matches the summary error
  definition: error phase, or finish + failure outcome + cause.
- Audit causality chains attribute finish + failure outcome + cause
  terminals (cause code and root cause), like summary and issues.
- Trace spans carry one `is_error` truth (error phase, or finish +
  failure outcome + cause, or a legacy failed/error/abandoned
  outcome) used by the summary error count, the `only_errors` query,
  flat-row `has_error`/`subtree_error_count`/`is_error`, and the
  scoped `trace_summary`. Error+ok and finish+refused+cause spans
  were previously invisible to three of the four.
- The audit verdict and the self-recorded blind-spot marker now name
  every problem class (progress-without-start, parent conflicts,
  outcome inconsistencies, uncorrelated lifecycle, unknown phase,
  event-after-terminal, parent cycles, duplicate starts, orphan
  parents, dangling caused-by, malformed lines, future timestamps)
  instead of reading as a row of zeroes when a newer class was the
  only problem.
- Issue representative seq is the most recent event in file order,
  not the maximum seq; legacy retryable is derived from the cause
  code when the field is absent; stream-fault dedupe resets on a
  fresh stream-open, so a reused correlation id faulting in its
  second generation counts again.
- Writers: `point(Abandoned)` and guard `finish` with a failure
  outcome write the error terminal they are (abandoned point events
  carry `OPERATION_ABANDONED`); `error_with` maps outcome from the
  cause category exactly like `error`.
- Alerts: a NaN score fails every score floor and a NaN floor
  matches nothing (NaN comparisons previously passed both ways).
- Metrics rendering sums duplicate category/cause rows instead of
  overwriting, and the series-cap overflow sum saturates.

## Unproven / known limits

- Simulated only: no live site, signed-in session, Windows host or
  Ali's machine was exercised by this lane.
- Trace spans still merge correlation-id generations into one span
  (duplicate start/terminal flags); the summary treats reuse after a
  close as a new generation. Splitting trace spans per generation
  changes flat-row identity and needs a frontend decision.
- Redaction still cannot recognise arbitrary message text in
  free-text fields that carry no secret shape or trigger word; the
  structural guards remain the boundary.
- Cross-process append races remain narrowed, not closed (no
  inter-process lock); duplicate seqs from a race are detected by
  the audit, not prevented.
- Full core test run was contended by parallel lanes and a full
  `/tmp` tmpfs; tests were run with `TMPDIR` inside `crates/core`
  and `CARGO_BUILD_JOBS=2`. See the lane report for exact results.
