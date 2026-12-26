//! # agent-ext-ops (Wave 21, OPS-SECURITY lane)
//!
//! Clean-room, licence-aware, defensive-only native Rust ops/security
//! primitives for Ali Studio / Living Kernel embedding. Patterns were
//! studied at the *concept* level from public descriptions of Gitleaks
//! (MIT), Trivy / OSV-Scanner / Syft (Apache-2.0), Semgrep CE
//! (LGPL-2.1 engine; registry rules under a separate rules licence —
//! **no rules or code copied**), MCP servers, and agent eval harnesses.
//! See `docs/research-wave21/ops-tools.md`.
//!
//! No exploit, no live credential verification, no network calls.
//! Findings are always redacted; raw secrets are never stored.
//!
//! - [`secret_scan`] — pattern + Shannon-entropy secret detection, baseline.
//! - [`inventory`] — manifest parsing, licence classification, SBOM subset.
//! - [`eval_score`] — weighted rubric, anti-reward-hacking hard gates.
//! - [`sandbox_policy`] — deny-by-default allow/ask/deny policy checker.
//! - [`trajectory`] — hash-chained JSONL trajectory record + replay diff.
//! - [`mcp_tools`] — MCP `tools/list`-shaped descriptors (descriptor only).

pub mod eval_score;
pub mod inventory;
pub mod mcp_tools;
pub mod sandbox_policy;
pub mod secret_scan;
pub mod trajectory;

/// FNV-1a 64-bit — stable fingerprinting (not a security hash).
pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
