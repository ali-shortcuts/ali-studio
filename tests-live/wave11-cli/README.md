# Wave 11 CLI parity harness (lane 11)

`./run.sh` (add `--strict` to make GAPs fail) live-tests the wave-11
terminal surfaces in an isolated `UNIFIED_HOME`: interactive `repl`
(history, model select incl. fail-closed refusal, streaming NDJSON,
history save), `chat --site`, `studio` search/describe/doctor, `news`
parse/search/OPML offline, `scanner` catalog/checks/scan (against a
local `serve` mock on 127.0.0.1), `telegram doctor`, shell
`completion` for bash/zsh/fish/PowerShell, `about`, `memory`,
`verify`, `templates`, and honest `embed` failure.

Tiers follow `tests-live/README.md`: PASS / FAIL / GAP. Until the
coordinator applies the `main.rs` patch points in
`docs/cli-parity-wave11.md` and rebuilds, the new commands report GAP
(unknown command in the shipped binary); each flips to PASS
automatically after wiring. Results land in `results.json`.
No external network; the admin/telegram tokens are never printed.
