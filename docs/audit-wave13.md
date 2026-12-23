# Audit wave 13 — lane H: core/monitor adversarial audit

Scope: `crates/core` only (plus this file and `evidence/audit-wave13/`),
local only, v0.1, no GitHub/push. Read first: `docs/audit-wave12.md`,
`docs/monitor-wave11.md`. Method: monitor cycle — inject faults against
ground truth, compare monitor findings vs reality, fix the monitor,
re-run. The new probes live in `monitor_faults::run_wave13_suite`
(wired into `run_monitor_cycle`) plus additions to the leak corpus and
grouping pairs, so the cycle keeps checking them.

Capability count: **51 before → 56 after** (+5, registry in
`monitor_faults::MONITOR_CAPABILITIES`, uniqueness/count asserted).

Evidence: `evidence/audit-wave13/01-red-monitor-faults.txt` (probes
failing before fixes: 8 leak, 3 grouping, 11 wave13 — synthetic
canaries scrubbed), `02-core-test.txt` (full core suite),
`03-perf-bounded.txt` (bounded perf timings).

## Bugs found and fixed

### Secret/PII leakage (all reproduced red first)
1. **Telegram bot token leaked** through free text and identifier
   fields (wave-12 L1, still open): `<digits>:<35-char>` shape and
   `bot<id>:<secret>` URL segments now secret-shaped in
   `looks_like_secret`; hyphenated opaque tokens no longer exempt
   from the long-run rule (segment-aware: long mixed segment, or
   mixed-case mixed segments) while model names
   (`meta-llama-3.1-70b-instruct-turbo`, `claude-sonnet-4-5-…`)
   survive — both directions are suite checks.
2. **Non-HTTP connection strings leaked userinfo**
   (`postgres://user:pass@host`): URL redaction now applies to any
   scheme, not only http/https.
3. **PEM private-key blocks leaked** line by line: redaction state
   machine now redacts everything between BEGIN/END armour.
4. **Fullwidth separators** (`password：…`, `token＝…`) bypassed
   key/value redaction: normalized before matching.
5. **Dotted card numbers** (`4111.1111.…`) and **parenthesized
   phones** (`(070) 123 4567`) escaped grouped-digit PII: both
   shapes covered; dates/versions/IPs still survive.
6. **Hand-edited sidecar `resolved_in_version`** surfaced raw in
   issue reports and was written back on save: sanitized on read
   and save (like notes already were); non-fingerprint sidecar keys
   are dropped on save instead of being persisted as free text.

### Missing-event detection / false alarms
7. **Stream correlation reuse false-alarmed**: two generations of one
   correlation id counted as duplicate stream terminal and audited
   unhealthy. Stream track now resets per generation; lifecycle
   activity before an open still proves missing-open even if an open
   arrives later out of order.
8. **Progress after terminal** was invisible (healthy audit): new
   `summary.events_after_terminal`, counted in audit health and the
   self-check blind-spot marker.
9. **Uncorrelated progress** events were not counted (only starts):
   now counted in `uncorrelated_lifecycle_events`.
10. **Self-parent** (`parent == correlation`) audited healthy: now
    reported with orphan parents. **Parent cycles** (A↔B) likewise:
    new `summary.parent_cycles` (O(n) DFS colouring), in audit
    health and the blind-spot marker.
11. **Seq 0** lines audited healthy: seq 0 is never issued (lossy API
    returns 0 on failure), now counted malformed.
12. **Codeless error events** (phase=error, no code/cause) audited
    healthy: now low-confidence `<missing>`.
13. **Telegram metrics label lagged** wave 12: `bounded_section` had
    the old nine sections, telegram errors labelled `other`. Now
    derived from `Section::ALL` so it cannot drift again.
14. **Discovery taxonomy false alarms** (wave-12 M3 remainder):
    gateway/media/orchestration discovery emitters were taxonomy
    violations; `Discovery` added to those sections' expected kinds.

### Grouping correctness
15. **Semantic HTTP synonyms split**: `TOO_MANY_REQUESTS` vs
    `PROVIDER_HTTP_429`, `BAD_GATEWAY`/`SERVICE_UNAVAILABLE` vs
    numeric 5xx were different issues. They now canonicalise to
    429/502/503. `QUOTA_EXCEEDED` deliberately does **not** merge
    with 429 (different fix). Fingerprint algorithm changed, so
    `GROUPING_VERSION` 2 → 3: old sidecar entries become visibly
    orphaned and drop on first triage write, per the established
    contract.

### Ordering / durability / config
16. **Timestamps could regress** on wall-clock steps, making
    staleness/duration audits blame sections: writer now clamps
    `ts_ms` monotonic per file (resumed from disk tail, adopted on
    external-append refresh).
17. **Directory entries were not crash-durable**: `sync_data` on the
    file does not guarantee a newly created/renamed file's entry.
    Parent directory is synced (Unix) on monitor-file creation and
    rotation; issue sidecar save now syncs temp file before rename
    and directory after.
18. **Retention-shrinking config merge**: a later handle to the same
    file with a tiny `max_bytes`/`max_rotated: 0` permanently shrank
    retention for every section (merge took the minimum). Retention
    now merges toward keeping more; sync still merges toward more
    durability. Empty path and sub-line `max_bytes` are normalized
    (default path, 256-byte floor).
19. **Unbounded startup read**: resume scan read the whole monitor
    file into memory. Now a bounded 256 KiB tail scan (same
    trade-off `refresh_from_disk_locked` already made; seq is
    monotonic in file order, crafted out-of-order files are the
    audit's job to flag).

### Perf under load (bounded)
20. **Quadratic root-cause / chain walks** on deep parent chains:
    memoized (cycle-safe, entry-point semantics preserved for
    cycles). Per-event identifier sanitization in summary/audit was
    repeated ~25× per event via the `field()` closure; fields are
    now cached once per event. Bounded checks: 5,000-deep chain
    audit correctness + time bound in
    `wave13_deep_parent_chain_root_and_depth_bounded`; group-commit
    coalescing, 8×50 concurrent writers, and the full monitor cycle
    timed in `evidence/audit-wave13/03-perf-bounded.txt` (shared,
    loaded machine — timings are upper bounds, not benchmarks).

### Config validation
21. **TLS SAN host shapes** passed validation and failed later in
    certificate generation (`a..b`, `-bad-`, `999.1.1.1`, `zzz:yyy`):
    TLS hosts now reuse URL host validation (wildcard `*.` allowed);
    colon hosts must parse as real IPv6.

## Verified good (rechecked, no change)
- One `bugs.jsonl`, seq order == file order under concurrency,
  group-commit sync coalescing with immediate error sync, torn-tail
  isolation, rotation-blockage fallback, missed-write self-recording.
- Read-side leak barrier over hand-edited files (summary/audit/
  issues/metrics/trace/validate) — extended, not weakened.
- Classification corpus, fault catalog across all ten sections,
  missing-event mutations: all still pass in the monitor cycle.

## Unproven / residual
- Simulated/local only: no Windows host, signed-in site, real
  Telegram, or Ali's machine. Directory-sync is Unix-only code;
  Windows durability relies on file sync as before.
- Cross-process append races remain narrowed, not closed (no
  inter-process lock); duplicate seqs are detected, not prevented.
- Redaction still cannot recognize arbitrary message text with no
  secret shape or trigger word; structural guards are the boundary.
- Summary/audit read the whole file text (rotation caps it at
  16 MiB by default); a hand-fed unbounded text is the caller's cap
  to enforce (`analyze_monitor` already caps scanned lines).
- Other crates were not rebuilt in this lane (core-only test rule);
  `MonitorSummary` gained two `#[serde(default)]` fields and
  `MonitorCycleReport` a `wave13` field — exhaustive struct literals
  elsewhere would need the new fields at integration.
