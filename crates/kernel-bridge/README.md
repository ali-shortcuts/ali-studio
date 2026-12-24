# kernel-bridge

Embeddable, GUI-free bridge between Ali Studio (this workspace) and the
future **Living Kernel** — Ali's advanced Rust AGI kernel, which will
connect later as a submodule/branch of Ali Studio.

This crate is the contract both sides code against *before* they are
wired together:

- **Versioned API** (`ApiVersion`, currently v1.0) with explicit
  compatibility rules and capability negotiation.
- **Traits** for agents, sections, tools, memory, monitor, and events —
  synchronous and object-safe, no async runtime required.
- **Plugin manifest** schema + validation (collects every error, not
  just the first).
- **Lifecycle**: `init -> start -> stop`, health aggregation, and a
  state machine that rejects out-of-order transitions.
- **MCP / JSON-RPC 2.0** protocol types and a dispatcher mapping
  `initialize`, `ping`, `tools/list`, and `tools/call` onto a host.
- **Feature flags**: `mcp`, `manifest`, `memory-inmemory` (default),
  and `unified-core` (adapters from `unified-core` types; off by
  default so the kernel can depend on this crate standalone).

See `../../docs/living-kernel-integration.md` for the integration plan
and `examples/embed.rs` for a minimal embedding.

Status: contract + reference implementations + tests. It is **not yet
wired into the shipped Ali Studio binary**; that is the later
connection step described in the integration doc.
