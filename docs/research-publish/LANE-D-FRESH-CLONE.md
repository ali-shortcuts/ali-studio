# Lane D — Fresh-clone simulation (2026-12-23, local only, no push)

Clean copy of the working tree respecting the root `.gitignore` (added by a
parallel lane during this run; initially absent) was made at
`/tmp/unified-fresh-lane-d`: 25 MB, 1132 files. Excluded per `.gitignore`:
`target/` (47 GB), `dist/`, `evidence/`, `live-proof-media/`, `.tmp*/`,
`**/.unified/`, `**/.target/`, `bugs.jsonl`, `*.log`, generated media
(`*.mp4`/`*.png`/…), `fixture-test-bin`, archives/binaries. Verified 0
`bugs.jsonl`/`*.mp4`/`fixture-test-bin` in the copy. Note: without the root
`.gitignore`, runtime residue inside the tree (`crates/*/.unified/bugs.jsonl`,
`tests-live/**/work/fixture-test-bin`, generated MP4s) would have been
committable — the new `.gitignore` covers all of these.

## Proven on the clean copy

- English gate `--source`: PASS, 0 findings.
- Shell syntax (`sh -n`) on `packaging/*.sh installer/*.sh release/*.sh
  scripts/*.sh`: all OK. Version guard: `v0.1` present, no three-number form.
- `cargo build -p unified --locked --offline -j 2` (debug): exit 0 in 59 s
  reusing the dependency cache compiled during the capped test run;
  `--help` first line shows `unified v0.1`.
- `cargo test -p unified-core --locked --offline`: 113 passed, 0 failed.
- Install/uninstall audit with the fresh-built (stripped debug) binary via
  `UNIFIED_BIN` into a scratch prefix with foreign files present: install
  exit 0, `doctor` 15 pass / 13 warn / 0 fail (exit 1 = warnings only),
  uninstall exit 0, zero unified residue, foreign files preserved.
- Existing `dist/unified-v0.1-linux-x86_64.tar.gz` (built earlier, not from
  this copy): English gate PASS.

## Unproven / findings

- Full `cargo test --workspace --locked --offline -j 2` did NOT finish within
  the 1200 s cap (exit 124, still compiling/linking workspace crates, 0 test
  suites completed) under heavy parallel-lane RAM contention (~0.5 GB free).
  An earlier attempt was also killed by a service restart that wiped `/tmp`.
  Full workspace test pass from a fresh clone is therefore unproven here;
  CI's 120-minute timeout is the realistic proof.
- English gate on the fresh debug binary (and its stripped copy) FAILS with
  1 finding: Arabic-script UTF-16LE cluster at offset `0xcf6526`. The older
  dist release tarball passes, so this is either debug-only data or a string
  added since dist was built. A fresh release build + gate (as CI runs) is
  required before publish; do not publish until that is green.
- Release build, Windows build/installer, network dependency fetch
  (`--offline` used; crates came from the local cargo cache), and GitHub CI
  itself: unproven in this lane. No push was made.
