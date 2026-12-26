//! agent-ext-code — clean-room native Rust coding-agent tools (wave 21).
//!
//! Patterns studied (no code copied) from aider's ranked repo map,
//! SWE-agent / mini-swe-agent's small agent-computer interface,
//! OpenHands' sandboxed edit+run loop, goose's MCP-style tool
//! surface, and ripgrep / tree-sitter's ignore-aware search and
//! symbol-tag ideas. See `docs/research-wave21/code-tools.md` for the
//! licence table. This crate is std-only.
//!
//! Integrator quick start:
//! ```no_run
//! use std::path::Path;
//! use agent_ext_code::*;
//! let root = Path::new(".");
//! let map = build_repo_map(root, &RepoMapOptions::default()).unwrap();
//! println!("{}", map.render(4000, &["main".into()]));
//! let hits = search_text(root, "TODO", &SearchOptions::default()).unwrap();
//! let applied = apply_patch(root, "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n",
//!                           &PatchOptions::default()).unwrap();
//! applied.rollback(root).unwrap();
//! let report = review_diff("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n");
//! println!("{}", report.render());
//! ```

pub mod error;
pub mod patch;
pub mod repo_map;
pub mod review;
pub mod search;
pub mod test_runner;
pub mod walk;

pub use error::{CodeError, Result};
pub use patch::{
    apply_patch, apply_search_replace, parse_unified_diff, AppliedPatch, FilePatch,
    FilePatchKind, Hunk,
    PatchLine, PatchOptions,
};
pub use repo_map::{
    build_repo_map, extract_symbols, FileEntry, RepoMap, RepoMapOptions, Symbol, SymbolKind,
};
pub use review::{review_diff, Finding, ReviewReport, Severity};
pub use search::{
    find_references, find_symbol_definitions, search_text, Hit, SearchOptions,
};
pub use test_runner::{
    detect_test_command, parse_test_output, run_tests, Framework, TestCommand, TestFailure,
    TestReport,
};

/// Minimal JSON string escaping for integrators that need to hand
/// results to an LLM/tool layer without pulling in serde here.
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
