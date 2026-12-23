# wave10-cli — CLI/terminal parity probe

Live evidence for `docs/cli-parity-wave10.md`. Runs the real binary in an
isolated `UNIFIED_HOME`, exercises every existing CLI path (help, doctor,
config, status, sites, chat, dag-demo, media-tools/media-call, news-fetch
against a local RSS server, scan against its own `serve` port, gateway
HTTP incl. SSE streaming and Anthropic shape, console + admin API with
token, tls-self-signed, MCP stdio initialize/tools/resources/prompts and
nine tool calls), then probes the proposed parity commands.

```sh
./run.sh            # PASS/FAIL/GAP report, writes results.json
./run.sh --strict   # GAPs also fail the exit code
UNIFIED_BIN=/path/to/unified ./run.sh
```

No build, no external network, admin token never printed. Tiers match
`tests-live/README.md`: a GAP probe that starts succeeding flips to PASS,
so re-running after each implementation wave measures parity progress.
The binary's sha256 prefix + mtime are printed: a green run proves that
binary, not necessarily current `crates/` if another lane rebuilt since.
