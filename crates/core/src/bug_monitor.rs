//! The ONE unified bug monitor for every section/site of the unified tool.
//!
//! Ali's requirement: a single append-only JSONL file that *all* sections
//! (gateway, orchestration, website sites, media, news, scanner, installer,
//! core/MCP) write into, detailed enough that he can send the one file back
//! whole and the failure can be diagnosed particle by particle — connect,
//! browser, tab, verification, login, discovery, model-select, dispatch,
//! busy, reply, tool, cookie, error, and the per-section kinds.
//!
//! Every event carries:
//! - `seq` — monotonic sequence number (continues across restarts and
//!   across rotation; never reused within a file's lifetime),
//! - `ts_ms` — millisecond Unix timestamp,
//! - `section` + optional `site` + `kind` + `operation`,
//! - `phase` — `start` | `finish` | `error`,
//! - `correlation_id` — links the start event of an operation with its
//!   finish/error event,
//! - `duration_ms` on finish/error, `outcome`, a structured `cause`
//!   (stable code + category + retryable + optional HTTP status), and a
//!   English `next_step` hint saying what to do next.
//!
//! # Privacy (hard rule, by design)
//! Secrets, tokens, cookies, and message/prompt/reply text are **never**
//! recorded. The API only accepts structured fields; free text that does
//! pass through (cause detail, legacy `record` detail, text details) is run
//! through [`redact_text`], detail keys that name a secret
//! (`token`, `cookie`, `password`, `prompt`, …) are refused outright and
//! stored only as `{"redacted":true,"len":N}`, and prompt/reply content can
//! only be attached as a [`TextFingerprint`] (lengths + truncated SHA-256),
//! never as text.
//!
//! # Durability
//! Appends are single `write_all` calls of one complete line under a
//! per-path in-process lock (all `BugMonitor` handles to the same path share
//! sequence state). Durability is group-committed: `sync_data` runs at
//! most once per `sync_interval_ms` (default 250 ms, env
//! `UNIFIED_BUG_SYNC_MS`) and immediately for error-phase events, and
//! never while holding the append lock — per-append fsync under the
//! lock capped the whole gateway at ~9 req/s (wave 10 perf lane). A torn final line
//! left by a crash is isolated with a newline on next open so later events
//! stay parseable. Size is capped by rotation (`bugs.jsonl` →
//! `bugs.jsonl.1` → …); after rotating, a `monitor/rotation` marker event
//! is written first so `seq` stays monotonic even across a crash there.
//!
//! # Integration (what other sections should call)
//! ```ignore
//! use unified_core::bug_monitor::{global, Section, EventKind, Outcome, Cause};
//!
//! // Preferred: one shared handle for the whole process.
//! let bugs = global();
//!
//! // Wrap an operation: writes phase=start now, finish/error on completion.
//! let op = bugs.begin(Section::Website, Some("arena"), EventKind::Dispatch, "chat");
//! match do_chat() {
//!     Ok(reply) => op.finish(Outcome::Ok),              // + duration_ms
//!     Err(e)    => op.error(Cause::new("SITE_REFUSED_HTTP_418")), // + English next_step
//! }
//! // Dropping `op` without finish/error records phase=error, outcome=abandoned.
//!
//! // Or a single point event (simplest per-event call; category,
//! // confidence, retryable and the English next step derives from the code):
//! bugs.event(Section::Gateway, None, EventKind::Gateway, "provider_failed",
//!            Outcome::Failed, Some("PROVIDER_HTTP_429"));
//! // Guard equivalent: op.error_code("SELECTOR_DRIFT");
//! // Periodically: bugs.self_check_expected(Section::Core, 60_000, &expected);
//! //   — audits pairing/gaps/orphans vs ground truth and self-records
//! //     any monitor miss in the same file. bugs.missed_writes() counts
//! //     append failures not yet self-recorded.
//! ```
//! The legacy `BugMonitor::record(section, code, detail)` / `count()` API
//! still works and writes into the same file (detail is redacted).
//!
//! # Streaming lifecycle (gateway / website / orchestration)
//! A streamed reply is one correlation with particle lifecycle kinds:
//! `stream-open` (phase=start) → `stream-first-chunk` → `stream-chunk`
//! progress snapshots → optional `stream-stall` → exactly one terminal
//! `stream-end` (phase=finish|error). Intermediate events use
//! `phase=progress`, so they never masquerade as the terminal close in
//! pairing audits. A stream whose operation closed (or went stale) with
//! no `stream-end` is a *missing terminal event*: the audit names it
//! (`streams_missing_terminal`) and health fails — upgrade the wiring,
//! not the diagnosis. Stream faults classify exactly (see
//! [`StreamFault`]): client disconnect mid-stream, upstream mid-stream
//! error, backpressure stall, first-chunk timeout, translation drift,
//! generic stall, missing terminal — each with an English label + next step.
//! Only counts/bytes/timings are recorded, never chunk text.
//!
//! ## Integration note for gateway wiring (wave 6, lane K → gateway lane)
//! ```ignore
//! use unified_core::bug_monitor::{global, Section, StreamFault};
//! // One guard per streamed response; parent = the gateway request op.
//! let mut stream = global().begin_stream_child(
//!     Section::Gateway, None, "chat-stream", request_correlation_id);
//! // On first upstream content chunk (bytes only, never text):
//! stream.first_chunk(chunk.len());
//! // Throttled progress (e.g. every 16 chunks or 250 ms), not per token:
//! stream.chunk(chunk.len());
//! // Downstream socket would block / buffer over threshold:
//! stream.backpressure_stall(buffered_bytes, stall_ms);
//! // Exactly one terminal call, whichever happens first:
//! stream.finish();                                   // clean [DONE]
//! stream.fail(StreamFault::ClientDisconnect);        // client went away
//! stream.fail(StreamFault::UpstreamMidStream);       // upstream error/EOF
//! stream.fail(StreamFault::FirstChunkTimeout);       // no chunk in budget
//! stream.fail(StreamFault::TranslationDrift);        // unknown SSE shape
//! // Dropping the guard with no terminal call self-records
//! // STREAM_MISSING_TERMINAL — so map every early return above instead
//! // of dropping, or the monitor will (correctly) blame the wiring.
//! ```
//!
//! # Audit loop (monitor vs reality)
//! [`audit_events`] / [`BugMonitor::self_check`] compare what the monitor
//! recorded with what should be there: seq gaps/duplicates (missed
//! events), orphan closes, stale open operations, stale/missing section
//! heartbeats, taxonomy violations per section, low-confidence root
//! causes, and causality chains (`parent_correlation_id`/`caused_by_seq`)
//! resolved to root causes. [`audit_expected`] checks caller-known ground
//! truth events against the file. If the monitor missed or misdiagnosed
//! anything, `self_check` records that blind spot in the same file —
//! upgrade the monitor first, then trust its diagnosis.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

use super::now_ms;

/// Default size cap for the single bug file before rotation (16 MiB).
pub const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Default number of rotated files kept next to the live file.
pub const DEFAULT_MAX_ROTATED: usize = 3;
/// Hard cap on any single free-text field after redaction.
pub const MAX_TEXT_CHARS: usize = 512;
/// Hard cap on identifier fields (section/site/operation/model/code).
pub const MAX_ID_CHARS: usize = 128;

// ---------------------------------------------------------------------------
// Vocabulary: sections, kinds, phases, outcomes
// ---------------------------------------------------------------------------

/// Top-level section of the unified tool an event belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Section {
    Gateway,
    Orchestration,
    Website,
    Media,
    News,
    Scanner,
    Telegram,
    Installer,
    Core,
    Mcp,
    /// Any future section; the name is sanitized before it is written.
    Custom(String),
}

impl Section {
    /// Every built-in section, for taxonomy-completeness audits: a summary
    /// can then say which sections never reported at all (a blind spot),
    /// instead of silently showing only the sections that happened to log.
    pub const ALL: [Section; 10] = [
        Section::Gateway, Section::Orchestration, Section::Website,
        Section::Media, Section::News, Section::Scanner, Section::Telegram,
        Section::Installer, Section::Core, Section::Mcp,
    ];

    /// Event kinds a section is expected to emit. An event outside its
    /// section's set is a taxonomy violation (mislabelled section/kind, or
    /// a vocabulary that needs extending) and is surfaced by the audit
    /// rather than silently accepted. `Error`/`Monitor`/`Heartbeat` are
    /// allowed everywhere: any section may fail, self-report, or heartbeat.
    pub fn expected_kinds(&self) -> &'static [EventKind] {
        use EventKind::*;
        const COMMON: &[EventKind] = &[Error, Monitor, Heartbeat, Lifecycle];
        match self {
            // Website flow, particle by particle, plus streaming replies.
            Section::Website => &[
                Connect, Browser, Tab, Verification, Login, Discovery,
                ModelSelect, Dispatch, Busy, Reply, Stream, StreamOpen,
                StreamFirstChunk, StreamChunk, StreamStall, StreamEnd,
                Tool, Cookie, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Gateway => &[
                Gateway, Connect, Discovery, Dispatch, Reply, Stream, StreamOpen,
                StreamFirstChunk, StreamChunk, StreamStall, StreamEnd,
                Tool, Config, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Orchestration => &[
                Orchestration, Discovery, Dispatch, Reply, Stream, StreamOpen,
                StreamFirstChunk, StreamChunk, StreamStall, StreamEnd,
                Tool, Busy, Storage, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Media => &[
                Media, Connect, Discovery, Storage, Tool, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::News => &[
                News, Connect, Storage, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Scanner => &[
                Scanner, Connect, Storage, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Telegram => &[
                Connect, Dispatch, Reply, Tool, Storage, Config, Discovery,
                Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Installer => &[
                Installer, Storage, Config, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Core => &[
                Monitor, Heartbeat, Lifecycle, Config, Storage, Error,
                Discovery, Tool, Dispatch, Reply,
            ],
            Section::Mcp => &[
                Tool, Connect, Dispatch, Reply, Error, Monitor, Heartbeat, Lifecycle,
            ],
            Section::Custom(_) => COMMON,
        }
    }

    /// True when `kind` belongs to this section's expected taxonomy.
    pub fn expects(&self, kind: EventKind) -> bool {
        self.expected_kinds().contains(&kind)
    }
}

impl Section {
    pub fn as_str(&self) -> &str {
        match self {
            Section::Gateway => "gateway",
            Section::Orchestration => "orchestration",
            Section::Website => "website",
            Section::Media => "media",
            Section::News => "news",
            Section::Scanner => "scanner",
            Section::Telegram => "telegram",
            Section::Installer => "installer",
            Section::Core => "core",
            Section::Mcp => "mcp",
            Section::Custom(name) => name,
        }
    }
    /// Parse a section name (unknown names become `Custom`, never an error:
    /// the monitor must not lose an event over vocabulary).
    pub fn parse(name: &str) -> Section {
        match name.trim().to_ascii_lowercase().as_str() {
            "gateway" => Section::Gateway,
            "orchestration" => Section::Orchestration,
            "website" => Section::Website,
            "media" => Section::Media,
            "news" => Section::News,
            "scanner" => Section::Scanner,
            "telegram" => Section::Telegram,
            "installer" => Section::Installer,
            "core" => Section::Core,
            "mcp" => Section::Mcp,
            other => Section::Custom(other.to_string()),
        }
    }
}

/// Particle-level event kind. The website-flow kinds (connect → browser →
/// tab → verification → login → discovery → model-select → dispatch → busy
/// → reply, plus tool/cookie) let a failed site chat be pinpointed to the
/// exact step; the section kinds cover the non-website sections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    Connect,
    Browser,
    Tab,
    Verification,
    Login,
    Discovery,
    ModelSelect,
    Dispatch,
    Busy,
    Reply,
    Tool,
    Cookie,
    Error,
    Gateway,
    Orchestration,
    Media,
    News,
    Scanner,
    Installer,
    /// The monitor itself (rotation markers, torn-line repair, self-check).
    Monitor,
    /// Liveness proof: a section that stops heartbeating is a blind spot.
    Heartbeat,
    /// Process/section start, stop, restart.
    Lifecycle,
    /// Configuration load/change/validation.
    Config,
    /// Local storage (files, cache, checkpoints, exports).
    Storage,
    /// Legacy generic streaming event (pre-lifecycle callers). New code
    /// uses the particle lifecycle kinds below; a legacy `stream`
    /// finish/error still counts as a stream terminal in audits.
    Stream,
    /// Stream established (upstream headers/SSE open). phase=start; the
    /// pairing start of the stream correlation.
    StreamOpen,
    /// First content chunk arrived. phase=progress; `duration_ms` (or
    /// detail `ttft_ms`) is time-to-first-chunk.
    StreamFirstChunk,
    /// Throttled progress snapshot (cumulative chunk/byte counts).
    /// phase=progress — never a close, never per-token by default.
    StreamChunk,
    /// Stream stalled (backpressure or upstream silence) but not yet
    /// terminal. phase=progress, outcome=observed, cause names the stall.
    StreamStall,
    /// THE terminal stream event: exactly one per stream correlation.
    /// phase=finish (clean end) or phase=error (a [`StreamFault`]).
    StreamEnd,
}

impl EventKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EventKind::Connect => "connect",
            EventKind::Browser => "browser",
            EventKind::Tab => "tab",
            EventKind::Verification => "verification",
            EventKind::Login => "login",
            EventKind::Discovery => "discovery",
            EventKind::ModelSelect => "model-select",
            EventKind::Dispatch => "dispatch",
            EventKind::Busy => "busy",
            EventKind::Reply => "reply",
            EventKind::Tool => "tool",
            EventKind::Cookie => "cookie",
            EventKind::Error => "error",
            EventKind::Gateway => "gateway",
            EventKind::Orchestration => "orchestration",
            EventKind::Media => "media",
            EventKind::News => "news",
            EventKind::Scanner => "scanner",
            EventKind::Installer => "installer",
            EventKind::Monitor => "monitor",
            EventKind::Heartbeat => "heartbeat",
            EventKind::Lifecycle => "lifecycle",
            EventKind::Config => "config",
            EventKind::Storage => "storage",
            EventKind::Stream => "stream",
            EventKind::StreamOpen => "stream-open",
            EventKind::StreamFirstChunk => "stream-first-chunk",
            EventKind::StreamChunk => "stream-chunk",
            EventKind::StreamStall => "stream-stall",
            EventKind::StreamEnd => "stream-end",
        }
    }
    pub fn parse(name: &str) -> Option<EventKind> {
        Some(match name.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "connect" => EventKind::Connect,
            "browser" => EventKind::Browser,
            "tab" => EventKind::Tab,
            "verification" => EventKind::Verification,
            "login" => EventKind::Login,
            "discovery" => EventKind::Discovery,
            "model-select" => EventKind::ModelSelect,
            "dispatch" => EventKind::Dispatch,
            "busy" => EventKind::Busy,
            "reply" => EventKind::Reply,
            "tool" => EventKind::Tool,
            "cookie" => EventKind::Cookie,
            "error" => EventKind::Error,
            "gateway" => EventKind::Gateway,
            "orchestration" => EventKind::Orchestration,
            "media" => EventKind::Media,
            "news" => EventKind::News,
            "scanner" => EventKind::Scanner,
            "installer" => EventKind::Installer,
            "monitor" => EventKind::Monitor,
            "heartbeat" => EventKind::Heartbeat,
            "lifecycle" => EventKind::Lifecycle,
            "config" => EventKind::Config,
            "storage" => EventKind::Storage,
            "stream" => EventKind::Stream,
            "stream-open" => EventKind::StreamOpen,
            "stream-first-chunk" => EventKind::StreamFirstChunk,
            "stream-chunk" => EventKind::StreamChunk,
            "stream-stall" => EventKind::StreamStall,
            "stream-end" => EventKind::StreamEnd,
            _ => return None,
        })
    }
    /// Every kind, for UIs/filters that enumerate the vocabulary.
    pub const ALL: [EventKind; 30] = [
        EventKind::Connect, EventKind::Browser, EventKind::Tab,
        EventKind::Verification, EventKind::Login, EventKind::Discovery,
        EventKind::ModelSelect, EventKind::Dispatch, EventKind::Busy,
        EventKind::Reply, EventKind::Tool, EventKind::Cookie,
        EventKind::Error, EventKind::Gateway, EventKind::Orchestration,
        EventKind::Media, EventKind::News, EventKind::Scanner,
        EventKind::Installer, EventKind::Monitor, EventKind::Heartbeat,
        EventKind::Lifecycle, EventKind::Config, EventKind::Storage,
        EventKind::Stream, EventKind::StreamOpen, EventKind::StreamFirstChunk,
        EventKind::StreamChunk, EventKind::StreamStall, EventKind::StreamEnd,
    ];
    /// Any streaming-lifecycle kind (legacy generic `stream` included).
    pub fn is_stream_lifecycle(&self) -> bool {
        matches!(self, EventKind::Stream | EventKind::StreamOpen
            | EventKind::StreamFirstChunk | EventKind::StreamChunk
            | EventKind::StreamStall | EventKind::StreamEnd)
    }
    /// Intermediate lifecycle kinds: progress, never the terminal close.
    pub fn is_stream_progress(&self) -> bool {
        matches!(self, EventKind::StreamFirstChunk | EventKind::StreamChunk
            | EventKind::StreamStall)
    }
    /// Kinds whose finish/error is a stream terminal (legacy included).
    pub fn is_stream_terminal(&self) -> bool {
        matches!(self, EventKind::Stream | EventKind::StreamOpen
            | EventKind::StreamEnd)
    }
}

/// Lifecycle phase of an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Start,
    /// Intermediate progress inside an open operation (stream chunks,
    /// stalls): neither a start nor a close, so pairing audits never
    /// mistake it for the terminal event.
    Progress,
    Finish,
    Error,
}
impl Phase {
    pub fn as_str(&self) -> &'static str {
        match self {
            Phase::Start => "start", Phase::Progress => "progress",
            Phase::Finish => "finish", Phase::Error => "error",
        }
    }
    pub fn parse(name: &str) -> Option<Phase> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "start" => Phase::Start,
            "progress" => Phase::Progress,
            "finish" => Phase::Finish,
            "error" => Phase::Error,
            _ => return None,
        })
    }
    /// True for the closing phases (finish/error).
    pub fn is_terminal(&self) -> bool {
        matches!(self, Phase::Finish | Phase::Error)
    }
}

/// How an operation ended (or, for point events, what was observed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Ok,
    Failed,
    /// Refused by the site/provider/policy (e.g. HTTP 418, fail-closed gate).
    Refused,
    Timeout,
    Busy,
    Skipped,
    /// A state was observed; nothing succeeded or failed (e.g. still busy).
    Observed,
    /// Started but never finished (guard dropped, process path abandoned).
    Abandoned,
    Unknown,
}
impl Outcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Failed => "failed",
            Outcome::Refused => "refused",
            Outcome::Timeout => "timeout",
            Outcome::Busy => "busy",
            Outcome::Skipped => "skipped",
            Outcome::Observed => "observed",
            Outcome::Abandoned => "abandoned",
            Outcome::Unknown => "unknown",
        }
    }
}

/// Coarse cause category, so summaries can group without parsing codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CauseCategory {
    Network,
    Browser,
    Auth,
    Verification,
    SiteRefused,
    Busy,
    Timeout,
    Config,
    Mapping,
    Tool,
    Io,
    Internal,
    /// Rate limit / quota exhausted (retry only after waiting).
    RateLimited,
    /// Malformed payload/config text that could not be parsed.
    Parse,
    /// Deliberately cancelled/abandoned by the caller or user.
    Cancelled,
    Unknown,
}
impl CauseCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            CauseCategory::Network => "network",
            CauseCategory::Browser => "browser",
            CauseCategory::Auth => "auth",
            CauseCategory::Verification => "verification",
            CauseCategory::SiteRefused => "site-refused",
            CauseCategory::Busy => "busy",
            CauseCategory::Timeout => "timeout",
            CauseCategory::Config => "config",
            CauseCategory::Mapping => "mapping",
            CauseCategory::Tool => "tool",
            CauseCategory::Io => "io",
            CauseCategory::Internal => "internal",
            CauseCategory::RateLimited => "rate-limited",
            CauseCategory::Parse => "parse",
            CauseCategory::Cancelled => "cancelled",
            CauseCategory::Unknown => "unknown",
        }
    }
    /// Best-effort category from a stable cause code. Token-based (see
    /// [`classify_cause_code`]): substring matching misdiagnosed e.g.
    /// `OPERATION_ABANDONED` as Io ("operat**io**n") and
    /// `CONNECTION_REFUSED` as site-refused instead of network.
    pub fn from_code(code: &str) -> CauseCategory {
        classify_cause_code(code).category
    }
    pub fn parse(name: &str) -> Option<CauseCategory> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "network" => CauseCategory::Network,
            "browser" => CauseCategory::Browser,
            "auth" => CauseCategory::Auth,
            "verification" => CauseCategory::Verification,
            "site-refused" => CauseCategory::SiteRefused,
            "busy" => CauseCategory::Busy,
            "timeout" => CauseCategory::Timeout,
            "config" => CauseCategory::Config,
            "mapping" => CauseCategory::Mapping,
            "tool" => CauseCategory::Tool,
            "io" => CauseCategory::Io,
            "internal" => CauseCategory::Internal,
            "rate-limited" => CauseCategory::RateLimited,
            "parse" => CauseCategory::Parse,
            "cancelled" => CauseCategory::Cancelled,
            "unknown" => CauseCategory::Unknown,
            _ => return None,
        })
    }
}

/// How sure the classifier is. `Low` means "unknown code — do not trust a
/// guessed root cause; the audit counts these so vocabulary gaps are
/// visible instead of papered over".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClassificationConfidence { High, Medium, Low }
impl ClassificationConfidence {
    pub fn as_str(&self) -> &'static str {
        match self { Self::High => "high", Self::Medium => "medium", Self::Low => "low" }
    }
}

/// Root-cause classification of one cause code, with the rule that fired
/// so a misdiagnosis can be traced back to the exact rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CauseClassification {
    pub category: CauseCategory,
    pub retryable: bool,
    pub http_status: Option<u16>,
    pub confidence: ClassificationConfidence,
    /// Stable rule id, e.g. `http-429`, `token:timeout`, `fallback:unknown`.
    pub matched_rule: &'static str,
}


/// Exact stream fault vocabulary. Each fault has one canonical cause
/// code, one category, one matched rule, and an English label + next step, so
/// a streamed reply that dies is attributed to the precise particle —
/// client, upstream, downstream backpressure, first-chunk budget,
/// protocol-translation drift, stall, or the wiring itself (missing
/// terminal) — never to a generic timeout/network/failed bucket.
/// Aliases are recognised by [`StreamFault::from_code`]; new callers
/// should emit the canonical [`StreamFault::code`] (via
/// [`Cause::stream_fault`] or [`StreamGuard::fail`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StreamFault {
    /// Client/downstream disconnected after the stream had opened.
    ClientDisconnect,
    /// Upstream errored, reset, or ended (EOF/truncation) mid-stream,
    /// after headers/first chunk — distinct from a pre-stream failure.
    UpstreamMidStream,
    /// Downstream too slow: send buffer full, writer stalled.
    BackpressureStall,
    /// No first content chunk within the time-to-first-chunk budget.
    FirstChunkTimeout,
    /// Upstream stream shape drifted from the protocol translation
    /// (unknown SSE event, changed chunk schema) — mapping, not parse
    /// of user input and not a website selector drift.
    TranslationDrift,
    /// Stream went silent mid-flight (no chunk within idle budget),
    /// without backpressure evidence: upstream stall.
    StreamStall,
    /// Stream lifecycle ended with no terminal `stream-end` event:
    /// the wiring/monitor contract itself was broken.
    MissingTerminal,
}

impl StreamFault {
    pub const ALL: [StreamFault; 7] = [
        StreamFault::ClientDisconnect, StreamFault::UpstreamMidStream,
        StreamFault::BackpressureStall, StreamFault::FirstChunkTimeout,
        StreamFault::TranslationDrift, StreamFault::StreamStall,
        StreamFault::MissingTerminal,
    ];
    /// Canonical stable cause code written to the bug file.
    pub fn code(&self) -> &'static str {
        match self {
            StreamFault::ClientDisconnect => "STREAM_CLIENT_DISCONNECT",
            StreamFault::UpstreamMidStream => "STREAM_UPSTREAM_MID_STREAM_ERROR",
            StreamFault::BackpressureStall => "STREAM_BACKPRESSURE_STALL",
            StreamFault::FirstChunkTimeout => "STREAM_FIRST_CHUNK_TIMEOUT",
            StreamFault::TranslationDrift => "STREAM_TRANSLATION_DRIFT",
            StreamFault::StreamStall => "STREAM_STALL_TIMEOUT",
            StreamFault::MissingTerminal => "STREAM_MISSING_TERMINAL",
        }
    }
    pub fn category(&self) -> CauseCategory {
        use CauseCategory as C;
        match self {
            // The client left: deliberate from the server's viewpoint.
            StreamFault::ClientDisconnect => C::Cancelled,
            StreamFault::UpstreamMidStream => C::Network,
            // Downstream cannot keep up: wait/relieve, like busy.
            StreamFault::BackpressureStall => C::Busy,
            StreamFault::FirstChunkTimeout | StreamFault::StreamStall => C::Timeout,
            StreamFault::TranslationDrift => C::Mapping,
            StreamFault::MissingTerminal => C::Internal,
        }
    }
    pub fn retryable(&self) -> bool {
        match self {
            // Retrying a stream the client abandoned, a drifted shape,
            // or broken wiring cannot succeed unchanged.
            StreamFault::ClientDisconnect | StreamFault::TranslationDrift
            | StreamFault::MissingTerminal => false,
            StreamFault::UpstreamMidStream | StreamFault::BackpressureStall
            | StreamFault::FirstChunkTimeout | StreamFault::StreamStall => true,
        }
    }
    /// Outcome recorded on the terminal `stream-end` error event.
    pub fn outcome(&self) -> Outcome {
        match self {
            StreamFault::ClientDisconnect | StreamFault::MissingTerminal => Outcome::Abandoned,
            StreamFault::BackpressureStall => Outcome::Busy,
            StreamFault::FirstChunkTimeout | StreamFault::StreamStall => Outcome::Timeout,
            StreamFault::UpstreamMidStream | StreamFault::TranslationDrift => Outcome::Failed,
        }
    }
    /// Stable classifier rule id (classification provenance in-file).
    pub fn matched_rule(&self) -> &'static str {
        match self {
            StreamFault::ClientDisconnect => "stream:client-disconnect",
            StreamFault::UpstreamMidStream => "stream:upstream-mid-stream",
            StreamFault::BackpressureStall => "stream:backpressure-stall",
            StreamFault::FirstChunkTimeout => "stream:first-chunk-timeout",
            StreamFault::TranslationDrift => "stream:translation-drift",
            StreamFault::StreamStall => "stream:stall",
            StreamFault::MissingTerminal => "stream:missing-terminal",
        }
    }
    /// Short English cause label (what happened). `label_fa` is a
    /// compatibility alias only: the shipped product is English-only,
    /// so it returns the same English label.
    pub fn label_fa(&self) -> &'static str { self.label_en() }
    pub fn label_en(&self) -> &'static str {
        match self {
            StreamFault::ClientDisconnect => "client disconnected mid-stream",
            StreamFault::UpstreamMidStream => "upstream errored or cut off mid-stream",
            StreamFault::BackpressureStall => "downstream too slow; send buffer full (backpressure)",
            StreamFault::FirstChunkTimeout => "no first chunk within the time-to-first-chunk budget",
            StreamFault::TranslationDrift => "upstream stream shape drifted; protocol translation cannot map it",
            StreamFault::StreamStall => "stream went silent mid-flight; no further chunk arrived",
            StreamFault::MissingTerminal => "stream ended with no terminal stream-end event",
        }
    }
    /// English next step (what to do), stored on the error event.
    pub fn next_step(&self) -> NextStep {
        let en = match self {
            StreamFault::ClientDisconnect => "The client closed the connection itself; no action needed — if it repeats often, check the client network/app stability and resend the request from the start.",
            StreamFault::UpstreamMidStream => "The upstream cut off mid-reply; retry or pick another provider/model — a partial streamed reply cannot be resumed.",
            StreamFault::BackpressureStall => "The client reads too slowly and the buffer filled; check the client read speed/network, or raise the buffer cap and backpressure deadline in the configuration.",
            StreamFault::FirstChunkTimeout => "The model/upstream never sent even the first chunk; check the connection and provider health, retry, or pick another model.",
            StreamFault::TranslationDrift => "The upstream stream event shape changed; this path stays fail-closed until the protocol translation is updated — send this bug file back.",
            StreamFault::StreamStall => "The stream went silent mid-reply; retry, and if it repeats pick another provider/model.",
            StreamFault::MissingTerminal => "The stream wiring never emitted its terminal event; find and fix that missing point in the code first, then trust the monitor diagnosis, and send this file back.",
        };
        NextStep::english(en)
    }
    /// Classification of this fault; an HTTP status carried by the
    /// upstream error frame is preserved, never allowed to rename the
    /// fault (a mid-stream 502 is upstream-mid-stream, not generic 5xx).
    pub fn classification(&self, http_status: Option<u16>) -> CauseClassification {
        CauseClassification {
            category: self.category(),
            retryable: self.retryable(),
            http_status,
            confidence: ClassificationConfidence::High,
            matched_rule: self.matched_rule(),
        }
    }
    /// Recognise a stream fault from a cause code (canonical or alias),
    /// token-based like [`classify_cause_code`]. `None` = not a stream
    /// fault code; the generic classifier then decides.
    pub fn from_code(code: &str) -> Option<StreamFault> {
        let upper = code.to_ascii_uppercase();
        let tokens: Vec<&str> = upper.split(['_', '-', ' ', '/'])
            .filter(|t| !t.is_empty()).collect();
        detect_stream_fault(&tokens)
    }
}

/// Token-level stream-fault detection, most specific first. Order is the
/// exactness contract: backpressure before generic stall/timeout,
/// first-chunk before generic timeout, translation drift before
/// selector drift, client disconnect before generic cancelled/connect,
/// missing-terminal before config-missing.
fn detect_stream_fault(tokens: &[&str]) -> Option<StreamFault> {
    let has = |words: &[&str]| tokens.iter().any(|t| words.contains(t));
    let pair = |a: &str, b: &str| tokens.windows(2).any(|w| w[0] == a && w[1] == b);
    let streamish = has(&["STREAM", "STREAMING", "SSE", "MIDSTREAM"])
        || pair("MID", "STREAM");
    if has(&["TERMINAL"])
        && has(&["MISSING", "ABSENT", "NEVER", "NO", "WITHOUT", "LOST"]) {
        return Some(StreamFault::MissingTerminal);
    }
    if has(&["BACKPRESSURE"]) {
        return Some(StreamFault::BackpressureStall);
    }
    if (has(&["FIRST"]) && has(&["CHUNK", "TOKEN", "BYTE", "BYTES"])
        && (has(&["TIMEOUT", "DEADLINE", "LATE"]) || pair("TIMED", "OUT")))
        || has(&["TTFT"]) && has(&["TIMEOUT", "DEADLINE"]) {
        return Some(StreamFault::FirstChunkTimeout);
    }
    if has(&["TRANSLATION"])
        && has(&["DRIFT", "MISMATCH", "SHAPE", "SCHEMA", "UNKNOWN", "UNSUPPORTED"]) {
        return Some(StreamFault::TranslationDrift);
    }
    if (has(&["CLIENT", "DOWNSTREAM"])
        && has(&["DISCONNECT", "DISCONNECTED", "DISCONNECTS", "ABORTED", "GONE"])
        && (streamish || has(&["DISCONNECT", "DISCONNECTED", "DISCONNECTS"])))
        || pair("CLIENT", "CLOSED") && streamish {
        return Some(StreamFault::ClientDisconnect);
    }
    if streamish && has(&["TRUNCATED", "EOF"])
        || has(&["UPSTREAM"]) && pair("MID", "STREAM")
        || has(&["UPSTREAM"]) && streamish
            && has(&["ERROR", "FAILED", "FAILURE", "CLOSED", "RESET", "CUT", "EOF", "TRUNCATED"]) {
        return Some(StreamFault::UpstreamMidStream);
    }
    if streamish && has(&["STALL", "STALLED", "IDLE", "SILENT", "SILENCE"]) {
        return Some(StreamFault::StreamStall);
    }
    None
}

/// Classify a cause code by whole `_`/`-`-separated tokens plus HTTP
/// status semantics, in root-cause-first order (a browser captcha is
/// verification, not browser; a connection refusal is network, not
/// site-refused; `BROWSER_MAPPING_REQUIRED` is mapping, not browser).
pub fn classify_cause_code(code: &str) -> CauseClassification {
    use CauseCategory as C;
    let upper = code.to_ascii_uppercase();
    let tokens: Vec<&str> = upper.split(['_', '-', ' ', '/'])
        .filter(|t| !t.is_empty()).collect();
    let has = |words: &[&str]| tokens.iter().any(|t| words.contains(t));
    let pair = |a: &str, b: &str| tokens.windows(2).any(|w| w[0] == a && w[1] == b);
    let http_status = parse_http_status(code);
    let mk = |category, retryable, confidence, matched_rule| CauseClassification {
        category, retryable, http_status, confidence, matched_rule,
    };
    // An exact stream fault outranks every generic signal, HTTP status
    // included: headers were already sent, so a mid-stream 502 / a
    // first-chunk 408 must keep its particle root cause (the status is
    // preserved inside the classification, not used to rename it).
    if let Some(fault) = detect_stream_fault(&tokens) {
        return fault.classification(http_status);
    }
    // A captcha/verification wall often arrives as HTTP 403: the wall,
    // not generic auth, is the root cause and the next step differs.
    if has(&["CAPTCHA", "CLOUDFLARE", "HCAPTCHA", "TURNSTILE"])
        || pair("TERMS", "GATE") || pair("HUMAN", "CHECK") {
        return mk(C::Verification, false, ClassificationConfidence::High, "token:verification");
    }
    // HTTP status is the most specific signal when present.
    if let Some(status) = http_status {
        return classify_http_status(status);
    }
    // The monitor reporting its own miss is a known internal cause, never
    // a low-confidence unknown — otherwise the self-check marker would
    // itself keep every later audit unhealthy forever.
    if has(&["MONITOR"]) && has(&["BLIND", "WRITE", "MISSING", "MISSED"]) {
        return mk(C::Internal, false, ClassificationConfidence::High, "monitor:self-miss");
    }
    // Agent-timeline / workflow invariant codes (wave 20): these are
    // emitted by the agent-step monitor itself, so leaving them
    // unknown/low made every agent alert a low-confidence blind spot.
    if pair("NO", "PROGRESS") || pair("RETRY", "LOOP")
        || pair("MISSING", "VALIDATE") || pair("VALIDATION", "FAILED")
        || pair("ARTIFACT", "QC") || pair("HANDOFF", "REQUIRED")
        || has(&["UNHANDLED"]) {
        return mk(C::Internal, false, ClassificationConfidence::High, "token:agent-invariant");
    }
    if pair("APPROVAL", "REQUIRED") || pair("ASK", "FIRST") {
        return mk(C::Auth, false, ClassificationConfidence::High, "token:approval-gate");
    }
    if pair("SAFETY", "REFUSAL") || pair("SAFETY", "REFUSED") {
        return mk(C::SiteRefused, false, ClassificationConfidence::High, "token:safety-refusal");
    }
    if has(&["CHECKPOINT"]) && has(&["CORRUPT", "CORRUPTED", "INVALID"]) {
        return mk(C::Io, false, ClassificationConfidence::High, "token:checkpoint-corrupt");
    }
    if has(&["WORKSPACE", "RESOURCE", "FILE"]) && has(&["LOCKED", "BUSY"]) {
        return mk(C::Busy, true, ClassificationConfidence::Medium, "token:resource-locked");
    }
    if has(&["DOWNLOAD", "UPLOAD"]) && has(&["INCOMPLETE", "TRUNCATED", "INTERRUPTED"]) {
        return mk(C::Network, true, ClassificationConfidence::Medium, "token:transfer-incomplete");
    }
    if pair("TOO", "MANY") && has(&["REQUESTS", "REQUEST"])
        || pair("RATE", "EXCEEDED") {
        return mk(C::RateLimited, true, ClassificationConfidence::High, "token:rate-limit");
    }
    if pair("API", "KEY") && has(&["INVALID", "EXPIRED", "REVOKED", "UNAUTHORIZED"])
        || pair("INVALID", "CREDENTIALS") || pair("CREDENTIALS", "EXPIRED")
        || pair("TOKEN", "EXPIRED") || pair("SESSION", "EXPIRED") {
        return mk(C::Auth, false, ClassificationConfidence::High, "token:auth-credential");
    }
    if pair("PERMISSION", "DENIED") || pair("ACCESS", "FORBIDDEN") {
        return mk(C::Auth, false, ClassificationConfidence::Medium, "token:permission-denied");
    }
    if has(&["CONTEXT"]) && has(&["LENGTH", "LIMIT", "EXCEEDED", "OVERFLOW"])
        || pair("TOKEN", "LIMIT") || pair("PROMPT", "TOO") {
        return mk(C::Config, false, ClassificationConfidence::Medium, "token:context-limit");
    }
    if pair("CONTENT", "FILTER") || pair("CONTENT", "FILTERED")
        || pair("SAFETY", "BLOCKED") || has(&["MODERATION"]) {
        return mk(C::SiteRefused, false, ClassificationConfidence::Medium, "token:content-filter");
    }
    if pair("EMPTY", "REPLY") || pair("EMPTY", "RESPONSE") || pair("NO", "REPLY")
        || pair("EMPTY", "COMPLETION") {
        return mk(C::Network, true, ClassificationConfidence::Medium, "token:empty-reply");
    }
    if pair("BAD", "GATEWAY") || pair("SERVICE", "UNAVAILABLE")
        || pair("BROKEN", "PIPE") || pair("CONNECTION", "RESET")
        || has(&["EOF"]) && has(&["UPSTREAM", "CONNECTION", "READ", "UNEXPECTED"]) {
        return mk(C::Network, true, ClassificationConfidence::High, "token:network");
    }
    if pair("MODEL", "NOT") || pair("ELEMENT", "NOT")
        || pair("PAGE", "NOT") && has(&["FOUND"]) {
        return mk(C::Mapping, false, ClassificationConfidence::Medium, "token:not-found");
    }
    if pair("OUT", "OF") && has(&["MEMORY"]) || pair("DISK", "FULL")
        || pair("NO", "SPACE") {
        return mk(C::Io, false, ClassificationConfidence::Medium, "token:resource-exhausted");
    }
    if pair("FILE", "NOT") || pair("NOT", "FOUND") && has(&["FILE", "PATH"]) {
        return mk(C::Io, false, ClassificationConfidence::Medium, "token:file-not-found");
    }
    if has(&["NAVIGATION", "CRASHED", "TARGET"]) && has(&["FAILED", "CLOSED", "CRASHED", "ERROR"]) {
        return mk(C::Browser, true, ClassificationConfidence::Medium, "token:browser");
    }
    if has(&["CANCELLED", "CANCELED", "ABANDONED", "ABORTED"]) {
        return mk(C::Cancelled, false, ClassificationConfidence::High, "token:cancelled");
    }
    if has(&["TIMEOUT", "DEADLINE"]) || pair("TIMED", "OUT") {
        return mk(C::Timeout, true, ClassificationConfidence::High, "token:timeout");
    }
    if has(&["CAPTCHA", "CLOUDFLARE", "VERIFICATION", "CHALLENGE", "HCAPTCHA", "TURNSTILE"])
        || pair("TERMS", "GATE") || pair("HUMAN", "CHECK") {
        return mk(C::Verification, false, ClassificationConfidence::High, "token:verification");
    }
    // Quota exhaustion and rate limiting share a category but keep
    // distinct rules: the fix differs (wait for reset vs slow down).
    if has(&["QUOTA"]) {
        return mk(C::RateLimited, true, ClassificationConfidence::High, "token:quota");
    }
    if pair("RATE", "LIMIT") || pair("RATE", "LIMITED")
        || has(&["THROTTLED", "RATELIMITED"]) {
        return mk(C::RateLimited, true, ClassificationConfidence::High, "token:rate-limit");
    }
    // Selector/locator drift (the site page changed) vs a site that was
    // never mapped: same category, distinct rule and next step.
    if has(&["SELECTOR", "SELECTORS", "LOCATOR", "LOCATORS", "DRIFT", "AMBIGUOUS"])
        || pair("LAYOUT", "CHANGED") {
        return mk(C::Mapping, false, ClassificationConfidence::High, "token:selector-drift");
    }
    if has(&["MAPPING", "UNMAPPED"])
        || pair("FAIL", "CLOSED") || pair("NOT", "MAPPED") {
        return mk(C::Mapping, false, ClassificationConfidence::High, "token:mapping");
    }
    if has(&["COOKIE", "COOKIES", "LOGIN", "UNAUTHORIZED", "AUTH", "SIGNIN", "EXPIRED", "REVOKED"])
        && !has(&["QUOTA", "CERTIFICATE", "CERT"])
        || pair("SIGN", "IN") || pair("ACCESS", "DENIED") || pair("ACCOUNT", "DISABLED")
        || pair("ACCOUNT", "LOCKED") {
        return mk(C::Auth, false, ClassificationConfidence::High, "token:auth");
    }
    if pair("CONNECTION", "REFUSED") || has(&["DNS", "NETWORK", "UPSTREAM", "OFFLINE", "UNREACHABLE", "TLS", "SSL"])
        || (has(&["CONNECT", "CONNECTION"]) && has(&["FAILED", "REFUSED", "RESET", "CLOSED", "ERROR"])) {
        return mk(C::Network, true, ClassificationConfidence::High, "token:network");
    }
    if has(&["BUSY"]) || pair("STILL", "REPLYING") {
        return mk(C::Busy, true, ClassificationConfidence::High, "token:busy");
    }
    if has(&["REFUSED", "BLOCKED", "FORBIDDEN", "UNAVAILABLE", "LOCKED"]) {
        return mk(C::SiteRefused, false, ClassificationConfidence::Medium, "token:site-refused");
    }
    if has(&["BROWSER", "CDP", "CHROME", "EDGE", "TAB", "PROFILE"]) {
        return mk(C::Browser, true, ClassificationConfidence::Medium, "token:browser");
    }
    if has(&["PARSE", "PARSING", "MALFORMED", "DECODE"]) {
        return mk(C::Parse, false, ClassificationConfidence::High, "token:parse");
    }
    if has(&["CONFIG", "INVALID", "MISSING", "UNSET", "PRIORITY", "DUPLICATE"])
        || pair("API", "KEY") || pair("NOT", "WIRED") && has(&["CONFIG"]) {
        return mk(C::Config, false, ClassificationConfidence::Medium, "token:config");
    }
    if has(&["TOOL", "TOOLS", "MCP"]) {
        return mk(C::Tool, false, ClassificationConfidence::Medium, "token:tool");
    }
    if has(&["IO", "FILE", "DISK", "PERMISSION", "READONLY"]) {
        return mk(C::Io, false, ClassificationConfidence::Medium, "token:io");
    }
    if has(&["INTERNAL", "PANIC", "UNIMPLEMENTED", "WIRED", "INVARIANT"]) {
        return mk(C::Internal, false, ClassificationConfidence::Medium, "token:internal");
    }
    if has(&["FAILED", "FAILURE", "ERROR"]) {
        // Legacy `provider_failed` / `tool_failed`-style codes: a failure
        // happened but the code carries no root cause. Say so (Low)
        // instead of inventing one.
        return mk(C::Unknown, false, ClassificationConfidence::Low, "legacy:failed-no-cause");
    }
    mk(C::Unknown, false, ClassificationConfidence::Low, "fallback:unknown")
}

/// Root-cause classification from an HTTP status alone. Used both for
/// codes embedding a status (`PROVIDER_HTTP_429`) and for an explicit
/// [`Cause::with_http_status`], so the two paths can never disagree:
/// 429 is rate-limited (not a generic failure), 401 is auth, 408 is a
/// timeout, 418 is the site refusing this browser/network.
pub fn classify_http_status(status: u16) -> CauseClassification {
    use CauseCategory as C;
    use ClassificationConfidence as Conf;
    let mk = |category, retryable, confidence, matched_rule| CauseClassification {
        category, retryable, http_status: Some(status), confidence, matched_rule,
    };
    match status {
        401 => mk(C::Auth, false, Conf::High, "http-401"),
        // 403 may be auth, a WAF, or a geo block: auth, but only medium.
        403 => mk(C::Auth, false, Conf::Medium, "http-403"),
        404 | 410 => mk(C::Mapping, false, Conf::Medium, "http-not-found"),
        408 => mk(C::Timeout, true, Conf::High, "http-408"),
        409 => mk(C::Busy, true, Conf::Medium, "http-409"),
        418 => mk(C::SiteRefused, false, Conf::High, "http-418"),
        429 => mk(C::RateLimited, true, Conf::High, "http-429"),
        400 | 422 => mk(C::Config, false, Conf::Medium, "http-bad-request"),
        500..=599 => mk(C::Network, true, Conf::Medium, "http-5xx"),
        400..=499 => mk(C::SiteRefused, false, Conf::Medium, "http-4xx"),
        _ => mk(C::Unknown, false, Conf::Low, "http-other"),
    }
}

/// Structured cause of a failure. `detail` is free text and is redacted
/// before writing; prefer putting facts in event details instead.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cause {
    /// Stable machine-readable code, e.g. `SITE_REFUSED_HTTP_418`.
    pub code: String,
    pub category: CauseCategory,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}
impl std::fmt::Debug for Cause {
    // `detail` is free text redacted only at write time; a Debug
    // print before that must not leak it (wave 15).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cause")
            .field("code", &sanitize_identifier(&self.code))
            .field("category", &self.category)
            .field("retryable", &self.retryable)
            .field("http_status", &self.http_status)
            .field("detail", &self.detail.as_deref().map(redact_text))
            .finish()
    }
}
impl Cause {
    pub fn new(code: impl Into<String>) -> Cause {
        let code = code.into();
        let classified = classify_cause_code(&code);
        Cause {
            code,
            category: classified.category,
            retryable: classified.retryable,
            http_status: classified.http_status,
            detail: None,
        }
    }
    /// Cause for an exact stream fault (canonical code/category/
    /// retryable; English next step derives automatically on write).
    pub fn stream_fault(fault: StreamFault) -> Cause {
        Cause {
            code: fault.code().to_string(),
            category: fault.category(),
            retryable: fault.retryable(),
            http_status: None,
            detail: None,
        }
    }
    /// Classification (category/retryable/confidence/rule) of this cause.
    /// An explicit HTTP status outranks the code text (a vague
    /// `PROVIDER_FAILED` + status 429 *is* rate-limited, high
    /// confidence); a caller category override that disagrees with the
    /// classifier is reported as such instead of masquerading as a
    /// classifier verdict.
    pub fn classification(&self) -> CauseClassification {
        // A stream-fault code keeps its exact rule even when the
        // upstream error frame also carried an HTTP status.
        let base = match StreamFault::from_code(&self.code) {
            Some(fault) => fault.classification(self.http_status),
            None => match self.http_status {
                Some(status) => {
                    // An exact code signal that agrees with the stored
                    // category outranks the status renaming it
                    // (`CAPTCHA_HTTP_403` is verification/high, not a
                    // caller override at medium confidence).
                    let by_code = classify_cause_code(&self.code);
                    if by_code.category == self.category
                        && by_code.confidence == ClassificationConfidence::High {
                        CauseClassification { http_status: Some(status), ..by_code }
                    } else {
                        classify_http_status(status)
                    }
                }
                None => classify_cause_code(&self.code),
            },
        };
        if self.category != base.category {
            return CauseClassification {
                category: self.category,
                retryable: self.retryable,
                http_status: self.http_status,
                confidence: ClassificationConfidence::Medium,
                matched_rule: "caller:category-override",
            };
        }
        if self.retryable != base.retryable {
            return CauseClassification {
                retryable: self.retryable,
                confidence: ClassificationConfidence::Medium,
                matched_rule: "caller:retryable-override",
                ..base
            };
        }
        base
    }
    pub fn with_detail(mut self, detail: impl Into<String>) -> Cause {
        self.detail = Some(detail.into());
        self
    }
    /// Attach the HTTP status and re-derive category/retryable from it,
    /// so `Cause::new("PROVIDER_FAILED").with_http_status(429)` is
    /// recorded as rate-limited, not unknown. Call `category()` /
    /// `retryable()` after this to override deliberately.
    pub fn with_http_status(mut self, status: u16) -> Cause {
        self.http_status = Some(status);
        // Stream fault: keep the particle category/retryable; the
        // status is evidence, not a rename (see StreamFault).
        if StreamFault::from_code(&self.code).is_none() {
            let classified = classify_http_status(status);
            self.category = classified.category;
            self.retryable = classified.retryable;
        }
        self
    }
    pub fn retryable(mut self, yes: bool) -> Cause {
        self.retryable = yes;
        self
    }
    pub fn category(mut self, category: CauseCategory) -> Cause {
        self.category = category;
        self
    }
}

fn parse_http_status(code: &str) -> Option<u16> {
    // `HTTP_429`, `HTTP-429`, `HTTP:429`, `HTTP429`, `STATUS_429`:
    // callers spell the marker several ways; a 4+ digit run is an id,
    // not a status, and a bare trailing number is never guessed.
    let upper = code.to_ascii_uppercase();
    for marker in ["HTTP", "STATUS"] {
        let mut search = 0;
        while let Some(rel) = upper[search..].find(marker) {
            let pos = search + rel;
            let rest = &upper[pos + marker.len()..];
            let rest = rest.strip_prefix(['_', '-', ':', ' ']).unwrap_or(rest);
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.len() == 3 {
                if let Ok(status) = digits.parse() { return Some(status); }
            }
            search = pos + marker.len();
        }
    }
    None
}

/// English "what to do next" hint attached to error events.
///
/// The shipped product is English-only. The legacy `fa` field is kept
/// only so existing callers and older bug files keep parsing; it
/// mirrors `en` in memory and is never serialized (wave 21: writing
/// `fa` = `en` duplicated every hint in the bug file and in API
/// error shapes). [`NextStep::new`] deliberately discards its first
/// argument so no caller can ship a non-English hint through core.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextStep {
    #[serde(default, skip_serializing)]
    pub fa: String,
    pub en: String,
}
impl std::fmt::Debug for NextStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NextStep")
            .field("en", &redact_text(&self.en)).finish()
    }
}
impl NextStep {
    pub fn new(_legacy_fa: impl Into<String>, en: impl Into<String>) -> NextStep {
        NextStep::english(en)
    }
    pub fn english(en: impl Into<String>) -> NextStep {
        let en = en.into();
        NextStep { fa: en.clone(), en }
    }
}

/// Next-step hint for a structured cause: an explicit HTTP status (or a
/// caller category override) names the fix even when the code text is
/// vague (`PROVIDER_FAILED` + 429 → wait for quota, not generic).
pub fn next_step_for_cause(cause: &Cause) -> NextStep {
    if let Some(fault) = StreamFault::from_code(&cause.code) {
        if cause.category == fault.category() {
            return fault.next_step();
        }
    }
    if classify_cause_code(&cause.code).matched_rule == "token:verification" {
        return next_step_for(&cause.code);
    }
    if let Some(status) = cause.http_status {
        return next_step_for(&format!("HTTP_{status}"));
    }
    if cause.classification().matched_rule == "caller:category-override" {
        let representative = match cause.category {
            CauseCategory::Auth => "LOGIN_REQUIRED",
            CauseCategory::RateLimited => "QUOTA_EXCEEDED",
            CauseCategory::Timeout => "UPSTREAM_TIMEOUT",
            CauseCategory::Mapping => "SELECTOR_DRIFT",
            CauseCategory::Verification => "VERIFICATION_REQUIRED",
            CauseCategory::SiteRefused => "SITE_REFUSED_HTTP_418",
            CauseCategory::Busy => "SITE_BUSY",
            CauseCategory::Config => "INVALID_CONFIG",
            CauseCategory::Network => "NETWORK_UNREACHABLE",
            CauseCategory::Cancelled => "OPERATION_CANCELLED",
            _ => return next_step_for(&cause.code),
        };
        return next_step_for(representative);
    }
    next_step_for(&cause.code)
}

/// Default next-step hint for a cause code. Callers may override per event;
/// unknown codes get an honest generic hint (send the one bug file back).
pub fn next_step_for(code: &str) -> NextStep {
    let c = code.to_ascii_uppercase();
    // Most specific signal first: an embedded HTTP status / quota /
    // selector token names the exact fix, whatever else the code says
    // (e.g. SITE_REFUSED_HTTP_429 is rate-limited, not "site refused").
    if let Some(fault) = StreamFault::from_code(code) {
        return fault.next_step();
    }
    let en = if c.contains("MONITOR_BLIND") || c.contains("MONITOR_WRITE")
        || c.contains("MONITOR_MISSING") {
        "The monitor itself missed or could not write an event; upgrade the monitor first, then trust its diagnosis, and send this file back."
    } else if c.contains("HTTP_429") || c.contains("STATUS_429")
        || c.contains("RATE_LIMIT") || c.contains("QUOTA") {
        "The site rate limit/quota is exhausted; wait or try another account."
    } else if c.contains("HTTP_401") || c.contains("STATUS_401")
        || c.contains("HTTP_403") || c.contains("STATUS_403") {
        "Access was denied (sign-in/permission); sign in to that site with your own account (Connect website), then retry."
    } else if c.contains("HTTP_408") || c.contains("STATUS_408") {
        "It timed out; check the internet connection and retry."
    } else if c.contains("HTTP_404") || c.contains("HTTP_410") {
        "The target page/address was not found; the site page changed and manual re-mapping is required."
    } else if c.contains("HTTP_409") {
        "The site is still replying; wait a little and send again."
    } else if c.contains("HTTP_400") || c.contains("HTTP_422") {
        "The request/configuration was rejected; check and fix the configuration (unified.json), then run again."
    } else if ["HTTP_500", "HTTP_502", "HTTP_503", "HTTP_504"].iter()
        .any(|s| c.contains(s)) {
        "The upstream server errored; check the network/upstream server and retry."
    } else if c.contains("CANCELLED") || c.contains("ABANDONED") {
        "The operation was abandoned mid-way; if that was not deliberate, send this bug file so the cut-off point can be found."
    } else if c.contains("TERMS_GATE") || c.contains("TERMS") {
        "Accept the site's Terms dialog yourself in the browser, then retry."
    } else if c.contains("AMBIGUOUS") || c.contains("LOCATOR") || c.contains("SELECTOR")
        || c.contains("LAYOUT") || c.contains("DRIFT") {
        "The site page changed and controls cannot be located unambiguously; manual re-mapping is required and dispatch stays fail-closed until then."
    } else if c.contains("PARSE") || c.contains("MALFORMED") {
        "The response/input could not be parsed; send this bug file so the exact shape can be checked."
    } else if c.contains("VERIFICATION") || c.contains("CAPTCHA") || c.contains("CLOUDFLARE") {
        "Complete the human verification yourself in the browser, then retry."
    } else if c.contains("SIGN_IN") || c.contains("LOGIN") || c.contains("UNAUTHORIZED") {
        "Sign in to that site with your own account (Connect website), then retry."
    } else if c.contains("COOKIE") {
        "Cookies look expired; sign in to the site again to refresh them."
    } else if c.contains("HTTP_418") || c.contains("REFUSED") {
        "The site refused this browser/network; retry on your own Chrome/Edge and network."
    } else if c.contains("BROWSER") || c.contains("CHROME") || c.contains("EDGE") || c.contains("CDP") {
        "Install/open Chrome or Edge and make sure the browser profile is not locked, then retry."
    } else if c.contains("MAPPING") || c.contains("FAIL_CLOSED") || c.contains("NOT_MAPPED") {
        "This site has no verified mapping yet and is fail-closed by design; manual signed-in mapping is required."
    } else if c.contains("BUSY") {
        "The site is still replying; wait a little and send again."
    } else if c.contains("TIMEOUT") || c.contains("TIMED_OUT") {
        "It timed out; check the internet connection and retry."
    } else if c.contains("RATE_LIMIT") || c.contains("QUOTA") || c.contains("HTTP_429") {
        "The site rate limit/quota is exhausted; wait or try another account."
    } else if c.contains("CONFIG") || c.contains("INVALID") {
        "Check and fix the configuration (unified.json), then run again."
    } else if c.contains("CONNECT") || c.contains("NETWORK") || c.contains("DNS") || c.contains("UPSTREAM") {
        "Check the network/upstream server and retry."
    } else {
        "Send this single bug file (bugs.jsonl) back whole for exact diagnosis."
    };
    NextStep::english(en)
}

// ---------------------------------------------------------------------------
// Privacy: redaction by design
// ---------------------------------------------------------------------------

/// Whole `_`/`-`-separated key tokens naming a secret or message text;
/// their values are refused outright (only length/hash may be stored).
/// Token-based, not substring: `author`/`keyboard` stay usable, while
/// `auth`, `x-api-key`, `otp`, `pin` are now caught too.
const SENSITIVE_KEY_TOKENS: [&str; 58] = [
    "token", "secret", "password", "passwd", "cookie", "cookies",
    "authorization", "auth", "apikey", "credential", "credentials",
    "session", "private", "prompt", "message", "reply", "content",
    "body", "text", "input", "output", "bearer", "otp", "pin", "key",
    "signature", "jwt", "seed", "mnemonic", "passphrase",
    "pwd", "csrf", "sessionid", "phpsessid", "jsessionid", "connectsid",
    "privatekey", "secretkey", "accesstoken", "authtoken", "refreshtoken",
    "idtoken", "csrftoken", "clientsecret", "setcookie", "sid",
    // PII / payment identifiers are refused exactly like secrets:
    // a detail key naming one must never store its value.
    "cvv", "cvc", "ssn", "iban", "passport", "dob", "birthdate", "cnonce",
    "email", "phone", "username", "response",
];

/// True when a detail key names a secret or message text and its value
/// must be refused. (`text_len`, `prompt_chars` etc. are fine: a key that
/// ends in a measurement suffix is a length, not the text itself.)
/// Fold lookalike characters to ASCII for key matching only:
/// fullwidth forms and Cyrillic/Greek homoglyphs (`p\u{430}ssword`)
/// name the same secret as their ASCII spelling. Prose text itself
/// is never rewritten by this — only key/trigger comparisons use it.
fn fold_confusables(text: &str) -> String {
    text.chars().map(|c| match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        '\u{430}' | '\u{3b1}' => 'a', '\u{435}' | '\u{3b5}' => 'e',
        '\u{43e}' | '\u{3bf}' => 'o', '\u{440}' | '\u{3c1}' => 'p',
        '\u{441}' => 'c', '\u{445}' | '\u{3c7}' => 'x',
        '\u{443}' | '\u{3c5}' => 'y', '\u{456}' | '\u{3b9}' => 'i',
        '\u{0455}' => 's', '\u{4bb}' => 'h', '\u{0458}' => 'j',
        '\u{410}' => 'A', '\u{412}' => 'B', '\u{415}' => 'E',
        '\u{41a}' => 'K', '\u{41c}' => 'M', '\u{41d}' => 'H',
        '\u{41e}' => 'O', '\u{420}' => 'P', '\u{421}' => 'C',
        '\u{422}' => 'T', '\u{425}' => 'X',
        c => c,
    }).collect()
}

pub fn is_sensitive_key(key: &str) -> bool {
    // Split camelCase too: `accessToken`, `clientSecret`, `privateKey`,
    // `sessionId` name secrets exactly like their snake_case forms.
    // Zero-width/format characters are stripped first: they are a
    // classic way to split a sensitive name past a naive matcher.
    let folded = fold_confusables(key.trim());
    let mut spaced = String::with_capacity(folded.len() + 4);
    let mut prev_lower = false;
    for c in folded.chars() {
        if matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}') { continue; }
        if c.is_ascii_uppercase() && prev_lower { spaced.push('_'); }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        spaced.push(c.to_ascii_lowercase());
    }
    let k = spaced;
    let tokens: Vec<&str> = k.split(['_', '-', '.', '/', '[', ']', '(', ')', '{', '}'])
        .filter(|t| !t.is_empty()).collect();
    // Concatenated forms (`mytoken`, `userpassword`, `sessionid`): a
    // token *ending* in a secret noun names a secret; `tokenizer`,
    // `keyboard` and `author` do not.
    let concatenated = tokens.iter().any(|t| {
        ["token", "secret", "password", "passwd", "cookie", "apikey",
         "sessionid", "passphrase"].iter()
            .any(|suffix| t.len() > suffix.len() && t.ends_with(suffix))
        // Prefix forms (`tokenvalue`, `secretdata`, `cookieheader`,
        // `authheader`, `sessionvalue`): a secret noun followed by a
        // value noun names the secret itself. `tokenizer` (remainder
        // `izer`) and `author` (remainder `or`) stay usable.
        || ["token", "password", "secret", "cookie", "auth", "apikey",
            "credential", "bearer", "session", "privatekey", "private",
            "message", "prompt", "response"].iter()
            .any(|prefix| t.strip_prefix(prefix)
                .map(|rest| matches!(rest, "value" | "values" | "data" | "header"))
                .unwrap_or(false))
        || matches!(*t, "masterkey" | "signingkey" | "encryptionkey"
            | "accesskey" | "privatekeyvalue")
    });
    let has_secret_token = tokens.iter().any(|t| SENSITIVE_KEY_TOKENS.contains(t))
        || concatenated;
    if !has_secret_token {
        return k.contains("api_key") || k.contains("api-key") || k.contains("private_key");
    }
    // Measurement suffixes are lengths, not values (`prompt_len`,
    // `token_count`) — but a hash of a secret is still secret-derived
    // (`password_hash`, `token_sha256`), so only length-like suffixes
    // exempt a secret-named key; hash/fingerprint suffixes exempt only
    // message-text keys (`prompt_fingerprint`).
    if ["_len", "_length", "_chars", "_bytes", "_count"].iter().any(|s| k.ends_with(s)) {
        return false;
    }
    let secret_named = concatenated || tokens.iter().any(|t| matches!(*t,
        "token" | "secret" | "password" | "passwd" | "cookie" | "cookies"
        | "authorization" | "auth" | "apikey" | "credential" | "credentials"
        | "session" | "private" | "bearer" | "otp" | "pin" | "key"
        | "signature" | "jwt" | "seed" | "mnemonic" | "passphrase"
        | "pwd" | "csrf" | "sessionid" | "phpsessid" | "jsessionid"
        | "connectsid" | "privatekey" | "secretkey" | "accesstoken"
        | "authtoken" | "refreshtoken" | "idtoken" | "csrftoken"
        | "clientsecret" | "setcookie" | "sid" | "cvv" | "cvc" | "ssn"
        | "iban" | "passport" | "dob" | "birthdate" | "email" | "phone" | "cnonce"
        | "username" | "response"));
    if !secret_named
        && ["_sha256", "_hash", "_fingerprint"].iter().any(|s| k.ends_with(s)) {
        return false;
    }
    true
}

/// True when a bare word in free text arms redaction of the next
/// token (`refresh_token: <value>`, `private_key: <value>`). Any
/// secret-named key arms, not only a hand-listed few (wave 14: the
/// list missed refresh_token/api_token/private_key and leaked the
/// value). Message-text names and bare `private`/`cookie` do not
/// arm: they are ordinary prose words, and the Cookie header has
/// its own mode.
fn is_secret_trigger_word(word: &str) -> bool {
    // A `key=value` / `key:value` assignment already carries its
    // value in this token; arming would eat the *next* trigger
    // word (`api_key=x password is y` leaked y that way).
    if word.contains('=') || word.contains(':') { return false; }
    let w = fold_confusables(word).to_ascii_lowercase();
    if matches!(w.as_str(), "bearer" | "basic") { return true; }
    if matches!(w.as_str(),
        "prompt" | "message" | "reply" | "content" | "body" | "text"
        | "input" | "output" | "private" | "cookie" | "cookies"
        | "email" | "phone" | "response") {
        return false;
    }
    is_sensitive_key(&w)
}

/// Length/hash fingerprint of text (prompt/reply) — the only form in
/// which message content may ever reach the bug file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextFingerprint {
    pub chars: usize,
    pub bytes: usize,
    /// First 16 hex chars of SHA-256; enough to correlate, not to read.
    pub sha256_16: String,
}
impl TextFingerprint {
    pub fn of(text: &str) -> TextFingerprint {
        TextFingerprint {
            chars: text.chars().count(),
            bytes: text.len(),
            sha256_16: sha256_hex(text.as_bytes())[..16].to_string(),
        }
    }
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"chars": self.chars, "bytes": self.bytes, "sha256_16": self.sha256_16})
    }
}


/// True when the token after a secret trigger word is honest
/// prose, not a credential: a status word ("token missing",
/// "password is expired") or a documentation placeholder
/// ("Bearer <token>", "api key ..."). Secret-shaped tokens and
/// anything carrying digits/`=`/`:` never qualify.
fn is_prose_after_trigger(token: &str, lower: &str) -> bool {
    let trimmed = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '.'));
    if matches!(trimmed, "..." | "\u{2026}" | "<token>" | "<api-key>" | "<apikey>"
        | "<secret>" | "<password>" | "<admin-token>" | "<your-token>"
        | "<your-api-key>" | "<credential>" | "<value>") {
        return true;
    }
    if trimmed.starts_with('<') && trimmed.ends_with('>')
        && trimmed[1..trimmed.len() - 1].chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '-' | '_'))
        && ["token", "key", "secret", "password", "credential", "placeholder"]
            .iter().any(|w| trimmed.contains(w)) {
        return true;
    }
    matches!(lower,
        "missing" | "expired" | "required" | "invalid" | "empty"
        | "unset" | "absent" | "rejected" | "denied" | "unavailable"
        | "configured" | "present" | "provided" | "accepted"
        | "refused" | "failed" | "failure" | "unknown" | "needed"
        | "optional" | "disabled" | "enabled" | "revoked" | "leaked"
        | "rotated" | "changed" | "reset" | "recovery" | "policy"
        | "field" | "header" | "count" | "limit" | "usage" | "expiry"
        | "incorrect" | "wrong" | "mismatch" | "verified" | "valid"
        | "active" | "inactive" | "not" | "no" | "none" | "null"
        // Conjunctions/prepositions and instruction verbs:
        // "(X-Unified-Token or Authorization: ...)",
        // "unified admin-token show)" name the token, they do
        // not carry its value.
        | "or" | "and" | "with" | "via" | "for" | "in" | "on"
        | "at" | "from" | "the" | "show" | "list" | "print"
        | "display" | "get" | "set" | "use" | "using" | "check"
        | "rotate" | "create" | "delete" | "remove" | "update"
        | "read" | "write" | "send" | "pass" | "provide"
        | "enter" | "copy" | "paste")
        && !looks_like_secret(token)
}

/// Redact secrets from free text before it is written. Removes:
/// `key=value` / `key: value` secrets (token, password, cookie,
/// authorization, api_key, …), `Bearer …`, well-known key shapes
/// (`sk-…`, `ghp_…`, `github_pat_…`, `AKIA…`, `xox?-…`, `AIza…`, JWTs),
/// URL userinfo and query strings, email local-parts, and any long
/// high-entropy token run. Result is capped at [`MAX_TEXT_CHARS`].
pub fn redact_text(input: &str) -> String {
    redact_text_inner(input, true)
}

/// Same redaction as [`redact_text`] without the length cap, for
/// callers scrubbing text whose tail must survive (scanner evidence
/// export, API response scrubbing). Truncating there would silently
/// drop report content instead of only removing the secret.
pub fn redact_text_uncapped(input: &str) -> String {
    redact_text_inner(input, false)
}

fn redact_text_inner(input: &str, cap: bool) -> String {
    // Zero-width/format characters split secrets past naive matchers
    // (`sk-<ZWSP>...`, `pass<ZWSP>word=`); strip them before anything.
    let stripped: String = input.chars()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}'))
        // Fullwidth ASCII (`password\u{ff1d}...`, fullwidth digits in a
        // card number) and Arabic-Indic/Persian digits are the same
        // characters for redaction purposes.
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{660}'..='\u{669}' => char::from_digit(c as u32 - 0x660, 10).unwrap_or(c),
            '\u{6f0}'..='\u{6f9}' => char::from_digit(c as u32 - 0x6f0, 10).unwrap_or(c),
            c => c,
        })
        .collect();
    // HTML-entity separators (`password&#61;...`) are separators too.
    let stripped = ["&#61;", "&#061;", "&#x3d;", "&#X3D;", "&equals;"]
        .iter().fold(stripped, |acc, e| acc.replace(e, "="));
    let stripped = ["&#58;", "&#058;", "&#x3a;", "&#X3A;", "&colon;"]
        .iter().fold(stripped, |acc, e| acc.replace(e, ":"));
    // Grouped digit sequences first: a card/phone/SSN written with
    // spaces or dashes is PII exactly like the unspaced form, and
    // token-by-token redaction cannot see it.
    let input = &redact_digit_sequences(&stripped);
    let mut out = String::with_capacity(input.len().min(1024));
    // `armed`: previous token named a secret, so this token is its value.
    let mut armed = false;
    let mut prev_was_api = false;
    // Cookie header mode: every `name=value` pair after `Cookie:` /
    // `Set-Cookie:` is a credential, whatever the cookie is called
    // (`theme=...; sessionid=...` — the second pair leaked before).
    let mut cookie_mode = false;
    // Quoted secret value spanning spaces: `password="correct horse …"`.
    let mut quoted_secret: Option<char> = None;
    // PEM block: everything between BEGIN/END armour lines is key
    // material, however short each base64 line is.
    let mut pem_mode = false;
    let mut pem_end_seen = false;
    for token in split_keep_ws(input) {
        if token.chars().all(char::is_whitespace) {
            out.push_str(token);
            continue;
        }
        if pem_mode || token.contains("-----BEGIN") {
            pem_mode = true;
            if token.contains("-----END") { pem_end_seen = true; }
            out.push_str(REDACTED);
            if pem_end_seen && token.ends_with("-----")
                && !token.contains("-----BEGIN") {
                pem_mode = false;
                pem_end_seen = false;
            }
            continue;
        }
        if let Some(quote) = quoted_secret {
            out.push_str(REDACTED);
            if token.contains(quote) { quoted_secret = None; }
            continue;
        }
        if cookie_mode {
            if token.contains('=') || token.ends_with(';') {
                out.push_str(REDACTED);
                continue;
            }
            cookie_mode = false; // fall through: prose after the header
        }
        let lower = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .to_ascii_lowercase();
        if armed && matches!(lower.as_str(),
                "is" | "equals" | "bearer" | "basic" | "token" | "apikey"
                | "api-key" | "digest" | "hmac" | "signature")
            || armed && matches!(token.trim(), "=" | ":" | ":=" | "->") {
            // "Authorization: Bearer/Token/Digest <credential>",
            // "password is: <value>": keep the scheme/copula word,
            // redact the credential after it (not the scheme itself).
            // A scheme word carrying closing punctuation
            // ("Authorization: Bearer)", "Bearer; get it with...")
            // names the scheme with no credential after it: disarm,
            // or the next honest prose word is eaten (wave 21
            // redactor mangling of the /api/v1 auth text).
            if matches!(lower.as_str(), "bearer" | "basic" | "digest")
                && token.trim_end().ends_with([')', ']', '}', ';', ',', '.']) {
                armed = false;
            }
            out.push_str(token);
            continue;
        }
        if armed && is_prose_after_trigger(token, &lower) {
            // "telegram token missing", "password is required",
            // "Authorization: Bearer <token>" (documentation
            // placeholder): status words and placeholders are not
            // credentials. Eating them mangles honest messages
            // while protecting nothing.
            armed = false;
            prev_was_api = false;
            out.push_str(token);
            continue;
        }
        if armed {
            // The credential itself, however short, never survives. A
            // quoted value may span several tokens (passphrase).
            let first = token.chars().next().unwrap_or(' ');
            if matches!(first, '"' | '\'')
                && !token[1..].contains(first) {
                quoted_secret = Some(first);
            }
            out.push_str(REDACTED);
            armed = false;
            prev_was_api = false;
            continue;
        }
        // Header forms arm cookie mode; the bare word in prose
        // ("cookies look expired") must not eat the next sentence.
        if matches!(lower.as_str(), "cookie" | "cookies" | "set-cookie")
            && token.trim_end().ends_with(':') {
            cookie_mode = true;
            out.push_str(token);
            continue;
        }
        // "api key is <value>" / "access token: <value>": the first
        // word arms the trigger, the second word completes it.
        armed = is_secret_trigger_word(&lower)
            || (prev_was_api && lower == "key");
        prev_was_api = matches!(lower.as_str(), "api" | "access" | "private" | "client");
        // `password="correct horse …"`: the value opens a quote that
        // closes several tokens later; redact until it closes.
        for sep in ['=', ':'] {
            if let Some((key, value)) = token.split_once(sep) {
                let k = key.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                    .to_ascii_lowercase();
                let value = value.trim_start();
                if is_sensitive_key(&k) {
                    if let Some(quote) = value.chars().next()
                        .filter(|c| matches!(c, '"' | '\''))
                    {
                        if !value[1..].contains(quote) {
                            quoted_secret = Some(quote);
                        }
                    }
                }
            }
        }
        out.push_str(&redact_token(token));
    }
    let mut out: String = if cap {
        out.chars().take(MAX_TEXT_CHARS).collect()
    } else {
        out
    };
    if cap && input.chars().count() > MAX_TEXT_CHARS && !out.ends_with('…') {
        out.push('…');
    }
    out.trim().to_string()
}

/// Redact grouped digit PII: card numbers (13-19 digits in 3-6 digit
/// groups separated by single spaces/dashes), SSNs (3-2-4), and phone
/// numbers (`+<country> ...` or leading-0 grouped, 9-15 digits total).
/// Plain counts, dates (`2026-12-22`), times and seq numbers do not
/// match these shapes and survive.
fn redact_digit_sequences(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let paren_phone = chars[i] == '('
            && chars.get(i + 1).map(|c| c.is_ascii_digit()).unwrap_or(false);
        let starts = chars[i].is_ascii_digit() || paren_phone
            || (chars[i] == '+' && chars.get(i + 1).map(|c| c.is_ascii_digit()).unwrap_or(false));
        if !starts {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // Consume digit groups joined by one space or dash.
        let mut j = if chars[i] == '+' || paren_phone { i + 1 } else { i };
        let mut groups: Vec<usize> = Vec::new();
        let mut total = 0usize;
        loop {
            let start = j;
            while j < chars.len() && chars[j].is_ascii_digit() { j += 1; }
            if j == start { break; }
            groups.push(j - start);
            total += j - start;
            // `(070) 123 4567` / `(070)1234567`: the closing paren
            // joins the groups, with or without a following space.
            if paren_phone && groups.len() == 1 && j < chars.len()
                && chars[j] == ')' {
                j += 1;
                if j < chars.len() && chars[j].is_ascii_digit() {
                    continue;
                }
            }
            if j + 1 < chars.len()
                && matches!(chars[j], ' ' | '-' | '.' | '_')
                && chars[j + 1].is_ascii_digit() {
                j += 1;
            } else {
                break;
            }
        }
        let plus = chars[i] == '+';
        let first_digit = chars[if plus || paren_phone { i + 1 } else { i }];
        let grouped = groups.len() >= 2 && groups.iter().all(|g| (2..=6).contains(g));
        let is_card = grouped && (13..=19).contains(&total);
        let is_ssn = groups == [3, 2, 4];
        let is_phone = (grouped && (groups == [3, 3, 4] || groups == [2, 3, 4]))
            || (plus && grouped && (9..=15).contains(&total))
            // `(070)1234567`: the subscriber part is one long group.
            || (paren_phone && groups.len() >= 2 && groups[0] <= 4
                && (9..=12).contains(&total))
            || (first_digit == '0' && grouped && (9..=12).contains(&total)
                && groups[0] <= 4);
        if is_card || is_ssn || is_phone {
            out.push_str(REDACTED);
        } else {
            out.extend(&chars[i..j]);
        }
        i = j;
    }
    out
}

fn split_keep_ws(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_ws = s.chars().next().map(char::is_whitespace).unwrap_or(false);
    for (i, c) in s.char_indices() {
        let ws = c.is_whitespace();
        if ws != in_ws {
            parts.push(&s[start..i]);
            start = i;
            in_ws = ws;
        }
    }
    if start < s.len() { parts.push(&s[start..]); }
    parts
}

const REDACTED: &str = "[REDACTED]";


/// Redact a URL embedded in a token, wherever it starts:
/// bare, quoted (`"https://user:pass@host/v1?token=x"` — the
/// config-validation error shape), prefixed (`base_url=https://…`,
/// `(https://…)`). Wave 21 P1-2: the key=value rule ran first,
/// so a URL carrying *both* userinfo and a sensitive query kept
/// its password (`https://user:PASS@host/v1?token=[REDACTED]`);
/// URL handling now runs before every assignment rule.
/// Returns None when the token carries no scheme URL.
fn redact_url_token(token: &str) -> Option<String> {
    let scheme_sep = token.find("://")?;
    // Scheme start: scan back over scheme characters.
    let bytes = token.as_bytes();
    let mut start = scheme_sep;
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.') {
            start -= 1;
        } else {
            break;
        }
    }
    let scheme = &token[start..scheme_sep];
    if scheme.is_empty()
        || !scheme.as_bytes()[0].is_ascii_alphabetic()
        || scheme.len() < 2
    {
        return None;
    }
    let prefix = &token[..start];
    // `token=https://host/…`: the whole value is the secret.
    if let Some((key, _)) = prefix.split_once(['=', ':']) {
        let k = key.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .to_ascii_lowercase();
        if is_sensitive_key(&k) {
            return Some(format!("{prefix}{REDACTED}"));
        }
    }
    // Trailing sentence punctuation is not part of the URL.
    let mut end = token.len();
    while end > scheme_sep + 3
        && matches!(token.as_bytes()[end - 1], b'"' | b'\'' | b')' | b']' | b'}' | b',' | b'.')
    {
        end -= 1;
    }
    let (url, suffix) = (&token[start..end], &token[end..]);
    // Drop query/fragment whole: tokens hide there.
    let url = match url.find(['?', '#']) {
        Some(q) => &url[..q],
        None => url,
    };
    let scheme_end = url.find("://").unwrap();
    let rest = &url[scheme_end + 3..];
    // Userinfo lives in the authority only (before the first
    // '/'); an '@' in the path is not a credential separator.
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    let authority = match authority.rfind('@') {
        Some(at) => format!("{REDACTED}@{}", &authority[at + 1..]),
        None => authority.to_string(),
    };
    // Path segments hide reset/invite tokens too
    // (`/reset/<token>`, `/auth/<opaque>`): redact secret-shaped
    // segments and whatever follows a credential segment name.
    // Webhook URLs carry the credential as trailing segments
    // (`/api/webhooks/<id>/<token>`,
    // `hooks.slack.com/services/<t>/<b>/<token>`): every segment
    // after the webhook marker is credential material.
    let host_lower = authority.to_ascii_lowercase();
    let mut prev_credential = false;
    let mut redact_rest = false;
    let cleaned: Vec<String> = path.split('/').map(|seg| {
        // Matrix parameters (`/cb;sessionid=x`): redact sensitive
        // pairs, keep the segment name.
        let (seg_name, matrix) = match seg.split_once(';') {
            Some((name, params)) => {
                let cleaned_params: Vec<String> = params.split(';').map(|pair| {
                    match pair.split_once('=') {
                        Some((key, value)) if !value.is_empty()
                            && is_sensitive_key(key.trim()) =>
                            format!("{key}={REDACTED}"),
                        _ => pair.to_string(),
                    }
                }).collect();
                (name, format!(";{}", cleaned_params.join(";")))
            }
            None => (seg, String::new()),
        };
        let lower = seg_name.to_ascii_lowercase();
        let credential_name = matches!(lower.as_str(),
            "reset" | "token" | "verify" | "confirm" | "auth"
            | "invite" | "magic" | "password" | "session"
            | "download" | "share" | "key" | "secret");
        let webhook_marker = matches!(lower.as_str(), "webhook" | "webhooks")
            || (lower == "services" && host_lower.starts_with("hooks."));
        // A short opaque segment is a share/reset token whatever
        // the preceding segment is called: mixed-case+digit, or a
        // long unhyphenated run.
        let opaque = seg_name.len() >= 12
            && seg_name.chars().all(|c| c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_'))
            && seg_name.chars().any(|c| c.is_ascii_digit())
            && ((seg_name.chars().any(|c| c.is_ascii_uppercase())
                    && seg_name.chars().any(|c| c.is_ascii_lowercase()))
                || (seg_name.len() >= 24 && !seg_name.contains('-')
                    && seg_name.chars().any(|c| c.is_ascii_alphabetic())));
        let out = if (redact_rest || prev_credential) && !seg_name.is_empty() {
            REDACTED.to_string()
        } else if opaque || looks_like_secret(seg_name) {
            REDACTED.to_string()
        } else {
            seg_name.to_string()
        };
        prev_credential = credential_name;
        if webhook_marker { redact_rest = true; }
        format!("{out}{matrix}")
    }).collect();
    Some(format!(
        "{prefix}{}://{authority}{}{suffix}",
        &url[..scheme_end],
        cleaned.join("/")
    ))
}

fn redact_token(token: &str) -> String {
    // URL first (wave 21 P1-2): assignment rules must never see
    // a URL token before its userinfo/query are stripped.
    if let Some(redacted) = redact_url_token(token) {
        return redacted;
    }
    // XML/HTML form: `<password>value</password>` carries the secret
    // as element text, with no `=`/`:` for the assignment rules.
    if token.starts_with('<') && !token.starts_with("</") {
        if let Some(gt) = token.find('>') {
            let tag = token[1..gt].trim().trim_end_matches('/')
                .split_whitespace().next().unwrap_or("");
            let rest = &token[gt + 1..];
            if !rest.is_empty() && is_sensitive_key(tag) {
                let closing = rest.rfind("</")
                    .map(|at| &rest[at..]).unwrap_or("");
                return format!("<{tag}>{REDACTED}{closing}");
            }
        }
    }
    // Home-directory paths leak the OS username (`C:\\Users\\<name>\\`,
    // `/home/<name>/`, `/Users/<name>/`), also after `path=`. Ordinary
    // app routes (`/api/v1/...`) are diagnostics and survive.
    {
        let t = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']'));
        let drive_path = t.len() > 2 && t.as_bytes()[1] == b':'
            && matches!(t.as_bytes()[2], b'/' | b'\\');
        if drive_path || t.starts_with("\\\\")
            || t.starts_with("/home/") || t.starts_with("/Users/")
            || t.contains("=/home/") || t.contains("=/Users/")
            || t.contains(":\\Users\\") || t.contains(":/home/")
            || t.contains(":/Users/") {
            return REDACTED.to_string();
        }
    }
    // Scheme-less userinfo (`user:pass@host.example/v1?token=x`):
    // same leak as the URL form, no scheme to trigger URL rules.
    {
        let t = token.trim_start_matches(['"', '\'', '(', '[']);
        let prefix_len = token.len() - t.len();
        if let Some(at) = t.find('@') {
            let (userinfo, host_and_path) = t.split_at(at);
            let host = host_and_path[1..].split(['/', '?', '#']).next().unwrap_or("");
            if userinfo.contains(':')
                && !userinfo.contains('/')
                && host.contains('.')
            {
                let host_and_path = match host_and_path.find(['?', '#']) {
                    Some(q) => &host_and_path[..q],
                    None => host_and_path,
                };
                return format!("{}{REDACTED}{host_and_path}", &token[..prefix_len]);
            }
        }
    }
    // Percent-encoded separator (`token%3D...`, `password%3A...`):
    // URL-encoding is not a redaction bypass.
    let lower_token = token.to_ascii_lowercase();
    for encoded in ["%3d", "%3a"] {
        if let Some(pos) = lower_token.find(encoded) {
            let key = &token[..pos];
            let k = key.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                .to_ascii_lowercase();
            if is_sensitive_key(&k) {
                return format!("{key}{encoded}{REDACTED}");
            }
        }
    }
    // Semicolon-joined pairs in one token (`a=1;sessionid=...` with no
    // spaces): redact each sensitive pair, keep the rest.
    if token.contains(';') && token.contains('=') {
        let parts: Vec<String> = token.split(';').map(|part| {
            match part.split_once('=') {
                Some((key, value)) if !value.is_empty()
                    && is_sensitive_key(key.trim()) =>
                    format!("{key}={REDACTED}"),
                _ => part.to_string(),
            }
        }).collect();
        let joined = parts.join(";");
        if joined != token { return joined; }
    }
    // key=value / key: value secrets (also "Cookie:" style headers).
    for sep in ['=', ':'] {
        if let Some((key, value)) = token.split_once(sep) {
            let k = key.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                .to_ascii_lowercase();
            if !value.is_empty() && is_sensitive_key(&k) {
                return format!("{key}{sep}{REDACTED}");
            }
        }
    }
    let lower = token.to_ascii_lowercase();
    if lower == "bearer" || lower == "basic" {
        return token.to_string(); // the following token is caught as a secret run
    }
    if looks_like_secret(token) {
        return REDACTED.to_string();
    }
    // Any token carrying a query string (even without a scheme): tokens
    // hide in `?token=…&…`, so the whole query is dropped.
    if let Some(q) = token.find('?') {
        if token[q..].contains('=') {
            return format!("{}?[REDACTED]", &token[..q]);
        }
    }
    // Ungrouped digit PII: card (13-19), phone/account (9-12) and SSN
    // (9) are indistinguishable from a bare identifier in free text,
    // and privacy wins over keeping a long number. Short counts,
    // years, seq numbers and durations (<9 digits) survive.
    let trimmed = token.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']'));
    let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if (9..=19).contains(&digits.len())
        && trimmed.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '+')) {
        return REDACTED.to_string();
    }
    // Email: mask the local part.
    if let Some((local, domain)) = token.split_once('@') {
        if !local.is_empty() && domain.contains('.') && !domain.contains('/') {
            return format!("***@{domain}");
        }
    }
    token.to_string()
}

/// Heuristic secret-shape check for a single whitespace-free token.
pub fn looks_like_secret(token: &str) -> bool {
    let t = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}'));
    let lower = t.to_ascii_lowercase();
    // Well-known key prefixes.
    for prefix in ["sk-", "sk-ant-", "sk_live_", "rk_live_", "whsec_",
                   "ghp_", "gho_", "ghu_", "ghs_", "ghr_",
                   "github_pat_", "akia", "xoxb-", "xoxp-", "xoxa-", "xoxr-",
                   "xoxs-", "aiza", "glpat-", "hf_", "npm_", "pypi-",
                   "xai-", "gsk_", "pplx-", "ya29.", "dapi", "xapp-",
                   "sk-proj-", "anthropic-", "1//0", "eaac"] {
        if lower.starts_with(prefix) && t.len() > prefix.len() + 6 {
            return true;
        }
    }
    // JWT: three base64url segments, header starts with eyJ.
    if t.starts_with("eyJ") && t.matches('.').count() == 2 && t.len() > 40 {
        return true;
    }
    // UUID shape: session/account ids are UUIDs far more often than
    // operation labels are. (Correlation ids use `safe_correlation_id`,
    // which hash-redacts instead of merging distinct ids.)
    {
        let parts: Vec<&str> = t.split('-').collect();
        if parts.len() == 5
            && parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
            && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit())) {
            return true;
        }
    }
    // IBAN shape: 2-letter country + 2 check digits + 11-30 alphanumerics.
    if (15..=34).contains(&t.len())
        && t.chars().take(2).all(|c| c.is_ascii_alphabetic())
        && t.chars().skip(2).take(2).all(|c| c.is_ascii_digit())
        && t.chars().all(|c| c.is_ascii_alphanumeric())
        && t.chars().filter(|c| c.is_ascii_digit()).count() >= 8 {
        return true;
    }
    // Hex session id / digest fragment: 24+ hex chars mixing digits
    // and a-f letters (a plain word or short git hash survives).
    if t.len() >= 24
        && t.chars().all(|c| c.is_ascii_hexdigit())
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().any(|c| ('a'..='f').contains(&c.to_ascii_lowercase())) {
        return true;
    }
    // Padded base64 credential (24+ chars, mixed case + digit + '=').
    if t.len() >= 24 && t.ends_with('=')
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().any(|c| c.is_ascii_lowercase())
        && t.chars().any(|c| c.is_ascii_uppercase()) {
        return true;
    }
    // Telegram bot token: `<bot-id>:<35-char secret>`, bare or as a
    // `bot<id>:<secret>` URL path segment. The hyphen/underscore in
    // the secret exempted it from the long-run rule below (wave-12 L1).
    {
        let body = lower.strip_prefix("bot").unwrap_or(&lower);
        if let Some((id, secret)) = body.split_once(':') {
            if (5..=16).contains(&id.len())
                && id.chars().all(|c| c.is_ascii_digit())
                && (30..=64).contains(&secret.len())
                && secret.chars().all(|c| c.is_ascii_alphanumeric()
                    || matches!(c, '-' | '_'))
                && secret.chars().any(|c| c.is_ascii_alphabetic()) {
                return true;
            }
        }
    }
    // Dotted opaque token (Discord-style `seg.seg.seg`, non-eyJ JWT
    // shapes): three or more long base64url segments. Hostnames
    // (lowercase, no digit), versions (no mixed case) and model
    // names (fewer/shorter segments) survive.
    {
        let segs: Vec<&str> = t.split('.').collect();
        if segs.len() >= 3 && t.len() >= 40
            && segs.iter().all(|seg| seg.len() >= 4
                && seg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
            && segs.iter().any(|seg| seg.len() >= 16)
            && t.chars().any(|c| c.is_ascii_digit())
            && t.chars().any(|c| c.is_ascii_lowercase())
            && t.chars().any(|c| c.is_ascii_uppercase()) {
            return true;
        }
    }
    // Long high-entropy run: >=32 token chars mixing letters and digits
    // (hex digests, session ids, opaque tokens). A hyphen no longer
    // exempts the whole token: hyphenated opaque/base64url tokens are
    // credentials, while model names (`meta-llama-3.1-70b-...`,
    // all-lowercase short segments) must survive. A hyphenated token
    // is secret-shaped when a long segment mixes letters+digits, or
    // mixed-case segments mix letters+digits.
    if t.len() >= 32
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '/' | '='))
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().any(|c| c.is_ascii_alphabetic())
    {
        if !t.contains('-') {
            return true;
        }
        let mixed_case = t.chars().any(|c| c.is_ascii_uppercase())
            && t.chars().any(|c| c.is_ascii_lowercase());
        let segment_secret = t.split('-').any(|seg| {
            seg.len() >= 8
                && seg.chars().any(|c| c.is_ascii_digit())
                && seg.chars().any(|c| c.is_ascii_alphabetic())
                && (seg.len() >= 16 || mixed_case)
        });
        if segment_secret {
            return true;
        }
    }
    false
}

/// Sanitize an identifier field (section/site/operation/model/code):
/// keep `[A-Za-z0-9._:/-]`, collapse everything else to `-`, cap length,
/// and refuse secret-looking values entirely.
pub fn sanitize_identifier(raw: &str) -> String {
    let trimmed = raw.trim();
    // Identifiers are short labels, never sentences or addresses: an
    // email, a secret shape, or >3 words (message text smuggled into an
    // operation/model/site field) is refused whole.
    // Absolute filesystem paths leak the OS username/home layout and
    // are never an operation/site/model label.
    let is_abs_path = trimmed.starts_with('/')
        || trimmed.starts_with("\\")
        || (trimmed.len() > 2 && trimmed.as_bytes()[1] == b':'
            && matches!(trimmed.as_bytes()[2], b'/' | b'\\'));
    // `token=<value>` smuggled into an identifier/version field is a
    // secret assignment, not a label (wave 14: it survived as
    // `token-<value>` through the character mapping below).
    let secret_assignment = ['=', ':'].iter().any(|sep| {
        trimmed.split_once(*sep).map(|(key, value)| {
            !value.is_empty() && is_sensitive_key(key.trim())
        }).unwrap_or(false)
    });
    if trimmed.is_empty() || looks_like_secret(trimmed) || trimmed.contains('@')
        || trimmed.split_whitespace().count() > 3 || is_abs_path
        || secret_assignment {
        return "redacted".to_string();
    }
    let full: String = trimmed.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-') { c } else { '-' })
        .collect();
    let full = full.trim_matches('-');
    if full.is_empty() { return "redacted".to_string(); }
    if full.chars().count() > MAX_ID_CHARS {
        // Truncation alone would false-merge distinct long ids that
        // share a prefix (correlation ids, model names): keep a hash
        // of the whole original so distinct ids stay distinct.
        let head: String = full.chars().take(MAX_ID_CHARS - 17).collect();
        return format!("{head}-{}", &sha256_hex(trimmed.as_bytes())[..16]);
    }
    full.to_string()
}

/// Correlation id as stored/displayed: ordinary ids pass through
/// [`sanitize_identifier`], but a secret-shaped id (UUID session id,
/// opaque token) becomes `redacted-<hash8>` so distinct operations
/// stay distinct and pairable without the secret itself appearing.
/// Read-side views (summary/trace) use the same form, so a hand-edited
/// or legacy file cannot leak through them either.
pub fn safe_correlation_id(raw: &str) -> String {
    let clean = sanitize_identifier(raw);
    if clean == "redacted" && !raw.trim().is_empty() {
        format!("redacted-{}", &sha256_hex(raw.trim().as_bytes())[..8])
    } else {
        clean
    }
}

/// Identifier as read back from disk: stored identifiers never contain
/// whitespace or `@` (write-side sanitization), so a value that does
/// is hand-edited/message text and is hash-redacted whole. This is
/// the read-side leak barrier for summary/trace/issue views.
pub fn safe_stored_identifier(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return String::new(); }
    if trimmed.chars().any(char::is_whitespace) || trimmed.contains('@') {
        return format!("redacted-{}", &sha256_hex(trimmed.as_bytes())[..8]);
    }
    let clean = sanitize_identifier(trimmed);
    if clean == "redacted" {
        format!("redacted-{}", &sha256_hex(trimmed.as_bytes())[..8])
    } else {
        clean
    }
}

/// SHA-256 (FIPS 180-4), std-only — core stays dependency-light.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

// ---------------------------------------------------------------------------
// Event
// ---------------------------------------------------------------------------

/// One bug-monitor event before `seq`/`ts_ms` are stamped by the monitor.
/// Build with [`BugEvent::new`] and the `with_*`/`detail_*` methods;
/// details can only be added through those methods, which enforce the
/// privacy rules — there is no way to attach raw text or a secret.
#[derive(Clone)]
pub struct BugEvent {
    pub section: Section,
    pub site: Option<String>,
    pub kind: EventKind,
    pub operation: String,
    pub phase: Phase,
    pub correlation_id: Option<String>,
    /// Correlation id of the parent operation (causality chain: e.g. a
    /// website dispatch spawned by an orchestration step spawned by a
    /// gateway request). The audit walks these to the root cause.
    pub parent_correlation_id: Option<String>,
    /// `seq` of the specific earlier event that caused this one, when
    /// known (finer-grained than the parent operation link).
    pub caused_by_seq: Option<u64>,
    pub duration_ms: Option<u64>,
    pub outcome: Option<Outcome>,
    pub cause: Option<Cause>,
    pub next_step: Option<NextStep>,
    /// Website account slot (1..=5) when relevant — a slot number, never
    /// an account name/email.
    pub account_slot: Option<u8>,
    pub model: Option<String>,
    pub attempt: Option<u32>,
    details: BTreeMap<String, serde_json::Value>,
}

/// Detail key as stored: the sanitized form, plus a hash suffix when
/// sanitization changed the key, so distinct keys that sanitize alike
/// (`a b` vs `a-b`) never silently overwrite each other.
impl std::fmt::Debug for BugEvent {
    // Every field in its stored (sanitized/redacted) form: Debug
    // must be exactly as safe as the file itself.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BugEvent")
            .field("section", &self.section)
            .field("site", &self.site.as_deref().map(sanitize_identifier))
            .field("kind", &self.kind)
            .field("operation", &sanitize_identifier(&self.operation))
            .field("phase", &self.phase)
            .field("correlation_id",
                &self.correlation_id.as_deref().map(safe_correlation_id))
            .field("parent_correlation_id",
                &self.parent_correlation_id.as_deref().map(safe_correlation_id))
            .field("outcome", &self.outcome)
            .field("cause", &self.cause)
            .field("model", &self.model.as_deref().map(sanitize_identifier))
            .field("details", &self.details)
            .finish()
    }
}

fn detail_key(key: &str) -> String {
    let clean = sanitize_identifier(key);
    if clean == key.trim() {
        clean
    } else {
        format!("{clean}-{}", &sha256_hex(key.as_bytes())[..8])
    }
}

impl BugEvent {
    pub fn new(section: Section, kind: EventKind, operation: impl Into<String>, phase: Phase) -> BugEvent {
        BugEvent {
            section,
            site: None,
            kind,
            operation: operation.into(),
            phase,
            correlation_id: None,
            parent_correlation_id: None,
            caused_by_seq: None,
            duration_ms: None,
            outcome: None,
            cause: None,
            next_step: None,
            account_slot: None,
            model: None,
            attempt: None,
            details: BTreeMap::new(),
        }
    }
    pub fn site(mut self, site: impl Into<String>) -> BugEvent { self.site = Some(site.into()); self }
    pub fn correlation(mut self, id: impl Into<String>) -> BugEvent { self.correlation_id = Some(id.into()); self }
    pub fn parent_correlation(mut self, id: impl Into<String>) -> BugEvent {
        self.parent_correlation_id = Some(id.into()); self
    }
    pub fn caused_by_seq(mut self, seq: u64) -> BugEvent { self.caused_by_seq = Some(seq); self }
    pub fn duration_ms(mut self, ms: u64) -> BugEvent { self.duration_ms = Some(ms); self }
    pub fn outcome(mut self, outcome: Outcome) -> BugEvent { self.outcome = Some(outcome); self }
    pub fn cause(mut self, cause: Cause) -> BugEvent { self.cause = Some(cause); self }
    pub fn next_step(mut self, step: NextStep) -> BugEvent { self.next_step = Some(step); self }
    pub fn account_slot(mut self, slot: u8) -> BugEvent { self.account_slot = Some(slot); self }
    pub fn model(mut self, model: impl Into<String>) -> BugEvent { self.model = Some(model.into()); self }
    pub fn attempt(mut self, attempt: u32) -> BugEvent { self.attempt = Some(attempt); self }

    /// Numeric/bool detail. Sensitive keys are refused (length only).
    pub fn detail_int(mut self, key: &str, value: i64) -> BugEvent {
        self.insert_detail(key, serde_json::json!(value), value.to_string().len());
        self
    }
    pub fn detail_bool(mut self, key: &str, value: bool) -> BugEvent {
        self.insert_detail(key, serde_json::json!(value), 1);
        self
    }
    /// Short factual text detail (a state name, a selector id, a count
    /// label). Redacted and capped; sensitive keys refused. Never pass
    /// prompt/reply/message text here — use [`BugEvent::detail_fingerprint`].
    pub fn detail_text(mut self, key: &str, value: &str) -> BugEvent {
        let len = value.chars().count();
        // Message-text guard: a short label ("waiting-for-reply") is a
        // fact; a sentence is user/model text whatever the key is called,
        // so >6 words is stored only as length+hash, never verbatim.
        if value.split_whitespace().count() > 6 {
            let fp = TextFingerprint::of(value);
            self.details.insert(detail_key(key), serde_json::json!({
                "redacted": true, "len": len, "sha256_16": fp.sha256_16,
                "reason": "message-text-guard",
            }));
            return self;
        }
        self.insert_detail(key, serde_json::json!(redact_text(value)), len);
        self
    }
    /// Attach prompt/reply content as length+hash only.
    pub fn detail_fingerprint(mut self, key: &str, text: &str) -> BugEvent {
        let fp = TextFingerprint::of(text);
        let safe_key = if is_sensitive_key(key) { format!("{key}_fingerprint") } else { key.to_string() };
        self.details.insert(detail_key(&safe_key), fp.to_json());
        self
    }

    fn insert_detail(&mut self, key: &str, value: serde_json::Value, refused_len: usize) {
        if is_sensitive_key(key) {
            self.details.insert(
                detail_key(key),
                serde_json::json!({"redacted": true, "len": refused_len}),
            );
        } else {
            self.details.insert(detail_key(key), value);
        }
    }

    pub fn details(&self) -> &BTreeMap<String, serde_json::Value> { &self.details }

    /// Serialize to the on-disk JSON object, applying every sanitizer.
    /// `code` duplicates the cause code (or operation) at top level so the
    /// older summary tooling in `validate.rs` keeps working unchanged.
    fn to_json(&self, seq: u64, ts_ms: u128) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert("v".into(), serde_json::json!(1));
        obj.insert("seq".into(), serde_json::json!(seq));
        obj.insert("ts_ms".into(), serde_json::json!(u64::try_from(ts_ms).unwrap_or(u64::MAX)));
        obj.insert("section".into(), serde_json::json!(sanitize_identifier(self.section.as_str())));
        if let Some(site) = &self.site {
            obj.insert("site".into(), serde_json::json!(sanitize_identifier(site)));
        }
        obj.insert("kind".into(), serde_json::json!(self.kind.as_str()));
        obj.insert("operation".into(), serde_json::json!(sanitize_identifier(&self.operation)));
        obj.insert("phase".into(), serde_json::json!(self.phase.as_str()));
        if let Some(id) = &self.correlation_id {
            obj.insert("correlation_id".into(), serde_json::json!(safe_correlation_id(id)));
        }
        if let Some(id) = &self.parent_correlation_id {
            obj.insert("parent_correlation_id".into(),
                serde_json::json!(safe_correlation_id(id)));
        }
        if let Some(seq) = self.caused_by_seq {
            obj.insert("caused_by_seq".into(), serde_json::json!(seq));
        }
        if let Some(ms) = self.duration_ms {
            obj.insert("duration_ms".into(), serde_json::json!(ms));
        }
        if let Some(outcome) = self.outcome {
            obj.insert("outcome".into(), serde_json::json!(outcome.as_str()));
        }
        let code = self.cause.as_ref().map(|c| c.code.clone())
            .unwrap_or_else(|| self.operation.clone());
        obj.insert("code".into(), serde_json::json!(sanitize_identifier(&code)));
        if let Some(cause) = &self.cause {
            let mut c = serde_json::Map::new();
            c.insert("code".into(), serde_json::json!(sanitize_identifier(&cause.code)));
            c.insert("category".into(), serde_json::json!(cause.category.as_str()));
            c.insert("retryable".into(), serde_json::json!(cause.retryable));
            // Classification provenance: a low-confidence root cause must
            // look low-confidence in the file Ali sends back.
            let classified = cause.classification();
            c.insert("confidence".into(), serde_json::json!(classified.confidence.as_str()));
            c.insert("matched_rule".into(), serde_json::json!(classified.matched_rule));
            if let Some(status) = cause.http_status {
                c.insert("http_status".into(), serde_json::json!(status));
            }
            if let Some(detail) = &cause.detail {
                c.insert("detail".into(), serde_json::json!(redact_text(detail)));
            }
            obj.insert("cause".into(), serde_json::Value::Object(c));
            // Error events always carry a next step (caller's, or derived).
            // Caller-supplied hints are redacted+capped like any free text:
            // they must not become a side channel for secrets/message text.
            let step = self.next_step.clone().unwrap_or_else(|| next_step_for_cause(cause));
            obj.insert("next_step".into(), serde_json::json!({
                "en": redact_text(&step.en)}));
        } else if let Some(step) = &self.next_step {
            obj.insert("next_step".into(), serde_json::json!({
                "en": redact_text(&step.en)}));
        }
        // Only real account slots (1..=5) are written; anything else is a
        // caller bug and must not masquerade as an account identity.
        if let Some(slot) = self.account_slot.filter(|s| (1..=5).contains(s)) {
            obj.insert("account_slot".into(), serde_json::json!(slot));
        }
        if let Some(model) = &self.model {
            obj.insert("model".into(), serde_json::json!(sanitize_identifier(model)));
        }
        if let Some(attempt) = self.attempt {
            obj.insert("attempt".into(), serde_json::json!(attempt));
        }
        if !self.details.is_empty() {
            obj.insert("details".into(), serde_json::Value::Object(
                self.details.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            ));
        }
        serde_json::Value::Object(obj)
    }
}

// ---------------------------------------------------------------------------
// Monitor: one file, shared sequence state, rotation, crash-safe append
// ---------------------------------------------------------------------------

/// Configuration for [`BugMonitor`]. Default path: `$UNIFIED_BUG_FILE`,
/// else `$UNIFIED_HOME/bugs.jsonl`, else `.unified/bugs.jsonl`.
#[derive(Debug, Clone)]
pub struct BugMonitorConfig {
    pub path: PathBuf,
    pub max_bytes: u64,
    pub max_rotated: usize,
    /// Master durability switch. When true, appends are group-committed
    /// (see `sync_interval_ms` / `sync_on_error`); when false, no
    /// `sync_data` ever runs (OS buffers only).
    pub sync_on_write: bool,
    /// Minimum milliseconds between batched `sync_data` calls for
    /// non-error events. `0` restores sync-every-append. Default
    /// 250 ms (env `UNIFIED_BUG_SYNC_MS` in [`BugMonitorConfig::default`]).
    pub sync_interval_ms: u64,
    /// Error-phase events sync immediately (waiting for a sync that
    /// started after their own write), so a crash never loses the
    /// error that explains it. Default true.
    pub sync_on_error: bool,
}
impl Default for BugMonitorConfig {
    fn default() -> Self {
        BugMonitorConfig {
            path: default_bug_path(),
            max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: DEFAULT_MAX_ROTATED,
            sync_on_write: true,
            sync_interval_ms: std::env::var("UNIFIED_BUG_SYNC_MS")
                .ok().and_then(|v| v.trim().parse().ok()).unwrap_or(250),
            sync_on_error: true,
        }
    }
}
impl BugMonitorConfig {
    pub fn with_path(path: impl Into<PathBuf>) -> BugMonitorConfig {
        BugMonitorConfig { path: path.into(), ..BugMonitorConfig::default() }
    }
}

/// Default single bug-file path under the tool data dir.
pub fn default_bug_path() -> PathBuf {
    if let Ok(p) = std::env::var("UNIFIED_BUG_FILE") {
        if !p.trim().is_empty() { return PathBuf::from(p); }
    }
    let dir = std::env::var("UNIFIED_HOME").unwrap_or_else(|_| ".unified".into());
    PathBuf::from(dir).join("bugs.jsonl")
}

struct SharedState {
    next_seq: u64,
    size_bytes: u64,
    /// A previous append may have torn the final line (partial write,
    /// failed flush/sync after bytes landed): isolate it with a
    /// newline before the next append so events never concatenate.
    torn_tail: bool,
    /// Group-commit bookkeeping: last completed sync, whether one is
    /// running (outside the lock), the highest seq it covered, and a
    /// count for tests/doctor.
    last_sync: Instant,
    sync_in_progress: bool,
    synced_through_seq: u64,
    sync_count: u64,
    config: BugMonitorConfig,
    /// Events whose append failed (disk full, path blocked, …). They
    /// cannot be recorded in the file that just failed, so they are
    /// counted here and self-recorded as a `monitor/write-failed`
    /// marker on the next successful append.
    missed_writes: u64,
    /// Highest ts_ms issued by this process (or resumed from disk):
    /// wall-clock steps backwards must not make file timestamps
    /// regress, or staleness/duration audits blame the sections.
    last_ts_ms: u64,
}

/// Process-wide registry: every handle to the same path shares one
/// sequence counter and one append lock, so sections that each construct
/// their own `BugMonitor` still write one ordered file.
struct Shared {
    state: Mutex<SharedState>,
    sync_done: Condvar,
}

fn registry() -> &'static Mutex<HashMap<PathBuf, Arc<Shared>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<Shared>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Canonical registry key for a monitor path: absolute, `.`/`..`
/// resolved lexically, symlinked parent resolved when it exists, and
/// case-folded on Windows. Without this, `bugs.jsonl`, `./bugs.jsonl`
/// and the absolute spelling were three sequence counters writing one
/// file — duplicate seqs and interleaved ordering.
fn registry_key(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path)
    };
    let mut normalized = PathBuf::new();
    for comp in abs.components() {
        use std::path::Component::*;
        match comp {
            CurDir => {}
            ParentDir => { normalized.pop(); }
            other => normalized.push(other.as_os_str()),
        }
    }
    let resolved = match (normalized.parent(), normalized.file_name()) {
        (Some(parent), Some(name)) => match std::fs::canonicalize(parent) {
            Ok(real_parent) => real_parent.join(name),
            Err(_) => normalized.clone(),
        },
        _ => normalized,
    };
    #[cfg(windows)]
    {
        return PathBuf::from(resolved.to_string_lossy().to_ascii_lowercase());
    }
    #[cfg(not(windows))]
    resolved
}

/// Clamp pathological config: `max_bytes: 0` would rotate away every
/// event, and an unbounded `max_rotated` makes rotation rename-loop
/// effectively forever. Both are config typos, not intent.
fn normalize_config(mut config: BugMonitorConfig) -> BugMonitorConfig {
    if config.path.as_os_str().is_empty() {
        config.path = default_bug_path();
    }
    if config.max_bytes == 0 { config.max_bytes = DEFAULT_MAX_BYTES; }
    // A cap below one typical event line rotates on every append and
    // churns retention away; clamp to a floor that holds a few events.
    config.max_bytes = config.max_bytes.max(256);
    config.max_rotated = config.max_rotated.min(64);
    config.sync_interval_ms = config.sync_interval_ms.min(60_000);
    config
}

fn shared_state(config: BugMonitorConfig) -> Arc<Shared> {
    let config = normalize_config(config);
    let key = registry_key(&config.path);
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = map.get(&key) {
        // Same file, later handle: merge config instead of silently
        // keeping the first handle's (a section must not disable sync
        // for everyone, nor shrink retention for everyone).
        let mut state = existing.state.lock().unwrap_or_else(|e| e.into_inner());
        // Retention merges toward keeping more history: a later
        // handle with a tiny cap / zero rotated files must not
        // silently delete every other section's record. (Sync merges
        // the other way, toward more durability, below.)
        state.config.max_bytes = state.config.max_bytes.max(config.max_bytes);
        state.config.max_rotated = state.config.max_rotated.max(config.max_rotated);
        state.config.sync_on_write |= config.sync_on_write;
        state.config.sync_interval_ms =
            state.config.sync_interval_ms.min(config.sync_interval_ms);
        state.config.sync_on_error |= config.sync_on_error;
        return existing.clone();
    }
    if let Some(parent) = config.path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            // Diagnostics are redacted, but the file still maps the
            // user's activity: private by default, not umask-default.
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let _ = std::fs::DirBuilder::new().recursive(true)
                    .mode(0o700).create(parent);
            }
            #[cfg(not(unix))]
            let _ = std::fs::create_dir_all(parent);
        }
    }
    // Resume sequence after restart: highest seq already in the file.
    // A torn final line (crash mid-append) is isolated with a newline so
    // the next event starts on its own parseable line.
    let mut next_seq = 1u64;
    let mut size_bytes = 0u64;
    let mut last_ts_ms = 0u64;
    // Bounded resume scan: only the tail is read (seq is monotonic in
    // file order, so the highest seq is at the end; a crafted
    // out-of-order file is the audit's job to flag, exactly as in
    // refresh_from_disk_locked). Reading a whole externally-grown
    // file into memory at startup was an unbounded allocation.
    if let Ok(meta) = std::fs::metadata(&config.path) {
        size_bytes = meta.len();
        if meta.len() > 0 {
            use std::io::{Read, Seek, SeekFrom};
            let tail_len = meta.len().min(256 * 1024);
            if let Ok(mut file) = std::fs::File::open(&config.path) {
                if file.seek(SeekFrom::Start(meta.len() - tail_len)).is_ok() {
                    let mut buf = Vec::with_capacity(tail_len as usize);
                    if file.read_to_end(&mut buf).is_ok() {
                        if let Ok(text) = std::str::from_utf8(&buf) {
                            for line in text.lines() {
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                                    if let Some(seq) = v.get("seq")
                                        .and_then(serde_json::Value::as_u64) {
                                        next_seq = next_seq.max(seq.saturating_add(1));
                                    }
                                    if let Some(ts) = v.get("ts_ms")
                                        .and_then(serde_json::Value::as_u64) {
                                        last_ts_ms = last_ts_ms.max(ts);
                                    }
                                }
                            }
                        }
                        if !buf.ends_with(b"\n") {
                            if let Ok(mut f) = std::fs::OpenOptions::new()
                                .append(true).open(&config.path) {
                                if f.write_all(b"\n").is_ok() {
                                    size_bytes += 1;
                                    if config.sync_on_write {
                                        let _ = f.sync_data();
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let state = Arc::new(Shared {
        state: Mutex::new(SharedState {
            next_seq, size_bytes, torn_tail: false,
            last_sync: Instant::now(), sync_in_progress: false,
            synced_through_seq: 0, sync_count: 0,
            config, missed_writes: 0, last_ts_ms,
        }),
        sync_done: Condvar::new(),
    });
    map.insert(key, state.clone());
    state
}

/// The unified bug monitor handle. Cheap to clone; all clones (and all
/// handles to the same path) share sequence state. `path` stays public
/// for the existing call sites/summary tooling.
#[derive(Clone)]
pub struct BugMonitor {
    pub path: PathBuf,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for BugMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BugMonitor").field("path", &self.path).finish()
    }
}

impl BugMonitor {
    /// Default location (see [`BugMonitorConfig`]).
    pub fn new() -> BugMonitor {
        BugMonitor::with_config(BugMonitorConfig::default())
    }
    pub fn with_path(path: impl Into<PathBuf>) -> BugMonitor {
        BugMonitor::with_config(BugMonitorConfig::with_path(path))
    }
    pub fn with_config(config: BugMonitorConfig) -> BugMonitor {
        let path = config.path.clone();
        BugMonitor { path, shared: shared_state(config) }
    }

    /// Append one event; returns its sequence number. This is the single
    /// write path every convenience method funnels through. A failed
    /// append is counted ([`BugMonitor::missed_writes`]) and, on the
    /// next successful append, self-recorded in the same file as a
    /// `monitor/write-failed` marker — the monitor never silently
    /// swallows its own misses.
    pub fn record_event(&self, event: BugEvent) -> std::io::Result<u64> {
        match self.try_record_event(&event) {
            Ok(seq) => {
                let missed = {
                    let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                    std::mem::take(&mut state.missed_writes)
                };
                if missed > 0 {
                    let marker = BugEvent::new(
                        Section::Core, EventKind::Monitor, "write-failed", Phase::Error)
                        .outcome(Outcome::Failed)
                        .cause(Cause::new("MONITOR_WRITE_FAILED"))
                        .detail_int("missed_writes", missed as i64);
                    if self.try_record_event(&marker).is_err() {
                        // Still cannot write: keep counting (marker too).
                        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                        state.missed_writes += missed + 1;
                    }
                }
                Ok(seq)
            }
            Err(e) => {
                let mut state = self.shared.state.lock().unwrap_or_else(|err| err.into_inner());
                state.missed_writes += 1;
                Err(e)
            }
        }
    }

    /// Events lost to append failures since the last successful write
    /// (they are self-recorded in-file once writing recovers).
    pub fn missed_writes(&self) -> u64 {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).missed_writes
    }

    fn try_record_event(&self, event: &BugEvent) -> std::io::Result<u64> {
        // Write under the lock (seq order == file order), sync outside
        // it (group commit): holding the lock across fsync serialized
        // every section behind one disk flush per event.
        let (seq, file, urgent) = {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            refresh_from_disk_locked(&mut state);
            let seq = state.next_seq;
            let line = format!("{}\n", event.to_json(seq, now_ms()));
            // Rotate before writing when the cap would be exceeded (a
            // single oversized line is still written rather than lost).
            if state.size_bytes > 0
                && state.size_bytes + line.len() as u64 > state.config.max_bytes {
                rotate_locked(&mut state)?;
                // Marker first in the fresh file: keeps seq monotonic
                // and explains the gap to whoever reads the file.
                let marker = BugEvent::new(
                    Section::Core, EventKind::Monitor, "rotation", Phase::Finish)
                    .outcome(Outcome::Observed)
                    .detail_int("rotated_at_seq", seq as i64)
                    .detail_int("max_bytes", state.config.max_bytes as i64);
                append_burning_seq(&mut state, &marker)?;
            }
            let (seq, file) = append_burning_seq(&mut state, event)?;
            let urgent = state.config.sync_on_write
                && ((event.phase == Phase::Error && state.config.sync_on_error)
                    || state.last_sync.elapsed().as_millis() as u64
                        >= state.config.sync_interval_ms);
            (seq, file, urgent)
        };
        if urgent {
            self.sync_through(seq, file, event.phase == Phase::Error)?;
        }
        Ok(seq)
    }

    /// Group-commit sync: ensure a `sync_data` that started after
    /// `seq` was written has completed. Concurrent callers coalesce —
    /// one syncs (without holding the append lock, so writes keep
    /// flowing), the rest wait on the condvar if their event is an
    /// error, or return immediately if it is not.
    fn sync_through(&self, seq: u64, file: std::fs::File, must_wait: bool)
        -> std::io::Result<()>
    {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if state.synced_through_seq >= seq {
                return Ok(());
            }
            if state.sync_in_progress {
                if !must_wait {
                    // A sync is already running; the next interval
                    // sync covers this event. Never queue behind fsync
                    // on the hot path.
                    return Ok(());
                }
                state = self.shared.sync_done.wait(state)
                    .unwrap_or_else(|e| e.into_inner());
                continue;
            }
            state.sync_in_progress = true;
            let target = state.next_seq.saturating_sub(1);
            drop(state);
            let result = file.sync_data();
            let mut state = self.shared.state.lock()
                .unwrap_or_else(|e| e.into_inner());
            state.sync_in_progress = false;
            state.last_sync = Instant::now();
            state.sync_count += 1;
            if result.is_ok() {
                state.synced_through_seq = state.synced_through_seq.max(target);
            }
            self.shared.sync_done.notify_all();
            return result;
        }
    }

    /// Durability barrier: sync everything written so far (shutdown,
    /// before handing the file to someone). No-op when sync is off.
    pub fn flush(&self) -> std::io::Result<()> {
        let (seq, path, enabled) = {
            let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            (state.next_seq.saturating_sub(1), state.config.path.clone(),
             state.config.sync_on_write)
        };
        if !enabled || seq == 0 {
            return Ok(());
        }
        let file = std::fs::OpenOptions::new().append(true).open(path)?;
        self.sync_through(seq, file, true)
    }

    /// Completed group-commit syncs (tests/doctor: proves coalescing).
    pub fn sync_count(&self) -> u64 {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).sync_count
    }

    /// Best-effort variant for call sites that must never fail on logging:
    /// returns the seq, or 0 if the write failed (the failure itself is
    /// not recursively recorded).
    pub fn record_event_lossy(&self, event: BugEvent) -> u64 {
        self.record_event(event).unwrap_or(0)
    }

    /// Begin an operation: writes `phase=start` immediately and returns a
    /// guard whose `finish`/`error` (or drop) writes the paired event with
    /// the same correlation id and measured `duration_ms`.
    pub fn begin(&self, section: Section, site: Option<&str>, kind: EventKind, operation: &str)
        -> OperationGuard
    {
        self.begin_inner(section, site, kind, operation, None)
    }

    /// Begin a child operation caused by `parent_correlation_id` (the
    /// causality chain the audit walks to find the root cause).
    pub fn begin_child(&self, section: Section, site: Option<&str>, kind: EventKind,
                       operation: &str, parent_correlation_id: &str) -> OperationGuard {
        self.begin_inner(section, site, kind, operation,
            Some(parent_correlation_id.to_string()))
    }

    fn begin_inner(&self, section: Section, site: Option<&str>, kind: EventKind,
                   operation: &str, parent: Option<String>) -> OperationGuard {
        let correlation_id = new_correlation_id();
        let mut event = BugEvent::new(section.clone(), kind, operation, Phase::Start)
            .correlation(correlation_id.clone());
        if let Some(site) = site { event = event.site(site); }
        if let Some(parent_id) = &parent { event = event.parent_correlation(parent_id.clone()); }
        let _ = self.record_event(event);
        OperationGuard {
            monitor: self.clone(),
            section,
            site: site.map(str::to_string),
            kind,
            operation: operation.to_string(),
            correlation_id,
            parent_correlation_id: parent,
            started: Instant::now(),
            account_slot: None,
            model: None,
            attempt: None,
            done: false,
        }
    }

    /// Begin a streamed reply: writes `stream-open` (phase=start) now
    /// and returns a [`StreamGuard`] for first-chunk/progress/stall and
    /// the exactly-one terminal `stream-end`. Dropping the guard with
    /// no terminal call self-records `STREAM_MISSING_TERMINAL`.
    pub fn begin_stream(&self, section: Section, site: Option<&str>, operation: &str)
        -> StreamGuard
    {
        self.begin_stream_inner(section, site, operation, None)
    }

    /// Begin a stream caused by a parent operation (e.g. the gateway
    /// request), so causality audits attribute the fault to its root.
    pub fn begin_stream_child(&self, section: Section, site: Option<&str>,
                              operation: &str, parent_correlation_id: &str)
        -> StreamGuard
    {
        self.begin_stream_inner(section, site, operation,
            Some(parent_correlation_id.to_string()))
    }

    fn begin_stream_inner(&self, section: Section, site: Option<&str>,
                          operation: &str, parent: Option<String>) -> StreamGuard {
        let correlation_id = new_correlation_id();
        let mut event = BugEvent::new(
            section.clone(), EventKind::StreamOpen, operation, Phase::Start)
            .correlation(correlation_id.clone())
            .outcome(Outcome::Observed);
        if let Some(site) = site { event = event.site(site); }
        if let Some(parent_id) = &parent {
            event = event.parent_correlation(parent_id.clone());
        }
        let _ = self.record_event(event);
        StreamGuard {
            monitor: self.clone(),
            section,
            site: site.map(str::to_string),
            operation: operation.to_string(),
            correlation_id,
            parent_correlation_id: parent,
            started: Instant::now(),
            first_chunk_ms: None,
            chunks: 0,
            bytes_total: 0,
            stalls: 0,
            account_slot: None,
            model: None,
            attempt: None,
            done: false,
        }
    }

    /// Liveness proof for one section. Sections should heartbeat on a
    /// timer; the audit then distinguishes "quiet because idle" from
    /// "silent because dead/blind" (no heartbeat, or heartbeat stale).
    pub fn heartbeat(&self, section: Section) -> u64 {
        self.record_event_lossy(
            BugEvent::new(section, EventKind::Heartbeat, "heartbeat", Phase::Finish)
                .outcome(Outcome::Observed))
    }

    /// Full missed-event audit of the live file (see [`audit_events`]).
    pub fn audit(&self, stale_after_ms: u64) -> MonitorAudit {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        audit_events(&text, Some(now_ms() as u64), stale_after_ms)
    }

    /// Self-check loop: heartbeat, audit what the file actually contains
    /// vs what should be there, and — if the monitor itself missed or
    /// mislabelled anything (seq gaps, orphan closes, stale open
    /// operations, taxonomy violations, low-confidence root causes) —
    /// record that as a `monitor/self-check` error in the same file, so
    /// the blind spot is itself visible in the file Ali sends back.
    /// Returns the audit taken before the self-check marker.
    pub fn self_check(&self, section: Section, stale_after_ms: u64) -> MonitorAudit {
        self.heartbeat(section);
        let audit = self.audit(stale_after_ms);
        if !audit.healthy {
            self.record_blind_spot(&audit, "MONITOR_BLIND_SPOT", &[]);
        }
        audit
    }

    /// Self-check against caller-known ground truth: heartbeat, audit,
    /// and compare `expected` events (things that really happened)
    /// against the file. Any missing/under-counted expected event — or
    /// any audit blind spot — is self-recorded in the same file as a
    /// `monitor/self-check` error naming the first missing event.
    /// Returns the audit (taken before the marker) and the missing list.
    pub fn self_check_expected(&self, section: Section, stale_after_ms: u64,
                               expected: &[ExpectedEvent])
        -> (MonitorAudit, Vec<ExpectedEvent>)
    {
        self.heartbeat(section);
        let audit = self.audit(stale_after_ms);
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let missing = audit_expected(&text, expected);
        if !missing.is_empty() {
            self.record_blind_spot(&audit, "MONITOR_MISSING_EXPECTED_EVENT", &missing);
        } else if !audit.healthy {
            self.record_blind_spot(&audit, "MONITOR_BLIND_SPOT", &[]);
        }
        (audit, missing)
    }

    /// Write the self-miss marker with every problem class counted, so
    /// the file Ali sends back shows exactly what the monitor missed.
    fn record_blind_spot(&self, audit: &MonitorAudit, code: &str,
                         missing: &[ExpectedEvent]) {
        let s = &audit.summary;
        let mut event = BugEvent::new(Section::Core, EventKind::Monitor, "self-check", Phase::Error)
            .outcome(Outcome::Failed)
            .cause(Cause::new(code))
            .detail_int("seq_gaps", s.seq_gap_count as i64)
            .detail_int("duplicate_seqs", s.duplicate_seqs.len() as i64)
            .detail_int("orphan_closes", s.orphan_closes.len() as i64)
            .detail_int("duplicate_starts", s.duplicate_starts.len() as i64)
            .detail_int("duplicate_closes", s.duplicate_closes.len() as i64)
            .detail_int("mismatched_closes", s.mismatched_closes.len() as i64)
            .detail_int("missing_duration_closes", s.missing_duration_closes.len() as i64)
            .detail_int("duration_mismatch_closes", s.duration_mismatch_closes.len() as i64)
            .detail_int("orphan_parents", s.orphan_parents.len() as i64)
            .detail_int("dangling_caused_by", s.dangling_caused_by.len() as i64)
            .detail_int("malformed_lines", s.malformed_lines as i64)
            .detail_int("out_of_order_events", s.out_of_order_events as i64)
            .detail_int("ts_regressions", s.ts_regressions as i64)
            .detail_int("stale_open", audit.stale_open_operations.len() as i64)
            .detail_int("streams_missing_terminal",
                audit.streams_missing_terminal.len() as i64)
            .detail_int("duplicate_stream_terminals",
                s.duplicate_stream_terminals.len() as i64)
            .detail_int("streams_missing_open",
                s.streams_missing_open.len() as i64)
            .detail_int("stale_heartbeat_sections",
                audit.stale_heartbeat_sections.len() as i64)
            .detail_int("sections_missing", s.sections_missing.len() as i64)
            .detail_int("taxonomy_violations",
                s.taxonomy_violations.values().sum::<usize>() as i64)
            .detail_int("low_confidence_causes",
                s.low_confidence_causes.values().sum::<usize>() as i64)
            .detail_int("events_after_terminal",
                s.events_after_terminal.len() as i64)
            .detail_int("parent_cycles", s.parent_cycles.len() as i64)
            .detail_int("missing_expected", missing.len() as i64)
            .detail_int("progress_without_start",
                s.progress_without_start.len() as i64)
            .detail_int("parent_conflicts", s.parent_conflicts.len() as i64)
            .detail_int("outcome_inconsistencies",
                s.outcome_inconsistencies as i64)
            .detail_int("uncorrelated_lifecycle_events",
                s.uncorrelated_lifecycle_events as i64)
            .detail_int("unknown_phase_events",
                s.unknown_phase_events as i64)
            .detail_int("future_events", audit.future_events as i64);
        if let Some(first) = missing.first() {
            // Identifiers only (sanitized on write), never message text.
            event = event
                .detail_text("missing_section", &first.section)
                .detail_text("missing_kind", &first.kind)
                .detail_text("missing_operation", &first.operation);
        }
        let _ = self.record_event(event);
    }

    /// One point event (no start/finish pair), e.g. an observed busy state
    /// or a provider failure inside the gateway loop.
    pub fn point(&self, section: Section, site: Option<&str>, kind: EventKind,
                 operation: &str, outcome: Outcome, cause: Option<Cause>) -> u64 {
        let phase = if cause.is_some() || matches!(outcome,
            Outcome::Failed | Outcome::Refused | Outcome::Timeout
            | Outcome::Abandoned) {
            Phase::Error
        } else {
            Phase::Finish
        };
        let mut event = BugEvent::new(section, kind, operation, phase).outcome(outcome);
        if let Some(site) = site { event = event.site(site); }
        match cause {
            Some(cause) => event = event.cause(cause),
            // Abandoned without a caller cause still has a known
            // cause; do not leave it low-confidence by omission.
            None if outcome == Outcome::Abandoned => {
                event = event.cause(Cause::new("OPERATION_ABANDONED"));
            }
            None => {}
        }
        self.record_event_lossy(event)
    }

    /// Simplest per-event call for other crates: one point event with an
    /// optional stable cause code (category/confidence/retryable and the
    /// English next step is derived automatically). Equivalent to
    /// [`BugMonitor::point`] with `Cause::new(code)`.
    pub fn event(&self, section: Section, site: Option<&str>, kind: EventKind,
                 operation: &str, outcome: Outcome, cause_code: Option<&str>) -> u64 {
        self.point(section, site, kind, operation, outcome,
                   cause_code.map(Cause::new))
    }

    /// Legacy API (existing gateway/MCP call sites): one error event.
    /// `detail` is redacted — secrets in error strings never reach disk.
    pub fn record(&self, section: &str, code: &str, detail: &str) {
        let event = BugEvent::new(Section::parse(section), EventKind::Error, code, Phase::Error)
            .outcome(Outcome::Failed)
            .cause(Cause::new(code).with_detail(detail));
        let _ = self.record_event(event);
    }

    /// Number of lines currently in the live file (legacy API).
    pub fn count(&self) -> usize {
        std::fs::read_to_string(&self.path).map(|t| t.lines().count()).unwrap_or(0)
    }

    /// Filtered summary of the live file (see [`summarize_events`]).
    pub fn summary(&self, filter: &SummaryFilter) -> MonitorSummary {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        summarize_events(&text, filter)
    }
    /// Summary restricted to one section (e.g. `"website"`).
    pub fn summary_for_section(&self, section: &str) -> MonitorSummary {
        self.summary(&SummaryFilter { section: Some(section.to_string()), ..Default::default() })
    }
}

impl Default for BugMonitor {
    fn default() -> Self { BugMonitor::new() }
}

/// Process-wide shared monitor at the default path — the handle sections
/// should use so there is exactly one file and one sequence.
pub fn global() -> BugMonitor {
    static GLOBAL: OnceLock<BugMonitor> = OnceLock::new();
    GLOBAL.get_or_init(BugMonitor::new).clone()
}

fn new_correlation_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    format!("c{}-{}-{}", std::process::id(), now_ms(), n)
}

/// Append one event, always advancing `next_seq` once the append was
/// attempted. If bytes may have landed but flush/sync then failed, the
/// old code reused the seq for the next event — a duplicate seq in the
/// file, and the "failed" event actually present. Burning the seq
/// leaves an honest gap the audit + write-failed marker explain.
fn append_burning_seq(state: &mut SharedState, event: &BugEvent)
    -> std::io::Result<(u64, std::fs::File)>
{
    let seq = state.next_seq;
    let ts = (now_ms() as u64).max(state.last_ts_ms);
    state.last_ts_ms = ts;
    let line = format!("{}\n", event.to_json(seq, ts as u128));
    let result = append_locked(state, &line);
    state.next_seq = state.next_seq.saturating_add(1);
    result.map(|file| (seq, file))
}

/// Write one line (no sync — group commit decides that outside the
/// lock) and return the handle, so a later sync flushes the exact
/// inode written even if rotation moved the path meanwhile.
/// Sync the parent directory so a newly created / renamed monitor
/// file's directory entry itself survives a crash (`sync_data` on
/// the file does not guarantee the entry). Unix-only; elsewhere the
/// file sync is the available barrier.
fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if let Ok(dir) = std::fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn append_locked(state: &mut SharedState, line: &str)
    -> std::io::Result<std::fs::File> {
    let existed = state.config.path.exists();
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&state.config.path)?;
    if !existed && state.config.sync_on_write {
        sync_parent_dir(&state.config.path);
    }
    if state.torn_tail {
        // Isolate a possibly torn previous line before writing ours.
        file.write_all(b"\n")?;
        state.size_bytes += 1;
        state.torn_tail = false;
    }
    // One write of the complete line: readers never see half an event
    // from this process, and a crash can tear at most this last line.
    let result = file.write_all(line.as_bytes()).and_then(|()| file.flush());
    match result {
        Ok(()) => {
            state.size_bytes += line.len() as u64;
            Ok(file)
        }
        Err(e) => {
            // Bytes may have landed wholly or partly: resync size from
            // disk and isolate the tail on the next append.
            state.torn_tail = true;
            if let Ok(meta) = std::fs::metadata(&state.config.path) {
                state.size_bytes = meta.len();
            }
            Err(e)
        }
    }
}

/// Reconcile in-memory state with the file when its size changed under
/// us — another process appended, an external rotation/truncation
/// happened, or the file was replaced. Without this, a second process
/// (gateway + console) reused seqs this process had already issued and
/// rotation decisions used a stale size. This narrows, but cannot
/// fully close, the cross-process race (no inter-process lock); the
/// audit still reports any duplicate seq that slips through.
fn refresh_from_disk_locked(state: &mut SharedState) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(meta) = std::fs::metadata(&state.config.path) else {
        if state.size_bytes > 0 {
            // File vanished (external rotation/deletion): seq keeps
            // climbing in memory, size restarts.
            state.size_bytes = 0;
            state.torn_tail = false;
        }
        return;
    };
    if meta.len() == state.size_bytes {
        return;
    }
    state.size_bytes = meta.len();
    if meta.len() == 0 {
        state.torn_tail = false;
        return;
    }
    // Read the tail and adopt the highest seq actually on disk.
    let tail_len = meta.len().min(256 * 1024);
    if let Ok(mut file) = std::fs::File::open(&state.config.path) {
        if file.seek(SeekFrom::Start(meta.len() - tail_len)).is_ok() {
            let mut buf = Vec::with_capacity(tail_len as usize);
            if file.read_to_end(&mut buf).is_ok() {
                state.torn_tail = !buf.ends_with(b"\n");
                if let Ok(text) = std::str::from_utf8(&buf) {
                    for line in text.lines() {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                            if let Some(seq) = v.get("seq")
                                .and_then(serde_json::Value::as_u64) {
                                state.next_seq =
                                    state.next_seq.max(seq.saturating_add(1));
                            }
                            if let Some(ts) = v.get("ts_ms")
                                .and_then(serde_json::Value::as_u64) {
                                state.last_ts_ms = state.last_ts_ms.max(ts);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn rotate_locked(state: &mut SharedState) -> std::io::Result<()> {
    let path = state.config.path.clone();
    let max_rotated = state.config.max_rotated;
    if max_rotated == 0 {
        let _ = std::fs::remove_file(&path);
        state.size_bytes = 0;
        state.torn_tail = false;
        return Ok(());
    }
    let rotated = |i: usize| -> PathBuf {
        let mut s = path.clone().into_os_string();
        s.push(format!(".{i}"));
        PathBuf::from(s)
    };
    let _ = std::fs::remove_file(rotated(max_rotated));
    for i in (1..max_rotated).rev() {
        let _ = std::fs::rename(rotated(i), rotated(i + 1));
    }
    match std::fs::rename(&path, rotated(1)) {
        Ok(()) => {}
        Err(first) => {
            // A blocked `.1` (e.g. a directory squatting there) must
            // not kill every future append: rotate to a seq-stamped
            // sibling instead, and only fail if that fails too.
            let mut fallback = path.clone().into_os_string();
            fallback.push(format!(".1.{}", state.next_seq));
            std::fs::rename(&path, PathBuf::from(fallback)).map_err(|_| first)?;
        }
    }
    state.size_bytes = 0;
    state.torn_tail = false;
    if state.config.sync_on_write {
        sync_parent_dir(&path);
    }
    Ok(())
}

/// Guard for one in-flight operation; see [`BugMonitor::begin`].
pub struct OperationGuard {
    monitor: BugMonitor,
    section: Section,
    site: Option<String>,
    kind: EventKind,
    operation: String,
    correlation_id: String,
    parent_correlation_id: Option<String>,
    started: Instant,
    account_slot: Option<u8>,
    model: Option<String>,
    attempt: Option<u32>,
    done: bool,
}

impl OperationGuard {
    pub fn correlation_id(&self) -> &str { &self.correlation_id }
    pub fn parent_correlation_id(&self) -> Option<&str> {
        self.parent_correlation_id.as_deref()
    }
    /// Begin a child operation caused by this one (same monitor/file).
    pub fn child(&self, section: Section, site: Option<&str>, kind: EventKind,
                 operation: &str) -> OperationGuard {
        self.monitor.begin_child(section, site, kind, operation, &self.correlation_id)
    }
    pub fn account_slot(mut self, slot: u8) -> OperationGuard { self.account_slot = Some(slot); self }
    pub fn model(mut self, model: impl Into<String>) -> OperationGuard { self.model = Some(model.into()); self }
    pub fn attempt(mut self, attempt: u32) -> OperationGuard { self.attempt = Some(attempt); self }

    fn base_event(&self, phase: Phase) -> BugEvent {
        let mut event = BugEvent::new(self.section.clone(), self.kind, self.operation.clone(), phase)
            .correlation(self.correlation_id.clone())
            .duration_ms(self.started.elapsed().as_millis() as u64);
        if let Some(parent) = &self.parent_correlation_id {
            event = event.parent_correlation(parent.clone());
        }
        if let Some(site) = &self.site { event = event.site(site.clone()); }
        if let Some(slot) = self.account_slot { event = event.account_slot(slot); }
        if let Some(model) = &self.model { event = event.model(model.clone()); }
        if let Some(attempt) = self.attempt { event = event.attempt(attempt); }
        event
    }

    /// Finish successfully (or with a non-error outcome like `Busy`).
    /// A failure outcome is written as the error terminal it is, so
    /// the summary error count cannot miss it. Returns the seq.
    pub fn finish(mut self, outcome: Outcome) -> u64 {
        self.done = true;
        let phase = if matches!(outcome, Outcome::Failed | Outcome::Refused
            | Outcome::Timeout | Outcome::Abandoned) {
            Phase::Error
        } else {
            Phase::Finish
        };
        self.monitor.record_event_lossy(self.base_event(phase).outcome(outcome))
    }
    /// Finish with extra structured details built by the caller.
    pub fn finish_with(mut self, outcome: Outcome, extra: impl FnOnce(BugEvent) -> BugEvent) -> u64 {
        self.done = true;
        let phase = if matches!(outcome, Outcome::Failed | Outcome::Refused
            | Outcome::Timeout | Outcome::Abandoned) {
            Phase::Error
        } else {
            Phase::Finish
        };
        self.monitor.record_event_lossy(extra(self.base_event(phase).outcome(outcome)))
    }
    /// Fail with a structured cause; an English next-step hint is added
    /// automatically unless the caller sets one via `error_with`.
    pub fn error(mut self, cause: Cause) -> u64 {
        self.done = true;
        let outcome = match cause.category {
            CauseCategory::Timeout => Outcome::Timeout,
            CauseCategory::SiteRefused | CauseCategory::Mapping
            | CauseCategory::RateLimited | CauseCategory::Auth
            | CauseCategory::Verification => Outcome::Refused,
            CauseCategory::Cancelled => Outcome::Abandoned,
            CauseCategory::Busy => Outcome::Busy,
            _ => Outcome::Failed,
        };
        self.monitor.record_event_lossy(
            self.base_event(Phase::Error).outcome(outcome).cause(cause))
    }
    /// Fail with just a stable cause code (see [`OperationGuard::error`]).
    pub fn error_code(self, code: &str) -> u64 {
        self.error(Cause::new(code))
    }
    pub fn error_with(mut self, cause: Cause, extra: impl FnOnce(BugEvent) -> BugEvent) -> u64 {
        self.done = true;
        let outcome = match cause.category {
            CauseCategory::Timeout => Outcome::Timeout,
            CauseCategory::SiteRefused | CauseCategory::Mapping
            | CauseCategory::RateLimited | CauseCategory::Auth
            | CauseCategory::Verification => Outcome::Refused,
            CauseCategory::Cancelled => Outcome::Abandoned,
            CauseCategory::Busy => Outcome::Busy,
            _ => Outcome::Failed,
        };
        self.monitor.record_event_lossy(
            extra(self.base_event(Phase::Error).outcome(outcome).cause(cause)))
    }
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        if !self.done {
            // Started but never finished: that itself is the bug signal
            // (hang, early return, panic path). Record it, never panic.
            let event = self.base_event(Phase::Error)
                .outcome(Outcome::Abandoned)
                .cause(Cause::new("OPERATION_ABANDONED"));
            let _ = self.monitor.record_event(event);
        }
    }
}


/// Guard for one streamed reply; see [`BugMonitor::begin_stream`].
///
/// Lifecycle contract: `stream-open` (written by `begin_stream`) →
/// [`StreamGuard::first_chunk`] → throttled [`StreamGuard::chunk`] /
/// [`StreamGuard::progress`] snapshots → optional stall observations →
/// exactly one terminal [`StreamGuard::finish`] / [`StreamGuard::fail`]
/// (`stream-end`). Only chunk/byte counts and timings are recorded —
/// chunk text never reaches the monitor. Dropping the guard without a
/// terminal call writes `stream-end` phase=error with cause
/// `STREAM_MISSING_TERMINAL`: the missing terminal is self-recorded at
/// the source instead of leaving a silent open stream.
pub struct StreamGuard {
    monitor: BugMonitor,
    section: Section,
    site: Option<String>,
    operation: String,
    correlation_id: String,
    parent_correlation_id: Option<String>,
    started: Instant,
    first_chunk_ms: Option<u64>,
    chunks: u64,
    bytes_total: u64,
    stalls: u64,
    account_slot: Option<u8>,
    model: Option<String>,
    attempt: Option<u32>,
    done: bool,
}

impl StreamGuard {
    pub fn correlation_id(&self) -> &str { &self.correlation_id }
    pub fn parent_correlation_id(&self) -> Option<&str> {
        self.parent_correlation_id.as_deref()
    }
    pub fn chunks(&self) -> u64 { self.chunks }
    pub fn bytes_total(&self) -> u64 { self.bytes_total }
    /// Time-to-first-chunk once the first chunk was recorded.
    pub fn first_chunk_ms(&self) -> Option<u64> { self.first_chunk_ms }
    pub fn account_slot(mut self, slot: u8) -> StreamGuard {
        self.account_slot = Some(slot); self
    }
    pub fn model(mut self, model: impl Into<String>) -> StreamGuard {
        self.model = Some(model.into()); self
    }
    pub fn attempt(mut self, attempt: u32) -> StreamGuard {
        self.attempt = Some(attempt); self
    }

    fn base_event(&self, kind: EventKind, phase: Phase) -> BugEvent {
        let mut event = BugEvent::new(
            self.section.clone(), kind, self.operation.clone(), phase)
            .correlation(self.correlation_id.clone())
            .duration_ms(self.started.elapsed().as_millis() as u64);
        if let Some(parent) = &self.parent_correlation_id {
            event = event.parent_correlation(parent.clone());
        }
        if let Some(site) = &self.site { event = event.site(site.clone()); }
        if let Some(slot) = self.account_slot { event = event.account_slot(slot); }
        if let Some(model) = &self.model { event = event.model(model.clone()); }
        if let Some(attempt) = self.attempt { event = event.attempt(attempt); }
        event
    }

    fn totals(&self, event: BugEvent) -> BugEvent {
        let mut event = event
            .detail_int("chunks", self.chunks as i64)
            .detail_int("bytes_total", self.bytes_total as i64)
            .detail_int("stalls", self.stalls as i64);
        if let Some(ttft) = self.first_chunk_ms {
            event = event.detail_int("ttft_ms", ttft as i64);
        }
        event
    }

    /// Record the first content chunk (byte count only). Emits
    /// `stream-first-chunk` phase=progress with `ttft_ms`. A second
    /// call is treated as an ordinary chunk snapshot, never a second
    /// first-chunk event.
    pub fn first_chunk(&mut self, chunk_bytes: usize) -> u64 {
        if self.first_chunk_ms.is_some() {
            return self.chunk(chunk_bytes);
        }
        self.chunks += 1;
        self.bytes_total += chunk_bytes as u64;
        let ttft = self.started.elapsed().as_millis() as u64;
        self.first_chunk_ms = Some(ttft);
        let event = self.totals(
            self.base_event(EventKind::StreamFirstChunk, Phase::Progress)
                .outcome(Outcome::Observed))
            .detail_int("chunk_bytes", chunk_bytes as i64);
        self.monitor.record_event_lossy(event)
    }

    /// Accumulate one chunk without emitting (throttling: accumulate
    /// per token/chunk, emit [`StreamGuard::progress`] on a cadence).
    pub fn record_chunk(&mut self, chunk_bytes: usize) {
        if self.first_chunk_ms.is_none() {
            self.first_chunk_ms =
                Some(self.started.elapsed().as_millis() as u64);
        }
        self.chunks += 1;
        self.bytes_total += chunk_bytes as u64;
    }

    /// Record one chunk and emit a `stream-chunk` progress snapshot.
    /// Callers should throttle (e.g. every 16 chunks or 250 ms): the
    /// monitor records exactly what it is told, it does not sample.
    pub fn chunk(&mut self, chunk_bytes: usize) -> u64 {
        self.record_chunk(chunk_bytes);
        let event = self.totals(
            self.base_event(EventKind::StreamChunk, Phase::Progress)
                .outcome(Outcome::Observed))
            .detail_int("chunk_bytes", chunk_bytes as i64);
        self.monitor.record_event_lossy(event)
    }

    /// Emit a `stream-chunk` progress snapshot of the accumulated
    /// totals without adding a chunk.
    pub fn progress(&mut self) -> u64 {
        let event = self.totals(
            self.base_event(EventKind::StreamChunk, Phase::Progress)
                .outcome(Outcome::Observed));
        self.monitor.record_event_lossy(event)
    }

    /// Observe a stall (not yet terminal): `stream-stall`
    /// phase=progress, outcome=observed, cause naming the stall fault
    /// with its English next step. If the stall kills the stream, follow
    /// with `fail(same fault)` for the terminal event.
    pub fn stall(&mut self, fault: StreamFault, buffered_bytes: Option<u64>,
                 stall_ms: u64) -> u64 {
        self.stalls += 1;
        let mut event = self.totals(
            self.base_event(EventKind::StreamStall, Phase::Progress)
                .outcome(Outcome::Observed)
                .cause(Cause::stream_fault(fault)))
            .detail_int("stall_ms", stall_ms as i64)
            .detail_text("stream_fault", fault.code());
        if let Some(buffered) = buffered_bytes {
            event = event.detail_int("buffered_bytes", buffered as i64);
        }
        self.monitor.record_event_lossy(event)
    }

    /// Downstream backpressure stall observation (buffer full).
    pub fn backpressure_stall(&mut self, buffered_bytes: u64, stall_ms: u64) -> u64 {
        self.stall(StreamFault::BackpressureStall, Some(buffered_bytes), stall_ms)
    }

    /// Upstream-silence stall observation (no chunk for `stall_ms`).
    pub fn upstream_stall(&mut self, stall_ms: u64) -> u64 {
        self.stall(StreamFault::StreamStall, None, stall_ms)
    }

    /// Clean terminal: `stream-end` phase=finish, outcome=ok, with
    /// cumulative chunks/bytes/ttft/stalls. Returns the event seq.
    pub fn finish(mut self) -> u64 {
        self.done = true;
        let event = self.totals(
            self.base_event(EventKind::StreamEnd, Phase::Finish)
                .outcome(Outcome::Ok));
        self.monitor.record_event_lossy(event)
    }

    /// Fault terminal: `stream-end` phase=error with the exact
    /// [`StreamFault`] cause, outcome, and English next step.
    pub fn fail(self, fault: StreamFault) -> u64 {
        self.fail_cause(Cause::stream_fault(fault))
    }

    /// Fault terminal by cause code; recognised stream-fault aliases
    /// are canonicalised, other codes keep their own classification.
    pub fn fail_code(self, code: &str) -> u64 {
        self.fail_cause(Cause::new(code))
    }

    /// Fault terminal with a structured cause (e.g. upstream
    /// mid-stream error carrying its HTTP status as evidence).
    pub fn fail_cause(mut self, cause: Cause) -> u64 {
        self.done = true;
        let fault = StreamFault::from_code(&cause.code);
        let outcome = match fault {
            Some(f) => f.outcome(),
            None => match cause.category {
                CauseCategory::Timeout => Outcome::Timeout,
                CauseCategory::Cancelled => Outcome::Abandoned,
                CauseCategory::Busy => Outcome::Busy,
                CauseCategory::SiteRefused | CauseCategory::Mapping
                | CauseCategory::RateLimited | CauseCategory::Auth
                | CauseCategory::Verification => Outcome::Refused,
                _ => Outcome::Failed,
            },
        };
        let mut event = self.totals(
            self.base_event(EventKind::StreamEnd, Phase::Error)
                .outcome(outcome)
                .cause(cause));
        if let Some(f) = fault {
            event = event.detail_text("stream_fault", f.code());
        }
        self.monitor.record_event_lossy(event)
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        if !self.done {
            // No terminal call: that itself is the wiring bug. Record
            // the missing terminal in the same file, never panic.
            let event = self.totals(
                self.base_event(EventKind::StreamEnd, Phase::Error)
                    .outcome(StreamFault::MissingTerminal.outcome())
                    .cause(Cause::stream_fault(StreamFault::MissingTerminal)))
                .detail_text("stream_fault", StreamFault::MissingTerminal.code());
            let _ = self.monitor.record_event(event);
        }
    }
}

// ---------------------------------------------------------------------------
// Summary view (per-section / filtered)
// ---------------------------------------------------------------------------

/// Filter for [`summarize_events`] / [`BugMonitor::summary`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SummaryFilter {
    pub section: Option<String>,
    pub site: Option<String>,
    pub kind: Option<String>,
    pub only_errors: bool,
    pub since_seq: Option<u64>,
}
impl SummaryFilter {
    fn matches(&self, v: &serde_json::Value) -> bool {
        let field = |k: &str| v.get(k).and_then(serde_json::Value::as_str).unwrap_or("");
        // Stored values are sanitized (and section/kind are lowercase
        // vocabulary): normalize the filter the same way, or a caller
        // filtering on the name they passed in matches nothing.
        if let Some(s) = &self.section {
            if field("section") != sanitize_identifier(&s.trim().to_ascii_lowercase()) { return false; }
        }
        if let Some(s) = &self.site {
            if field("site") != sanitize_identifier(s) { return false; }
        }
        if let Some(k) = &self.kind {
            if field("kind") != sanitize_identifier(&k.trim().to_ascii_lowercase()) { return false; }
        }
        if self.only_errors {
            // Same error definition as the summary itself: error
            // phase, or a finish terminal carrying a failure outcome
            // plus a cause (wave 16: the filter hid those errors).
            let finish_failure = field("phase") == "finish"
                && matches!(field("outcome"),
                    "failed" | "refused" | "timeout" | "abandoned")
                && v.get("cause").map(|c| c.is_object()).unwrap_or(false);
            if field("phase") != "error" && !finish_failure { return false; }
        }
        if let Some(since) = self.since_seq {
            if v.get("seq").and_then(serde_json::Value::as_u64).unwrap_or(0) < since { return false; }
        }
        true
    }
}

/// One still-open operation (start with no finish/error yet).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenOperation {
    pub correlation_id: String,
    pub section: String,
    pub kind: String,
    pub operation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_correlation_id: Option<String>,
    pub started_seq: u64,
    pub started_ts_ms: u64,
    /// Newest event timestamp seen for this correlation (progress
    /// counts): staleness is judged from last activity, so a long but
    /// actively-progressing operation/stream is not called hung.
    #[serde(default)]
    pub last_activity_ts_ms: u64,
    /// Age relative to the newest event in the slice (or audit `now`),
    /// measured from `started_ts_ms`.
    pub age_ms: u64,
    /// Milliseconds since last activity at the audit anchor.
    #[serde(default)]
    pub idle_ms: u64,
}

/// Aggregated view of (a filtered slice of) the one bug file, including
/// the missed-event self-checks: seq gaps/duplicates, orphan closes,
/// taxonomy violations, sections that never reported, stale heartbeats,
/// and root causes resolved through causality chains.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonitorSummary {
    pub total_events: usize,
    pub malformed_lines: usize,
    pub errors: usize,
    pub by_section: BTreeMap<String, usize>,
    pub by_site: BTreeMap<String, usize>,
    pub by_kind: BTreeMap<String, usize>,
    pub by_phase: BTreeMap<String, usize>,
    pub by_outcome: BTreeMap<String, usize>,
    pub by_code: BTreeMap<String, usize>,
    /// Error counts by root-cause category.
    #[serde(default)]
    pub by_category: BTreeMap<String, usize>,
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    pub first_ts_ms: Option<u64>,
    pub last_ts_ms: Option<u64>,
    /// Correlation ids with a start but no finish/error yet (in flight
    /// or hung) — the first thing to look at when something "just stops".
    pub open_operations: Vec<String>,
    #[serde(default)]
    pub open_operation_details: Vec<OpenOperation>,
    /// Slowest finished operation per `section/kind`, in ms.
    pub max_duration_ms: BTreeMap<String, u64>,
    /// Most recent error event, structured fields only: `details`,
    /// cause detail and next-step text are never copied, so a
    /// hand-edited/legacy file cannot leak secrets or message text
    /// through the summary view.
    pub last_error: Option<serde_json::Value>,
    /// Missing seq ranges `[from, to]` inclusive — events the monitor
    /// lost (crash, rotation boundary, another writer) or never wrote.
    /// Rotation markers explain a jump only if the rotated file is kept;
    /// a gap is always reported, never silently forgiven.
    #[serde(default)]
    pub seq_gaps: Vec<[u64; 2]>,
    #[serde(default)]
    pub seq_gap_count: u64,
    #[serde(default)]
    pub duplicate_seqs: Vec<u64>,
    /// Events whose seq went backwards in file order.
    #[serde(default)]
    pub out_of_order_events: usize,
    /// Events whose timestamp went backwards vs the previous event.
    #[serde(default)]
    pub ts_regressions: usize,
    /// finish/error correlation ids with no *prior* start (lost start,
    /// or a close that arrived before its start — order-aware).
    #[serde(default)]
    pub orphan_closes: Vec<String>,
    /// Correlation ids closed more than once (double finish/error).
    #[serde(default)]
    pub duplicate_closes: Vec<String>,
    /// Closes whose section/kind/operation disagree with their start
    /// (paired by id but describing a different operation).
    #[serde(default)]
    pub mismatched_closes: Vec<String>,
    /// Correlated finish/error events with no `duration_ms`.
    #[serde(default)]
    pub missing_duration_closes: Vec<String>,
    /// Closes whose `duration_ms` wildly disagrees with the start→close
    /// timestamp delta (broken clock/duration wiring).
    #[serde(default)]
    pub duration_mismatch_closes: Vec<String>,
    /// Correlation ids started more than once.
    #[serde(default)]
    pub duplicate_starts: Vec<String>,
    /// Parent correlation ids referenced but never seen as an operation.
    #[serde(default)]
    pub orphan_parents: Vec<String>,
    /// `caused_by_seq` references pointing at a seq not in the slice.
    #[serde(default)]
    pub dangling_caused_by: Vec<u64>,
    /// `section/kind` combos outside the section's expected taxonomy.
    #[serde(default)]
    pub taxonomy_violations: BTreeMap<String, usize>,
    /// Built-in sections with zero events in the slice (blind spots).
    #[serde(default)]
    pub sections_missing: Vec<String>,
    /// Newest heartbeat timestamp per section.
    #[serde(default)]
    pub last_heartbeat_ts_ms: BTreeMap<String, u64>,
    /// Root-cause code counts: each error operation is attributed to the
    /// deepest ancestor in its causality chain that itself errored.
    #[serde(default)]
    pub root_causes: BTreeMap<String, usize>,
    /// Error codes whose classification confidence is low (vocabulary
    /// gap: the monitor cannot honestly name the root cause).
    #[serde(default)]
    pub low_confidence_causes: BTreeMap<String, usize>,
    /// Stream correlations that opened (`stream-open`) in the slice.
    #[serde(default)]
    pub streams_opened: usize,
    /// Stream correlations with a terminal `stream-end` (or legacy
    /// `stream` close) in the slice.
    #[serde(default)]
    pub streams_terminal: usize,
    /// Stream correlations with lifecycle events but NO terminal event
    /// in the slice. In-flight streams appear here too; the audit
    /// narrows this to proven missing terminals (operation already
    /// closed without `stream-end`, or stale beyond the threshold).
    #[serde(default)]
    pub streams_without_terminal: Vec<String>,
    /// Proven missing terminals visible from the slice alone: the
    /// correlation was closed by a non-stream terminal (or a second
    /// lifecycle start superseded it) yet no `stream-end` ever came.
    #[serde(default)]
    pub streams_missing_terminal: Vec<String>,
    /// Stream correlations with progress/terminal events but no
    /// `stream-open` (lost open, or lifecycle started mid-flight).
    #[serde(default)]
    pub streams_missing_open: Vec<String>,
    /// Stream correlations with more than one terminal event.
    #[serde(default)]
    pub duplicate_stream_terminals: Vec<String>,
    /// Start events with no correlation id: the operation can never
    /// be paired with its close, so a lost close is undetectable.
    /// (Finish/error point events legitimately have no correlation.)
    #[serde(default)]
    pub uncorrelated_lifecycle_events: usize,
    /// Events whose phase is missing or outside
    /// start/progress/finish/error.
    #[serde(default)]
    pub unknown_phase_events: usize,
    /// Correlation ids with a progress event after their terminal
    /// close (and no newer start): activity after the operation
    /// ended is a pairing violation, not liveness.
    #[serde(default)]
    pub events_after_terminal: Vec<String>,
    /// Correlation ids whose parent chain cycles (A parent B, B
    /// parent A): causality is broken even though every parent
    /// referenced exists.
    #[serde(default)]
    pub parent_cycles: Vec<String>,
    /// True when a filter narrowed the slice: seq gaps, orphan closes
    /// and friends are then slice-local, not whole-file verdicts.
    #[serde(default)]
    pub filtered: bool,
    /// Correlation ids with progress but no prior start: the start
    /// event was lost, so the operation can never be paired or
    /// staleness-checked (wave 15; previously only uncorrelated
    /// progress and orphan closes were visible).
    #[serde(default)]
    pub progress_without_start: Vec<String>,
    /// Correlation ids whose events named two different parents:
    /// causality attribution for them is entry-dependent.
    #[serde(default)]
    pub parent_conflicts: Vec<String>,
    /// Events whose phase and outcome contradict each other
    /// (`error`+`ok`, `finish`+`failed` with no cause, …): the
    /// summary and the issue grouper would count them differently.
    #[serde(default)]
    pub outcome_inconsistencies: usize,
}

impl MonitorSummary {
    /// Plain-text view for CLI/doctor output (English).
    pub fn render_text(&self) -> String {
        self.render_lang(false)
    }
    /// Compatibility alias: shipped output is English-only.
    pub fn render_text_fa(&self) -> String { self.render_text() }
    /// Compatibility alias: shipped output is English-only.
    pub fn render_bilingual(&self) -> String { self.render_text() }
    fn render_lang(&self, fa: bool) -> String {
        let _ = fa;
        let (head, by_section, by_site, by_kind, by_outcome, by_code,
             by_category, root, gaps, missing, violations, last_err) =
            ("bug monitor", "by section", "by site", "by kind", "by outcome",
             "by code", "by root-cause category",
             "root causes (via causality chains)", "seq gaps (missed events)",
             "sections with no events (blind spots)",
             "taxonomy violations (section/kind)", "last error");
        let mut out = format!("{head}: {} event(s), {} error(s), {} malformed line(s), {} open operation(s), {} missed event(s)\n",
            self.total_events, self.errors, self.malformed_lines,
            self.open_operations.len(), self.seq_gap_count);
        let mut section = |title: &str, map: &BTreeMap<String, usize>| {
            if !map.is_empty() {
                out.push_str(title);
                out.push_str(":\n");
                for (k, n) in map { out.push_str(&format!("  {k}: {n}\n")); }
            }
        };
        section(by_section, &self.by_section);
        section(by_site, &self.by_site);
        section(by_kind, &self.by_kind);
        section(by_outcome, &self.by_outcome);
        section(by_code, &self.by_code);
        section(by_category, &self.by_category);
        section(root, &self.root_causes);
        section(violations, &self.taxonomy_violations);
        if !self.seq_gaps.is_empty() {
            out.push_str(&format!("{gaps}:\n"));
            for [from, to] in &self.seq_gaps {
                out.push_str(&format!("  {from}..={to}\n"));
            }
        }
        if !self.sections_missing.is_empty() {
            out.push_str(&format!("{missing}: {}\n", self.sections_missing.join(", ")));
        }
        if self.streams_opened > 0 || !self.streams_without_terminal.is_empty() {
            out.push_str(&format!(
                "streams: {} opened, {} with terminal, {} without terminal, {} proven missing terminal, {} missing open\n",
                self.streams_opened, self.streams_terminal,
                self.streams_without_terminal.len(),
                self.streams_missing_terminal.len(),
                self.streams_missing_open.len()));
        }
        if let Some(err) = &self.last_error {
            out.push_str(&format!("{last_err}: {err}\n"));
        }
        out
    }
}

/// Summarize bug-file JSONL text under a filter. Malformed/torn lines are
/// counted, never fatal; legacy `{ts_ms,section,code,detail}` lines are
/// understood too (kind/phase buckets just stay empty for them).
/// Gap/orphan checks run on the filtered slice, so filter narrowly only
/// when that is the slice being audited.
/// Structured-only view of one error event for summary/frontends:
/// identifiers in safe-stored form, bounded cause fields, and no
/// `details`, cause detail, or next-step text ever copied.
fn structured_error_view(value: &serde_json::Value) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    for key in ["seq", "ts_ms", "duration_ms", "attempt",
                "caused_by_seq"] {
        if let Some(v) = value.get(key).and_then(serde_json::Value::as_u64) {
            obj.insert(key.into(), serde_json::json!(v));
        }
    }
    // Only real account slots (1..=5), as on the write side.
    if let Some(slot) = value.get("account_slot")
        .and_then(serde_json::Value::as_u64)
        .filter(|slot| (1..=5).contains(slot)) {
        obj.insert("account_slot".into(), serde_json::json!(slot));
    }
    for key in ["section", "site", "kind", "operation", "phase", "outcome",
                "code", "model"] {
        if let Some(v) = value.get(key).and_then(serde_json::Value::as_str) {
            let clean = safe_stored_identifier(v);
            if !clean.is_empty() { obj.insert(key.into(), serde_json::json!(clean)); }
        }
    }
    for key in ["correlation_id", "parent_correlation_id"] {
        if let Some(v) = value.get(key).and_then(serde_json::Value::as_str) {
            obj.insert(key.into(), serde_json::json!(safe_correlation_id(v)));
        }
    }
    if let Some(cause) = value.get("cause") {
        let mut c = serde_json::Map::new();
        if let Some(code) = cause.get("code").and_then(serde_json::Value::as_str) {
            c.insert("code".into(), serde_json::json!(safe_stored_identifier(code)));
        }
        if let Some(category) = cause.get("category")
            .and_then(serde_json::Value::as_str).and_then(CauseCategory::parse) {
            c.insert("category".into(), serde_json::json!(category.as_str()));
        }
        if let Some(retryable) = cause.get("retryable").and_then(serde_json::Value::as_bool) {
            c.insert("retryable".into(), serde_json::json!(retryable));
        }
        if let Some(confidence) = cause.get("confidence")
            .and_then(serde_json::Value::as_str)
            .filter(|v| matches!(*v, "high" | "medium" | "low")) {
            c.insert("confidence".into(), serde_json::json!(confidence));
        }
        if let Some(rule) = cause.get("matched_rule").and_then(serde_json::Value::as_str) {
            c.insert("matched_rule".into(),
                     serde_json::json!(safe_stored_identifier(rule)));
        }
        if let Some(status) = cause.get("http_status")
            .and_then(serde_json::Value::as_u64).filter(|v| (100..=599).contains(v)) {
            c.insert("http_status".into(), serde_json::json!(status));
        }
        obj.insert("cause".into(), serde_json::Value::Object(c));
    }
    serde_json::Value::Object(obj)
}

pub fn summarize_events(text: &str, filter: &SummaryFilter) -> MonitorSummary {
    let mut summary = MonitorSummary {
        filtered: filter.section.is_some() || filter.site.is_some()
            || filter.kind.is_some() || filter.only_errors
            || filter.since_seq.is_some(),
        ..Default::default()
    };
    let mut seen_seqs: HashSet<u64> = HashSet::new();
    let mut prev_seq: Option<u64> = None;
    let mut prev_ts: Option<u64> = None;
    let mut starts: BTreeMap<String, OpenOperation> = BTreeMap::new();
    let mut start_order: HashMap<String, usize> = HashMap::new();
    let mut last_close_order: HashMap<String, usize> = HashMap::new();
    let mut event_order = 0usize;
    let mut close_counts: HashMap<String, usize> = HashMap::new();
    let mut orphan_closes: HashSet<String> = HashSet::new();
    let mut duplicate_closes: HashSet<String> = HashSet::new();
    let mut mismatched_closes: HashSet<String> = HashSet::new();
    let mut missing_duration_closes: HashSet<String> = HashSet::new();
    let mut duration_mismatch_closes: HashSet<String> = HashSet::new();
    let mut duplicate_starts: HashSet<String> = HashSet::new();
    let mut events_after_terminal: HashSet<String> = HashSet::new();
    let mut progress_without_start: HashSet<String> = HashSet::new();
    let mut parent_conflicts: HashSet<String> = HashSet::new();
    // Start identity beyond OpenOperation's fields, for close pairing.
    let mut start_site_model: HashMap<String, (Option<String>, Option<String>)> =
        HashMap::new();
    let mut self_parents: HashSet<String> = HashSet::new();
    let mut streams_missing_open_ids: HashSet<String> = HashSet::new();
    let mut parents: BTreeMap<String, String> = BTreeMap::new();
    let mut error_code_by_corr: BTreeMap<String, String> = BTreeMap::new();
    let mut caused_by_refs: Vec<(u64, Option<u64>)> = Vec::new();
    let mut known_correlations: HashSet<String> = HashSet::new();
    let mut last_activity: HashMap<String, u64> = HashMap::new();
    // Stream lifecycle tracking per correlation.
    #[derive(Default)]
    struct StreamTrack {
        opened: bool,
        lifecycle: bool,
        terminals: usize,
        closed_by_non_stream: bool,
    }
    let mut stream_tracks: BTreeMap<String, StreamTrack> = BTreeMap::new();
    for line in text.lines() {
        if line.trim().is_empty() { continue; }
        let value: serde_json::Value = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) if v.is_object() => v,
            _ => { summary.malformed_lines += 1; continue; }
        };
        if !filter.matches(&value) { continue; }
        summary.total_events += 1;
        event_order += 1;
        // Particle fields of the wrong JSON type are non-conforming:
        // gap/pairing detection cannot see them, so count the line
        // malformed instead of silently treating it as legacy. A
        // phased event missing seq/ts_ms is likewise malformed
        // (legacy phaseless lines stay exempt: wave 16).
        for key in ["seq", "ts_ms", "duration_ms", "caused_by_seq",
                    "account_slot", "attempt"] {
            if let Some(v) = value.get(key) {
                if v.as_u64().is_none() { summary.malformed_lines += 1; }
            }
        }
        for key in ["section", "site", "kind", "operation", "phase",
                    "outcome", "code", "model", "correlation_id",
                    "parent_correlation_id"] {
            if let Some(v) = value.get(key) {
                if !v.is_string() { summary.malformed_lines += 1; }
            }
        }
        for key in ["cause", "next_step", "details"] {
            if let Some(v) = value.get(key) {
                if !v.is_object() { summary.malformed_lines += 1; }
            }
        }
        if value.get("phase").and_then(serde_json::Value::as_str).is_some()
            && (value.get("seq").is_none() || value.get("ts_ms").is_none()) {
            summary.malformed_lines += 1;
        }
        // Seq 0 is never issued (the lossy API returns 0 for a failed
        // write): a seq-0 line is non-conforming, not a first event.
        if value.get("seq").and_then(serde_json::Value::as_u64) == Some(0) {
            summary.malformed_lines += 1;
        }
        // Read-side leak barrier: every identifier copied into the
        // summary is safe-stored form; correlation ids hash-redact
        // when secret-shaped. Raw file values never propagate.
        let field = |k: &str| value.get(k).and_then(serde_json::Value::as_str)
            .map(|v| if k == "correlation_id" || k == "parent_correlation_id" {
                safe_correlation_id(v)
            } else {
                safe_stored_identifier(v)
            })
            .filter(|v| !v.is_empty());
        // Cache sanitized fields once per event: field() re-runs the
        // identifier sanitizer, and calling it ~25x per event made
        // summary/audit the hot path on a full 16 MiB file.
        let f_phase = field("phase");
        let f_correlation_id = field("correlation_id");
        let f_section = field("section");
        let f_site = field("site");
        let f_kind = field("kind");
        let f_outcome = field("outcome");
        let f_code = field("code");
        let f_parent_correlation_id = field("parent_correlation_id");
        let f_operation = field("operation");
        let f_model = field("model");
        let bump = |map: &mut BTreeMap<String, usize>, key: Option<String>| {
            if let Some(key) = key { *map.entry(key).or_insert(0) += 1; }
        };
        match f_phase.as_deref() {
            Some("start" | "progress" | "finish" | "error") => {
                if matches!(f_phase.as_deref(), Some("start" | "progress"))
                    && f_correlation_id.is_none() {
                    summary.uncorrelated_lifecycle_events += 1;
                }
            }
            _ => summary.unknown_phase_events += 1,
        }
        if let Some(id) = f_correlation_id.clone() {
            known_correlations.insert(id.clone());
            if let Some(ts) = value.get("ts_ms").and_then(serde_json::Value::as_u64) {
                let slot = last_activity.entry(id).or_insert(0);
                *slot = (*slot).max(ts);
            }
        }
        bump(&mut summary.by_section, f_section.clone());
        bump(&mut summary.by_site, f_site.clone());
        bump(&mut summary.by_kind, f_kind.clone());
        bump(&mut summary.by_phase, f_phase.clone());
        bump(&mut summary.by_outcome, f_outcome.clone());
        bump(&mut summary.by_code, f_code.clone());

        // Taxonomy completeness: known section + expected kind, or
        // flag. A missing section/kind on a phased event is a
        // violation too: it previously audited healthy because the
        // check only ran when both were present (wave 15). Legacy
        // phaseless lines stay exempt (already unknown-phase).
        if f_phase.is_some() {
            let sec = f_section.clone().unwrap_or_else(|| "<missing>".into());
            let kind = f_kind.clone().unwrap_or_else(|| "<missing>".into());
            let section = Section::parse(&sec);
            let ok = f_section.is_some() && f_kind.is_some()
                && !matches!(section, Section::Custom(_))
                && EventKind::parse(&kind).map(|k| section.expects(k)).unwrap_or(false);
            if !ok {
                *summary.taxonomy_violations
                    .entry(format!("{sec}/{kind}")).or_insert(0) += 1;
            }
        }
        // Phase/outcome consistency (see the summary field docs).
        {
            let outcome = f_outcome.as_deref();
            let has_cause = value.get("cause")
                .map(|c| c.is_object()).unwrap_or(false);
            let unknown_outcome = outcome.map(|o| !matches!(o,
                "ok" | "failed" | "refused" | "timeout" | "busy"
                | "skipped" | "observed" | "abandoned" | "unknown"))
                .unwrap_or(false);
            let inconsistent = unknown_outcome || match f_phase.as_deref() {
                Some("error") => matches!(outcome,
                    Some("ok" | "observed" | "skipped")),
                Some("finish") => (matches!(outcome,
                    Some("failed" | "refused" | "timeout" | "abandoned"))
                    && !has_cause)
                    // A cause on a successful finish is a failure the
                    // error count cannot see.
                    || (has_cause && matches!(outcome,
                        Some("ok" | "observed" | "skipped" | "busy"))),
                Some("start") => has_cause || matches!(outcome,
                    Some("ok" | "failed" | "refused" | "timeout" | "abandoned")),
                // Progress failure without a cause (a stream-stall
                // progress carries its fault cause and stays honest).
                Some("progress") => matches!(outcome,
                    Some("failed" | "refused" | "timeout" | "abandoned"))
                    && !has_cause,
                _ => false,
            };
            if inconsistent {
                summary.outcome_inconsistencies += 1;
            }
        }

        if let Some(seq) = value.get("seq").and_then(serde_json::Value::as_u64) {
            summary.first_seq = Some(summary.first_seq.map_or(seq, |f| f.min(seq)));
            summary.last_seq = Some(summary.last_seq.map_or(seq, |l| l.max(seq)));
            if !seen_seqs.insert(seq) && !summary.duplicate_seqs.contains(&seq) {
                summary.duplicate_seqs.push(seq);
            }
            if prev_seq.map(|p| seq < p).unwrap_or(false) {
                summary.out_of_order_events += 1;
            }
            prev_seq = Some(seq);
        }
        if let Some(ts) = value.get("ts_ms").and_then(serde_json::Value::as_u64) {
            summary.first_ts_ms = Some(summary.first_ts_ms.map_or(ts, |f| f.min(ts)));
            summary.last_ts_ms = Some(summary.last_ts_ms.map_or(ts, |l| l.max(ts)));
            if prev_ts.map(|p| ts < p).unwrap_or(false) {
                summary.ts_regressions += 1;
            }
            prev_ts = Some(ts);
            if f_kind.as_deref() == Some("heartbeat") {
                if let Some(sec) = f_section.clone() {
                    let slot = summary.last_heartbeat_ts_ms.entry(sec).or_insert(0);
                    *slot = (*slot).max(ts);
                }
            }
        }
        if let Some(parent) = f_parent_correlation_id.clone() {
            if let Some(id) = f_correlation_id.clone() {
                if parent == id {
                    self_parents.insert(id.clone());
                }
                match parents.get(&id) {
                    Some(existing) if *existing != parent => {
                        parent_conflicts.insert(id.clone());
                    }
                    Some(_) => {}
                    None => { parents.insert(id, parent); }
                }
            }
        }
        if let Some(seq) = value.get("caused_by_seq").and_then(serde_json::Value::as_u64) {
            caused_by_refs.push((seq,
                value.get("seq").and_then(serde_json::Value::as_u64)));
        }
        // Stream lifecycle bookkeeping (before pairing): progress
        // kinds never close; stream-end/legacy-stream close is the
        // terminal; a non-stream close of a stream correlation proves
        // the terminal event is missing.
        if let Some(id) = f_correlation_id.clone() {
            let kind = f_kind.clone().unwrap_or_default();
            let phase = f_phase.clone().unwrap_or_default();
            let parsed_kind = EventKind::parse(&kind);
            if parsed_kind.map(|k| k.is_stream_lifecycle()).unwrap_or(false) {
                let track = stream_tracks.entry(id.clone()).or_default();
                // Correlation reuse: a fresh stream-open after a
                // terminated generation starts a new generation —
                // its terminal is not a duplicate of the first.
                if kind == "stream-open" && phase == "start"
                    && track.opened && track.terminals > 0 {
                    *track = StreamTrack::default();
                }
                track.lifecycle = true;
                if kind == "stream-open" && phase == "start" {
                    track.opened = true;
                } else if !track.opened {
                    // Lifecycle activity before any open in this
                    // generation proves the open is missing, even if
                    // an open arrives later out of order.
                    streams_missing_open_ids.insert(id.clone());
                }
                if parsed_kind.map(|k| k.is_stream_terminal()).unwrap_or(false)
                    && (phase == "finish" || phase == "error")
                    // A stream-open finish/error is the generic guard
                    // closing its own start: still a terminal.
                    && !(kind == "stream-open" && phase == "start")
                {
                    track.terminals += 1;
                }
            } else if (phase == "finish" || phase == "error")
                && stream_tracks.get(&id).map(|t| t.lifecycle).unwrap_or(false)
            {
                stream_tracks.entry(id.clone()).or_default()
                    .closed_by_non_stream = true;
            }
        }
        if let Some(id) = f_correlation_id.clone() {
            match f_phase.as_deref() {
                Some("start") => {
                    // Correlation reuse after a close is a new
                    // generation, not a duplicate start: the reused
                    // operation must be visible as open again (it was
                    // invisible before, hidden behind the first close).
                    let previous_closed = starts.contains_key(&id)
                        && last_close_order.get(&id).copied().unwrap_or(0)
                            > start_order.get(&id).copied().unwrap_or(0);
                    if starts.contains_key(&id) && !previous_closed {
                        duplicate_starts.insert(id.clone());
                    } else {
                        start_order.insert(id.clone(), event_order);
                        if previous_closed {
                            close_counts.remove(&id);
                            starts.remove(&id);
                            start_site_model.remove(&id);
                        }
                    }
                    let started_ts = value.get("ts_ms")
                        .and_then(serde_json::Value::as_u64).unwrap_or(0);
                    start_site_model.entry(id.clone())
                        .or_insert_with(|| (f_site.clone(), f_model.clone()));
                    starts.entry(id.clone()).or_insert(OpenOperation {
                        correlation_id: id,
                        section: f_section.clone().unwrap_or_default(),
                        kind: f_kind.clone().unwrap_or_default(),
                        operation: f_operation.clone().unwrap_or_default(),
                        parent_correlation_id: f_parent_correlation_id.clone(),
                        started_seq: value.get("seq")
                            .and_then(serde_json::Value::as_u64).unwrap_or(0),
                        started_ts_ms: started_ts,
                        last_activity_ts_ms: started_ts,
                        age_ms: 0,
                        idle_ms: 0,
                    });
                }
                Some("progress") => {
                    let started = start_order.get(&id).copied().unwrap_or(0);
                    if started == 0 {
                        // Progress for an operation whose start was
                        // never recorded: pairing/staleness are blind.
                        progress_without_start.insert(id.clone());
                    }
                    if last_close_order.get(&id)
                        .map(|closed| *closed > started).unwrap_or(false) {
                        events_after_terminal.insert(id.clone());
                    }
                }
                Some("finish") | Some("error") => {
                    last_close_order.insert(id.clone(), event_order);
                    let count = close_counts.entry(id.clone()).or_insert(0);
                    *count += 1;
                    if *count > 1 { duplicate_closes.insert(id.clone()); }
                    let duration = value.get("duration_ms")
                        .and_then(serde_json::Value::as_u64);
                    if duration.is_none() {
                        missing_duration_closes.insert(id.clone());
                    }
                    match starts.get(&id) {
                        // No start seen *yet*: orphan even if a start
                        // shows up later (close-before-start is a
                        // pairing bug, not a pair).
                        None => { orphan_closes.insert(id); }
                        Some(start) => {
                            let differs = |close: Option<String>, start: &str| {
                                close.as_deref().map(|c| !c.is_empty() && c != start)
                                    .unwrap_or(false)
                            };
                            // Stream lifecycle: stream-open start is
                            // closed by stream-end (or legacy stream);
                            // that kind change is the contract, not a
                            // mismatch. Operation must still agree.
                            let stream_pair = matches!(start.kind.as_str(),
                                    "stream-open" | "stream")
                                && matches!(f_kind.as_deref(),
                                    Some("stream-end") | Some("stream")
                                    | Some("stream-open"));
                            let (start_site, start_model) = start_site_model
                                .get(&id).cloned().unwrap_or_default();
                            let differs_opt = |close: Option<String>,
                                               start: Option<String>| {
                                match (close, start) {
                                    (Some(c), Some(st)) =>
                                        !c.is_empty() && c != st,
                                    _ => false,
                                }
                            };
                            if differs(f_section.clone(), &start.section)
                                || (!stream_pair
                                    && differs(f_kind.clone(), &start.kind))
                                || differs(f_operation.clone(), &start.operation)
                                || differs_opt(f_site.clone(), start_site)
                                || differs_opt(f_model.clone(), start_model) {
                                mismatched_closes.insert(id.clone());
                            }
                            if let (Some(ms), Some(ts)) = (duration,
                                value.get("ts_ms").and_then(serde_json::Value::as_u64)) {
                                let delta = ts.saturating_sub(start.started_ts_ms);
                                let diff = ms.abs_diff(delta);
                                // Generous tolerance (wall vs monotonic
                                // clock): flag only wild disagreement.
                                if diff > 2_000 && diff > delta {
                                    duration_mismatch_closes.insert(id);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let (Some(ms), Some(sec)) = (
            value.get("duration_ms").and_then(serde_json::Value::as_u64), f_section.clone()) {
            let key = format!("{sec}/{}", f_kind.clone().unwrap_or_else(|| "-".into()));
            let slot = summary.max_duration_ms.entry(key).or_insert(0);
            *slot = (*slot).max(ms);
        }
        // Terminal failure closed as `finish`+cause counts as an
        // error here exactly as the issue grouper counts it;
        // otherwise summary and issues disagree on the same file.
        let is_error = f_phase.as_deref() == Some("error")
            || (f_phase.as_deref() == Some("finish")
                && matches!(f_outcome.as_deref(),
                    Some("failed" | "refused" | "timeout" | "abandoned"))
                && value.get("cause").map(|c| c.is_object()).unwrap_or(false));
        if is_error {
            summary.errors += 1;
            let code = f_code.clone().unwrap_or_default();
            // Bounded vocabularies only: a hand-edited category /
            // confidence string is not copied into the summary.
            let category = value.get("cause")
                .and_then(|c| c.get("category"))
                .and_then(serde_json::Value::as_str)
                .and_then(CauseCategory::parse)
                .map(|c| c.as_str().to_string())
                .unwrap_or_else(|| classify_cause_code(&code).category.as_str().to_string());
            *summary.by_category.entry(category).or_insert(0) += 1;
            let confidence = value.get("cause")
                .and_then(|c| c.get("confidence"))
                .and_then(serde_json::Value::as_str)
                .filter(|c| matches!(*c, "high" | "medium" | "low"))
                .map(str::to_string)
                .unwrap_or_else(|| classify_cause_code(&code).confidence.as_str().to_string());
            if confidence == "low" {
                let key = if code.is_empty() {
                    "<missing>".to_string()
                } else {
                    code.clone()
                };
                *summary.low_confidence_causes.entry(key).or_insert(0) += 1;
            }
            if let Some(id) = f_correlation_id.clone() {
                error_code_by_corr.insert(id, code);
            }
            summary.last_error = Some(structured_error_view(&value));
        }
    }
    // Seq gaps (missed events) as merged ranges, computed from the
    // sorted seen seqs — never by iterating min..=max, so a crafted
    // huge seq cannot hang the audit.
    {
        let mut sorted: Vec<u64> = seen_seqs.iter().copied().collect();
        sorted.sort_unstable();
        for pair in sorted.windows(2) {
            if pair[1] > pair[0] + 1 {
                summary.seq_gap_count += pair[1] - pair[0] - 1;
                summary.seq_gaps.push([pair[0] + 1, pair[1] - 1]);
            }
        }
    }
    summary.duplicate_seqs.sort_unstable();
    let newest_ts = summary.last_ts_ms.unwrap_or(0);
    // Open = started, with no close *after* that start. A close that
    // arrived before its start (orphan) does not close the operation
    // that began later.
    let mut open_details: Vec<OpenOperation> = starts.values()
        .filter(|op| {
            let started = start_order.get(&op.correlation_id).copied().unwrap_or(0);
            last_close_order.get(&op.correlation_id)
                .map(|closed| *closed < started).unwrap_or(true)
        })
        .cloned().collect();
    for op in &mut open_details {
        op.age_ms = newest_ts.saturating_sub(op.started_ts_ms);
        op.last_activity_ts_ms = last_activity.get(&op.correlation_id)
            .copied().unwrap_or(op.started_ts_ms).max(op.started_ts_ms);
        op.idle_ms = newest_ts.saturating_sub(op.last_activity_ts_ms);
    }
    open_details.sort_by(|a, b| a.started_seq.cmp(&b.started_seq));
    summary.open_operations =
        open_details.iter().map(|op| op.correlation_id.clone()).collect();
    summary.open_operation_details = open_details;
    let sorted = |set: HashSet<String>| {
        let mut v: Vec<String> = set.into_iter().collect();
        v.sort();
        v
    };
    summary.orphan_closes = sorted(orphan_closes);
    summary.duplicate_closes = sorted(duplicate_closes);
    summary.mismatched_closes = sorted(mismatched_closes);
    summary.missing_duration_closes = sorted(missing_duration_closes);
    summary.duration_mismatch_closes = sorted(duration_mismatch_closes);
    summary.duplicate_starts = duplicate_starts.into_iter().collect();
    summary.duplicate_starts.sort();
    summary.events_after_terminal = sorted(events_after_terminal);
    summary.progress_without_start = sorted(progress_without_start);
    summary.parent_conflicts = sorted(parent_conflicts);
    let mut orphan_parents: Vec<String> = parents.values()
        .filter(|p| !known_correlations.contains(*p)).cloned().collect();
    // A self-parent link is present but invalid: report it with the
    // orphan parents so the audit verdict names a broken causality link.
    orphan_parents.extend(self_parents);
    orphan_parents.sort();
    orphan_parents.dedup();
    summary.orphan_parents = orphan_parents;
    // Parent cycles: iterative DFS colouring over the parent map,
    // O(n) — a cycle makes root-cause attribution entry-dependent.
    {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark { Visiting, Done }
        let mut marks: HashMap<String, Mark> = HashMap::new();
        let mut cycle_nodes: HashSet<String> = HashSet::new();
        for start in parents.keys() {
            if marks.contains_key(start) { continue; }
            let mut path: Vec<String> = Vec::new();
            let mut current = start.clone();
            loop {
                match marks.get(&current) {
                    Some(Mark::Done) => break,
                    Some(Mark::Visiting) => {
                        // Everything from the first occurrence of
                        // `current` in this path is on the cycle.
                        if let Some(pos) = path.iter().position(|n| n == &current) {
                            cycle_nodes.extend(path[pos..].iter().cloned());
                        }
                        break;
                    }
                    None => {
                        marks.insert(current.clone(), Mark::Visiting);
                        path.push(current.clone());
                        match parents.get(&current) {
                            Some(parent) => current = parent.clone(),
                            None => break,
                        }
                    }
                }
            }
            for node in path {
                marks.insert(node, Mark::Done);
            }
        }
        // Self-parent is already reported as an orphan parent; do
        // not double-report it as a cycle.
        summary.parent_cycles = sorted(
            cycle_nodes.into_iter()
                .filter(|id| parents.get(id).map(|p| p != id).unwrap_or(false))
                .collect());
    }
    // Dangling = absent from the slice, or pointing at/after its own
    // seq (a cause cannot be its own or a future event).
    let mut dangling: Vec<u64> = caused_by_refs.into_iter()
        .filter(|(seq, own)| !seen_seqs.contains(seq)
            || own.map(|own| *seq >= own).unwrap_or(false))
        .map(|(seq, _)| seq).collect();
    dangling.sort_unstable();
    dangling.dedup();
    summary.dangling_caused_by = dangling;
    // Only meaningful once something reported: an empty file is "no data
    // yet", not nine blind spots.
    if summary.total_events > 0 {
        summary.sections_missing = Section::ALL.iter()
            .map(|s| s.as_str().to_string())
            .filter(|name| !summary.by_section.contains_key(name))
            .collect();
    }
    // Stream lifecycle verdicts for the slice.
    {
        let mut without_terminal: Vec<String> = Vec::new();
        let mut missing_terminal: Vec<String> = Vec::new();
        let mut missing_open: Vec<String> = Vec::new();
        let mut duplicate_terminals: Vec<String> = Vec::new();
        for (id, track) in &stream_tracks {
            if track.opened { summary.streams_opened += 1; }
            if track.terminals > 0 { summary.streams_terminal += 1; }
            if track.terminals > 1 { duplicate_terminals.push(id.clone()); }
            if track.lifecycle && track.terminals == 0 {
                without_terminal.push(id.clone());
                if track.closed_by_non_stream {
                    missing_terminal.push(id.clone());
                }
            }
            if (track.lifecycle && !track.opened)
                || streams_missing_open_ids.contains(id) {
                missing_open.push(id.clone());
            }
        }
        summary.streams_without_terminal = without_terminal;
        summary.streams_missing_terminal = missing_terminal;
        summary.streams_missing_open = missing_open;
        summary.duplicate_stream_terminals = duplicate_terminals;
    }
    // Root causes: walk each error operation's parent chain (cycle-safe)
    // to the deepest ancestor that itself errored. Memoized with path
    // compression: a deep crafted chain made this O(n^2) before.
    let mut root_memo: HashMap<String, String> = HashMap::new();
    for (corr, code) in &error_code_by_corr {
        let root = resolve_root_code(corr, code, &parents,
                                     &error_code_by_corr, &mut root_memo);
        *summary.root_causes.entry(root).or_insert(0) += 1;
    }
    summary
}

/// Deepest errored ancestor's code for `corr` (its own code if none),
/// memoized in `memo` for every node on the walked path. Cycle-safe:
/// a parent cycle resolves to the deepest error code seen before the
/// cycle repeats, matching the unmemoized walk.
fn resolve_root_code(
    corr: &str, own_code: &str,
    parents: &BTreeMap<String, String>,
    error_code_by_corr: &BTreeMap<String, String>,
    memo: &mut HashMap<String, String>,
) -> String {
    if let Some(root) = memo.get(corr) {
        return root.clone();
    }
    let mut path: Vec<String> = Vec::new();
    let mut cycle = false;
    let mut visited: HashSet<String> = HashSet::new();
    let mut root = own_code.to_string();
    let mut current = corr.to_string();
    loop {
        if let Some(known) = memo.get(&current) {
            // The memoized root of an ancestor outranks anything
            // errored below it only if that ancestor chain actually
            // errored above this node; memo stores exactly that.
            if current != corr {
                root = known.clone();
            }
            break;
        }
        if !visited.insert(current.clone()) {
            cycle = true;
            break;
        }
        path.push(current.clone());
        match parents.get(&current) {
            Some(parent) => {
                if let Some(parent_code) = error_code_by_corr.get(parent) {
                    root = parent_code.clone();
                }
                current = parent.clone();
            }
            None => break,
        }
    }
    // Memoize only errored nodes (their root is the final root of
    // this walk) and never across a cycle (root then depends on the
    // entry point). Non-errored ancestors must not inherit a root
    // from an unrelated descendant walk.
    if cycle {
        memo.entry(corr.to_string()).or_insert_with(|| root.clone());
    } else {
        for node in path {
            if error_code_by_corr.contains_key(&node) {
                memo.entry(node).or_insert_with(|| root.clone());
            }
        }
    }
    root
}

/// Summarize a bug file on disk (missing file = empty summary).
pub fn summarize_file(path: impl AsRef<Path>, filter: &SummaryFilter) -> MonitorSummary {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    summarize_events(&text, filter)
}

// ---------------------------------------------------------------------------
// Audit loop: what the monitor discovered vs what actually happened
// ---------------------------------------------------------------------------

/// One causality chain: an operation, its parent link, and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalityChain {
    pub correlation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_correlation_id: Option<String>,
    pub section: String,
    pub kind: String,
    pub operation: String,
    pub event_count: usize,
    pub closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_code: Option<String>,
    /// Deepest errored ancestor's code (this op's own code if none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_cause_code: Option<String>,
    /// Depth in the parent chain (0 = root operation).
    pub depth: usize,
}

/// Full audit verdict over one bug file. `healthy` is false when the
/// monitor itself missed/mislabelled anything — the signal to upgrade
/// the monitor first, before trusting its diagnosis of other sections.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonitorAudit {
    pub summary: MonitorSummary,
    pub healthy: bool,
    /// Open operations older than the stale threshold (likely hung).
    pub stale_open_operations: Vec<OpenOperation>,
    /// Streams proven to have no terminal event: closed by a
    /// non-stream terminal without `stream-end`, or still open past
    /// the stale threshold. Each entry is the stream-open operation.
    #[serde(default)]
    pub streams_missing_terminal: Vec<OpenOperation>,
    /// Sections whose newest heartbeat is older than the threshold, or
    /// that never heartbeated while other sections did.
    pub stale_heartbeat_sections: Vec<String>,
    /// Events timestamped further than the stale threshold ahead of
    /// the audit anchor (clock skew / crafted file): they must not
    /// masquerade as fresh heartbeats or young operations.
    #[serde(default)]
    pub future_events: usize,
    pub chains: Vec<CausalityChain>,
    /// Human verdict (English; `verdict_fa` mirrors it for compatibility).
    pub verdict_fa: String,
    pub verdict_en: String,
}

impl MonitorAudit {
    pub fn render_bilingual(&self) -> String {
        format!("{}\n{}", self.verdict_en, self.summary.render_text())
    }
}

/// Audit bug-file text: summary + stale-open/heartbeat checks + chains.
/// `now_ms` anchors ages (pass `None` to anchor at the newest event).
pub fn audit_events(text: &str, now_ms: Option<u64>, stale_after_ms: u64) -> MonitorAudit {
    let summary = summarize_events(text, &SummaryFilter::default());
    let anchor = now_ms.or(summary.last_ts_ms).unwrap_or(0);
    // Stale = no activity (start/progress/any event for the
    // correlation) within the threshold. A long operation that is
    // still progressing is not hung, however old its start is.
    let mut stale_open: Vec<OpenOperation> = summary.open_operation_details.iter()
        .map(|op| {
            let mut op = op.clone();
            op.age_ms = anchor.saturating_sub(op.started_ts_ms);
            op.idle_ms = anchor.saturating_sub(
                op.last_activity_ts_ms.max(op.started_ts_ms));
            op
        })
        .filter(|op| op.idle_ms > stale_after_ms)
        .collect();
    stale_open.sort_by(|a, b| b.age_ms.cmp(&a.age_ms));

    // Missing stream terminals: proven in-slice (closed without
    // stream-end) at any age, plus without-terminal streams whose
    // open operation is stale. In-flight young streams are not blamed.
    let proven_missing: HashSet<&String> =
        summary.streams_missing_terminal.iter().collect();
    let mut streams_missing_terminal: Vec<OpenOperation> = summary
        .open_operation_details.iter()
        .filter(|op| proven_missing.contains(&op.correlation_id)
            || (summary.streams_without_terminal.contains(&op.correlation_id)
                && anchor.saturating_sub(
                    op.last_activity_ts_ms.max(op.started_ts_ms)) > stale_after_ms))
        .map(|op| {
            let mut op = op.clone();
            op.age_ms = anchor.saturating_sub(op.started_ts_ms);
            op
        })
        .collect();
    // Proven-missing streams whose operation already closed are not in
    // open_operation_details; surface them with what the slice knows.
    for id in &summary.streams_missing_terminal {
        if !streams_missing_terminal.iter().any(|op| &op.correlation_id == id) {
            streams_missing_terminal.push(OpenOperation {
                correlation_id: id.clone(),
                kind: "stream-open".to_string(),
                ..Default::default()
            });
        }
    }
    streams_missing_terminal.sort_by(|a, b| a.correlation_id.cmp(&b.correlation_id));

    let mut stale_heartbeats: Vec<String> = Vec::new();
    if !summary.last_heartbeat_ts_ms.is_empty() {
        for section in Section::ALL {
            match summary.last_heartbeat_ts_ms.get(section.as_str()) {
                Some(ts) if anchor.saturating_sub(*ts) > stale_after_ms => {
                    stale_heartbeats.push(section.as_str().to_string());
                }
                None => stale_heartbeats.push(section.as_str().to_string()),
                _ => {}
            }
        }
    }

    // Rebuild chains from the raw events (parent links + endings).
    let mut chains_map: BTreeMap<String, CausalityChain> = BTreeMap::new();
    let mut parents: BTreeMap<String, String> = BTreeMap::new();
    let mut error_code: BTreeMap<String, String> = BTreeMap::new();
    let mut future_events = 0usize;
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        // Far-future timestamps are clock skew (or a crafted file):
        // saturating age math would otherwise call them fresh.
        if now_ms.is_some()
            && value.get("ts_ms").and_then(serde_json::Value::as_u64)
                .map(|ts| ts > anchor.saturating_add(stale_after_ms))
                .unwrap_or(false) {
            future_events += 1;
        }
        let field = |k: &str| value.get(k).and_then(serde_json::Value::as_str)
            .map(|v| if k == "correlation_id" || k == "parent_correlation_id" {
                safe_correlation_id(v)
            } else {
                safe_stored_identifier(v)
            })
            .filter(|v| !v.is_empty());
        let f_correlation_id = field("correlation_id");
        let f_parent_correlation_id = field("parent_correlation_id");
        let f_section = field("section");
        let f_kind = field("kind");
        let f_operation = field("operation");
        let f_phase = field("phase");
        let f_outcome = field("outcome");
        let f_code = field("code");
        let Some(id) = f_correlation_id.clone() else { continue };
        if let Some(parent) = f_parent_correlation_id.clone() {
            parents.entry(id.clone()).or_insert(parent);
        }
        let chain = chains_map.entry(id.clone()).or_insert_with(|| CausalityChain {
            correlation_id: id.clone(),
            parent_correlation_id: f_parent_correlation_id.clone(),
            section: f_section.clone().unwrap_or_default(),
            kind: f_kind.clone().unwrap_or_default(),
            operation: f_operation.clone().unwrap_or_default(),
            ..Default::default()
        });
        chain.event_count += 1;
        if chain.parent_correlation_id.is_none() {
            chain.parent_correlation_id = f_parent_correlation_id.clone();
        }
        match f_phase.as_deref() {
            Some("finish") | Some("error") => {
                chain.closed = true;
                chain.outcome = f_outcome.clone();
                // Same error definition as summary/issues: a finish
                // terminal with failure outcome + cause is an error
                // terminal and carries the chain's cause (wave 16).
                let error_terminal = f_phase.as_deref() == Some("error")
                    || (matches!(f_outcome.as_deref(),
                            Some("failed" | "refused" | "timeout" | "abandoned"))
                        && value.get("cause")
                            .map(|c| c.is_object()).unwrap_or(false));
                if error_terminal {
                    chain.cause_code = f_code.clone();
                    if let Some(code) = f_code.clone() {
                        error_code.insert(id.clone(), code);
                    }
                }
            }
            _ => {}
        }
    }
    let mut chains: Vec<CausalityChain> = chains_map.into_values().collect();
    // Depth/root per chain, memoized (a deep crafted parent chain
    // made the per-chain walk O(n^2)). Cycle nodes fall back to the
    // plain walk and are not memoized: their depth/root depend on
    // the entry point.
    let own_cause: HashMap<String, Option<String>> = chains.iter()
        .map(|c| (c.correlation_id.clone(), c.cause_code.clone())).collect();
    let mut chain_memo: HashMap<String, (usize, Option<String>)> = HashMap::new();
    for chain in &mut chains {
        if let Some((depth, root)) = chain_memo.get(&chain.correlation_id) {
            chain.depth = *depth;
            chain.root_cause_code = root.clone();
            continue;
        }
        let mut path: Vec<String> = Vec::new();
        let mut visited: HashSet<String> = HashSet::new();
        let mut current = chain.correlation_id.clone();
        let mut cycle = false;
        let (mut depth, mut root) = loop {
            if let Some((d, r)) = chain_memo.get(&current) {
                // Path nodes sit below the memoized ancestor: the
                // deepest of them is one level deeper than it.
                break (*d + 1, r.clone());
            }
            if !visited.insert(current.clone()) {
                cycle = true;
                break (0, None);
            }
            path.push(current.clone());
            match parents.get(&current) {
                Some(parent) => current = parent.clone(),
                None => break (0, None),
            }
        };
        if cycle {
            // Plain entry-point walk, exactly as before memoization.
            let mut d = 0usize;
            let mut r = chain.cause_code.clone();
            let mut cur = chain.correlation_id.clone();
            let mut seen: HashSet<String> = HashSet::new();
            while seen.insert(cur.clone()) {
                match parents.get(&cur) {
                    Some(parent) => {
                        d += 1;
                        if let Some(code) = error_code.get(parent) {
                            r = Some(code.clone());
                        }
                        cur = parent.clone();
                    }
                    None => break,
                }
            }
            chain.depth = d;
            chain.root_cause_code = r;
            continue;
        }
        // Unwind: each path node is one deeper than its parent, and
        // inherits the parent's root unless no ancestor errored.
        for node in path.iter().rev() {
            if root.is_none() {
                root = own_cause.get(node).cloned().flatten()
                    .or_else(|| error_code.get(node).cloned());
            }
            chain_memo.insert(node.clone(), (depth, root.clone()));
            depth += 1;
        }
        let (d, r) = chain_memo[&chain.correlation_id].clone();
        chain.depth = d;
        chain.root_cause_code = r;
    }
    chains.sort_by(|a, b| a.depth.cmp(&b.depth)
        .then_with(|| a.correlation_id.cmp(&b.correlation_id)));

    // Pairing violations: a close that is duplicated, mismatched with
    // its start, or missing/implausible in duration means the monitor's
    // start/finish picture cannot be trusted for that operation.
    let pairing_violations = summary.duplicate_closes.len()
        + summary.mismatched_closes.len()
        + summary.missing_duration_closes.len()
        + summary.duration_mismatch_closes.len();
    // A heartbeat that existed and then went stale is a proven
    // missing event; a section that never heartbeated may be idle.
    let proven_stale_heartbeats = summary.last_heartbeat_ts_ms.values()
        .filter(|ts| anchor.saturating_sub(**ts) > stale_after_ms).count();
    // Saturating: a crafted seq pair (1, u64::MAX) must not overflow.
    let problems = [
        summary.seq_gap_count.min(1_000_000) as usize,
        summary.duplicate_seqs.len(),
        summary.orphan_closes.len(),
        summary.duplicate_starts.len(),
        pairing_violations,
        summary.orphan_parents.len(),
        summary.dangling_caused_by.len(),
        summary.out_of_order_events,
        summary.taxonomy_violations.values().sum::<usize>(),
        summary.low_confidence_causes.values().sum::<usize>(),
        summary.duplicate_stream_terminals.len(),
        summary.streams_missing_open.len(),
        proven_stale_heartbeats,
        streams_missing_terminal.len(),
        stale_open.len(),
        summary.uncorrelated_lifecycle_events,
        summary.unknown_phase_events,
        summary.events_after_terminal.len(),
        summary.parent_cycles.len(),
        summary.progress_without_start.len(),
        summary.parent_conflicts.len(),
        summary.outcome_inconsistencies,
        future_events,
    ].into_iter().fold(0usize, usize::saturating_add);
    // Deliberately not health blockers (warnings): sections with no
    // events or no heartbeat ever — a section may legitimately be
    // idle — and ts regressions (wall-clock adjustments). A heartbeat
    // that existed and went stale IS a blocker (proven missing).
    // An empty slice proves nothing: healthy-by-absence would hide a
    // monitor that never wrote at all.
    let healthy = problems == 0 && summary.malformed_lines == 0
        && summary.total_events > 0;
    let verdict_en = if summary.total_events == 0 {
        "Monitor blind spot: no events in the slice; nothing was recorded, so health cannot be proven.".to_string()
    } else if healthy {
        "Monitor healthy: no missed events, stale open operations, or unclassified causes.".to_string()
    } else {
        format!("Monitor blind spots: {} missed event(s), {} orphan close(s), {} start/finish pairing violation(s), {} stale open operation(s), {} stream(s) missing terminal event, {} taxonomy violation(s), {} low-confidence cause(s) — upgrade the monitor first, then trust its diagnosis.",
            summary.seq_gap_count, summary.orphan_closes.len(), pairing_violations,
            stale_open.len(), streams_missing_terminal.len(),
            summary.taxonomy_violations.values().sum::<usize>(),
            summary.low_confidence_causes.values().sum::<usize>())
            + &{
                // Name every other problem class that made the audit
                // unhealthy, or the verdict reads as a row of zeroes
                // for exactly the newest blind spots (wave 16).
                let classes: [(&str, usize); 12] = [
                    ("progress-without-start", summary.progress_without_start.len()),
                    ("parent-conflict", summary.parent_conflicts.len()),
                    ("outcome-inconsistency", summary.outcome_inconsistencies),
                    ("uncorrelated-lifecycle", summary.uncorrelated_lifecycle_events),
                    ("unknown-phase", summary.unknown_phase_events),
                    ("event-after-terminal", summary.events_after_terminal.len()),
                    ("parent-cycle", summary.parent_cycles.len()),
                    ("duplicate-start", summary.duplicate_starts.len()),
                    ("orphan-parent", summary.orphan_parents.len()),
                    ("dangling-caused-by", summary.dangling_caused_by.len()),
                    ("malformed-line", summary.malformed_lines),
                    ("future-timestamp", future_events),
                ];
                let named: Vec<String> = classes.iter()
                    .filter(|(_, n)| *n > 0)
                    .map(|(name, n)| format!("{n} {name}"))
                    .collect();
                if named.is_empty() { String::new() }
                else { format!(" Plus {}.", named.join(", ")) }
            }
    };
    // Compatibility field only: shipped output is English-only.
    let verdict_fa = verdict_en.clone();
    MonitorAudit {
        summary,
        healthy,
        stale_open_operations: stale_open,
        streams_missing_terminal,
        stale_heartbeat_sections: stale_heartbeats,
        future_events,
        chains,
        verdict_fa,
        verdict_en,
    }
}

/// One event a caller knows actually happened (e.g. a click, a dispatch,
/// a reply) and therefore expects to find in the one bug file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedEvent {
    pub section: String,
    pub kind: String,
    pub operation: String,
    pub min_count: usize,
    /// Optional phase the ground truth requires (`start`, `progress`,
    /// `finish`, `error`). Without it, a lone start satisfies an
    /// expectation whose terminal event was actually lost.
    pub phase: Option<String>,
    /// Optional outcome the ground truth requires (`ok`, `failed`, …).
    pub outcome: Option<String>,
    /// Optional cause code the ground truth requires (error events).
    pub cause_code: Option<String>,
}
impl ExpectedEvent {
    pub fn new(section: &str, kind: &str, operation: &str) -> ExpectedEvent {
        ExpectedEvent {
            section: section.to_string(), kind: kind.to_string(),
            operation: operation.to_string(), min_count: 1,
            phase: None, outcome: None, cause_code: None,
        }
    }
    pub fn at_least(mut self, min_count: usize) -> ExpectedEvent {
        self.min_count = min_count; self
    }
    pub fn phase(mut self, phase: &str) -> ExpectedEvent {
        self.phase = Some(phase.to_string()); self
    }
    pub fn outcome(mut self, outcome: &str) -> ExpectedEvent {
        self.outcome = Some(outcome.to_string()); self
    }
    pub fn cause_code(mut self, code: &str) -> ExpectedEvent {
        self.cause_code = Some(code.to_string()); self
    }
}

/// One ground-truth expectation vs what the file actually contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedEventFinding {
    pub section: String,
    pub kind: String,
    pub operation: String,
    pub phase: Option<String>,
    pub outcome: Option<String>,
    pub cause_code: Option<String>,
    pub expected_at_least: usize,
    pub found: usize,
    pub missing: bool,
}

/// Detailed expected-vs-actual audit: every expectation with its found
/// count, so a caller can see *how far* the monitor is from ground
/// truth, not only which expectations failed.
pub fn audit_expected_detailed(
    text: &str, expected: &[ExpectedEvent],
) -> Vec<ExpectedEventFinding> {
    // (section, kind, operation, phase, outcome, cause_code)
    type Key = (String, String, String, String, String, String);
    let mut counts: BTreeMap<Key, usize> = BTreeMap::new();
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let field = |k: &str| value.get(k).and_then(serde_json::Value::as_str)
            .unwrap_or_default().to_string();
        let cause = value.get("cause")
            .and_then(|c| c.get("code")).and_then(serde_json::Value::as_str)
            .map(str::to_string).unwrap_or_else(|| field("code"));
        *counts.entry((field("section"), field("kind"), field("operation"),
                       field("phase"), field("outcome"), cause))
            .or_insert(0) += 1;
    }
    expected.iter().map(|e| {
        // Ground truth is stated in caller vocabulary; the file holds
        // sanitized/lowercase forms. Compare like with like or every
        // expected event with spaces/case false-misses.
        let section = sanitize_identifier(&e.section.trim().to_ascii_lowercase());
        let kind = sanitize_identifier(&e.kind.trim().to_ascii_lowercase());
        let operation = sanitize_identifier(&e.operation);
        let phase = e.phase.as_deref()
            .map(|v| sanitize_identifier(&v.trim().to_ascii_lowercase()));
        let outcome = e.outcome.as_deref()
            .map(|v| sanitize_identifier(&v.trim().to_ascii_lowercase()));
        let cause_code = e.cause_code.as_deref().map(sanitize_identifier);
        let found: usize = counts.iter()
            .filter(|((s, k, o, ph, out, cause), _)| {
                *s == section && *k == kind && *o == operation
                    && phase.as_ref().map(|v| ph == v).unwrap_or(true)
                    && outcome.as_ref().map(|v| out == v).unwrap_or(true)
                    && cause_code.as_ref().map(|v| cause == v).unwrap_or(true)
            })
            .map(|(_, n)| *n).sum();
        ExpectedEventFinding {
            section: e.section.clone(), kind: e.kind.clone(),
            operation: e.operation.clone(),
            phase: e.phase.clone(), outcome: e.outcome.clone(),
            cause_code: e.cause_code.clone(),
            expected_at_least: e.min_count, found,
            missing: found < e.min_count,
        }
    }).collect()
}

/// Expected-vs-actual audit: compare what really happened (the caller's
/// ground truth) with what the monitor recorded. Returns the expected
/// events that are missing or under-counted — exactly the monitor's
/// blind spots, in structured form.
pub fn audit_expected(text: &str, expected: &[ExpectedEvent]) -> Vec<ExpectedEvent> {
    let findings = audit_expected_detailed(text, expected);
    expected.iter().zip(findings)
        .filter(|(_, finding)| finding.missing)
        .map(|(event, _)| event.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_monitor(tag: &str) -> (BugMonitor, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-{}-{}", std::process::id(), tag, now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.jsonl");
        let monitor = BugMonitor::with_config(BugMonitorConfig {
            path: path.clone(), max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: 3, sync_on_write: false, sync_interval_ms: 250, sync_on_error: true,
        });
        (monitor, path)
    }
    fn read_events(path: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path).unwrap_or_default().lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn ordering_seq_and_timestamps_are_monotonic() {
        let (bugs, path) = temp_monitor("ordering");
        for i in 0..20 {
            let seq = bugs.record_event(
                BugEvent::new(Section::Website, EventKind::Dispatch, "chat", Phase::Finish)
                    .site("gemma").outcome(Outcome::Ok).detail_int("i", i)).unwrap();
            assert_eq!(seq, (i + 1) as u64);
        }
        let events = read_events(&path);
        assert_eq!(events.len(), 20);
        let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, (1..=20).collect::<Vec<_>>());
        let stamps: Vec<u64> = events.iter().map(|e| e["ts_ms"].as_u64().unwrap()).collect();
        assert!(stamps.windows(2).all(|w| w[0] <= w[1]));
        assert!(stamps[0] > 1_700_000_000_000);
        assert_eq!(events[0]["section"], "website");
        assert_eq!(events[0]["site"], "gemma");
        assert_eq!(events[0]["kind"], "dispatch");
        assert_eq!(events[0]["phase"], "finish");
    }

    #[test]
    fn separate_handles_to_same_path_share_one_sequence() {
        let (bugs, path) = temp_monitor("shared");
        let other = BugMonitor::with_path(path.clone());
        bugs.record("gateway", "provider_failed", "echo: boom");
        other.record("mcp", "tool_failed", "news_parse: boom");
        bugs.point(Section::News, None, EventKind::News, "fetch", Outcome::Ok, None);
        let events = read_events(&path);
        let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, vec![1, 2, 3], "one file, one ordered sequence");
        assert_eq!(bugs.count(), 3);
    }

    #[test]
    fn start_finish_pairing_with_correlation_and_duration() {
        let (bugs, path) = temp_monitor("pairing");
        let op = bugs.begin(Section::Website, Some("arena"), EventKind::Login, "google-sign-in")
            .account_slot(2);
        let cid = op.correlation_id().to_string();
        std::thread::sleep(std::time::Duration::from_millis(3));
        op.finish(Outcome::Ok);

        let op = bugs.begin(Section::Website, Some("duckai"), EventKind::Dispatch, "chat")
            .model("gpt-4o-mini").attempt(1);
        let cid2 = op.correlation_id().to_string();
        op.error(Cause::new("SITE_REFUSED_HTTP_418"));

        // Dropped guard = abandoned operation, still paired.
        let op = bugs.begin(Section::Gateway, None, EventKind::Gateway, "chat-completion");
        let cid3 = op.correlation_id().to_string();
        drop(op);

        let events = read_events(&path);
        assert_eq!(events.len(), 6);
        assert_eq!(events[0]["phase"], "start");
        assert_eq!(events[0]["correlation_id"], cid);
        assert_eq!(events[1]["phase"], "finish");
        assert_eq!(events[1]["correlation_id"], cid);
        assert_eq!(events[1]["account_slot"], 2);
        assert!(events[1]["duration_ms"].as_u64().unwrap() >= 3);
        assert_eq!(events[2]["correlation_id"], cid2);
        assert_eq!(events[3]["phase"], "error");
        assert_eq!(events[3]["correlation_id"], cid2);
        assert_eq!(events[3]["outcome"], "refused");
        assert_eq!(events[3]["model"], "gpt-4o-mini");
        assert_eq!(events[3]["cause"]["code"], "SITE_REFUSED_HTTP_418");
        assert_eq!(events[3]["cause"]["http_status"], 418);
        assert_eq!(events[3]["cause"]["category"], "site-refused");
        // Bilingual next step auto-attached.
        assert!(events[3]["next_step"]["en"].as_str().unwrap().contains("Chrome"));
        assert!(events[3]["next_step"]["en"].as_str().unwrap().contains("refused"));
        assert_eq!(events[5]["correlation_id"], cid3);
        assert_eq!(events[5]["outcome"], "abandoned");
        assert_eq!(events[5]["code"], "OPERATION_ABANDONED");
        // Summary sees no open operations: every start was closed.
        let summary = bugs.summary(&SummaryFilter::default());
        assert!(summary.open_operations.is_empty(), "{:?}", summary.open_operations);
        assert_eq!(summary.errors, 2);
    }

    #[test]
    fn every_particle_kind_round_trips() {
        for kind in EventKind::ALL {
            assert_eq!(EventKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(EventKind::parse("model_select"), Some(EventKind::ModelSelect));
        assert_eq!(EventKind::parse("nope"), None);
        // The kinds Ali named are all present.
        for name in ["connect", "browser", "tab", "verification", "login",
                     "discovery", "model-select", "dispatch", "busy", "reply",
                     "tool", "cookie", "error", "gateway", "orchestration",
                     "media", "news", "scanner", "installer"] {
            assert!(EventKind::parse(name).is_some(), "{name}");
        }
    }

    #[test]
    fn secrets_are_redacted_everywhere() {
        let (bugs, path) = temp_monitor("redaction");
        let secrets = [
            "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturepart123456",
            "supersecretpasswordvalue",
            "sessionid=abcdef1234567890abcdef1234567890",
            "Bearer abc123shorttoken",
        ];
        bugs.record("website", "login_failed",
            &format!("auth failed api_key={} token={} password={}",
                     secrets[0], secrets[2], secrets[3]));
        bugs.point(Section::Website, Some("arena"), EventKind::Cookie, "validate",
            Outcome::Failed,
            Some(Cause::new("COOKIE_EXPIRED").with_detail(
                format!("Cookie: {} Authorization: {} url https://x.example/cb?token={} mail ali@example.com",
                        secrets[4], secrets[5], secrets[1]))));
        let event = BugEvent::new(Section::Gateway, EventKind::Gateway, "chat", Phase::Error)
            .cause(Cause::new("UPSTREAM_UNAUTHORIZED"))
            .detail_text("api_key", secrets[0])
            .detail_text("cookie", secrets[4])
            .detail_text("prompt", "my private prompt text here")
            .detail_text("state", "waiting-for-reply")
            .detail_fingerprint("reply", "the model said something private")
            .detail_int("reply_chars", 32);
        bugs.record_event(event).unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        for secret in secrets {
            assert!(!raw.contains(secret), "secret leaked: {secret}\n{raw}");
        }
        for fragment in ["abcdefghijklmnopqrstuvwxyz0123456789", "supersecretpasswordvalue",
                         "abcdef1234567890", "abc123shorttoken", "ali@example.com",
                         "my private prompt", "model said something"] {
            assert!(!raw.contains(fragment), "fragment leaked: {fragment}\n{raw}");
        }
        assert!(raw.contains("[REDACTED]"));
        assert!(raw.contains("***@example.com"));
        assert!(raw.contains("https://x.example/cb"), "url path kept, query dropped: {raw}");
        let events = read_events(&path);
        let details = &events[2]["details"];
        assert_eq!(details["api_key"]["redacted"], true);
        assert!(details["api_key"]["len"].as_u64().unwrap() > 0);
        assert_eq!(details["prompt"]["redacted"], true);
        assert_eq!(details["state"], "waiting-for-reply");
        assert_eq!(details["reply_fingerprint"]["chars"], 32);
        assert_eq!(details["reply_fingerprint"]["sha256_16"].as_str().unwrap().len(), 16);
        assert_eq!(details["reply_chars"], 32);
    }

    #[test]
    fn redact_text_units() {
        assert_eq!(redact_text("plain failure at step 3"), "plain failure at step 3");
        assert!(redact_text("key is sk-abcdefghijklmnopqrstuvwxyz").contains("[REDACTED]"));
        assert_eq!(redact_text("Authorization: Bearer xyz"), "Authorization: Bearer [REDACTED]");
        assert!(redact_text("see https://user:pass@host.example/p?q=1").contains("[REDACTED]@host.example/p"));
        assert!(!redact_text(&"x ".repeat(600)).chars().count() > MAX_TEXT_CHARS + 1);
        assert!(is_sensitive_key("access_token"));
        assert!(is_sensitive_key("prompt"));
        assert!(!is_sensitive_key("prompt_chars"));
        assert!(!is_sensitive_key("state"));
        assert_eq!(sanitize_identifier("gpt-4o-mini"), "gpt-4o-mini");
        assert_eq!(sanitize_identifier("has space"), "has-space");
        assert_eq!(sanitize_identifier("sk-abcdefghijklmnopqrstuvwxyz0123"), "redacted");
    }

    #[test]
    fn wave21_url_password_and_prose_redaction() {
        // P1-2: userinfo + sensitive query together (the live
        // config-error shape), quoted and prefixed forms included.
        for text in [
            "invalid base_url \"https://user:CANARYURLPASS123@example.com/v1?token=CANARYURLQUERY123\"",
            "see https://user:CANARYURLPASS123@example.com/v1?token=CANARYURLQUERY123 now",
            "base_url=https://user:CANARYURLPASS123@example.com/v1?token=CANARYURLQUERY123",
            "(postgres://user:CANARYURLPASS123@db.example/app?sslmode=require)",
            "user:CANARYURLPASS123@host.example/v1?token=CANARYURLQUERY123",
        ] {
            let out = redact_text(text);
            assert!(!out.contains("CANARYURLPASS123"), "{text}: {out}");
            assert!(!out.contains("CANARYURLQUERY123"), "{text}: {out}");
            assert!(out.contains("[REDACTED]@"), "{text}: {out}");
        }
        // Honest prose after a trigger word survives (mangling).
        for text in [
            "telegram token missing",
            "password is required",
            "api key expired; rotate it",
            "per-install admin token required (X-Unified-Token or Authorization: Bearer; get it with: unified admin-token show)",
            "send Authorization: Bearer <token> with the request",
        ] {
            assert_eq!(redact_text(text), text, "{text}");
        }
        // Real credentials after the same triggers still redact.
        assert_eq!(redact_text("password is CANARYPASSVALUE1"),
            "password is [REDACTED]");
        assert_eq!(redact_text("Authorization: Bearer CANARYTOKENVALUE1"),
            "Authorization: Bearer [REDACTED]");
        // NextStep serializes English only; legacy fa still parses.
        let step = NextStep::english("restart the browser");
        let json = serde_json::to_value(&step).unwrap();
        assert_eq!(json, serde_json::json!({"en": "restart the browser"}));
        let legacy: NextStep = serde_json::from_value(
            serde_json::json!({"fa": "old", "en": "restart"})).unwrap();
        assert_eq!(legacy.en, "restart");
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    #[test]
    fn rotation_caps_size_and_keeps_seq_monotonic() {
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-rotation-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.jsonl");
        let bugs = BugMonitor::with_config(BugMonitorConfig {
            path: path.clone(), max_bytes: 1200, max_rotated: 2, sync_on_write: false, sync_interval_ms: 250, sync_on_error: true,
        });
        let mut last_seq = 0;
        for i in 0..30 {
            let seq = bugs.record_event(
                BugEvent::new(Section::Scanner, EventKind::Scanner, "probe", Phase::Finish)
                    .outcome(Outcome::Ok).detail_int("i", i)).unwrap();
            assert!(seq > last_seq, "seq must keep rising across rotation");
            last_seq = seq;
        }
        assert!(std::fs::metadata(&path).unwrap().len() <= 1200 + 400);
        let rotated1 = dir.join("bugs.jsonl.1");
        assert!(rotated1.exists(), "rotated file kept");
        assert!(!dir.join("bugs.jsonl.3").exists(), "oldest beyond cap removed");
        let events = read_events(&path);
        assert!(events.iter().any(|e| e["operation"] == "rotation"),
            "rotation marker present: {events:?}");
        let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn seq_resumes_from_existing_file_and_torn_line_is_isolated() {
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-resume-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.jsonl");
        // Simulate a previous run ending in a crash mid-append (no newline).
        std::fs::write(&path,
            "{\"v\":1,\"seq\":41,\"ts_ms\":1,\"section\":\"news\",\"kind\":\"news\",\"operation\":\"fetch\",\"phase\":\"finish\"}\n{\"v\":1,\"seq\":42,\"ts_ms\":2,\"sect").unwrap();
        let bugs = BugMonitor::with_config(BugMonitorConfig {
            path: path.clone(), max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: 3, sync_on_write: false, sync_interval_ms: 250, sync_on_error: true,
        });
        let seq = bugs.point(Section::News, None, EventKind::News, "fetch", Outcome::Ok, None);
        assert_eq!(seq, 42, "resumes after highest intact seq");
        let summary = bugs.summary(&SummaryFilter::default());
        assert_eq!(summary.malformed_lines, 1, "torn line counted, not fatal");
        assert_eq!(summary.total_events, 2);
        assert_eq!(summary.last_seq, Some(42));
    }

    #[test]
    fn summary_filters_by_section_site_kind_and_errors() {
        let (bugs, _path) = temp_monitor("summary");
        bugs.begin(Section::Website, Some("arena"), EventKind::Dispatch, "chat")
            .error(Cause::new("VERIFICATION_REQUIRED"));
        bugs.begin(Section::Website, Some("gemma"), EventKind::Dispatch, "chat")
            .finish(Outcome::Ok);
        bugs.begin(Section::Gateway, None, EventKind::Gateway, "chat")
            .error(Cause::new("UPSTREAM_TIMEOUT"));
        bugs.point(Section::Media, None, EventKind::Media, "probe", Outcome::Ok, None);
        // An operation left open on purpose (start only).
        bugs.record_event(BugEvent::new(Section::Orchestration, EventKind::Orchestration, "dag", Phase::Start)
            .correlation("c-open-1")).unwrap();

        let all = bugs.summary(&SummaryFilter::default());
        assert_eq!(all.total_events, 8);
        assert_eq!(all.errors, 2);
        assert_eq!(all.by_section["website"], 4);
        assert_eq!(all.by_site["arena"], 2);
        assert_eq!(all.by_kind["dispatch"], 4);
        assert_eq!(all.by_code["VERIFICATION_REQUIRED"], 1);
        assert_eq!(all.open_operations, vec!["c-open-1".to_string()]);
        assert!(all.last_error.is_some());
        assert!(all.render_text().contains("by section"));

        let website = bugs.summary_for_section("website");
        assert_eq!(website.total_events, 4);
        assert_eq!(website.errors, 1);
        assert!(website.by_section.get("gateway").is_none());

        let arena_errors = bugs.summary(&SummaryFilter {
            site: Some("arena".into()), only_errors: true, ..Default::default() });
        assert_eq!(arena_errors.total_events, 1);
        assert_eq!(arena_errors.last_error.unwrap()["cause"]["category"], "verification");

        let since = bugs.summary(&SummaryFilter { since_seq: Some(7), ..Default::default() });
        assert_eq!(since.total_events, 2);
        assert_eq!(since.first_seq, Some(7));
    }

    #[test]
    fn concurrent_writers_never_interleave_or_duplicate_seq() {
        let (bugs, path) = temp_monitor("concurrent");
        let mut handles = Vec::new();
        for t in 0..8 {
            let bugs = bugs.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..25 {
                    bugs.record_event(
                        BugEvent::new(Section::Website, EventKind::Busy, "poll", Phase::Finish)
                            .site("t3-chat").outcome(Outcome::Observed)
                            .detail_int("thread", t).detail_int("i", i)).unwrap();
                }
            }));
        }
        for h in handles { h.join().unwrap(); }
        let events = read_events(&path); // every line parses: no interleaving
        assert_eq!(events.len(), 200);
        let mut seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, (1..=200).collect::<Vec<_>>(), "file order = seq order");
        seqs.dedup();
        assert_eq!(seqs.len(), 200);
    }

    #[test]
    fn legacy_record_shape_still_summarizes_in_validate() {
        let (bugs, _path) = temp_monitor("legacy");
        bugs.record("gateway", "provider_failed", "builtin-echo: boom");
        let summary = crate::validate::summarize_bug_monitor(&bugs).unwrap();
        assert_eq!(summary.parsed, 1);
        assert_eq!(summary.by_section["gateway"], 1);
        assert_eq!(summary.by_code["provider_failed"], 1);
        assert!(summary.first_ts_ms.is_some());
    }

    #[test]
    fn next_step_hints_cover_known_causes_english_only() {
        for code in ["VERIFICATION_REQUIRED", "SIGN_IN_REQUIRED", "COOKIE_EXPIRED",
                     "SITE_REFUSED_HTTP_418", "BROWSER_NOT_FOUND",
                     "BROWSER_MAPPING_REQUIRED", "SITE_BUSY", "UPSTREAM_TIMEOUT",
                     "RATE_LIMITED", "INVALID_CONFIG", "CONNECT_FAILED", "WHATEVER"] {
            let step = next_step_for(code);
            assert!(!step.en.is_empty(), "{code}");
            assert_eq!(step.fa, step.en, "legacy fa field mirrors English for {code}");
            assert!(!step.en.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)),
                "hint must be English-only for {code}: {}", step.en);
        }
        assert_eq!(Cause::new("UPSTREAM_TIMEOUT").category, CauseCategory::Timeout);
        assert!(Cause::new("UPSTREAM_TIMEOUT").retryable);
        assert_eq!(Cause::new("BROWSER_MAPPING_REQUIRED").category, CauseCategory::Mapping);
        assert!(!Cause::new("BROWSER_MAPPING_REQUIRED").retryable);
    }

    #[test]
    fn classification_is_token_based_not_substring() {
        // The old substring classifier misdiagnosed all of these.
        let cases = [
            ("OPERATION_ABANDONED", CauseCategory::Cancelled),
            ("CONNECTION_REFUSED", CauseCategory::Network),
            ("CONNECT_FAILED", CauseCategory::Network),
            ("BROWSER_CAPTCHA_REQUIRED", CauseCategory::Verification),
            ("BROWSER_MAPPING_REQUIRED", CauseCategory::Mapping),
            ("AMBIGUOUS_COMPOSER", CauseCategory::Mapping),
            ("ARENA_TERMS_GATE", CauseCategory::Verification),
            ("ARENA_LOGIN_REQUIRED", CauseCategory::Auth),
            ("COOKIE_DOMAIN_MISMATCH", CauseCategory::Auth),
            ("API_KEY_ENV_MISSING", CauseCategory::Config),
            ("SECRET_IN_CONFIG", CauseCategory::Config),
            ("CDP_PORT_COLLISION", CauseCategory::Browser),
            ("ARENA_RATE_LIMITED", CauseCategory::RateLimited),
            ("GATEWAY_HTTP_401", CauseCategory::Auth),
            ("GATEWAY_HTTP_404", CauseCategory::Mapping),
            ("GATEWAY_HTTP_429", CauseCategory::RateLimited),
            ("GATEWAY_HTTP_502", CauseCategory::Network),
            ("SITE_REFUSED_HTTP_418", CauseCategory::SiteRefused),
            ("TOOL_FAILED", CauseCategory::Tool),
            ("PARSE_FAILED", CauseCategory::Parse),
            ("DISPATCH_NOT_WIRED_IN_RUST", CauseCategory::Internal),
        ];
        for (code, expected) in cases {
            assert_eq!(classify_cause_code(code).category, expected, "{code}");
        }
        // Legacy codes with no root cause are honestly low-confidence.
        let legacy = classify_cause_code("provider_failed");
        assert_eq!(legacy.category, CauseCategory::Unknown);
        assert_eq!(legacy.confidence, ClassificationConfidence::Low);
        assert!(classify_cause_code("GATEWAY_HTTP_429").retryable);
        assert!(!classify_cause_code("GATEWAY_HTTP_401").retryable);
    }

    #[test]
    fn taxonomy_per_section_is_complete_and_audited() {
        for section in Section::ALL {
            assert!(!section.expected_kinds().is_empty(), "{}", section.as_str());
            assert!(section.expects(EventKind::Heartbeat));
            assert!(section.expects(EventKind::Error));
        }
        assert!(Section::Website.expects(EventKind::Verification));
        assert!(Section::Website.expects(EventKind::Stream));
        assert!(!Section::News.expects(EventKind::Login));
        // A mislabelled event is flagged, and silent sections are named.
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1,\"section\":\"news\",\"kind\":\"login\",\"operation\":\"x\",\"phase\":\"error\",\"code\":\"LOGIN_REQUIRED\"}\n",
            "{\"seq\":2,\"ts_ms\":2,\"section\":\"mystery\",\"kind\":\"teleport\",\"operation\":\"y\",\"phase\":\"finish\"}\n",
        );
        let summary = summarize_events(text, &SummaryFilter::default());
        assert_eq!(summary.taxonomy_violations["news/login"], 1);
        assert_eq!(summary.taxonomy_violations["mystery/teleport"], 1);
        assert!(summary.sections_missing.contains(&"website".to_string()));
        assert!(!summary.sections_missing.contains(&"news".to_string()));
        let fa = summary.render_text_fa();
        assert!(fa.contains("blind spots"), "{fa}"); assert_eq!(fa, summary.render_text());
        assert!(summary.render_bilingual().contains("blind spots"));
    }

    #[test]
    fn causality_chain_resolves_root_cause() {
        let (bugs, path) = temp_monitor("causality");
        let root = bugs.begin(Section::Gateway, None, EventKind::Gateway, "openai_chat");
        let mid = root.child(Section::Orchestration, None, EventKind::Orchestration, "agent_step");
        let leaf = mid.child(Section::Website, Some("arena"), EventKind::Dispatch, "chat");
        assert_eq!(leaf.parent_correlation_id(), Some(mid.correlation_id()));
        leaf.error(Cause::new("VERIFICATION_REQUIRED"));
        mid.error(Cause::new("TOOL_FAILED"));
        root.error(Cause::new("GATEWAY_HTTP_502"));
        let text = std::fs::read_to_string(&path).unwrap();
        let audit = audit_events(&text, None, 60_000);
        assert_eq!(audit.chains.len(), 3);
        let leaf_chain = audit.chains.iter()
            .find(|c| c.operation == "chat").unwrap();
        assert_eq!(leaf_chain.depth, 2);
        // Deepest errored ancestor is the gateway root itself... chain
        // walk: leaf's root is the gateway code (deepest ancestor).
        assert_eq!(leaf_chain.root_cause_code.as_deref(), Some("GATEWAY_HTTP_502"));
        assert_eq!(audit.summary.root_causes["GATEWAY_HTTP_502"], 3);
        assert_eq!(audit.summary.by_category["verification"], 1);
        assert!(audit.summary.orphan_parents.is_empty());
    }

    #[test]
    fn audit_detects_gaps_duplicates_orphans_and_stale() {
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"website\",\"kind\":\"heartbeat\",\"operation\":\"heartbeat\",\"phase\":\"finish\"}\n",
            "{\"seq\":2,\"ts_ms\":2000,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c1\"}\n",
            // seq 3,4 missing; duplicate seq 5; orphan close c9; ts regresses
            "{\"seq\":5,\"ts_ms\":3000,\"section\":\"website\",\"kind\":\"reply\",\"operation\":\"chat\",\"phase\":\"finish\",\"correlation_id\":\"c9\"}\n",
            "{\"seq\":5,\"ts_ms\":2500,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"chat\",\"phase\":\"error\",\"correlation_id\":\"c2\",\"code\":\"provider_failed\"}\n",
        );
        let audit = audit_events(text, Some(1_000_000), 60_000);
        assert!(!audit.healthy);
        assert_eq!(audit.summary.seq_gaps, vec![[3, 4]]);
        assert_eq!(audit.summary.seq_gap_count, 2);
        assert_eq!(audit.summary.duplicate_seqs, vec![5]);
        assert_eq!(audit.summary.orphan_closes,
            vec!["c2".to_string(), "c9".to_string()]);
        assert_eq!(audit.summary.ts_regressions, 1);
        assert_eq!(audit.summary.low_confidence_causes["provider_failed"], 1);
        // c1 started at 2000, anchor 1_000_000: stale/hung.
        assert_eq!(audit.stale_open_operations.len(), 1);
        assert_eq!(audit.stale_open_operations[0].correlation_id, "c1");
        // Only website heartbeated (long ago): every section is stale.
        assert!(audit.stale_heartbeat_sections.contains(&"website".to_string()));
        assert!(audit.stale_heartbeat_sections.contains(&"scanner".to_string()));
        assert!(audit.verdict_fa.contains("blind spots")); assert_eq!(audit.verdict_fa, audit.verdict_en);
        assert!(audit.render_bilingual().contains("blind spots"));
    }

    #[test]
    fn expected_vs_actual_finds_missing_events() {
        let (bugs, path) = temp_monitor("expected");
        bugs.begin(Section::Website, Some("gemma"), EventKind::Dispatch, "chat")
            .finish(Outcome::Ok);
        let text = std::fs::read_to_string(&path).unwrap();
        let missing = audit_expected(&text, &[
            ExpectedEvent::new("website", "dispatch", "chat"),
            ExpectedEvent::new("website", "reply", "chat"),
            ExpectedEvent::new("website", "dispatch", "chat").at_least(3),
        ]);
        // dispatch start+finish = 2 < 3, reply never recorded.
        assert_eq!(missing.len(), 2);
        assert!(missing.iter().any(|e| e.kind == "reply"));
    }

    #[test]
    fn self_check_records_its_own_blind_spot() {
        let (bugs, path) = temp_monitor("selfcheck");
        bugs.record("gateway", "provider_failed", "echo: boom");
        let audit = bugs.self_check(Section::Core, 60_000);
        assert!(!audit.healthy, "low-confidence legacy cause = blind spot");
        let events = read_events(&path);
        assert!(events.iter().any(|e| e["kind"] == "heartbeat"));
        let marker = events.iter().find(|e| e["operation"] == "self-check").unwrap();
        assert_eq!(marker["code"], "MONITOR_BLIND_SPOT");
        assert_eq!(marker["details"]["low_confidence_causes"], 1);
        assert!(marker["next_step"]["en"].as_str().unwrap().len() > 10);
    }

    #[test]
    fn redaction_proofs_message_text_and_side_channels() {
        let (bugs, path) = temp_monitor("redaction2");
        let event = BugEvent::new(Section::Website, EventKind::Dispatch, "chat", Phase::Error)
            .site("arena")
            .account_slot(99) // invalid slot must not be written
            .cause(Cause::new("LOGIN_REQUIRED")
                .with_detail("password is hunter2value otp: 123456 card 4111-1111-1111-1111 \
                              key=abc123secret auth=zzz999 cb?token=qqq111"))
            .next_step(NextStep::english("send token=abc123secret please"))
            // Innocuous key, but the value is a whole message sentence.
            .detail_text("state", "the user privately asked about their salary and debts today")
            .detail_text("auth", "zzz999")
            .detail_text("x-api-key", "abc123secret")
            .detail_text("author", "ali")
            .detail_fingerprint("prompt", "my private prompt text here");
        bugs.record_event(event).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        for leaked in ["hunter2value", "4111", "abc123secret", "zzz999",
                       "qqq111", "sk-abcdefghijklmnopqrstuvwxyz0123",
                       "privately asked", "salary", "my private prompt"] {
            assert!(!raw.contains(leaked), "leaked {leaked}:\n{raw}");
        }
        let events = read_events(&path);
        assert!(events[0].get("account_slot").is_none(), "slot 99 refused");
        assert_eq!(events[0]["details"]["state"]["redacted"], true);
        assert_eq!(events[0]["details"]["state"]["reason"], "message-text-guard");
        assert_eq!(events[0]["details"]["auth"]["redacted"], true);
        assert_eq!(events[0]["details"]["author"], "ali");
        assert_eq!(events[0]["cause"]["confidence"], "high");
        assert!(is_sensitive_key("auth") && is_sensitive_key("x-api-key"));
        assert!(!is_sensitive_key("author") && !is_sensitive_key("keyboard"));
        assert_eq!(sanitize_identifier("ali@example.com"), "redacted");
        assert_eq!(sanitize_identifier("one two three four"), "redacted");
        assert_eq!(redact_text("password is hunter2value"), "password is [REDACTED]");
    }

    #[test]
    fn injected_faults_identify_exact_root_cause() {
        // Ground truth injected per fault; the monitor must name the
        // exact root cause (not a neighbouring one) with confidence,
        // retryable, and a fa/en next step specific to that cause.
        let (bugs, path) = temp_monitor("injected");
        // Provider 429 via the simple per-event API.
        bugs.event(Section::Gateway, None, EventKind::Gateway, "chat",
                   Outcome::Failed, Some("PROVIDER_HTTP_429"));
        // Quota exhaustion is rate-limited too, but a distinct rule.
        bugs.event(Section::Gateway, None, EventKind::Gateway, "chat",
                   Outcome::Failed, Some("PROVIDER_QUOTA_EXCEEDED"));
        // Vague code + explicit status: the status is the root cause.
        bugs.point(Section::Gateway, None, EventKind::Gateway, "chat",
                   Outcome::Failed,
                   Some(Cause::new("PROVIDER_FAILED").with_http_status(429)));
        // Timeout (paired guard, error_code API).
        bugs.begin(Section::Gateway, None, EventKind::Dispatch, "chat")
            .error_code("UPSTREAM_TIMEOUT");
        // Auth 401, and selector drift on a website dispatch.
        bugs.event(Section::Gateway, None, EventKind::Gateway, "chat",
                   Outcome::Failed, Some("PROVIDER_HTTP_401"));
        bugs.begin(Section::Website, Some("arena"), EventKind::Dispatch, "chat")
            .error_code("SELECTOR_DRIFT");
        bugs.event(Section::Website, Some("arena"), EventKind::Dispatch, "chat",
                   Outcome::Failed, Some("SELECTOR_NOT_FOUND"));

        let events = read_events(&path);
        let errors: Vec<&serde_json::Value> = events.iter()
            .filter(|e| e["phase"] == "error").collect();
        assert_eq!(errors.len(), 7);
        // (code, category, confidence, matched_rule, retryable, fa fragment)
        let expected = [
            ("PROVIDER_HTTP_429", "rate-limited", "high", "http-429", true, "quota"),
            ("PROVIDER_QUOTA_EXCEEDED", "rate-limited", "high", "token:quota", true, "quota"),
            ("PROVIDER_FAILED", "rate-limited", "high", "http-429", true, "quota"),
            ("UPSTREAM_TIMEOUT", "timeout", "high", "token:timeout", true, "timed out"),
            ("PROVIDER_HTTP_401", "auth", "high", "http-401", false, "sign in"),
            ("SELECTOR_DRIFT", "mapping", "high", "token:selector-drift", false, "re-mapping"),
            ("SELECTOR_NOT_FOUND", "mapping", "high", "token:selector-drift", false, "re-mapping"),
        ];
        for (event, (code, category, confidence, rule, retryable, fa)) in
            errors.iter().zip(expected) {
            assert_eq!(event["cause"]["code"], code);
            assert_eq!(event["cause"]["category"], category, "{code}");
            assert_eq!(event["cause"]["confidence"], confidence, "{code}");
            assert_eq!(event["cause"]["matched_rule"], rule, "{code}");
            assert_eq!(event["cause"]["retryable"], retryable, "{code}");
            assert!(event["next_step"]["en"].as_str().unwrap().contains(fa),
                "{code} en next step: {}", event["next_step"]["en"]);
            assert!(!event["next_step"]["en"].as_str().unwrap().is_empty(), "{code}");
        }
        assert_eq!(errors[0]["cause"]["http_status"], 429);
        assert_eq!(errors[2]["cause"]["http_status"], 429);
        assert_eq!(errors[4]["cause"]["http_status"], 401);
        // Paired faults carry duration; the audit trusts this file:
        // every root cause named, none low-confidence, no pairing gaps.
        assert!(errors[3].get("duration_ms").is_some());
        assert!(errors[5].get("duration_ms").is_some());
        let text = std::fs::read_to_string(&path).unwrap();
        let audit = audit_events(&text, None, 60_000);
        assert!(audit.healthy, "{}", audit.verdict_en);
        assert_eq!(audit.summary.by_category["rate-limited"], 3);
        assert_eq!(audit.summary.by_category["timeout"], 1);
        assert_eq!(audit.summary.by_category["auth"], 1);
        assert_eq!(audit.summary.by_category["mapping"], 2);
        assert!(audit.summary.low_confidence_causes.is_empty());
        // Neighbouring causes stay distinct at the classifier level too.
        assert_eq!(classify_cause_code("SITE_REFUSED_HTTP_418").category,
                   CauseCategory::SiteRefused);
        assert_eq!(classify_cause_code("PROVIDER_HTTP_403").confidence,
                   ClassificationConfidence::Medium);
        assert_eq!(Cause::new("WHATEVER").category(CauseCategory::Auth)
                       .classification().matched_rule,
                   "caller:category-override");
    }

    #[test]
    fn pairing_audit_catches_duplicate_mismatch_and_duration_faults() {
        let text = concat!(
            // c1: clean pair.
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c1\"}\n",
            "{\"seq\":2,\"ts_ms\":1100,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"finish\",\"correlation_id\":\"c1\",\"duration_ms\":100}\n",
            // c2: closed twice.
            "{\"seq\":3,\"ts_ms\":1200,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c2\"}\n",
            "{\"seq\":4,\"ts_ms\":1300,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"finish\",\"correlation_id\":\"c2\",\"duration_ms\":100}\n",
            "{\"seq\":5,\"ts_ms\":1400,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"error\",\"correlation_id\":\"c2\",\"duration_ms\":200,\"code\":\"UPSTREAM_TIMEOUT\"}\n",
            // c3: close before its start (order-aware orphan).
            "{\"seq\":6,\"ts_ms\":1500,\"section\":\"website\",\"kind\":\"reply\",\"operation\":\"chat\",\"phase\":\"finish\",\"correlation_id\":\"c3\",\"duration_ms\":10}\n",
            "{\"seq\":7,\"ts_ms\":1600,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c3\"}\n",
            // c4: close describes a different operation than its start.
            "{\"seq\":8,\"ts_ms\":1700,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c4\"}\n",
            "{\"seq\":9,\"ts_ms\":1800,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"other\",\"phase\":\"finish\",\"correlation_id\":\"c4\",\"duration_ms\":100}\n",
            // c5: correlated close with no duration.
            "{\"seq\":10,\"ts_ms\":1900,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c5\"}\n",
            "{\"seq\":11,\"ts_ms\":2000,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"finish\",\"correlation_id\":\"c5\"}\n",
            // c6: duration wildly disagrees with the timestamp delta.
            "{\"seq\":12,\"ts_ms\":2100,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c6\"}\n",
            "{\"seq\":13,\"ts_ms\":2200,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat\",\"phase\":\"finish\",\"correlation_id\":\"c6\",\"duration_ms\":60000}\n",
        );
        let audit = audit_events(text, Some(2_300), 60_000);
        let s = &audit.summary;
        assert_eq!(s.duplicate_closes, vec!["c2".to_string()]);
        assert_eq!(s.orphan_closes, vec!["c3".to_string()]);
        assert_eq!(s.mismatched_closes, vec!["c4".to_string()]);
        assert_eq!(s.missing_duration_closes, vec!["c5".to_string()]);
        assert_eq!(s.duration_mismatch_closes, vec!["c6".to_string()]);
        assert!(!audit.healthy);
        assert!(audit.verdict_en.contains("pairing violation"), "{}", audit.verdict_en);
        assert!(audit.verdict_fa.contains("pairing"), "{}", audit.verdict_fa);
    }

    #[test]
    fn self_check_expected_self_records_missing_ground_truth() {
        let (bugs, path) = temp_monitor("selfcheck-expected");
        bugs.begin(Section::Website, Some("gemma"), EventKind::Dispatch, "chat")
            .finish(Outcome::Ok);
        // Ground truth: a reply really happened, but was never recorded.
        let (audit, missing) = bugs.self_check_expected(Section::Website, 60_000, &[
            ExpectedEvent::new("website", "dispatch", "chat"),
            ExpectedEvent::new("website", "reply", "chat"),
        ]);
        assert!(audit.healthy, "file itself is consistent: {}", audit.verdict_en);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].kind, "reply");
        let events = read_events(&path);
        let marker = events.iter().find(|e| e["operation"] == "self-check").unwrap();
        assert_eq!(marker["code"], "MONITOR_MISSING_EXPECTED_EVENT");
        assert_eq!(marker["cause"]["category"], "internal");
        assert_eq!(marker["cause"]["confidence"], "high");
        assert_eq!(marker["details"]["missing_expected"], 1);
        assert_eq!(marker["details"]["missing_kind"], "reply");
        assert!(marker["next_step"]["en"].as_str().unwrap().contains("monitor"));
        // The marker must not itself be a low-confidence blind spot.
        let summary = bugs.summary(&SummaryFilter::default());
        assert!(summary.low_confidence_causes.is_empty(), "{:?}",
                summary.low_confidence_causes);
        assert_eq!(classify_cause_code("MONITOR_BLIND_SPOT").category,
                   CauseCategory::Internal);
        assert_eq!(classify_cause_code("MONITOR_BLIND_SPOT").confidence,
                   ClassificationConfidence::High);
    }

    #[test]
    fn write_failure_is_counted_and_self_recorded_on_recovery() {
        // Path blocked by a directory: appends fail, misses are counted.
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-writefail-{}", std::process::id(), now_ms()));
        let path = dir.join("bugs.jsonl");
        std::fs::create_dir_all(&path).unwrap(); // bugs.jsonl is a directory
        let bugs = BugMonitor::with_config(BugMonitorConfig {
            path: path.clone(), max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: 3, sync_on_write: false, sync_interval_ms: 250, sync_on_error: true,
        });
        assert!(bugs.record_event(
            BugEvent::new(Section::News, EventKind::News, "fetch", Phase::Finish)
                .outcome(Outcome::Ok)).is_err());
        assert_eq!(bugs.missed_writes(), 1);
        // Unblock: the next successful append self-records the miss.
        std::fs::remove_dir(&path).unwrap();
        bugs.event(Section::News, None, EventKind::News, "fetch", Outcome::Ok, None);
        assert_eq!(bugs.missed_writes(), 0);
        let events = read_events(&path);
        assert_eq!(events.len(), 2, "{events:?}");
        let marker = events.iter().find(|e| e["operation"] == "write-failed").unwrap();
        assert_eq!(marker["code"], "MONITOR_WRITE_FAILED");
        assert_eq!(marker["cause"]["category"], "internal");
        assert_eq!(marker["cause"]["confidence"], "high");
        assert_eq!(marker["details"]["missed_writes"], 1);
        assert!(marker["next_step"]["en"].as_str().unwrap().contains("monitor"));
    }

    #[test]
    fn stream_fault_classification_is_exact_for_canonical_and_aliases() {
        // (fault, category, rule, retryable, outcome, aliases)
        let table: [(StreamFault, CauseCategory, &str, bool, Outcome, &[&str]); 7] = [
            (StreamFault::ClientDisconnect, CauseCategory::Cancelled,
             "stream:client-disconnect", false, Outcome::Abandoned,
             &["CLIENT_DISCONNECTED_MID_STREAM", "DOWNSTREAM_DISCONNECT",
               "CLIENT_DISCONNECTED"]),
            (StreamFault::UpstreamMidStream, CauseCategory::Network,
             "stream:upstream-mid-stream", true, Outcome::Failed,
             &["UPSTREAM_MID_STREAM_ERROR", "STREAM_TRUNCATED",
               "UPSTREAM_STREAM_EOF", "STREAM_UPSTREAM_MID_STREAM_HTTP_502"]),
            (StreamFault::BackpressureStall, CauseCategory::Busy,
             "stream:backpressure-stall", true, Outcome::Busy,
             &["BACKPRESSURE_STALL", "STREAM_BACKPRESSURE_TIMEOUT"]),
            (StreamFault::FirstChunkTimeout, CauseCategory::Timeout,
             "stream:first-chunk-timeout", true, Outcome::Timeout,
             &["FIRST_CHUNK_TIMEOUT", "FIRST_TOKEN_TIMEOUT", "TTFT_TIMEOUT"]),
            (StreamFault::TranslationDrift, CauseCategory::Mapping,
             "stream:translation-drift", false, Outcome::Failed,
             &["TRANSLATION_DRIFT", "SSE_TRANSLATION_MISMATCH"]),
            (StreamFault::StreamStall, CauseCategory::Timeout,
             "stream:stall", true, Outcome::Timeout,
             &["STREAM_IDLE_TIMEOUT", "STREAM_STALLED"]),
            (StreamFault::MissingTerminal, CauseCategory::Internal,
             "stream:missing-terminal", false, Outcome::Abandoned,
             &["STREAM_NO_TERMINAL_EVENT", "TERMINAL_EVENT_MISSING"]),
        ];
        let mut labels_fa = HashSet::new();
        let mut labels_en = HashSet::new();
        for (fault, category, rule, retryable, outcome, aliases) in table {
            assert_eq!(fault.category(), category, "{fault:?}");
            assert_eq!(fault.matched_rule(), rule, "{fault:?}");
            assert_eq!(fault.retryable(), retryable, "{fault:?}");
            assert_eq!(fault.outcome(), outcome, "{fault:?}");
            assert!(!fault.label_fa().is_empty() && !fault.label_en().is_empty());
            assert!(labels_fa.insert(fault.label_fa()), "fa labels distinct");
            assert!(labels_en.insert(fault.label_en()), "en labels distinct");
            assert!(!fault.next_step().fa.is_empty());
            assert!(!fault.next_step().en.is_empty());
            assert_eq!(next_step_for(fault.code()), fault.next_step(), "{fault:?}");
            for code in std::iter::once(fault.code()).chain(aliases.iter().copied()) {
                assert_eq!(StreamFault::from_code(code), Some(fault), "{code}");
                let classified = classify_cause_code(code);
                assert_eq!(classified.category, category, "{code}");
                assert_eq!(classified.matched_rule, rule, "{code}");
                assert_eq!(classified.retryable, retryable, "{code}");
                assert_eq!(classified.confidence,
                           ClassificationConfidence::High, "{code}");
                let cause = Cause::new(code);
                assert_eq!(cause.category, category, "{code}");
                assert_eq!(next_step_for_cause(&cause), fault.next_step(), "{code}");
            }
            let cause = Cause::stream_fault(fault);
            assert_eq!(cause.code, fault.code());
            assert_eq!(cause.classification().matched_rule, rule);
        }
        // HTTP status is evidence, never a rename of a stream fault.
        let drift = Cause::stream_fault(StreamFault::TranslationDrift)
            .with_http_status(502);
        assert_eq!(drift.category, CauseCategory::Mapping);
        assert_eq!(drift.classification().matched_rule, "stream:translation-drift");
        assert_eq!(drift.classification().http_status, Some(502));
        assert_eq!(next_step_for_cause(&drift),
                   StreamFault::TranslationDrift.next_step());
        let upstream = classify_cause_code("STREAM_UPSTREAM_MID_STREAM_HTTP_502");
        assert_eq!(upstream.http_status, Some(502));
        // Neighbouring non-stream causes keep their own exact rules.
        assert_eq!(classify_cause_code("SELECTOR_DRIFT").matched_rule,
                   "token:selector-drift");
        assert_eq!(classify_cause_code("UPSTREAM_TIMEOUT").matched_rule,
                   "token:timeout");
        assert_eq!(classify_cause_code("OPERATION_ABANDONED").matched_rule,
                   "token:cancelled");
        assert_eq!(StreamFault::from_code("UPSTREAM_TIMEOUT"), None);
        assert_eq!(StreamFault::from_code("PROVIDER_HTTP_429"), None);
    }

    #[test]
    fn stream_lifecycle_kinds_taxonomy_and_phase() {
        for (kind, name) in [
            (EventKind::StreamOpen, "stream-open"),
            (EventKind::StreamFirstChunk, "stream-first-chunk"),
            (EventKind::StreamChunk, "stream-chunk"),
            (EventKind::StreamStall, "stream-stall"),
            (EventKind::StreamEnd, "stream-end"),
        ] {
            assert_eq!(kind.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(kind));
            assert!(kind.is_stream_lifecycle());
            for section in [Section::Gateway, Section::Website,
                            Section::Orchestration] {
                assert!(section.expects(kind), "{section:?} {name}");
            }
            assert!(!Section::Media.expects(kind), "media {name}");
            assert!(!Section::News.expects(kind), "news {name}");
        }
        assert!(EventKind::StreamFirstChunk.is_stream_progress());
        assert!(EventKind::StreamChunk.is_stream_progress());
        assert!(EventKind::StreamStall.is_stream_progress());
        assert!(EventKind::StreamEnd.is_stream_terminal());
        assert!(!EventKind::StreamChunk.is_stream_terminal());
        assert_eq!(Phase::Progress.as_str(), "progress");
        assert_eq!(Phase::parse("progress"), Some(Phase::Progress));
        assert!(!Phase::Progress.is_terminal());
        assert!(Phase::Finish.is_terminal() && Phase::Error.is_terminal());
    }

    #[test]
    fn fault_injection_stream_guard_exact_root_causes() {
        // Monitor-level fault injection: inject every stream fault
        // through the real guard, then compare the monitor's findings
        // against the injected ground truth, particle by particle.
        let (bugs, path) = temp_monitor("stream-fault-injection");
        // One clean stream.
        let mut clean = bugs.begin_stream(Section::Gateway, None, "chat-stream")
            .model("test-model");
        clean.first_chunk(12);
        clean.chunk(30);
        clean.finish();
        // Every fault, exactly once.
        for fault in StreamFault::ALL {
            let mut stream = bugs.begin_stream(Section::Gateway, None, "chat-stream");
            if fault != StreamFault::FirstChunkTimeout {
                stream.first_chunk(8);
                stream.chunk(16);
            }
            match fault {
                StreamFault::BackpressureStall =>
                    { stream.backpressure_stall(65_536, 2_000); }
                StreamFault::StreamStall =>
                    { stream.upstream_stall(15_000); }
                _ => {}
            }
            if fault == StreamFault::MissingTerminal {
                drop(stream); // no terminal call: self-recorded miss
            } else {
                stream.fail(fault);
            }
        }
        let events = read_events(&path);
        let terminals: Vec<&serde_json::Value> = events.iter()
            .filter(|e| e["kind"] == "stream-end").collect();
        assert_eq!(terminals.len(), 8, "{events:?}");
        assert_eq!(terminals[0]["phase"], "finish");
        assert_eq!(terminals[0]["outcome"], "ok");
        assert_eq!(terminals[0]["details"]["chunks"], 2);
        assert_eq!(terminals[0]["details"]["bytes_total"], 42);
        assert!(terminals[0]["details"]["ttft_ms"].is_number());
        // (fault, fa fragment, en fragment) in injection order.
        let expected = [
            (StreamFault::ClientDisconnect, "client closed", "client closed"),
            (StreamFault::UpstreamMidStream, "cut off mid-reply", "cut off mid-reply"),
            (StreamFault::BackpressureStall, "reads too slowly", "reads too slowly"),
            (StreamFault::FirstChunkTimeout, "first chunk", "first chunk"),
            (StreamFault::TranslationDrift, "event shape changed", "event shape changed"),
            (StreamFault::StreamStall, "went silent", "went silent"),
            (StreamFault::MissingTerminal, "never emitted its terminal",
             "never emitted its terminal"),
        ];
        for (event, (fault, fa, en)) in terminals[1..].iter().zip(expected) {
            assert_eq!(event["phase"], "error", "{fault:?}");
            assert_eq!(event["code"], fault.code(), "{fault:?}");
            assert_eq!(event["outcome"], fault.outcome().as_str(), "{fault:?}");
            assert_eq!(event["cause"]["category"],
                       fault.category().as_str(), "{fault:?}");
            assert_eq!(event["cause"]["confidence"], "high", "{fault:?}");
            assert_eq!(event["cause"]["matched_rule"],
                       fault.matched_rule(), "{fault:?}");
            assert_eq!(event["cause"]["retryable"], fault.retryable(), "{fault:?}");
            assert_eq!(event["details"]["stream_fault"], fault.code(), "{fault:?}");
            assert!(event["next_step"]["en"].as_str().unwrap().contains(fa),
                "{fault:?} en: {}", event["next_step"]["en"]);
            assert!(event["next_step"]["en"].as_str().unwrap().contains(en),
                "{fault:?} en: {}", event["next_step"]["en"]);
            assert!(event["duration_ms"].is_number(), "{fault:?}");
        }
        // Stall observations are progress, not errors/closes.
        let stalls: Vec<&serde_json::Value> = events.iter()
            .filter(|e| e["kind"] == "stream-stall").collect();
        assert_eq!(stalls.len(), 2);
        assert!(stalls.iter().all(|e| e["phase"] == "progress"
            && e["outcome"] == "observed"));
        assert_eq!(stalls[0]["details"]["buffered_bytes"], 65_536);
        assert_eq!(stalls[0]["details"]["stall_ms"], 2_000);
        // Audit vs ground truth: monitor found exactly what was injected.
        let text = std::fs::read_to_string(&path).unwrap();
        let audit = audit_events(&text, None, 60_000);
        assert!(audit.healthy, "{}", audit.verdict_en);
        let s = &audit.summary;
        assert_eq!(s.streams_opened, 8);
        assert_eq!(s.streams_terminal, 8);
        assert!(s.streams_without_terminal.is_empty(), "{:?}",
                s.streams_without_terminal);
        assert!(s.streams_missing_terminal.is_empty());
        assert!(s.streams_missing_open.is_empty());
        assert!(s.duplicate_stream_terminals.is_empty());
        assert!(s.open_operations.is_empty());
        assert!(s.duplicate_closes.is_empty(), "{:?}", s.duplicate_closes);
        assert!(s.mismatched_closes.is_empty(), "{:?}", s.mismatched_closes);
        assert!(s.low_confidence_causes.is_empty());
        assert_eq!(s.errors, 7);
        for fault in StreamFault::ALL {
            assert_eq!(s.root_causes.get(fault.code()), Some(&1),
                "root cause {}", fault.code());
        }
        assert_eq!(s.by_category["cancelled"], 1);
        assert_eq!(s.by_category["network"], 1);
        assert_eq!(s.by_category["busy"], 1);
        assert_eq!(s.by_category["timeout"], 2);
        assert_eq!(s.by_category["mapping"], 1);
        assert_eq!(s.by_category["internal"], 1);
        assert!(audit.streams_missing_terminal.is_empty());
    }

    #[test]
    fn stream_progress_and_child_causality_do_not_break_pairing() {
        let (bugs, path) = temp_monitor("stream-pairing");
        let parent = bugs.begin(Section::Gateway, None, EventKind::Gateway,
                                "chat-completion");
        let parent_id = parent.correlation_id().to_string();
        let mut stream = bugs.begin_stream_child(
            Section::Gateway, None, "chat-stream", &parent_id);
        stream.first_chunk(4);
        for _ in 0..5 { stream.record_chunk(10); }
        stream.progress();
        stream.chunk(6);
        stream.upstream_stall(900);
        assert_eq!(stream.chunks(), 7);
        assert_eq!(stream.bytes_total(), 60);
        stream.fail(StreamFault::ClientDisconnect);
        parent.finish(Outcome::Ok);
        let text = std::fs::read_to_string(&path).unwrap();
        let audit = audit_events(&text, None, 60_000);
        assert!(audit.healthy, "{}", audit.verdict_en);
        assert!(audit.summary.open_operations.is_empty());
        assert!(audit.summary.duplicate_closes.is_empty());
        assert!(audit.summary.mismatched_closes.is_empty());
        assert!(audit.summary.missing_duration_closes.is_empty());
        let chain = audit.chains.iter()
            .find(|c| c.kind == "stream-open").unwrap();
        assert_eq!(chain.depth, 1);
        assert_eq!(chain.root_cause_code.as_deref(),
                   Some("STREAM_CLIENT_DISCONNECT"));
        assert_eq!(audit.summary.by_kind["stream-chunk"], 2);
        assert_eq!(audit.summary.by_phase["progress"], 4);
    }

    #[test]
    fn missing_terminal_detection_stale_closed_young_and_duplicate() {
        // s1: opened, progressed, then silence (stale at audit time).
        // s2: opened, then closed by a non-stream terminal, no stream-end.
        // s3: clean lifecycle.
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"gateway\",\"kind\":\"stream-open\",\"operation\":\"chat-stream\",\"phase\":\"start\",\"correlation_id\":\"s1\"}\n",
            "{\"seq\":2,\"ts_ms\":1100,\"section\":\"gateway\",\"kind\":\"stream-first-chunk\",\"operation\":\"chat-stream\",\"phase\":\"progress\",\"correlation_id\":\"s1\",\"duration_ms\":100}\n",
            "{\"seq\":3,\"ts_ms\":1200,\"section\":\"gateway\",\"kind\":\"stream-chunk\",\"operation\":\"chat-stream\",\"phase\":\"progress\",\"correlation_id\":\"s1\",\"duration_ms\":200}\n",
            "{\"seq\":4,\"ts_ms\":100000,\"section\":\"gateway\",\"kind\":\"stream-open\",\"operation\":\"chat-stream\",\"phase\":\"start\",\"correlation_id\":\"s2\"}\n",
            "{\"seq\":5,\"ts_ms\":100100,\"section\":\"gateway\",\"kind\":\"stream-chunk\",\"operation\":\"chat-stream\",\"phase\":\"progress\",\"correlation_id\":\"s2\",\"duration_ms\":100}\n",
            "{\"seq\":6,\"ts_ms\":100200,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"chat-stream\",\"phase\":\"finish\",\"correlation_id\":\"s2\",\"duration_ms\":200}\n",
            "{\"seq\":7,\"ts_ms\":100300,\"section\":\"gateway\",\"kind\":\"stream-open\",\"operation\":\"chat-stream\",\"phase\":\"start\",\"correlation_id\":\"s3\"}\n",
            "{\"seq\":8,\"ts_ms\":100400,\"section\":\"gateway\",\"kind\":\"stream-end\",\"operation\":\"chat-stream\",\"phase\":\"finish\",\"correlation_id\":\"s3\",\"duration_ms\":100,\"outcome\":\"ok\"}\n",
        );
        let audit = audit_events(text, Some(101_000), 60_000);
        let s = &audit.summary;
        assert_eq!(s.streams_opened, 3);
        assert_eq!(s.streams_terminal, 1);
        assert_eq!(s.streams_without_terminal,
                   vec!["s1".to_string(), "s2".to_string()]);
        // Proven from the slice alone: only s2 (closed without stream-end).
        assert_eq!(s.streams_missing_terminal, vec!["s2".to_string()]);
        // Audit adds stale s1; clean s3 is never blamed.
        let missing: Vec<&str> = audit.streams_missing_terminal.iter()
            .map(|op| op.correlation_id.as_str()).collect();
        assert_eq!(missing, vec!["s1", "s2"]);
        assert!(!audit.healthy);
        assert!(audit.verdict_en.contains("missing terminal"), "{}",
                audit.verdict_en);
        assert!(audit.verdict_fa.contains("missing terminal"), "{}",
                audit.verdict_fa);
        assert!(s.render_bilingual().contains("missing terminal"));
        // A young in-flight stream is without-terminal but NOT missing:
        // the audit must not blame a stream still legitimately running.
        let young = concat!(
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"gateway\",\"kind\":\"stream-open\",\"operation\":\"chat-stream\",\"phase\":\"start\",\"correlation_id\":\"s4\"}\n",
            "{\"seq\":2,\"ts_ms\":1100,\"section\":\"gateway\",\"kind\":\"stream-chunk\",\"operation\":\"chat-stream\",\"phase\":\"progress\",\"correlation_id\":\"s4\",\"duration_ms\":100}\n",
        );
        let audit = audit_events(young, Some(2_000), 60_000);
        assert_eq!(audit.summary.streams_without_terminal,
                   vec!["s4".to_string()]);
        assert!(audit.streams_missing_terminal.is_empty());
        assert!(audit.healthy, "{}", audit.verdict_en);
        // Terminal without open, and duplicate terminal.
        let broken = concat!(
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"gateway\",\"kind\":\"stream-end\",\"operation\":\"chat-stream\",\"phase\":\"error\",\"correlation_id\":\"s5\",\"duration_ms\":10,\"code\":\"STREAM_UPSTREAM_MID_STREAM_ERROR\"}\n",
            "{\"seq\":2,\"ts_ms\":1100,\"section\":\"gateway\",\"kind\":\"stream-open\",\"operation\":\"chat-stream\",\"phase\":\"start\",\"correlation_id\":\"s6\"}\n",
            "{\"seq\":3,\"ts_ms\":1200,\"section\":\"gateway\",\"kind\":\"stream-end\",\"operation\":\"chat-stream\",\"phase\":\"finish\",\"correlation_id\":\"s6\",\"duration_ms\":100}\n",
            "{\"seq\":4,\"ts_ms\":1300,\"section\":\"gateway\",\"kind\":\"stream-end\",\"operation\":\"chat-stream\",\"phase\":\"error\",\"correlation_id\":\"s6\",\"duration_ms\":200,\"code\":\"STREAM_CLIENT_DISCONNECT\"}\n",
        );
        let audit = audit_events(broken, Some(2_000), 60_000);
        assert_eq!(audit.summary.streams_missing_open,
                   vec!["s5".to_string()]);
        assert_eq!(audit.summary.duplicate_stream_terminals,
                   vec!["s6".to_string()]);
        assert!(audit.summary.orphan_closes.contains(&"s5".to_string()));
        assert!(audit.summary.duplicate_closes.contains(&"s6".to_string()));
        assert!(!audit.healthy);
    }

    #[test]
    fn self_check_self_records_missing_stream_terminal() {
        let (bugs, path) = temp_monitor("stream-selfcheck");
        // Raw lifecycle with no terminal and no guard to self-record it
        // (e.g. process died mid-stream): the self-check must name it.
        bugs.record_event(BugEvent::new(
            Section::Gateway, EventKind::StreamOpen, "chat-stream", Phase::Start)
            .correlation("orphan-stream")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let audit = bugs.self_check(Section::Gateway, 0);
        assert_eq!(audit.streams_missing_terminal.len(), 1);
        assert_eq!(audit.streams_missing_terminal[0].correlation_id,
                   "orphan-stream");
        assert!(!audit.healthy);
        let events = read_events(&path);
        let marker = events.iter()
            .find(|e| e["operation"] == "self-check").unwrap();
        assert_eq!(marker["details"]["streams_missing_terminal"], 1);
        assert_eq!(marker["code"], "MONITOR_BLIND_SPOT");
    }

    #[test]
    fn wave10_privacy_fault_injection() {
        // CamelCase secret keys, hash-of-secret keys.
        for key in ["accessToken", "refreshToken", "clientSecret", "privateKey",
                    "sessionId", "cookieValue", "password_hash", "token_sha256"] {
            assert!(is_sensitive_key(key), "{key}");
        }
        for key in ["prompt_len", "token_count", "prompt_fingerprint", "author"] {
            assert!(!is_sensitive_key(key), "{key}");
        }
        // Header forms and two-word key names.
        for text in ["Authorization: hunter2value", "api key is hunter2value",
                     "access token: hunter2value", "x-api-key hunter2value"] {
            assert!(!redact_text(text).contains("hunter2value"), "{text}: {}", redact_text(text));
        }
        // Grouped digit PII; ordinary numbers/dates survive.
        for text in ["card 4111 1111 1111 1111 end", "card 4111-1111-1111-1111",
                     "ssn 123-45-6789", "call +93 700 123 456", "call 0700 123 456"] {
            let r = redact_text(text);
            assert!(r.contains("[REDACTED]"), "{text}: {r}");
            assert!(!r.contains("4111") && !r.contains("123-45"), "{r}");
        }
        assert_eq!(redact_text("on 2026-12-22 seq 12345 took 300 ms"),
                   "on 2026-12-22 seq 12345 took 300 ms");
        // Reset-token URL path segment.
        let r = redact_text("see https://example.com/reset/abc123secrettoken now");
        assert!(!r.contains("abc123secrettoken"), "{r}");
        // Absolute paths and long-id truncation collisions.
        assert_eq!(sanitize_identifier("/home/ali/secret.txt"), "redacted");
        assert_eq!(sanitize_identifier("C:/Users/ali/secret.txt"), "redacted");
        let a = sanitize_identifier(&format!("{}-alpha", "x".repeat(140)));
        let b = sanitize_identifier(&format!("{}-beta", "x".repeat(140)));
        assert_ne!(a, b);
        assert!(a.chars().count() <= MAX_ID_CHARS);
        // Detail-key sanitization collisions do not overwrite.
        let (bugs, path) = temp_monitor("detail-key-collision");
        bugs.record_event(BugEvent::new(Section::Core, EventKind::Monitor, "probe", Phase::Finish)
            .detail_text("a b", "first").detail_text("a-b", "second")).unwrap();
        let events = read_events(&path);
        let details = events[0]["details"].as_object().unwrap();
        assert_eq!(details.len(), 2, "{details:?}");
    }

    #[test]
    fn wave10_same_file_spellings_share_one_sequence() {
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-spellings-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("bugs.jsonl");
        let dotted = dir.join("./bugs.jsonl");
        let a = BugMonitor::with_config(BugMonitorConfig {
            path: plain.clone(), max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: 3, sync_on_write: false, sync_interval_ms: 250, sync_on_error: true });
        let b = BugMonitor::with_config(BugMonitorConfig {
            path: dotted, max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: 3, sync_on_write: false, sync_interval_ms: 250, sync_on_error: true });
        assert_eq!(a.event(Section::Core, None, EventKind::Monitor, "one",
                           Outcome::Observed, None), 1);
        assert_eq!(b.event(Section::Core, None, EventKind::Monitor, "two",
                           Outcome::Observed, None), 2);
        let seqs: Vec<u64> = read_events(&plain).iter()
            .map(|e| e["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, vec![1, 2]);
    }

    #[test]
    fn wave10_external_append_and_rotation_blockage() {
        let (bugs, path) = temp_monitor("external-append");
        bugs.event(Section::Core, None, EventKind::Monitor, "one",
                   Outcome::Observed, None);
        // Another process appends seq 41 behind our back.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "{{\"seq\":41,\"ts_ms\":1,\"section\":\"core\",\"kind\":\"monitor\",\"operation\":\"other\",\"phase\":\"finish\"}}").unwrap();
        drop(f);
        let seq = bugs.event(Section::Core, None, EventKind::Monitor, "two",
                             Outcome::Observed, None);
        assert_eq!(seq, 42, "must not reuse the external writer's seq");

        // Blocked rotation target (directory at .1) must not kill appends.
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-rotblock-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.jsonl");
        std::fs::create_dir_all(dir.join("bugs.jsonl.1")).unwrap();
        let bugs = BugMonitor::with_config(BugMonitorConfig {
            path: path.clone(), max_bytes: 400, max_rotated: 2,
            sync_on_write: false, sync_interval_ms: 250, sync_on_error: true });
        for i in 0..6 {
            let seq = bugs.record_event(BugEvent::new(
                Section::Core, EventKind::Monitor,
                format!("op-{i}"), Phase::Finish)).unwrap();
            assert!(seq >= 1);
        }
        assert!(!read_events(&path).is_empty());
    }

    #[test]
    fn wave10_audit_missing_event_detection_gaps() {
        // Stream progress+terminal with no open: unhealthy.
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"gateway\",\"kind\":\"stream-chunk\",\"operation\":\"s\",\"phase\":\"progress\",\"correlation_id\":\"x1\"}\n",
            "{\"seq\":2,\"ts_ms\":1100,\"section\":\"gateway\",\"kind\":\"stream-end\",\"operation\":\"s\",\"phase\":\"finish\",\"correlation_id\":\"x1\",\"duration_ms\":100}\n",
        );
        let audit = audit_events(text, Some(1_200), 60_000);
        assert_eq!(audit.summary.streams_missing_open, vec!["x1".to_string()]);
        assert!(!audit.healthy, "missing stream-open is a blind spot");
        // Proven stale heartbeat: unhealthy. Never-heartbeated: warning only.
        let text = "{\"seq\":1,\"ts_ms\":1000,\"section\":\"website\",\"kind\":\"heartbeat\",\"operation\":\"heartbeat\",\"phase\":\"finish\"}\n";
        assert!(!audit_events(text, Some(1_000_000), 60_000).healthy);
        assert!(audit_events(text, Some(2_000), 60_000).healthy);
        // Wrong-typed seq is malformed, not invisible.
        let text = "{\"seq\":\"7\",\"ts_ms\":1000,\"section\":\"core\",\"kind\":\"monitor\",\"operation\":\"x\",\"phase\":\"finish\"}\n";
        let audit = audit_events(text, Some(2_000), 60_000);
        assert_eq!(audit.summary.malformed_lines, 1);
        assert!(!audit.healthy);
        // Close before start does not close the later operation.
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"core\",\"kind\":\"monitor\",\"operation\":\"x\",\"phase\":\"finish\",\"correlation_id\":\"c1\",\"duration_ms\":5}\n",
            "{\"seq\":2,\"ts_ms\":1100,\"section\":\"core\",\"kind\":\"monitor\",\"operation\":\"x\",\"phase\":\"start\",\"correlation_id\":\"c1\"}\n",
        );
        let summary = summarize_events(text, &SummaryFilter::default());
        assert_eq!(summary.open_operations, vec!["c1".to_string()]);
        assert_eq!(summary.orphan_closes, vec!["c1".to_string()]);
        // Crafted huge seq gap must not overflow the verdict.
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1,\"section\":\"core\",\"kind\":\"monitor\",\"operation\":\"x\",\"phase\":\"finish\"}\n",
            "{\"seq\":18446744073709551615,\"ts_ms\":2,\"section\":\"core\",\"kind\":\"monitor\",\"operation\":\"x\",\"phase\":\"finish\"}\n",
        );
        assert!(!audit_events(text, Some(3), 60_000).healthy);
        // Expected/filter vocabulary normalization.
        let text = "{\"seq\":1,\"ts_ms\":1,\"section\":\"website\",\"kind\":\"dispatch\",\"operation\":\"chat-now\",\"phase\":\"finish\"}\n";
        assert!(audit_expected(text, &[ExpectedEvent::new("Website", "Dispatch", "chat now")]).is_empty());
        let filtered = summarize_events(text, &SummaryFilter {
            section: Some("Website".into()), ..Default::default() });
        assert_eq!(filtered.total_events, 1);
    }

    #[test]
    fn wave10_concurrent_writers_ordered_unique_seq() {
        let (bugs, path) = temp_monitor("concurrent-order");
        let mut handles = Vec::new();
        for t in 0..8 {
            let bugs = bugs.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..50 {
                    bugs.event(Section::Core, None, EventKind::Monitor,
                               &format!("op-{t}-{i}"), Outcome::Observed, None);
                }
            }));
        }
        for h in handles { h.join().unwrap(); }
        let events = read_events(&path);
        assert_eq!(events.len(), 400);
        let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, (1..=400).collect::<Vec<_>>(),
                   "file order must be exactly seq order under concurrency");
    }

    #[test]
    fn wave10_group_commit_coalesces_syncs_errors_sync_now() {
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-groupcommit-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let bugs = BugMonitor::with_config(BugMonitorConfig {
            path: dir.join("bugs.jsonl"), max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: 3, sync_on_write: true,
            sync_interval_ms: 60_000, sync_on_error: true });
        // 100 ordinary events inside the interval: no fsync at all.
        for i in 0..100 {
            bugs.event(Section::Gateway, None, EventKind::Gateway,
                       &format!("chat-{i}"), Outcome::Ok, None);
        }
        assert_eq!(bugs.sync_count(), 0, "batched, not per-append");
        // An error syncs immediately, exactly once.
        bugs.event(Section::Gateway, None, EventKind::Gateway, "chat",
                   Outcome::Failed, Some("PROVIDER_HTTP_502"));
        assert_eq!(bugs.sync_count(), 1);
        for i in 0..100 {
            bugs.event(Section::Gateway, None, EventKind::Gateway,
                       &format!("chat-{i}"), Outcome::Ok, None);
        }
        assert_eq!(bugs.sync_count(), 1);
        bugs.flush().unwrap();
        assert_eq!(bugs.sync_count(), 2);
        // Ordering/content untouched by batching.
        let events = read_events(&dir.join("bugs.jsonl"));
        assert_eq!(events.len(), 201);
        let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, (1..=201).collect::<Vec<_>>());
    }

    /// Throughput repro for the wave-10 perf defect: per-append fsync
    /// (interval 0) vs group commit (250 ms), 2 events per gateway
    /// request. Run: cargo test -p unified-core bench_group_commit
    /// -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_group_commit_throughput() {
        for (label, interval) in [("sync-every-append", 0u64), ("group-commit-250ms", 250)] {
            // Real disk, not tmpfs: fsync on /tmp is nearly free and
            // would hide the defect this bench exists to show.
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target").join(format!(
                "w10-bench-{label}-{}-{}", std::process::id(), now_ms()));
            std::fs::create_dir_all(&dir).unwrap();
            let bugs = BugMonitor::with_config(BugMonitorConfig {
                path: dir.join("bugs.jsonl"), max_bytes: DEFAULT_MAX_BYTES,
                max_rotated: 3, sync_on_write: true,
                sync_interval_ms: interval, sync_on_error: true });
            let requests = 100;
            let started = Instant::now();
            let mut handles = Vec::new();
            for t in 0..10 {
                let bugs = bugs.clone();
                handles.push(std::thread::spawn(move || {
                    for i in 0..requests / 10 {
                        let op = bugs.begin(Section::Gateway, None,
                                            EventKind::Gateway, "chat");
                        let _ = (t, i);
                        op.finish(Outcome::Ok);
                    }
                }));
            }
            for h in handles { h.join().unwrap(); }
            bugs.flush().unwrap();
            let secs = started.elapsed().as_secs_f64();
            println!("{label}: {requests} requests ({} events) in {secs:.3}s = {:.1} req/s, syncs={}",
                     requests * 2, requests as f64 / secs, bugs.sync_count());
        }
    }
    #[test]
    fn wave11_expected_phase_outcome_cause_and_detailed() {
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1000,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"g1\"}\n",
            "{\"seq\":2,\"ts_ms\":1100,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"chat\",\"phase\":\"error\",\"correlation_id\":\"g1\",\"duration_ms\":100,\"outcome\":\"failed\",\"code\":\"UPSTREAM_TIMEOUT\",\"cause\":{\"code\":\"UPSTREAM_TIMEOUT\"}}\n",
        );
        // A lone start must not satisfy a terminal expectation.
        let start_only = &text[..text.find('\n').unwrap()];
        let expected = vec![
            ExpectedEvent::new("gateway", "gateway", "chat").phase("error")
                .outcome("failed").cause_code("UPSTREAM_TIMEOUT"),
            ExpectedEvent::new("gateway", "gateway", "chat").phase("finish"),
        ];
        let findings = audit_expected_detailed(start_only, &expected);
        assert!(findings.iter().all(|f| f.missing && f.found == 0));
        let findings = audit_expected_detailed(text, &expected);
        assert_eq!(findings[0].found, 1);
        assert!(!findings[0].missing);
        assert!(findings[1].missing);
        assert_eq!(audit_expected(text, &expected).len(), 1);
    }

    #[test]
    fn wave11_safe_ids_and_structured_last_error() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let safe = safe_correlation_id(uuid);
        assert!(safe.starts_with("redacted-") && !safe.contains("550e8400"));
        assert_ne!(safe, safe_correlation_id(
            "123e4567-e89b-12d3-a456-426614174000"));
        assert_eq!(safe_correlation_id("c123-456-1"), "c123-456-1");
        // Caller-supplied UUID correlation stays pairable, never raw.
        let (bugs, path) = temp_monitor("wave11-safe-id");
        bugs.record_event(BugEvent::new(
            Section::Gateway, EventKind::Gateway, "chat", Phase::Start)
            .correlation(uuid)).unwrap();
        bugs.record_event(BugEvent::new(
            Section::Gateway, EventKind::Gateway, "chat", Phase::Error)
            .correlation(uuid).duration_ms(5)
            .cause(Cause::new("UPSTREAM_TIMEOUT")
                .with_detail("token=canarydetailvalue9"))).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("550e8400") && !raw.contains("canarydetailvalue9"));
        let summary = summarize_events(&raw, &SummaryFilter::default());
        assert!(summary.open_operations.is_empty());
        let last = summary.last_error.unwrap().to_string();
        assert!(!last.contains("canarydetailvalue9") && !last.contains("details"));
        assert!(last.contains("UPSTREAM_TIMEOUT"));
    }

    #[test]
    fn wave13_config_normalize_and_retention_merge() {
        let normalized = normalize_config(BugMonitorConfig {
            path: PathBuf::new(), max_bytes: 1, max_rotated: 999,
            sync_on_write: false, sync_interval_ms: u64::MAX,
            sync_on_error: true });
        assert!(!normalized.path.as_os_str().is_empty());
        assert_eq!(normalized.max_bytes, 256);
        assert_eq!(normalized.max_rotated, 64);
        assert_eq!(normalized.sync_interval_ms, 60_000);

        // A later handle with a tiny cap must not shrink retention
        // for the sections already writing to the file.
        let (bugs, path) = temp_monitor("wave13-retention-merge");
        let _tiny = BugMonitor::with_config(BugMonitorConfig {
            path: path.clone(), max_bytes: 256, max_rotated: 0,
            sync_on_write: false, sync_interval_ms: 250,
            sync_on_error: true });
        for i in 0..10 {
            bugs.event(Section::Core, None, EventKind::Monitor,
                       &format!("op-{i}"), Outcome::Observed, None);
        }
        assert_eq!(read_events(&path).len(), 10);
        let mut rotated = path.clone().into_os_string();
        rotated.push(".1");
        assert!(!PathBuf::from(rotated).exists(), "no rotation churn");
    }

    #[test]
    fn wave13_timestamps_never_regress() {
        // Resume from a file whose last ts is far in the future (wall
        // clock stepped back): new events must not regress below it.
        let dir = std::env::temp_dir().join(format!(
            "unified-bugmon-{}-wave13-ts-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.jsonl");
        let future = now_ms() as u64 + 1_000_000_000;
        std::fs::write(&path, format!(
            "{{\"seq\":1,\"ts_ms\":{future},\"section\":\"core\",\"kind\":\"monitor\",\"operation\":\"seed\",\"phase\":\"finish\"}}\n"))
            .unwrap();
        let bugs = BugMonitor::with_config(BugMonitorConfig {
            path: path.clone(), max_bytes: DEFAULT_MAX_BYTES,
            max_rotated: 3, sync_on_write: false,
            sync_interval_ms: 250, sync_on_error: true });
        bugs.event(Section::Core, None, EventKind::Monitor, "next",
                   Outcome::Observed, None);
        let events = read_events(&path);
        assert_eq!(events.len(), 2);
        assert!(events[1]["ts_ms"].as_u64().unwrap() >= future);
        assert_eq!(events[1]["seq"].as_u64().unwrap(), 2);
    }

    #[test]
    fn wave13_deep_parent_chain_root_and_depth_bounded() {
        // 5,000-deep causality chain: root/depth must stay correct
        // and the audit must not go quadratic.
        let n = 5_000usize;
        let mut text = String::new();
        for i in 0..n {
            let parent = if i == 0 { String::new() } else {
                format!(r#","parent_correlation_id":"c{}""#, i - 1)
            };
            text.push_str(&format!(
                r#"{{"seq":{},"ts_ms":{},"section":"gateway","kind":"gateway","operation":"chat","phase":"error","correlation_id":"c{i}"{parent},"duration_ms":1,"outcome":"failed","code":"UPSTREAM_TIMEOUT","cause":{{"code":"UPSTREAM_TIMEOUT","confidence":"high"}}}}"#,
                i + 1, 1_000 + i as u64));
            text.push('\n');
        }
        let started = Instant::now();
        let audit = audit_events(&text, Some(10_000), 60_000);
        assert!(started.elapsed().as_secs() < 10,
            "deep-chain audit too slow: {:?}", started.elapsed());
        assert_eq!(audit.summary.root_causes.get("UPSTREAM_TIMEOUT"),
                   Some(&n));
        let deepest = audit.chains.iter().map(|c| c.depth).max().unwrap();
        assert_eq!(deepest, n - 1);
    }
}
