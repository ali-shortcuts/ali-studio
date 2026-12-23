# Gateway + orchestration wave 12 — parity + adversarial bug hunt

Scope owned and edited: `crates/gateway/**`, `crates/orchestration/**`,
this file. Local only, v0.1, no GitHub. English-only shipped strings.

Method (monitor cycle): 17 regression tests were written first
against correct behaviour (`crates/gateway/tests/wave12_regression.rs`,
`crates/orchestration/tests/wave12_regression.rs`) and run against the
wave-11 code: **all 17 failed**, each on the bug it names. Root causes
were then fixed in the owning crate and the same tests re-run. Faults
were checked against the unified monitor: where a fault class was
invisible in the monitor, recording was added in the gateway crate
itself (below); no core monitor code was edited.

## Gateway bugs found and fixed

1. **Guardrail secret assignments evaded by env names and symbols.**
   `AWS_SECRET_ACCESS_KEY=...`, `DB_PASSWORD=...` and
   `OPENAI_API_KEY=<unprefixed>` were not masked (the label had to
   stand alone, so an env prefix disqualified it), and
   `password: P@ssw0rd!123` was not masked at all (the value scan
   stopped at `@`, fell under the length floor, and the whole
   password passed through). Fix: `_` is a segment boundary, compound
   labels (`aws_secret_access_key`, hyphen variants) are recognised,
   and the value token includes symbol characters with sentence
   punctuation trimmed.
2. **Log-only phrase suppressed secret masking.** Overlap resolution
   was earliest-span-first, so a log-only deny phrase containing a
   secret displaced the secret's mask span and the secret leaked
   verbatim. Fix: overlap resolution is action-severity first
   (block > mask > log), then kind priority, then position — a block
   also can no longer be displaced by a mask.
3. **Lowercase PEM headers and dotted phones evaded guardrails.**
   `-----begin private key-----` was not detected (case-sensitive
   header search); `0700.123.456` was not a phone (`.` was not a
   digit-group separator). Fix: case-insensitive PEM scan, `.`
   separator (dates/IPs still do not classify).
4. **Embeddings accepted non-finite and wrong-model vectors.** A
   finite f64 beyond f32 range became `inf` as f32 and rendered as
   JSON `null`; base64 vectors carrying NaN/inf were accepted;
   truncation re-normalisation overflowed f32 squares to `inf` and
   silently zeroed the vector; with `dimensions` requested, an
   upstream answering longer than the registered native dimension
   (a different model) was accepted and truncated. Fix: finite-f32
   check on both forms, f64 norm, native-dimension bound in all
   cases (answer is native, or exactly the requested shorter
   length). Non-string `user` is now invalid instead of dropped.
5. **Rate-limit admission skipped key quota and burned key tokens.**
   `admit_at(api_key, None, ...)` never checked the key-scope quota
   (the provider-unknown path used by chat/embeddings ingress), and
   a provider-bucket rejection had already consumed the caller's
   key-bucket token. Fix: key quota always checked in `admit_at`;
   the cache-aware ingress paths that defer quota to execution time
   (so exact-cache hits stay quota-free) now say so explicitly via
   `admit_without_quota`; key token refunded on provider rejection.
6. **Quota reservation double-release freed another request's slot.**
   `QuotaReservation` is `Clone` and release was scope arithmetic, so
   releasing a stale clone decremented a live reservation. Fix:
   reservations carry a unique id tracked in the limiter; release is
   exactly-once by identity.
7. **Rate-limit bucket maps grew without bound under key churn.**
   Pruning only removed refilled-to-full buckets; distinct keys each
   spending one token left no full bucket, so the map passed
   `MAX_BUCKETS` forever. Fix: evict the bucket closest to full
   (deterministic tie-break) when at cap.
8. **Usage summary under-reported in-flight quota spend.** Summary
   warnings ignored in-flight reservations, so the monitor's quota
   picture disagreed with admission. Fix: summary warnings include
   in-flight requests/tokens, including entities with only
   in-flight spend.
9. **Exact-cache eligibility failed open on malformed shapes.**
   `n: 2.0`, `stream: "true"`, non-array `tools`, and
   thinking/reasoning at temperature 0 were all cache-eligible.
   Fix: only explicit `stream: false`/absent, `n` exactly 1, empty
   or absent tools (and no `tool_choice`) are eligible; extended
   thinking / reasoning effort bypass as `non_deterministic`.
10. **Cache key collided distinct requests.** Secret-named fields
    were stripped at any depth, so two requests differing only in a
    nested `password` field shared one cache entry. Fix: stripping
    is top-level only (credential rotation still does not bust the
    cache; the key is a hash either way).
11. **Cache refresh coalesced onto the stale flight; invalidate
    during a flight still stored.** A refresh caller joined a
    pre-refresh leader and received the stale result, and the stale
    leader finishing last overwrote the refreshed value;
    `invalidate`/`clear` during a flight did not stop the leader
    storing afterwards. Fix: refresh leads a new flight and
    supersedes the old leader's store; invalidate/clear suppress
    in-flight stores; a leader only unregisters its own flight.
12. **Virtual-key reservation ids were guessable.**
    `rsv_<now>_<seq>` let any key holder infer another request's
    reservation from their own and settle/release it (budget theft
    or exhaustion). Fix: 128-bit OS-CSPRNG ids, fail closed if
    randomness is unavailable.
13. **Virtual-key settle at unknown cost charged 0.** When actual
    cost was unpriced at settle time (e.g. provider-specific price
    missing although the estimate was priced), spend was erased.
    Fix: settle falls back to the reserved estimate.
14. **Rotating a disabled or expired virtual key resurrected it.**
    Rotation created an enabled replacement, and an expired key's
    replacement had no expiry. Fix: rotation of revoked, disabled,
    or expired keys is rejected.
15. **Virtual-key prune dropped settled spend at the event cap.**
    Past 500k events the oldest were popped, silently resetting
    budgets (lifetime included) under volume. Fix: events older
    than the minute window are compacted per key+team into an
    aggregate at the newest merged timestamp (spend stays in-window
    at least as long, never less); only then are oldest
    non-lifetime events dropped, lifetime aggregates last.

## Orchestration bugs found and fixed

16. **HITL auto-approve honoured for unclassified actions.** A
    pending approval with no side-effect class (legacy/hand-written
    checkpoint) was auto-approved by timeout; an already-decided
    interrupt could also receive a timeout decision. Fix: unknown
    class fails closed like destructive; decided interrupts get no
    second decision.
17. **Cost caps admitted unpriced models at cost 0.**
    `SharedBudget::try_reserve` and the agent loop's local budget
    gate let unlimited calls through a cost cap when no price
    existed. Fix: admission fails closed on the cost dimension
    (explicit zero rate remains the way to price a free/website
    model); the existing `budget-hard-stop` monitor point records
    the dimension.
18. **Assurance redaction left private-key bodies and bearer tails.**
    Only the PEM header was redacted, leaving the base64 body;
    bearer tokens stopped at `+`/`/`/`=`, leaving the tail;
    `sk_live_`-style keys were not recognised. Fix: whole PEM block
    (or following base64 lines when no END line), full bearer
    charset, more key prefixes.
19. **Eval scoring inflated and leaked.** One dispatch satisfied
    multiple expected argument checks; `1` vs `1.0` arguments never
    matched; a cost cap passed with unpriced calls; a secret in the
    final text was stored verbatim in the report's `final_text`;
    padded tool names in a devset (`" delete_file "`) silently
    disarmed the forbidden-tool gate, and expected-args for a
    forbidden/non-allowed tool were accepted. Fix: dispatches are
    consumed one-to-one, numeric-aware subset match, unpriced calls
    fail a cost cap, stored final text is redacted when a secret is
    detected, tool names must be exact and consistent. Aggregate
    sums saturate instead of wrapping.
20. **Vector memory accepted NaN cosine and unbounded replacement.**
    `cosine` returned `Some(NaN)` for NaN/inf components; replacing
    an entry bypassed the byte cap. Binary load silently defaulted
    missing meta fields, truncated `chunk_index` to u32, and
    accepted duplicate entries whose count disagreed with the
    header. Fix: non-finite cosine is `None`, replacement respects
    the byte cap, binary meta is strict and count-checked.

## Monitor cycle

- Guardrail scans that hit the scan cap with no findings were
  invisible in the monitor (unscanned tail, nothing recorded).
  `guardrail_check` now records truncated scans too
  (`guardrails ... truncated=true`).
- Embeddings failures recorded nothing (no monitor record, no error
  accounting), unlike chat failures. They now record
  `embedding_failed code=<code> status=<status> model=<model>`
  (codes/model only, never input text) and count as usage errors.
- Usage-summary quota warnings now include in-flight reservations
  (bug 8), so the monitor picture matches admission.
- Budget hard stops already record the exact dimension via the
  `budget-hard-stop` point; the new unpriced-cost refusal uses the
  same path, so it appears in the monitor exactly.
- Monitor gap noted, not fixed here (core-owned): the core bug
  monitor has no dedicated cause/kind for guardrail truncation or
  embeddings failure; both ride the gateway's existing free-text
  record kinds (`guardrail`, `embedding_failed`). A typed cause in
  `unified_core::bug_monitor` would make these queryable by cause
  code like orchestration points. Vector-store load failures
  (`load_jsonl`/`load_binary`) also have no monitor sink parameter,
  so a corrupt vector file is invisible in the monitor unless the
  caller records it; adding a sink parameter is an API change for
  the owning lane to schedule.

## Tests

- Baseline (wave 11): gateway 351 passed, orchestration 171 passed
  (522 total), verified at lane start.
- Pre-fix evidence: the 17 new wave-12 regression tests all failed
  on wave-11 code (10 gateway + 7 orchestration).
- After: **gateway 366 passed** (336 lib + 2 gateway-serve bin +
  16 wave-11 regression + 12 wave-12 regression),
  **orchestration 178 passed** (171 lib + 7 wave-12 regression);
  544 total, 0 failed, run twice consecutively with identical
  results (monitor-cycle repeat). +22 tests over baseline.
- English gate over `crates/gateway/src`, `crates/gateway/tests`,
  `crates/orchestration/src`, `crates/orchestration/tests` and this
  file: **PASS, 0 findings** (five pre-existing non-English
  product-language comments in gateway source were reworded).
  Scanning the whole gateway crate directory also flags
  `crates/gateway/.unified/bugs.jsonl`, a test-generated monitor log
  containing test prompt text; it is not shipped source.
- Command: `CARGO_BUILD_JOBS=1 cargo test --offline
  -p unified-gateway -p unified-orchestration`.
- One pre-existing cache test that encoded any-depth secret
  stripping was corrected to the new top-level-only semantics
  (bug 10), not deleted.

## Unproven / honest caps

- Real third-party providers and real Windows runs: unchanged from
  wave 11, all proof is local/mock in this environment.
- Guardrail detectors remain shape heuristics: secrets split by
  whitespace/zero-width characters, URL-encoded secrets, and
  non-ASCII email addresses are still not detected.
- Virtual-key reservations still do not expire: a leaked
  reservation (caller never settles/releases) counts against the
  budget until process restart. A reservation TTL needs a
  settle-after-expiry policy decision.
- Cache eligibility treats thinking/reasoning as
  non-deterministic; providers that are deterministic at
  temperature 0 with thinking will simply miss the cache.
- Cost-cap fail-closed (bug 17) means a DAG/loop with a cost cap
  and no price table now stops instead of running unpriced;
  operators must add rates (zero for free models).
