# Wave 21 ext lane — agent coding tools (clean-room Rust)

Date: 2026-12-25. Scope: research the strongest open agent coding
tools, then implement the transferable *patterns* natively in Rust
in a new crate `crates/agent-ext-code/` (built standalone, since
integrated as a workspace member with its read-only tools wired
into MCP — see Integration status below). **No code was copied
from any project below**; only public
behaviour/architecture descriptions were studied. The crate is
std-only (zero dependencies), so no third-party licence obligations
are introduced at all.

## Licence table (verified via web search 2026-12-25)

| Project | What it is | Licence | Pattern adopted here | Not adopted / caution |
|---|---|---|---|---|
| aider (Aider-AI/aider) | Terminal AI pair programmer, git-native edits | Apache-2.0 | Ranked repo map (symbol tags + graph ranking + token budget, personalised by mentioned identifiers); search/replace edit format; every change reversible | Python/litellm stack; auto-commit policy (integrator decides) |
| SWE-agent (SWE-agent/SWE-agent) | Research issue-fixing agent, SWE-bench | MIT | Small agent-computer interface: few, sharp tools (view/search/edit/run) with structured feedback | Benchmark harness, Docker env |
| mini-swe-agent | Successor, ~100-line agent, bash-only tool | MIT | Lesson: tool surface should stay tiny and composable | Bash-only is too weak/unsafe for our product |
| OpenHands (OpenHands/OpenHands) | Sandboxed autonomous dev agent platform | MIT (core; check enterprise subdirs separately before any reuse) | Edit → run tests → structured failure loop; sandbox-first execution | Whole platform; any non-core enterprise code |
| goose (aaif-goose/goose, ex-Block) | Local extensible Rust agent, MCP extensions, recipes | Apache-2.0 | MCP-style tool naming/shape so tools can be exposed 1:1 as MCP tools later; Rust-native precedent | MCP runtime itself (other lane) |
| opencode | Terminal coding agent | MIT | Provider-agnostic tool layer | — |
| Cline | VS Code agent, approval per step | Apache-2.0 | Approval-before-edit/run UX pattern for integrator | Editor extension |
| Codex CLI (openai/codex) | Terminal coding agent, sandboxed | Apache-2.0 | Sandbox/approval defaults for test execution | — |
| ripgrep (BurntSushi/ripgrep) | Line-oriented recursive search | MIT OR Unlicense | Ignore-aware walk (.gitignore, hidden, binary skip), fast literal search, result caps | Regex engine (std-only here: literal + whole-word only) |
| tree-sitter | Incremental parser generator, CSTs | MIT | Symbol "tags" (definitions + references) as the repo-map substrate | Actual parser/grammars: line-pattern extraction instead (see limits); grammars have own licences |
| ast-grep | Structural search/rewrite on tree-sitter | MIT | Future direction: syntax-shaped search | Not implemented this wave |
| Semgrep | Pattern static analysis | LGPL-2.1 | Idea only: deterministic review rules | **Do not copy/embed** (copyleft); review rules here are original |
| universal-ctags | Symbol indexing | GPL-2.0 | Idea only | **Do not copy/embed** (copyleft) |

Licence rule applied: permissive projects (MIT/Apache-2.0/Unlicense)
were studied for patterns; copyleft projects (Semgrep LGPL, ctags
GPL) were treated as idea-only. Since nothing is copied or linked,
even permissive attribution duties do not arise; this table is the
provenance record.

## What was implemented (`crates/agent-ext-code`, ~1,550 LOC + tests)

- **Repo map** (`repo_map.rs`): ignore-aware walk → per-file
  definition symbols (Rust, Python, JS/TS, Go, Java/C#/Kotlin/Swift,
  C/C++, Ruby, PHP, shell) with kind/line/signature → reference
  graph (file mentions symbol defined elsewhere) → PageRank-style
  ranking (damping 0.85, 20 iterations) → `render(budget_chars,
  focus)` with focus-term personalisation, plus `to_json()`.
- **Symbol + text search** (`search.rs`, `walk.rs`): literal /
  case-insensitive / whole-word search, include glob, context
  lines, result cap, binary + .gitignore + hidden skipping, symlink
  non-following; `find_symbol_definitions` (exact/prefix) and
  `find_references` (whole-word occurrences).
- **Patch apply/rollback** (`patch.rs`): unified-diff parser
  (create/delete/rename, multi-file, multi-hunk), context
  verification with offset relocation (never context-ignoring
  fuzz), all-or-nothing apply with in-memory backup journal,
  `AppliedPatch::rollback()`, dry-run, path-escape guard
  (`..`/absolute rejected); exact search/replace with
  exactly-one-anchor rule.
- **Test runner parse** (`test_runner.rs`): framework detection
  (Cargo/pytest/Go/npm from marker files), output parsers for
  cargo test, pytest, go test, jest/vitest producing
  passed/failed/ignored + named failures with detail, JSON form;
  `run_tests` with hard timeout/kill.
- **Diff review** (`review.rs`): deterministic findings —
  possible-secret (error), test-file-deleted / test-removed,
  panic-prone (`unwrap`/`panic!`/`todo!`), unsafe-added,
  debug-output, todo-added, large-file-change, no-test-change —
  with severity, render + JSON.

## Tests

`cargo test -p agent-ext-code`
(PATH must include `~/.cargo/bin` in this VM): **8 integration
tests + 1 doc-test, all passing**. Coverage: gitignore honoured,
ranking (referenced file outranks unreferenced), budget render,
definition/reference search, patch apply/create/delete/rollback,
dry-run, context mismatch leaves file untouched, offset
relocation, path escape rejected, anchor-count rules, all four
test-output parsers, real command run + timeout kill, review
rules, multi-language symbol extraction.

## Wiring API for the integrator

```rust
use agent_ext_code::*;

// 1. Context for the model
let map = build_repo_map(root, &RepoMapOptions::default())?;
let context = map.render(16_000, &focus_terms);      // ~4k tokens
let defs = find_symbol_definitions(root, "greet", false)?;
let refs = find_references(root, "greet", 100)?;
let hits = search_text(root, "TODO", &SearchOptions::default())?;

// 2. Review before applying (gate on has_errors())
let review = review_diff(&diff);
if review.has_errors() { /* surface review.render() to user/model */ }

// 3. Apply (all-or-nothing), keep the handle for undo
let applied = apply_patch(root, &diff, &PatchOptions::new())?;
//    or: apply_search_replace(root, "src/lib.rs", old, new, false)?

// 4. Verify; roll back on failure if policy says so
if let Some(cmd) = detect_test_command(root) {
    let report = run_tests(root, &cmd, 600)?;   // sandbox/approval = integrator's layer
    if !report.success() {
        // feed report.to_json() / report.failures back to the model,
        // and/or applied.rollback(root)?;
    }
}
```

Integration status (bug-hunt cycle 2026-12-25): step (1) is done —
the crate is a root workspace member and the empty `[workspace]`
table is gone. Step (2) is done for the read-only slice only:
`code_repo_map`, `code_search` and `code_review_diff` are MCP
tools in every profile (strict arguments, capped, secret-redacted
output; regression test
`wave21_code_tools_listed_dispatchable_and_strict` in
`crates/unified/src/main.rs`). `apply_patch` and `run_tests` are
still **not** exposed: they write/execute and must sit behind the
existing approval/sandbox layer first — `run_tests` executes the
project's own test command by design and must not bypass approval.
Step (3) remains open: optionally swap line-pattern symbol
extraction for a real parser later behind the same `Symbol` type.
The sibling crates `agent-ext-ops`, `agent-ext-web` and
`agent-ext-data` are workspace members but still have no consumer;
wiring them is the same class of remaining work.

## Honest limits

- Symbol extraction is line-pattern based, not a real parser:
  multi-line signatures, macros, and nested definitions can be
  missed or approximated. It is a map, not a compiler.
- Search is literal/whole-word only (no regex) to stay std-only.
- `.gitignore` support is a pragmatic subset: names, `*.ext`,
  `dir/`, anchored paths; no `!negation`, no `**` semantics.
- Patch relocation searches ±50 lines for exact context; it never
  applies with mismatched context (fail-closed, by design).
- Test parsers cover the four named frameworks' common output;
  exotic reporters fall back to exit-code pass/fail.
- Secret detection is heuristic (shape/prefix based): a review
  aid, not a guarantee.
