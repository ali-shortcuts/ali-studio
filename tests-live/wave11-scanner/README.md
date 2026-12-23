# wave11-scanner — scanner parity probe

Live evidence for `docs/scanner-wave11.md`. Loopback and fixtures only:
nothing here contacts a third party, and the guarded audit default
remains loopback-only.

```sh
./run.sh              # catalog accounting + wave11 Rust tests, writes results.json
./run.sh --strict     # GAPs also fail the exit code
./run.sh --no-build   # accounting only (Rust tests reported as GAP)
```

What it proves:

- The catalog grew from 62 checks (wave 10) to 78, across the same
  6 categories, with unique ids and English-only titles.
- The 16 wave-11 checks exist in the catalog; their collectors are
  exercised by the `wave11` Rust tests in `crates/scanner` against
  hand-built fixtures and 127.0.0.1 servers (silent server timeout,
  malformed banner, huge headers, banner/port mismatch, truncated and
  mutated certificate DER, malformed DNS packets).
- `docs/scanner-wave11.md` states the same counts and the unproven scope.

A build failure (for example another lane mid-edit in a shared crate)
is reported as FAIL with the compiler tail, never as a pass against a
stale binary. Tiers match `tests-live/README.md`.
