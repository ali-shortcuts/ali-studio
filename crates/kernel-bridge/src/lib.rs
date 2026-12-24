//! # kernel-bridge
//!
//! Embeddable, GUI-free contract between Ali Studio and the future
//! **Living Kernel** (Ali's advanced Rust AGI kernel, to connect later
//! as a submodule/branch). Both sides code against this crate first,
//! so connecting them is wiring, not redesign.
//!
//! - [`version`] — two-number API versioning and compatibility rules.
//! - [`capability`] — namespaced capabilities and fail-closed negotiation.
//! - [`traits`] — agent / section / tool / memory / monitor / event traits.
//! - [`lifecycle`] — `init -> start -> stop` state machine and health.
//! - [`host`] — [`KernelHost`] registry with ordered lifecycle.
//! - `manifest` (feature) — plugin manifest schema and validation.
//! - `mcp` (feature) — MCP / JSON-RPC 2.0 types and dispatcher.
//! - `adapters` (feature `unified-core`) — conversions from existing
//!   unified-core types.
//!
//! Synchronous and runtime-free by design: embed it in the desktop
//! binary, a headless service, a test, or the kernel itself.
//!
//! See `docs/living-kernel-integration.md` in the workspace root and
//! `examples/embed.rs` in this crate.

pub mod capability;
pub mod error;
pub mod host;
pub mod lifecycle;
pub mod traits;
pub mod types;
pub mod version;

#[cfg(feature = "manifest")]
pub mod manifest;
#[cfg(feature = "mcp")]
pub mod mcp;
#[cfg(feature = "unified-core")]
pub mod adapters;

pub use capability::{caps, negotiate, Capability, CapabilityOffer, CapabilityRequest, Negotiated};
pub use error::{BridgeError, BridgeResult};
pub use host::KernelHost;
pub use lifecycle::{Health, HealthStatus, InitConfig, Lifecycle, LifecycleGuard, LifecycleState};
pub use traits::{
    AgentBackend, CallContext, CollectingContext, EventSink, MemoryStore, MonitorSink,
    SectionProvider, ToolProvider, VecMonitorSink,
};
#[cfg(feature = "memory-inmemory")]
pub use traits::inmemory::{EventBus, InMemoryStore};
pub use types::{
    AgentDescriptor, AgentRequest, AgentResponse, AgentStatus, KernelEvent, MemoryQuery,
    MemoryRecord, MonitorEvent, SectionDescriptor, SectionId, Severity, ToolCall,
    ToolDescriptor, ToolResult,
};
pub use version::{ApiVersion, API_VERSION, MIN_SUPPORTED_API};
