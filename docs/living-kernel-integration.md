# Living Kernel integration (wave 19)

## Purpose

The **Living Kernel** is Ali's advanced Rust AGI kernel, developed on
his own machine. It will connect to Ali Studio later as a
submodule/branch. This wave does **not** import kernel code and does
**not** wire anything into the shipped binary. It builds the contract
both sides will code against, so connecting them is wiring, not
redesign: the new crate `crates/kernel-bridge`.

## What exists now

`crates/kernel-bridge` — pure Rust, synchronous, no async runtime, no
GUI dependency. Only `serde`/`serde_json` (workspace versions).

| Area | Surface |
|---|---|
| Versioned API | `ApiVersion` (exactly two numbers, currently **v1.0**), `API_VERSION`, `MIN_SUPPORTED_API`; same-major compatibility, fail closed otherwise |
| Capabilities | Namespaced strings (`agent.plan`, `memory.search`, `section.media`, ...), `CapabilityOffer` / `CapabilityRequest` / `negotiate()`; missing required capability or incompatible major is an error, missing optional is reported so the feature stays honestly off |
| Traits | `AgentBackend`, `SectionProvider`, `ToolProvider`, `MemoryStore`, `MonitorSink`, `EventSink`, `CallContext` — all object-safe, `Send`, runtime-free |
| Lifecycle | `init -> start -> stop` + `health()`, `LifecycleGuard` state machine (out-of-order calls error with stable codes), restart after clean stop |
| Host | `KernelHost` registry: duplicate section/tool rejection, ordered init/start, reverse stop, rollback of already-started sections when a start fails, worst-of health, capability offer built from registered sections |
| Plugin manifest | `PluginManifest` JSON schema (unknown fields denied) + validation collecting **all** errors with stable codes: id, two-number version, API compatibility, capability names/cycles, tool uniqueness/sections/JSON-Schema, dependencies, justification for high-risk permissions (`secrets-read`, `process-spawn`) |
| MCP / JSON | JSON-RPC 2.0 types, MCP `initialize` (with bridge capability negotiation extension), `ping`, `tools/list`, `tools/call`, notifications; tool failures are `isError` results with stable codes, unknown methods are `-32601` |
| Reference impls | `InMemoryStore`, `EventBus`, `VecMonitorSink`, `CollectingContext` |
| Adapters | Feature `unified-core`: `unified_core::bug_monitor::Section -> SectionId`, `unified_core::ToolDef -> ToolDescriptor` (side-effecting defaults to `true`, the safe assumption, until sections annotate) |
| Examples | `examples/embed.rs` (in-process embedding), `examples/mcp_stdio.rs` (MCP over stdio lines, the separate-process shape) |

Feature flags: `mcp`, `manifest`, `memory-inmemory` (default on);
`unified-core` (default off, so a standalone kernel checkout can depend
on this crate without this workspace).

## How the kernel connects later

Two supported shapes, same contract:

1. **In-process (submodule/branch):** the kernel crate depends on
   `kernel-bridge`, implements `AgentBackend` (+ its own
   `MemoryStore`), and Ali Studio registers its sections in a
   `KernelHost`. Negotiation runs at startup; the kernel drives tools
   through `KernelHost::call_tool` with a `CallContext` that forwards
   monitor events into the one unified bug monitor.
2. **Separate process:** the kernel speaks MCP/JSON-RPC to a host
   process (see `examples/mcp_stdio.rs`). `initialize` carries
   `requiredCapabilities`; the host answers with granted/missing sets
   and `bridgeApi: "v1.0"`.

Plugin/section packages describe themselves with a `PluginManifest`
JSON file, validated before any code loads. `PluginKind` already
names `builtin`, `mcp-server`, `dynamic-library`, and `wasm`; only
`builtin` and `mcp-server` should be enabled until sandboxing for the
other two is designed and proven.

## Connection checklist (later wave, needs Ali's kernel)

1. Add the kernel as submodule/branch; depend on `kernel-bridge`
   (path or git) — no other workspace crate required.
2. Implement `AgentBackend` in the kernel; implement
   `SectionProvider` wrappers for existing Ali Studio sections
   (starting with one section, e.g. media, as proof).
3. Forward `MonitorEvent`s into the unified bug monitor; keep cause
   codes stable.
4. Negotiate at startup and surface granted/missing capabilities in
   the UI honestly (missing optional = feature off, not faked).
5. Live-proof in the real host (register, negotiate, call real tools,
   stop cleanly) before calling the integration done.
6. Only then consider dynamic/WASM plugins, with a sandbox design.

## Rules kept

- English-only product text; two-number versions (`v1.0`, plugin
  `"0.1"`); three-number forms are rejected by validation.
- Fail closed: incompatible API, missing required capability,
  duplicate tools, out-of-order lifecycle — all explicit errors with
  stable codes, never silent downgrades.
- No GUI, no runtime lock-in, no new external dependencies.
- Honest status: contract + reference implementations + tests are
  proven; **kernel connection itself is not done** — it needs Ali's
  Living Kernel code, which is not in this workspace.

## Verification (wave 19)

- `cargo test -j2 -p kernel-bridge --all-features` — 14 unit +
  4 integration tests pass.
- `cargo test -j2 -p kernel-bridge --no-default-features --lib` —
  7 tests pass (core contract without MCP/manifest/memory features).
- `cargo run -p kernel-bridge --example embed` — negotiate, start,
  call, stop, all live.
- `examples/mcp_stdio.rs` driven over stdin — `tools/list` and
  `tools/call` answered correctly.
- `Cargo.lock` gained the `kernel-bridge` package entry (serde /
  serde_json / optional unified-core only; no new external crates).
