//! Incremental, event-by-event OpenAI SSE <-> Anthropic SSE translation
//! (wave 6, lane B).
//!
//! Unlike [`super::streaming`]'s accumulators — which reassemble a whole
//! buffered stream into one response — the two state machines here emit
//! translated output events **as input arrives**, without buffering the
//! whole stream:
//!
//! * [`OpenAiToAnthropic`] — feed raw upstream bytes from an OpenAI
//!   `chat.completion.chunk` SSE stream, get Anthropic Messages SSE
//!   events (`message_start`, `content_block_*`, `message_delta`,
//!   `message_stop`, `error`) back immediately.
//! * [`AnthropicToOpenAi`] — the reverse: Anthropic Messages SSE in,
//!   OpenAI `chat.completion.chunk` SSE out, terminated by `[DONE]`.
//!
//! Both accept **arbitrary byte-boundary splits**: [`SseDecoder`] buffers
//! only the current partial line/event, so a chunk may end mid-line,
//! mid-`data:` prefix, between the `\r` and `\n` of a CRLF, inside a
//! multi-byte UTF-8 character, or inside the leading BOM. CRLF, LF and
//! bare-CR line endings, `:` comment/keepalive lines, multi-line `data:`
//! fields, `event:`/`id:`/`retry:` fields and a leading UTF-8 BOM are
//! all handled per the SSE specification.
//!
//! Covered semantics: text deltas, thinking/reasoning deltas, tool-call
//! argument deltas (including interleaved parallel tool calls and the
//! legacy OpenAI `function_call` delta), refusal text, finish/stop
//! reason mapping (via [`super::streaming::StopReason`]), usage
//! (including prompt-cache fields, via [`super::streaming::Usage`]) and
//! mid-stream error events in both directions. A stream that ends
//! (EOF via `finish()`) without a terminal signal is reported as a
//! truncation error event rather than a fabricated clean stop, unless a
//! finish/stop reason was already seen (some providers close without
//! `[DONE]` / `message_stop` after sending it).
//!
//! Honest gaps (cannot be represented across the dialects):
//! * Anthropic thinking-block `signature_delta`s have no OpenAI twin;
//!   they are dropped from the output but recorded
//!   ([`AnthropicToOpenAi::signatures`]). Conversely OpenAI
//!   `reasoning_content` becomes an *unsigned* Anthropic thinking block
//!   (no `signature_delta` is fabricated), so a strict Anthropic client
//!   cannot replay it in a tool-use continuation.
//! * `redacted_thinking` blocks and `citations_delta`s are dropped
//!   (counted, see accessors). Anthropic `pause_turn` / `stop_sequence`
//!   render lossily as OpenAI `"stop"` (the normalized
//!   [`StopReason`] accessor preserves them).
//! * OpenAI choices beyond index 0 are dropped (counted): an Anthropic
//!   message has a single content stream. Tool-name sanitization /
//!   `NameMap` restoration is the caller's job, as in the buffered path.
//! * Terminal events are deferred by one step on purpose: OpenAI sends
//!   the usage chunk *after* the finish chunk, so
//!   [`OpenAiToAnthropic`] holds `message_delta`/`message_stop` until
//!   the usage chunk, `[DONE]`, or EOF — content still streams
//!   immediately. Symmetrically [`AnthropicToOpenAi`] emits the finish
//!   chunk at `message_stop` (usage arrives in `message_delta` just
//!   before it).
//!
//! ## Wiring (wave 7)
//!
//! [`super::streaming::pump_stream`] feeds every upstream body chunk
//! to these machines for cross-protocol pairs and writes+flushes each
//! returned event immediately; on upstream EOF it calls `finish()`.
//! Same-protocol streaming passes frames through untouched. The pump
//! post-processes translated events only to restore the client-facing
//! id/model and any sanitized tool names (`NameMap`), and records
//! `usage()` / `stop_reason()` / `error()` exactly once, as the
//! buffered path does. A mid-stream `error()` after headers were
//! sent cannot fail over — it is already on the wire as a protocol
//! error event.

use serde_json::{json, Value};
use std::collections::HashMap;

use super::streaming::{StopReason, Usage};

/// Default cap on one buffered SSE line/event, guarding against a
/// peer that never sends a newline. Overflow fails closed with a
/// protocol error event (see the translators' `feed`).
pub const DEFAULT_MAX_BUFFER_BYTES: usize = 1 << 20;

// ---------------------------------------------------------------------------
// SSE wire layer
// ---------------------------------------------------------------------------

/// One decoded (or to-be-encoded) Server-Sent Event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// `event:` field, when present. OpenAI chunks carry none;
    /// Anthropic events always do.
    pub event: Option<String>,
    /// Joined `data:` payload (multi-line data joined with `\n`).
    pub data: String,
}

impl SseEvent {
    pub fn data(data: impl Into<String>) -> Self {
        Self { event: None, data: data.into() }
    }
    pub fn named(event: impl Into<String>, data: impl Into<String>) -> Self {
        Self { event: Some(event.into()), data: data.into() }
    }
    /// Serialize to wire form: optional `event:` line, one `data:`
    /// line per payload line, blank-line terminator.
    pub fn render(&self) -> String {
        let mut out = String::new();
        if let Some(event) = &self.event {
            out.push_str("event: ");
            out.push_str(event);
            out.push('\n');
        }
        for line in self.data.split('\n') {
            out.push_str("data: ");
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
        out
    }
}

/// Render a batch of events to one wire string, ready to write+flush.
pub fn render_events(events: &[SseEvent]) -> String {
    events.iter().map(SseEvent::render).collect()
}

/// Incremental SSE decoder tolerant of arbitrary byte splits.
///
/// Buffers only the current partial line plus the pending event's
/// fields — never the whole stream. A trailing `\r` is held back
/// (it may be half of a split CRLF) until more bytes or
/// [`SseDecoder::finish`].
#[derive(Debug, Clone)]
pub struct SseDecoder {
    buf: Vec<u8>,
    /// True until the first bytes are checked for a UTF-8 BOM; a
    /// partial BOM prefix is held rather than mis-decoded.
    bom_pending: bool,
    event_type: Option<String>,
    data_lines: Vec<String>,
    data_bytes: usize,
    last_event_id: Option<String>,
    max_buffer_bytes: usize,
    overflowed: bool,
}

impl Default for SseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::with_max_buffer_bytes(DEFAULT_MAX_BUFFER_BYTES)
    }
    pub fn with_max_buffer_bytes(max_buffer_bytes: usize) -> Self {
        Self {
            buf: Vec::new(),
            bom_pending: true,
            event_type: None,
            data_lines: Vec::new(),
            data_bytes: 0,
            last_event_id: None,
            max_buffer_bytes: max_buffer_bytes.max(64),
            overflowed: false,
        }
    }

    /// Last `id:` field seen, per SSE semantics.
    pub fn last_event_id(&self) -> Option<&str> {
        self.last_event_id.as_deref()
    }
    /// True once the buffer cap was exceeded; the decoder then drops
    /// everything (translators surface this as an error event).
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// Feed raw bytes; returns every event completed by them.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        if self.overflowed {
            return Vec::new();
        }
        self.buf.extend_from_slice(bytes);
        if self.buf.len() > self.max_buffer_bytes && !self.buf.contains(&b'\n') {
            // A single line past the cap with no terminator in sight.
            self.overflowed = true;
            self.buf.clear();
            return Vec::new();
        }
        let mut out = Vec::new();
        self.strip_bom(false);
        while let Some(line) = self.take_line(false) {
            self.process_line(&line, &mut out);
            if self.data_bytes > self.max_buffer_bytes {
                self.overflowed = true;
                self.buf.clear();
                self.data_lines.clear();
                self.data_bytes = 0;
                break;
            }
        }
        out
    }

    /// Flush at EOF: a final unterminated line and/or pending event
    /// (no trailing blank line) are still delivered.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if self.overflowed {
            return out;
        }
        self.strip_bom(true);
        while let Some(line) = self.take_line(true) {
            self.process_line(&line, &mut out);
        }
        if !self.buf.is_empty() {
            let rest = std::mem::take(&mut self.buf);
            let line = String::from_utf8_lossy(&rest).into_owned();
            self.process_line(&line, &mut out);
        }
        // Dispatch a pending event that never got its blank line.
        self.dispatch(&mut out);
        out
    }

    fn strip_bom(&mut self, eof: bool) {
        if !self.bom_pending {
            return;
        }
        const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
        if self.buf.starts_with(BOM) {
            self.buf.drain(..BOM.len());
            self.bom_pending = false;
        } else if !eof && self.buf.len() < BOM.len() && BOM.starts_with(&self.buf) {
            // Possible split BOM: wait for more bytes. An empty
            // buffer also lands here and simply keeps waiting.
        } else {
            self.bom_pending = false;
        }
    }

    /// Extract one complete line (terminator stripped). Returns
    /// `None` when no complete line is buffered yet; a trailing
    /// `\r` counts as complete only at EOF (split-CRLF guard).
    fn take_line(&mut self, eof: bool) -> Option<String> {
        if self.bom_pending {
            return None; // still deciding on a split BOM
        }
        let mut i = 0;
        while i < self.buf.len() {
            match self.buf[i] {
                b'\n' => {
                    let line: Vec<u8> = self.buf.drain(..=i).collect();
                    return Some(decode_line(&line[..line.len() - 1]));
                }
                b'\r' => {
                    if i + 1 < self.buf.len() {
                        let skip = if self.buf[i + 1] == b'\n' { 2 } else { 1 };
                        let line: Vec<u8> = self.buf.drain(..i + skip).collect();
                        return Some(decode_line(&line[..i]));
                    }
                    if eof {
                        let line: Vec<u8> = self.buf.drain(..=i).collect();
                        return Some(decode_line(&line[..line.len() - 1]));
                    }
                    return None; // may be a split CRLF; wait
                }
                _ => i += 1,
            }
        }
        None
    }

    fn process_line(&mut self, line: &str, out: &mut Vec<SseEvent>) {
        if line.is_empty() {
            self.dispatch(out);
            return;
        }
        if let Some(comment) = line.strip_prefix(':') {
            let _ = comment; // keepalive / comment: ignored per spec
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "data" => {
                self.data_bytes += value.len() + 1;
                self.data_lines.push(value.to_string());
            }
            "event" => self.event_type = Some(value.to_string()),
            "id" => {
                if !value.contains('\0') {
                    self.last_event_id = Some(value.to_string());
                }
            }
            // "retry" and unknown fields are ignored per spec.
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<SseEvent>) {
        let event_type = self.event_type.take();
        if self.data_lines.is_empty() {
            return; // spec: no data, no dispatch (event type reset)
        }
        let data = std::mem::take(&mut self.data_lines).join("\n");
        self.data_bytes = 0;
        out.push(SseEvent { event: event_type, data });
    }
}

fn decode_line(bytes: &[u8]) -> String {
    // A line is complete, so any multi-byte character split across
    // feed() calls has been reassembled in the byte buffer. Truly
    // invalid UTF-8 degrades lossily instead of killing the stream.
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

// ---------------------------------------------------------------------------
// Shared translator state
// ---------------------------------------------------------------------------

/// Options shared by both directions.
#[derive(Debug, Clone)]
pub struct StreamTranslateOptions {
    /// Fallback message/chunk id when the upstream never sends one.
    pub fallback_id: String,
    /// Fallback model name when the upstream never sends one.
    pub fallback_model: String,
    /// Cap for one buffered SSE line/event (see [`SseDecoder`]).
    pub max_buffer_bytes: usize,
    /// Prompt-token estimate shown until the upstream reports real
    /// usage (`message_start` input_tokens for an Anthropic client;
    /// the usage chunk's prompt count for an OpenAI client whose
    /// Anthropic upstream never reported input tokens).
    pub prompt_tokens_estimate: usize,
}

impl Default for StreamTranslateOptions {
    fn default() -> Self {
        Self {
            fallback_id: "msg_stream".to_string(),
            fallback_model: "unknown".to_string(),
            max_buffer_bytes: DEFAULT_MAX_BUFFER_BYTES,
            prompt_tokens_estimate: 0,
        }
    }
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Extract text from an OpenAI delta `content`/`reasoning_content`
/// value: a plain string, or an array of parts (`{type:"text",text}`,
/// `{type:"refusal",refusal}`, bare strings).
fn delta_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for part in parts {
                match part {
                    Value::String(s) => out.push_str(s),
                    Value::Object(_) => {
                        if let Some(t) = str_field(part, "text") {
                            out.push_str(t);
                        } else if let Some(t) = str_field(part, "refusal") {
                            out.push_str(t);
                        }
                    }
                    _ => {}
                }
            }
            out
        }
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------
// OpenAI -> Anthropic
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum BlockKind {
    Text,
    Thinking,
    Tool { openai_index: i64 },
}

#[derive(Debug, Clone)]
struct OpenBlock {
    index: usize,
    kind: BlockKind,
}

/// Incremental OpenAI `chat.completion.chunk` SSE -> Anthropic
/// Messages SSE translator. Feed bytes as they arrive; write each
/// returned batch to the client immediately. Call
/// [`OpenAiToAnthropic::finish`] at upstream EOF.
#[derive(Debug, Clone)]
struct PendingTool {
    openai_index: i64,
    id: Option<String>,
    name: String,
    arguments: String,
}

#[derive(Debug)]
pub struct OpenAiToAnthropic {
    decoder: SseDecoder,
    options: StreamTranslateOptions,
    id: Option<String>,
    model: Option<String>,
    started: bool,
    /// Open content blocks, in start order. Text/thinking blocks
    /// close when the other kind (or a tool) begins; tool blocks
    /// stay open until the terminal events so interleaved parallel
    /// tool-call argument deltas keep their block index.
    open_blocks: Vec<OpenBlock>,
    next_block_index: usize,
    /// OpenAI tool-call index -> Anthropic block index (started).
    tool_blocks: HashMap<i64, usize>,
    /// Tool calls whose name/id are still arriving (fragmented or
    /// late): the Anthropic block start is deferred until arguments
    /// begin (or another block/terminal forces it), so the block
    /// never carries an empty or partial name (wave 11; the
    /// buffered accumulator already reassembled these correctly).
    pending_tools: Vec<PendingTool>,
    pending_finish: Option<StopReason>,
    usage: Option<Usage>,
    terminal_sent: bool,
    error: Option<String>,
    error_code: Option<String>,
    dropped_choices: usize,
}

impl Default for OpenAiToAnthropic {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiToAnthropic {
    pub fn new() -> Self {
        Self::with_options(StreamTranslateOptions::default())
    }
    pub fn with_options(options: StreamTranslateOptions) -> Self {
        let decoder = SseDecoder::with_max_buffer_bytes(options.max_buffer_bytes);
        Self {
            decoder,
            options,
            id: None,
            model: None,
            started: false,
            open_blocks: Vec::new(),
            next_block_index: 0,
            tool_blocks: HashMap::new(),
            pending_tools: Vec::new(),
            pending_finish: None,
            usage: None,
            terminal_sent: false,
            error: None,
            error_code: None,
            dropped_choices: 0,
        }
    }

    /// Usage from the final usage chunk, once seen.
    pub fn usage(&self) -> Option<Usage> {
        self.usage
    }
    /// Normalized stop reason, once a finish chunk was seen.
    pub fn stop_reason(&self) -> Option<&StopReason> {
        self.pending_finish.as_ref()
    }
    /// Mid-stream error message, once one terminated the stream.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// Machine-readable code of the terminal error, when one was
    /// emitted: `malformed_chunk` / `malformed_event` (upstream shape
    /// drift), `stream_truncated`, `stream_event_too_large`, or the
    /// upstream error's own code/type. Lets the pump classify the
    /// monitor fault (drift vs upstream) without parsing messages.
    pub fn error_code(&self) -> Option<&str> {
        self.error_code.as_deref()
    }
    /// True after `message_stop` or an `error` event was emitted;
    /// further input is ignored.
    pub fn is_terminal(&self) -> bool {
        self.terminal_sent
    }
    /// Choices beyond index 0 dropped so far (no Anthropic twin).
    pub fn dropped_choices(&self) -> usize {
        self.dropped_choices
    }

    /// Feed raw upstream bytes; returns Anthropic events to write now.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if self.terminal_sent {
            return out;
        }
        for event in self.decoder.push(bytes) {
            self.handle_event(&event, &mut out);
            if self.terminal_sent {
                break;
            }
        }
        if self.decoder.overflowed() && !self.terminal_sent {
            self.emit_error(
                "api_error",
                "upstream SSE event exceeded buffer limit",
                Some("stream_event_too_large"),
                &mut out,
            );
        }
        out
    }

    /// Convenience for already-decoded text chunks.
    pub fn feed_str(&mut self, text: &str) -> Vec<SseEvent> {
        self.feed(text.as_bytes())
    }

    /// Upstream EOF: flush the decoder, then close the message.
    /// A seen finish reason closes cleanly (providers that omit
    /// `[DONE]`); content without any finish reason is a truncation
    /// error; a completely empty stream emits nothing (no fabricated
    /// message).
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if self.terminal_sent {
            return out;
        }
        for event in self.decoder.finish() {
            self.handle_event(&event, &mut out);
            if self.terminal_sent {
                return out;
            }
        }
        if self.pending_finish.is_some() {
            self.emit_terminal(&mut out);
        } else if self.started {
            self.emit_error(
                "api_error",
                "upstream stream ended without a finish reason (truncated)",
                Some("stream_truncated"),
                &mut out,
            );
        }
        out
    }

    fn handle_event(&mut self, event: &SseEvent, out: &mut Vec<SseEvent>) {
        let data = event.data.trim();
        if data == "[DONE]" {
            if self.started && !self.terminal_sent {
                if self.pending_finish.is_none() {
                    // [DONE] with no finish chunk: some providers do
                    // this after plain text. Treat as end_turn rather
                    // than erroring a visibly complete reply.
                    self.pending_finish = Some(if self.tool_blocks.is_empty() && self.pending_tools.is_empty() {
                        StopReason::EndTurn
                    } else {
                        StopReason::ToolUse
                    });
                }
                self.emit_terminal(out);
            }
            return;
        }
        let value: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                self.emit_error(
                    "api_error",
                    &format!("malformed upstream stream chunk: {e}"),
                    Some("malformed_chunk"),
                    out,
                );
                return;
            }
        };
        // Mid-stream error object: {"error": {...}} (some providers
        // nest it under a chunk with empty choices).
        if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
            let message = str_field(err, "message").unwrap_or("upstream stream error");
            let kind = anthropic_error_type(
                str_field(err, "type"),
                str_field(err, "code"),
            );
            let code = str_field(err, "code").map(str::to_string);
            self.emit_error(kind, message, code.as_deref(), out);
            return;
        }
        if self.id.is_none() {
            self.id = str_field(&value, "id").map(str::to_string);
        }
        if self.model.is_none() {
            self.model = str_field(&value, "model").map(str::to_string);
        }
        // Final usage chunk (choices: [] + usage) or usage riding on
        // the finish chunk.
        if let Some(u) = value.get("usage").filter(|u| !u.is_null()) {
            if let Some(parsed) = Usage::from_openai_json(u) {
                self.usage = Some(parsed);
            }
        }
        let choices = value.get("choices").and_then(Value::as_array);
        let Some(choices) = choices else {
            // Usage-only or keepalive-shaped chunk: if we were only
            // waiting for usage, close now.
            if self.pending_finish.is_some() && self.usage.is_some() {
                self.emit_terminal(out);
            }
            return;
        };
        if choices.len() > 1 {
            self.dropped_choices += choices.len() - 1;
        }
        let Some(choice) = choices.first() else {
            if self.pending_finish.is_some() && self.usage.is_some() {
                self.emit_terminal(out);
            }
            return;
        };
        self.ensure_started(out);
        let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
        // Thinking first: providers emit reasoning before content in
        // the same delta when both appear.
        let thinking = {
            let mut t = delta_text(delta.get("reasoning_content"));
            if t.is_empty() {
                t = delta_text(delta.get("reasoning"));
            }
            t
        };
        if !thinking.is_empty() {
            let index = self.ensure_block(BlockKind::Thinking, out);
            out.push(SseEvent::named(
                "content_block_delta",
                json!({"type":"content_block_delta","index":index,
                       "delta":{"type":"thinking_delta","thinking":thinking}})
                .to_string(),
            ));
        }
        let text = delta_text(delta.get("content"));
        let refusal = delta_text(delta.get("refusal"));
        let text = if refusal.is_empty() { text } else { format!("{text}{refusal}") };
        if !text.is_empty() {
            let index = self.ensure_block(BlockKind::Text, out);
            out.push(SseEvent::named(
                "content_block_delta",
                json!({"type":"content_block_delta","index":index,
                       "delta":{"type":"text_delta","text":text}})
                .to_string(),
            ));
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                self.handle_tool_call_delta(call, out);
            }
        }
        // Legacy function_call delta: one implicit tool call.
        if let Some(fc) = delta.get("function_call").filter(|f| f.is_object()) {
            let legacy = json!({
                "index": 0,
                "id": "call_0",
                "type": "function",
                "function": {
                    "name": fc.get("name").cloned().unwrap_or(Value::Null),
                    "arguments": fc.get("arguments").cloned().unwrap_or(Value::Null),
                },
            });
            self.handle_tool_call_delta(&legacy, out);
        }
        if let Some(finish) = str_field(choice, "finish_reason") {
            let mut stop = StopReason::from_openai(finish);
            if stop == StopReason::EndTurn && (!self.tool_blocks.is_empty() || !self.pending_tools.is_empty()) {
                stop = StopReason::ToolUse;
            }
            self.pending_finish = Some(stop);
            // Usage already present on this chunk: close now instead
            // of waiting for a usage chunk that may never come.
            if self.usage.is_some() {
                self.emit_terminal(out);
            }
        }
    }

    fn handle_tool_call_delta(&mut self, call: &Value, out: &mut Vec<SseEvent>) {
        let openai_index = call.get("index").and_then(Value::as_i64).unwrap_or(0);
        let function = call.get("function").cloned().unwrap_or(Value::Null);
        let name = str_field(&function, "name").map(str::to_string);
        let id = str_field(call, "id").map(str::to_string);
        let arguments = delta_text(function.get("arguments"));
        if let Some(&block_index) = self.tool_blocks.get(&openai_index) {
            if !arguments.is_empty() {
                out.push(SseEvent::named(
                    "content_block_delta",
                    json!({"type":"content_block_delta","index":block_index,
                           "delta":{"type":"input_json_delta","partial_json":arguments}})
                    .to_string(),
                ));
            }
            return;
        }
        if name.is_none() && id.is_none() && arguments.is_empty()
            && !self.pending_tools.iter().any(|t| t.openai_index == openai_index)
        {
            return; // empty shell delta; wait for identity
        }
        let pos = match self.pending_tools.iter().position(|t| t.openai_index == openai_index) {
            Some(pos) => pos,
            None => {
                self.pending_tools.push(PendingTool {
                    openai_index,
                    id: None,
                    name: String::new(),
                    arguments: String::new(),
                });
                self.pending_tools.len() - 1
            }
        };
        if let Some(name) = name {
            self.pending_tools[pos].name.push_str(&name);
        }
        if id.is_some() {
            self.pending_tools[pos].id = id;
        }
        let has_arguments = !arguments.is_empty();
        self.pending_tools[pos].arguments.push_str(&arguments);
        if has_arguments {
            // Arguments have begun: identity is as complete as it
            // will get. Flush in first-seen order so block indices
            // stay sequential.
            self.flush_pending_tools(Some(openai_index), out);
        }
    }

    /// Emit deferred tool block starts (all, or up to and including
    /// `upto`), each followed by its buffered argument fragment.
    fn flush_pending_tools(&mut self, upto: Option<i64>, out: &mut Vec<SseEvent>) {
        loop {
            let Some(tool) = self.pending_tools.first().cloned() else { break };
            self.pending_tools.remove(0);
            self.close_non_tool_blocks(out);
            let index = self.next_block_index;
            self.next_block_index += 1;
            self.open_blocks.push(OpenBlock {
                index,
                kind: BlockKind::Tool { openai_index: tool.openai_index },
            });
            self.tool_blocks.insert(tool.openai_index, index);
            out.push(SseEvent::named(
                "content_block_start",
                json!({"type":"content_block_start","index":index,
                       "content_block":{"type":"tool_use",
                                        "id": tool.id.unwrap_or_else(|| format!("call_{}", tool.openai_index)),
                                        "name": tool.name,
                                        "input":{}}})
                .to_string(),
            ));
            if !tool.arguments.is_empty() {
                out.push(SseEvent::named(
                    "content_block_delta",
                    json!({"type":"content_block_delta","index":index,
                           "delta":{"type":"input_json_delta","partial_json":tool.arguments}})
                    .to_string(),
                ));
            }
            if upto == Some(tool.openai_index) {
                break;
            }
        }
    }

    fn ensure_started(&mut self, out: &mut Vec<SseEvent>) {
        if self.started {
            return;
        }
        self.started = true;
        let id = self.id.clone().unwrap_or_else(|| self.options.fallback_id.clone());
        let model = self
            .model
            .clone()
            .unwrap_or_else(|| self.options.fallback_model.clone());
        out.push(SseEvent::named(
            "message_start",
            json!({"type":"message_start",
                   "message":{"id":id,"type":"message","role":"assistant",
                              "model":model,"content":[],
                              "stop_reason":null,"stop_sequence":null,
                              "usage":{"input_tokens":self.options.prompt_tokens_estimate,"output_tokens":0}}})
            .to_string(),
        ));
    }

    /// Open (or reuse) the current text/thinking block, closing the
    /// other non-tool kind first. Returns the block index.
    fn ensure_block(&mut self, kind: BlockKind, out: &mut Vec<SseEvent>) -> usize {
        if let Some(open) = self.open_blocks.iter().find(|b| b.kind == kind) {
            return open.index;
        }
        // A deferred tool call was seen before this block: emit it
        // first so block order matches arrival order.
        self.flush_pending_tools(None, out);
        self.close_non_tool_blocks(out);
        let index = self.next_block_index;
        self.next_block_index += 1;
        let content_block = match kind {
            BlockKind::Text => json!({"type":"text","text":""}),
            BlockKind::Thinking => json!({"type":"thinking","thinking":""}),
            BlockKind::Tool { .. } => unreachable!("tool blocks open separately"),
        };
        self.open_blocks.push(OpenBlock { index, kind });
        out.push(SseEvent::named(
            "content_block_start",
            json!({"type":"content_block_start","index":index,
                   "content_block":content_block})
            .to_string(),
        ));
        index
    }

    fn close_block(&mut self, index: usize, out: &mut Vec<SseEvent>) {
        if let Some(pos) = self.open_blocks.iter().position(|b| b.index == index) {
            self.open_blocks.remove(pos);
            out.push(SseEvent::named(
                "content_block_stop",
                json!({"type":"content_block_stop","index":index}).to_string(),
            ));
        }
    }

    fn close_non_tool_blocks(&mut self, out: &mut Vec<SseEvent>) {
        let indices: Vec<usize> = self
            .open_blocks
            .iter()
            .filter(|b| !matches!(b.kind, BlockKind::Tool { .. }))
            .map(|b| b.index)
            .collect();
        for index in indices {
            self.close_block(index, out);
        }
    }

    fn close_all_blocks(&mut self, out: &mut Vec<SseEvent>) {
        let mut indices: Vec<usize> = self.open_blocks.iter().map(|b| b.index).collect();
        indices.sort_unstable();
        for index in indices {
            self.close_block(index, out);
        }
    }

    fn emit_terminal(&mut self, out: &mut Vec<SseEvent>) {
        if self.terminal_sent {
            return;
        }
        self.ensure_started(out);
        self.flush_pending_tools(None, out);
        self.close_all_blocks(out);
        let stop = self.pending_finish.clone().unwrap_or(StopReason::EndTurn);
        let mut usage = self.usage.unwrap_or_default();
        if usage.prompt_tokens == 0 {
            usage.prompt_tokens = self.options.prompt_tokens_estimate;
        }
        out.push(SseEvent::named(
            "message_delta",
            json!({"type":"message_delta",
                   "delta":{"stop_reason":stop.to_anthropic(),
                            "stop_sequence":stop.stop_sequence()},
                   "usage":usage.to_anthropic_json()})
            .to_string(),
        ));
        out.push(SseEvent::named(
            "message_stop",
            json!({"type":"message_stop"}).to_string(),
        ));
        self.terminal_sent = true;
    }

    fn emit_error(
        &mut self,
        kind: &str,
        message: &str,
        code: Option<&str>,
        out: &mut Vec<SseEvent>,
    ) {
        if self.terminal_sent {
            return;
        }
        if self.started {
            self.flush_pending_tools(None, out);
            self.close_all_blocks(out);
        }
        let mut error = json!({"type":kind,"message":message});
        if let Some(code) = code {
            error["code"] = json!(code);
        }
        out.push(SseEvent::named(
            "error",
            json!({"type":"error","error":error}).to_string(),
        ));
        self.error = Some(message.to_string());
        self.error_code = code.map(str::to_string);
        self.terminal_sent = true;
    }
}

/// Map an OpenAI error `type`/`code` to an Anthropic error type.
fn anthropic_error_type(openai_type: Option<&str>, code: Option<&str>) -> &'static str {
    let hay = format!("{} {}", openai_type.unwrap_or(""), code.unwrap_or(""))
        .to_ascii_lowercase();
    if hay.contains("rate_limit") || hay.contains("rate limit") {
        "rate_limit_error"
    } else if hay.contains("overload") {
        "overloaded_error"
    } else if hay.contains("auth") || hay.contains("api_key") || hay.contains("permission") {
        "authentication_error"
    } else if hay.contains("invalid") || hay.contains("not_found") || hay.contains("context") {
        "invalid_request_error"
    } else {
        "api_error"
    }
}

// ---------------------------------------------------------------------------
// Anthropic -> OpenAI
// ---------------------------------------------------------------------------

/// Options for [`AnthropicToOpenAi`].
#[derive(Debug, Clone)]
pub struct AnthropicToOpenAiOptions {
    pub shared: StreamTranslateOptions,
    /// Emit the trailing usage-only chunk (`choices: []` + `usage`)
    /// before `[DONE]`, mirroring OpenAI `include_usage`. Set from
    /// the client's `stream_options.include_usage`.
    pub include_usage: bool,
    /// `created` epoch seconds for emitted chunks. `None` = wall
    /// clock at construction; tests inject a fixed value.
    pub created: Option<u64>,
}

impl Default for AnthropicToOpenAiOptions {
    fn default() -> Self {
        Self { shared: StreamTranslateOptions::default(), include_usage: false, created: None }
    }
}

/// Incremental Anthropic Messages SSE -> OpenAI
/// `chat.completion.chunk` SSE translator. Feed bytes as they
/// arrive; write each returned batch to the client immediately.
/// Call [`AnthropicToOpenAi::finish`] at upstream EOF.
#[derive(Debug)]
pub struct AnthropicToOpenAi {
    decoder: SseDecoder,
    options: AnthropicToOpenAiOptions,
    created: u64,
    id: Option<String>,
    model: Option<String>,
    started: bool,
    /// Anthropic block index -> OpenAI tool-call index.
    tool_indices: HashMap<i64, usize>,
    next_tool_index: usize,
    stop: Option<StopReason>,
    usage: Option<Usage>,
    terminal_sent: bool,
    error: Option<String>,
    error_code: Option<String>,
    signatures: Vec<String>,
    dropped_redacted_thinking: usize,
    dropped_citations: usize,
    /// Server-tool blocks dropped instead of being handed to the
    /// client as executable tool calls (wave 11), with their block
    /// indices so argument deltas cannot resurrect them.
    dropped_server_tools: usize,
    dropped_block_indices: Vec<i64>,
    pings: usize,
}

impl Default for AnthropicToOpenAi {
    fn default() -> Self {
        Self::new()
    }
}

impl AnthropicToOpenAi {
    pub fn new() -> Self {
        Self::with_options(AnthropicToOpenAiOptions::default())
    }
    pub fn with_options(options: AnthropicToOpenAiOptions) -> Self {
        let decoder = SseDecoder::with_max_buffer_bytes(options.shared.max_buffer_bytes);
        let created = options.created.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        });
        Self {
            decoder,
            options,
            created,
            id: None,
            model: None,
            started: false,
            tool_indices: HashMap::new(),
            next_tool_index: 0,
            stop: None,
            usage: None,
            terminal_sent: false,
            error: None,
            error_code: None,
            signatures: Vec::new(),
            dropped_redacted_thinking: 0,
            dropped_citations: 0,
            dropped_server_tools: 0,
            dropped_block_indices: Vec::new(),
            pings: 0,
        }
    }

    /// Merged usage (input from `message_start`, cumulative output
    /// from `message_delta`), once any was reported.
    pub fn usage(&self) -> Option<Usage> {
        self.usage
    }
    /// Normalized stop reason, once `message_delta` was seen.
    pub fn stop_reason(&self) -> Option<&StopReason> {
        self.stop.as_ref()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// Machine-readable code of the terminal error, when one was
    /// emitted: `malformed_chunk` / `malformed_event` (upstream shape
    /// drift), `stream_truncated`, `stream_event_too_large`, or the
    /// upstream error's own code/type. Lets the pump classify the
    /// monitor fault (drift vs upstream) without parsing messages.
    pub fn error_code(&self) -> Option<&str> {
        self.error_code.as_deref()
    }
    /// True after `[DONE]` was emitted; further input is ignored.
    pub fn is_terminal(&self) -> bool {
        self.terminal_sent
    }
    /// Thinking-block signatures dropped from the OpenAI output
    /// (no twin there), kept for the caller's records.
    pub fn signatures(&self) -> &[String] {
        &self.signatures
    }
    pub fn dropped_redacted_thinking(&self) -> usize {
        self.dropped_redacted_thinking
    }
    pub fn dropped_citations(&self) -> usize {
        self.dropped_citations
    }
    pub fn dropped_server_tools(&self) -> usize {
        self.dropped_server_tools
    }
    pub fn pings(&self) -> usize {
        self.pings
    }

    /// Feed raw upstream bytes; returns OpenAI events to write now.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if self.terminal_sent {
            return out;
        }
        for event in self.decoder.push(bytes) {
            self.handle_event(&event, &mut out);
            if self.terminal_sent {
                break;
            }
        }
        if self.decoder.overflowed() && !self.terminal_sent {
            self.emit_error(
                "api_error",
                "upstream SSE event exceeded buffer limit",
                Some("stream_event_too_large"),
                &mut out,
            );
        }
        out
    }

    pub fn feed_str(&mut self, text: &str) -> Vec<SseEvent> {
        self.feed(text.as_bytes())
    }

    /// Upstream EOF: flush the decoder, then close the stream. A
    /// seen stop reason closes cleanly (missing `message_stop`
    /// tolerated); a started message without one is a truncation
    /// error; a completely empty stream emits nothing.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if self.terminal_sent {
            return out;
        }
        for event in self.decoder.finish() {
            self.handle_event(&event, &mut out);
            if self.terminal_sent {
                return out;
            }
        }
        if self.stop.is_some() {
            self.emit_terminal(&mut out);
        } else if self.started {
            self.emit_error(
                "api_error",
                "upstream stream ended without a stop reason (truncated)",
                Some("stream_truncated"),
                &mut out,
            );
        }
        out
    }

    fn handle_event(&mut self, event: &SseEvent, out: &mut Vec<SseEvent>) {
        let data = event.data.trim();
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        let value: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                self.emit_error(
                    "api_error",
                    &format!("malformed upstream stream event: {e}"),
                    Some("malformed_event"),
                    out,
                );
                return;
            }
        };
        // Prefer the payload's own type; fall back to the SSE
        // `event:` field for providers that omit it in the body.
        let kind = str_field(&value, "type")
            .map(str::to_string)
            .or_else(|| event.event.clone())
            .unwrap_or_default();
        match kind.as_str() {
            "ping" => self.pings += 1,
            "message_start" => {
                let message = value.get("message").cloned().unwrap_or(Value::Null);
                if self.id.is_none() {
                    self.id = str_field(&message, "id").map(str::to_string);
                }
                if self.model.is_none() {
                    self.model = str_field(&message, "model").map(str::to_string);
                }
                if let Some(u) = message.get("usage").filter(|u| !u.is_null()) {
                    self.merge_usage(u);
                }
                self.ensure_started(out);
            }
            "content_block_start" => self.handle_block_start(&value, out),
            "content_block_delta" => self.handle_block_delta(&value, out),
            "content_block_stop" => {}
            "message_delta" => {
                let delta = value.get("delta").cloned().unwrap_or(Value::Null);
                if let Some(reason) = str_field(&delta, "stop_reason") {
                    self.stop = Some(StopReason::from_anthropic(
                        reason,
                        str_field(&delta, "stop_sequence"),
                    ));
                }
                if let Some(u) = value.get("usage").filter(|u| !u.is_null()) {
                    self.merge_usage(u);
                }
            }
            "message_stop" => {
                if self.stop.is_none() {
                    self.stop = Some(if self.tool_indices.is_empty() {
                        StopReason::EndTurn
                    } else {
                        StopReason::ToolUse
                    });
                }
                self.emit_terminal(out);
            }
            "error" => {
                let err = value.get("error").cloned().unwrap_or(Value::Null);
                let message = str_field(&err, "message").unwrap_or("upstream stream error");
                let err_type = str_field(&err, "type").unwrap_or("api_error");
                self.emit_error(err_type, message, Some(err_type), out);
            }
            _ => {} // unknown event kinds are ignored, not fatal
        }
    }

    fn handle_block_start(&mut self, value: &Value, out: &mut Vec<SseEvent>) {
        self.ensure_started(out);
        let block_index = value.get("index").and_then(Value::as_i64).unwrap_or(0);
        let block = value.get("content_block").cloned().unwrap_or(Value::Null);
        match str_field(&block, "type").unwrap_or("") {
            "text" => {
                let text = delta_text(block.get("text"));
                if !text.is_empty() {
                    out.push(self.chunk(json!({"content": text}), None));
                }
            }
            "thinking" => {
                let thinking = delta_text(block.get("thinking"));
                if !thinking.is_empty() {
                    out.push(self.chunk(json!({"reasoning_content": thinking}), None));
                }
            }
            "redacted_thinking" => self.dropped_redacted_thinking += 1,
            "server_tool_use" => {
                // Runs upstream-side; rendering it as a client tool
                // call would make the client try to execute it.
                self.dropped_server_tools += 1;
                self.dropped_block_indices.push(block_index);
            }
            "tool_use" => {
                let tool_index = self.next_tool_index;
                self.next_tool_index += 1;
                self.tool_indices.insert(block_index, tool_index);
                // Standard streams send input:{} then input_json
                // deltas; some providers send the whole input here.
                let initial_args = match block.get("input") {
                    Some(v @ Value::Object(map)) if !map.is_empty() => v.to_string(),
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    _ => String::new(),
                };
                out.push(self.chunk(
                    json!({"tool_calls":[{
                        "index": tool_index,
                        "id": str_field(&block, "id").unwrap_or(""),
                        "type": "function",
                        "function": {
                            "name": str_field(&block, "name").unwrap_or(""),
                            "arguments": initial_args,
                        },
                    }]}),
                    None,
                ));
            }
            _ => {} // unknown block kinds dropped
        }
    }

    fn handle_block_delta(&mut self, value: &Value, out: &mut Vec<SseEvent>) {
        self.ensure_started(out);
        let block_index = value.get("index").and_then(Value::as_i64).unwrap_or(0);
        let delta = value.get("delta").cloned().unwrap_or(Value::Null);
        match str_field(&delta, "type").unwrap_or("") {
            "text_delta" => {
                let text = delta_text(delta.get("text"));
                if !text.is_empty() {
                    out.push(self.chunk(json!({"content": text}), None));
                }
            }
            "thinking_delta" => {
                let thinking = delta_text(delta.get("thinking"));
                if !thinking.is_empty() {
                    out.push(self.chunk(json!({"reasoning_content": thinking}), None));
                }
            }
            "signature_delta" => {
                if let Some(sig) = str_field(&delta, "signature") {
                    self.signatures.push(sig.to_string());
                }
            }
            "input_json_delta" => {
                if self.dropped_block_indices.contains(&block_index) {
                    return;
                }
                let partial = delta_text(delta.get("partial_json"));
                if partial.is_empty() {
                    return;
                }
                // A delta for a block we never saw start: assign it
                // the next tool index rather than dropping arguments.
                let tool_index = match self.tool_indices.get(&block_index) {
                    Some(&i) => i,
                    None => {
                        let i = self.next_tool_index;
                        self.next_tool_index += 1;
                        self.tool_indices.insert(block_index, i);
                        i
                    }
                };
                out.push(self.chunk(
                    json!({"tool_calls":[{
                        "index": tool_index,
                        "function": {"arguments": partial},
                    }]}),
                    None,
                ));
            }
            "citations_delta" => self.dropped_citations += 1,
            _ => {}
        }
    }

    /// Anthropic usage is cumulative: `message_start` carries input
    /// (+cache) tokens, `message_delta` the running output total.
    /// Merge field-wise, replacing — never adding — reported values.
    fn merge_usage(&mut self, u: &Value) {
        // Field-wise merge input: each side may be absent in this
        // event, so parse partial parts (presence is checked
        // below before any field is applied).
        let parsed = Usage::from_anthropic_parts(
            u["input_tokens"].as_u64().unwrap_or(0) as usize,
            u["output_tokens"].as_u64().unwrap_or(0) as usize,
            u["cache_read_input_tokens"].as_u64().unwrap_or(0) as usize,
            u["cache_creation_input_tokens"].as_u64().unwrap_or(0) as usize,
        );
        let mut usage = self.usage.unwrap_or_default();
        // prompt_tokens is the total; recompute it from whichever
        // components this event carries (a delta may report cache
        // fields without input_tokens, or vice versa).
        let uncached = if u.get("input_tokens").is_some() {
            parsed.uncached_prompt_tokens()
        } else {
            usage.uncached_prompt_tokens()
        };
        if u.get("cache_read_input_tokens").is_some() {
            usage.cache_read_tokens = parsed.cache_read_tokens;
        }
        if u.get("cache_creation_input_tokens").is_some() {
            usage.cache_creation_tokens = parsed.cache_creation_tokens;
        }
        if u.get("input_tokens").is_some()
            || u.get("cache_read_input_tokens").is_some()
            || u.get("cache_creation_input_tokens").is_some()
        {
            usage.prompt_tokens = uncached
                .saturating_add(usage.cache_read_tokens)
                .saturating_add(usage.cache_creation_tokens);
        }
        if u.get("output_tokens").is_some() {
            usage.completion_tokens = parsed.completion_tokens;
        }
        self.usage = Some(usage);
    }

    fn ensure_started(&mut self, out: &mut Vec<SseEvent>) {
        if self.started {
            return;
        }
        self.started = true;
        out.push(self.chunk(json!({"role":"assistant","content":""}), None));
    }

    fn chunk(&self, delta: Value, finish_reason: Option<&str>) -> SseEvent {
        let id = self
            .id
            .clone()
            .unwrap_or_else(|| self.options.shared.fallback_id.clone());
        let model = self
            .model
            .clone()
            .unwrap_or_else(|| self.options.shared.fallback_model.clone());
        SseEvent::data(
            json!({"id":id,"object":"chat.completion.chunk","created":self.created,
                   "model":model,
                   "choices":[{"index":0,"delta":delta,
                               "finish_reason":finish_reason}]})
            .to_string(),
        )
    }

    fn emit_terminal(&mut self, out: &mut Vec<SseEvent>) {
        if self.terminal_sent {
            return;
        }
        self.ensure_started(out);
        let stop = self.stop.clone().unwrap_or(StopReason::EndTurn);
        out.push(self.chunk(json!({}), Some(stop.to_openai())));
        if self.options.include_usage {
            let id = self
                .id
                .clone()
                .unwrap_or_else(|| self.options.shared.fallback_id.clone());
            let model = self
                .model
                .clone()
                .unwrap_or_else(|| self.options.shared.fallback_model.clone());
            let mut usage = self.usage.unwrap_or_default();
            if usage.prompt_tokens == 0 {
                usage.prompt_tokens = self.options.shared.prompt_tokens_estimate;
            }
            out.push(SseEvent::data(
                json!({"id":id,"object":"chat.completion.chunk","created":self.created,
                       "model":model,"choices":[],
                       "usage":usage.to_openai_json()})
                .to_string(),
            ));
        }
        out.push(SseEvent::data("[DONE]"));
        self.terminal_sent = true;
    }

    fn emit_error(
        &mut self,
        kind: &str,
        message: &str,
        code: Option<&str>,
        out: &mut Vec<SseEvent>,
    ) {
        if self.terminal_sent {
            return;
        }
        out.push(SseEvent::data(
            json!({"error":{"message":message,"type":kind,
                            "code":code,"param":null}})
            .to_string(),
        ));
        out.push(SseEvent::data("[DONE]"));
        self.error = Some(message.to_string());
        self.error_code = code.map(str::to_string);
        self.terminal_sent = true;
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn names(events: &[SseEvent]) -> Vec<&str> {
        events.iter().map(|e| e.event.as_deref().unwrap_or("")).collect()
    }
    fn payloads(events: &[SseEvent]) -> Vec<Value> {
        events
            .iter()
            .filter(|e| e.data != "[DONE]")
            .map(|e| serde_json::from_str(&e.data).unwrap())
            .collect()
    }
    fn oa_chunk(delta: Value, finish: Option<&str>) -> String {
        format!(
            "data: {}\n\n",
            json!({"id":"chatcmpl-1","object":"chat.completion.chunk","created":7,
                   "model":"gpt-x",
                   "choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
        )
    }
    fn anth_event(name: &str, body: Value) -> String {
        format!("event: {name}\ndata: {body}\n\n")
    }

    /// A rich OpenAI stream: reasoning, Persian+emoji text, two
    /// interleaved tool calls, finish, usage, [DONE].
    fn openai_sample() -> String {
        let mut s = String::new();
        s.push_str(&oa_chunk(json!({"role":"assistant","content":""}), None));
        s.push_str(&oa_chunk(json!({"reasoning_content":"\u{641}\u{6a9}\u{631} \u{645}\u{6cc}\u{200c}\u{6a9}\u{646}\u{645} "}), None));
        s.push_str(&oa_chunk(json!({"reasoning_content":"🤔"}), None));
        s.push_str(&oa_chunk(json!({"content":"\u{633}\u{644}\u{627}\u{645} "}), None));
        s.push_str(&oa_chunk(json!({"content":"\u{62f}\u{646}\u{6cc}\u{627}"}), None));
        s.push_str(&oa_chunk(
            json!({"tool_calls":[{"index":0,"id":"call_a","type":"function",
                    "function":{"name":"get_weather","arguments":"{\"ci"}}]}),
            None,
        ));
        s.push_str(&oa_chunk(
            json!({"tool_calls":[{"index":1,"id":"call_b","type":"function",
                    "function":{"name":"get_time","arguments":"{\"tz\":"}}]}),
            None,
        ));
        s.push_str(&oa_chunk(
            json!({"tool_calls":[{"index":0,"function":{"arguments":"ty\":\"\u{6a9}\u{627}\u{628}\u{644}\"}"}}]}),
            None,
        ));
        s.push_str(&oa_chunk(
            json!({"tool_calls":[{"index":1,"function":{"arguments":"\"Asia/Kabul\"}"}}]}),
            None,
        ));
        s.push_str(&oa_chunk(json!({}), Some("tool_calls")));
        s.push_str(&format!(
            "data: {}\n\n",
            json!({"id":"chatcmpl-1","object":"chat.completion.chunk","created":7,
                   "model":"gpt-x","choices":[],
                   "usage":{"prompt_tokens":11,"completion_tokens":22,"total_tokens":33,
                            "prompt_tokens_details":{"cached_tokens":5}}})
        ));
        s.push_str("data: [DONE]\n\n");
        s
    }

    fn anthropic_sample() -> String {
        let mut s = String::new();
        s.push_str(&anth_event("message_start", json!({"type":"message_start",
            "message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-x",
                       "content":[],"stop_reason":null,"stop_sequence":null,
                       "usage":{"input_tokens":13,"output_tokens":1,
                                "cache_read_input_tokens":4,
                                "cache_creation_input_tokens":2}}})));
        s.push_str(&anth_event("ping", json!({"type":"ping"})));
        s.push_str(&anth_event("content_block_start", json!({"type":"content_block_start",
            "index":0,"content_block":{"type":"thinking","thinking":""}})));
        s.push_str(&anth_event("content_block_delta", json!({"type":"content_block_delta",
            "index":0,"delta":{"type":"thinking_delta","thinking":"\u{641}\u{6a9}\u{631} 🤔"}})));
        s.push_str(&anth_event("content_block_delta", json!({"type":"content_block_delta",
            "index":0,"delta":{"type":"signature_delta","signature":"sig-abc"}})));
        s.push_str(&anth_event("content_block_stop",
            json!({"type":"content_block_stop","index":0})));
        s.push_str(&anth_event("content_block_start", json!({"type":"content_block_start",
            "index":1,"content_block":{"type":"text","text":""}})));
        s.push_str(&anth_event("content_block_delta", json!({"type":"content_block_delta",
            "index":1,"delta":{"type":"text_delta","text":"\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}"}})));
        s.push_str(&anth_event("content_block_stop",
            json!({"type":"content_block_stop","index":1})));
        s.push_str(&anth_event("content_block_start", json!({"type":"content_block_start",
            "index":2,"content_block":{"type":"tool_use","id":"toolu_1",
                                       "name":"get_weather","input":{}}})));
        s.push_str(&anth_event("content_block_delta", json!({"type":"content_block_delta",
            "index":2,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}})));
        s.push_str(&anth_event("content_block_delta", json!({"type":"content_block_delta",
            "index":2,"delta":{"type":"input_json_delta","partial_json":"\"\u{6a9}\u{627}\u{628}\u{644}\"}"}})));
        s.push_str(&anth_event("content_block_stop",
            json!({"type":"content_block_stop","index":2})));
        s.push_str(&anth_event("message_delta", json!({"type":"message_delta",
            "delta":{"stop_reason":"tool_use","stop_sequence":null},
            "usage":{"output_tokens":17}})));
        s.push_str(&anth_event("message_stop", json!({"type":"message_stop"})));
        s
    }

    fn run_oa(bytes: &[u8]) -> (Vec<SseEvent>, OpenAiToAnthropic) {
        let mut t = OpenAiToAnthropic::new();
        let mut out = t.feed(bytes);
        out.extend(t.finish());
        (out, t)
    }
    fn run_ao(bytes: &[u8]) -> (Vec<SseEvent>, AnthropicToOpenAi) {
        let mut t = AnthropicToOpenAi::with_options(AnthropicToOpenAiOptions {
            include_usage: true,
            created: Some(42),
            ..Default::default()
        });
        let mut out = t.feed(bytes);
        out.extend(t.finish());
        (out, t)
    }

    // -- decoder -----------------------------------------------------

    #[test]
    fn decoder_crlf_cr_comments_multiline_and_fields() {
        let mut d = SseDecoder::new();
        let wire = ": keepalive\r\nevent: greeting\r\nid: 9\r\ndata: line1\r\ndata:line2\r\n\r\ndata: second\rdata: third\r\r";
        let mut events = d.push(wire.as_bytes());
        // The final bare \r is held as a possible split CRLF until
        // finish(), so the second event completes there.
        assert_eq!(events.len(), 1);
        events.extend(d.finish());
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event.as_deref(), Some("greeting"));
        assert_eq!(events[0].data, "line1\nline2");
        assert_eq!(events[1].data, "second\nthird");
        assert_eq!(d.last_event_id(), Some("9"));
    }

    #[test]
    fn decoder_finish_flushes_unterminated_event() {
        let mut d = SseDecoder::new();
        assert!(d.push(b"data: tail").is_empty());
        let events = d.finish();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "tail");
    }

    #[test]
    fn decoder_event_without_data_does_not_dispatch() {
        let mut d = SseDecoder::new();
        let events = d.push(b"event: ping\n\ndata: x\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, None);
    }

    #[test]
    fn render_round_trips_through_decoder() {
        let events = vec![
            SseEvent::named("message_start", "{\"a\":1}"),
            SseEvent::data("[DONE]"),
            SseEvent::data("multi\nline"),
        ];
        let mut d = SseDecoder::new();
        let back = d.push(render_events(&events).as_bytes());
        assert_eq!(back, events);
    }

    // -- byte-split equivalence (fuzz-ish) ---------------------------

    #[test]
    fn openai_to_anthropic_every_byte_split_matches_whole() {
        let sample = openai_sample();
        let (whole, _) = run_oa(sample.as_bytes());
        let whole = render_events(&whole);
        for split in 0..=sample.len() {
            let mut t = OpenAiToAnthropic::new();
            let mut out = t.feed(&sample.as_bytes()[..split]);
            out.extend(t.feed(&sample.as_bytes()[split..]));
            out.extend(t.finish());
            assert_eq!(render_events(&out), whole, "split at {split}");
        }
    }

    #[test]
    fn anthropic_to_openai_every_byte_split_matches_whole() {
        let sample = anthropic_sample();
        let (whole, _) = run_ao(sample.as_bytes());
        let whole = render_events(&whole);
        for split in 0..=sample.len() {
            let mut t = AnthropicToOpenAi::with_options(AnthropicToOpenAiOptions {
                include_usage: true,
                created: Some(42),
                ..Default::default()
            });
            let mut out = t.feed(&sample.as_bytes()[..split]);
            out.extend(t.feed(&sample.as_bytes()[split..]));
            out.extend(t.finish());
            assert_eq!(render_events(&out), whole, "split at {split}");
        }
    }

    #[test]
    fn byte_by_byte_and_lcg_chunking_match_whole() {
        for sample in [openai_sample(), anthropic_sample()] {
            let is_oa = sample.contains("chat.completion.chunk");
            let whole = if is_oa {
                render_events(&run_oa(sample.as_bytes()).0)
            } else {
                render_events(&run_ao(sample.as_bytes()).0)
            };
            // Deterministic pseudo-random chunk sizes (LCG).
            let mut seed = 0x2545F491u32;
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut rest = sample.as_bytes();
            while !rest.is_empty() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = ((seed >> 16) % 23 + 1) as usize;
                let n = n.min(rest.len());
                chunks.push(&rest[..n]);
                rest = &rest[n..];
            }
            let got = if is_oa {
                let mut t = OpenAiToAnthropic::new();
                let mut out = Vec::new();
                for c in &chunks {
                    out.extend(t.feed(c));
                }
                out.extend(t.finish());
                render_events(&out)
            } else {
                let mut t = AnthropicToOpenAi::with_options(AnthropicToOpenAiOptions {
                    include_usage: true,
                    created: Some(42),
                    ..Default::default()
                });
                let mut out = Vec::new();
                for c in &chunks {
                    out.extend(t.feed(c));
                }
                out.extend(t.finish());
                render_events(&out)
            };
            assert_eq!(got, whole);
            // Byte-by-byte is the extreme case of the split tests,
            // asserted explicitly for the decoder contract.
            let mut d = SseDecoder::new();
            let mut count = 0;
            for b in sample.as_bytes() {
                count += d.push(&[*b]).len();
            }
            count += d.finish().len();
            assert!(count > 5);
        }
    }

    #[test]
    fn split_bom_and_crlf_across_feeds() {
        let mut t = OpenAiToAnthropic::new();
        let mut wire = vec![0xEF, 0xBB, 0xBF];
        wire.extend_from_slice(
            oa_chunk(json!({"role":"assistant","content":"hi"}), Some("stop"))
                .replace('\n', "\r\n")
                .as_bytes(),
        );
        wire.extend_from_slice(b"data: [DONE]\r\n\r\n");
        // Feed BOM one byte at a time, then split every CRLF pair by
        // feeding in 3-byte pieces.
        let mut out = Vec::new();
        for b in &wire[..3] {
            out.extend(t.feed(&[*b]));
        }
        for piece in wire[3..].chunks(3) {
            out.extend(t.feed(piece));
        }
        out.extend(t.finish());
        assert_eq!(names(&out).last(), Some(&"message_stop"));
        assert!(payloads(&out).iter().any(|v| {
            v["delta"]["text"] == json!("hi")
        }));
    }

    // -- OpenAI -> Anthropic semantics -------------------------------

    #[test]
    fn oa_full_stream_shape_and_usage() {
        let (events, t) = run_oa(openai_sample().as_bytes());
        assert_eq!(
            names(&events),
            vec![
                "message_start",
                "content_block_start", // thinking
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "content_block_start", // text
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "content_block_start", // tool a
                "content_block_delta",
                "content_block_start", // tool b (a stays open)
                "content_block_delta",
                "content_block_delta", // a args continue
                "content_block_delta", // b args continue
                "content_block_stop",  // a
                "content_block_stop",  // b
                "message_delta",
                "message_stop",
            ]
        );
        let p = payloads(&events);
        assert_eq!(p[0]["message"]["id"], json!("chatcmpl-1"));
        assert_eq!(p[0]["message"]["model"], json!("gpt-x"));
        assert_eq!(p[1]["content_block"]["type"], json!("thinking"));
        assert_eq!(p[9]["content_block"]["name"], json!("get_weather"));
        assert_eq!(p[9]["content_block"]["id"], json!("call_a"));
        let delta = p.iter().find(|v| v["type"] == "message_delta").unwrap();
        assert_eq!(delta["delta"]["stop_reason"], json!("tool_use"));
        // OpenAI prompt 11 includes 5 cached: Anthropic input is 6.
        assert_eq!(delta["usage"]["input_tokens"], json!(6));
        assert_eq!(delta["usage"]["output_tokens"], json!(22));
        assert_eq!(delta["usage"]["cache_read_input_tokens"], json!(5));
        assert_eq!(t.usage().unwrap().total_tokens(), 33);
        assert_eq!(t.stop_reason(), Some(&StopReason::ToolUse));
        assert!(t.is_terminal());
        // Tool argument fragments reassemble per block.
        let mut args: HashMap<i64, String> = HashMap::new();
        for v in &p {
            if v["delta"]["type"] == "input_json_delta" {
                args.entry(v["index"].as_i64().unwrap())
                    .or_default()
                    .push_str(v["delta"]["partial_json"].as_str().unwrap());
            }
        }
        let mut reassembled: Vec<&String> = args.values().collect();
        reassembled.sort();
        assert_eq!(
            reassembled,
            vec!["{\"city\":\"\u{6a9}\u{627}\u{628}\u{644}\"}", "{\"tz\":\"Asia/Kabul\"}"]
        );
    }

    #[test]
    fn oa_emits_incrementally_before_stream_ends() {
        let mut t = OpenAiToAnthropic::new();
        let first = t.feed_str(&oa_chunk(
            json!({"role":"assistant","content":"partial"}),
            None,
        ));
        // message_start + block start + delta, with no finish seen.
        assert_eq!(first.len(), 3);
        assert_eq!(first[2].event.as_deref(), Some("content_block_delta"));
        assert!(!t.is_terminal());
        // Finish chunk alone does not emit terminal events yet:
        // the usage chunk may still follow.
        let second = t.feed_str(&oa_chunk(json!({}), Some("stop")));
        assert!(second.is_empty());
        let third = t.feed_str("data: [DONE]\n\n");
        assert_eq!(names(&third), vec!["content_block_stop", "message_delta", "message_stop"]);
    }

    #[test]
    fn oa_finish_mappings_and_no_usage() {
        for (finish, stop) in [
            ("stop", "end_turn"),
            ("length", "max_tokens"),
            ("content_filter", "refusal"),
            ("tool_calls", "tool_use"),
        ] {
            let wire = format!(
                "{}{}data: [DONE]\n\n",
                oa_chunk(json!({"content":"x"}), None),
                oa_chunk(json!({}), Some(finish)),
            );
            let (events, _) = run_oa(wire.as_bytes());
            let delta = payloads(&events)
                .into_iter()
                .find(|v| v["type"] == "message_delta")
                .unwrap();
            assert_eq!(delta["delta"]["stop_reason"], json!(stop), "{finish}");
            assert_eq!(delta["usage"]["output_tokens"], json!(0));
        }
    }

    #[test]
    fn oa_usage_on_finish_chunk_closes_without_done() {
        let wire = format!(
            "data: {}\n\n",
            json!({"id":"c1","model":"m","choices":[{"index":0,
                    "delta":{"content":"x"},"finish_reason":"stop"}],
                   "usage":{"prompt_tokens":3,"completion_tokens":4,"total_tokens":7}})
        );
        let (events, t) = run_oa(wire.as_bytes());
        assert_eq!(names(&events).last(), Some(&"message_stop"));
        assert_eq!(t.usage().unwrap().prompt_tokens, 3);
    }

    #[test]
    fn oa_mid_stream_error_and_error_before_start() {
        let wire = format!(
            "{}{}",
            oa_chunk(json!({"content":"half"}), None),
            "data: {\"error\":{\"message\":\"slow down\",\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\"}}\n\n",
        );
        let (events, t) = run_oa(wire.as_bytes());
        assert_eq!(
            names(&events),
            vec!["message_start", "content_block_start", "content_block_delta",
                 "content_block_stop", "error"]
        );
        let err = payloads(&events).pop().unwrap();
        assert_eq!(err["error"]["type"], json!("rate_limit_error"));
        assert_eq!(err["error"]["message"], json!("slow down"));
        assert_eq!(t.error(), Some("slow down"));
        // Input after the error is ignored.
        let mut t = t;
        assert!(t.feed_str(&oa_chunk(json!({"content":"late"}), None)).is_empty());

        let (events, _) = run_oa(
            b"data: {\"error\":{\"message\":\"bad key\",\"type\":\"invalid_request_error\",\"code\":\"invalid_api_key\"}}\n\n",
        );
        assert_eq!(names(&events), vec!["error"]);
        assert_eq!(payloads(&events)[0]["error"]["type"], json!("authentication_error"));
    }

    #[test]
    fn oa_malformed_chunk_is_error_event() {
        let wire = format!("{}data: {{not json}}\n\n", oa_chunk(json!({"content":"x"}), None));
        let (events, t) = run_oa(wire.as_bytes());
        assert_eq!(names(&events).last(), Some(&"error"));
        assert!(t.error().unwrap().contains("malformed"));
    }

    #[test]
    fn oa_truncation_empty_and_done_without_finish() {
        // Content but EOF with no finish/[DONE]: truncation error.
        let (events, t) = run_oa(oa_chunk(json!({"content":"cut"}), None).as_bytes());
        assert_eq!(names(&events).last(), Some(&"error"));
        assert!(t.error().unwrap().contains("truncated"));
        // Empty stream: nothing fabricated.
        let (events, _) = run_oa(b"");
        assert!(events.is_empty());
        // [DONE] without a finish chunk: clean end_turn.
        let wire = format!("{}data: [DONE]\n\n", oa_chunk(json!({"content":"x"}), None));
        let (events, t) = run_oa(wire.as_bytes());
        assert_eq!(names(&events).last(), Some(&"message_stop"));
        assert_eq!(t.stop_reason(), Some(&StopReason::EndTurn));
        // Finish chunk then EOF (no [DONE], no usage): clean close.
        let wire = format!(
            "{}{}",
            oa_chunk(json!({"content":"x"}), None),
            oa_chunk(json!({}), Some("length")),
        );
        let (events, t) = run_oa(wire.as_bytes());
        assert_eq!(names(&events).last(), Some(&"message_stop"));
        assert_eq!(t.stop_reason(), Some(&StopReason::MaxTokens));
    }

    #[test]
    fn oa_refusal_legacy_function_call_and_array_content() {
        let wire = format!(
            "{}{}{}data: [DONE]\n\n",
            oa_chunk(json!({"content":[{"type":"text","text":"array "},
                                        {"type":"text","text":"parts"}]}), None),
            oa_chunk(json!({"refusal":"cannot help"}), None),
            oa_chunk(json!({"function_call":{"name":"legacy_fn","arguments":"{\"a\":1}"}}),
                     Some("function_call")),
        );
        let (events, _) = run_oa(wire.as_bytes());
        let p = payloads(&events);
        let texts: Vec<&str> = p
            .iter()
            .filter(|v| v["delta"]["type"] == "text_delta")
            .map(|v| v["delta"]["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts, vec!["array parts", "cannot help"]);
        let tool = p
            .iter()
            .find(|v| v["content_block"]["type"] == "tool_use")
            .unwrap();
        assert_eq!(tool["content_block"]["name"], json!("legacy_fn"));
        assert_eq!(tool["content_block"]["id"], json!("call_0"));
    }

    #[test]
    fn oa_extra_choices_counted_and_dropped() {
        let wire = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"id":"c","model":"m","choices":[
                {"index":0,"delta":{"content":"main"},"finish_reason":"stop"},
                {"index":1,"delta":{"content":"alt"},"finish_reason":"stop"}]})
        );
        let (events, t) = run_oa(wire.as_bytes());
        assert_eq!(t.dropped_choices(), 1);
        assert!(!render_events(&events).contains("alt"));
    }

    // -- Anthropic -> OpenAI semantics -------------------------------

    #[test]
    fn ao_full_stream_shape_and_usage() {
        let (events, t) = run_ao(anthropic_sample().as_bytes());
        assert_eq!(events.last().unwrap().data, "[DONE]");
        let p = payloads(&events);
        // role, thinking, text, tool start, 2 arg deltas, finish, usage
        assert_eq!(p.len(), 8);
        assert_eq!(p[0]["choices"][0]["delta"]["role"], json!("assistant"));
        assert_eq!(p[0]["id"], json!("msg_1"));
        assert_eq!(p[0]["created"], json!(42));
        assert_eq!(p[1]["choices"][0]["delta"]["reasoning_content"], json!("\u{641}\u{6a9}\u{631} 🤔"));
        assert_eq!(p[2]["choices"][0]["delta"]["content"], json!("\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}"));
        let tool = &p[3]["choices"][0]["delta"]["tool_calls"][0];
        assert_eq!(tool["index"], json!(0));
        assert_eq!(tool["id"], json!("toolu_1"));
        assert_eq!(tool["function"]["name"], json!("get_weather"));
        assert_eq!(tool["function"]["arguments"], json!(""));
        assert_eq!(
            p[4]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            json!("{\"city\":")
        );
        assert_eq!(p[6]["choices"][0]["finish_reason"], json!("tool_calls"));
        assert_eq!(p[7]["choices"], json!([]));
        // 13 uncached + 4 cache-read + 2 cache-creation = 19 total.
        assert_eq!(p[7]["usage"]["prompt_tokens"], json!(19));
        assert_eq!(p[7]["usage"]["completion_tokens"], json!(17));
        assert_eq!(p[7]["usage"]["total_tokens"], json!(36));
        assert_eq!(p[7]["usage"]["prompt_tokens_details"]["cached_tokens"], json!(4));
        assert_eq!(t.signatures(), ["sig-abc".to_string()].as_slice());
        assert_eq!(t.pings(), 1);
        assert_eq!(t.stop_reason(), Some(&StopReason::ToolUse));
        assert_eq!(t.usage().unwrap().cache_creation_tokens, 2);
    }

    #[test]
    fn ao_emits_incrementally_and_usage_is_opt_in() {
        let mut t = AnthropicToOpenAi::with_options(AnthropicToOpenAiOptions {
            include_usage: false,
            created: Some(1),
            ..Default::default()
        });
        let first = t.feed_str(&anth_event("message_start", json!({"type":"message_start",
            "message":{"id":"msg_9","model":"claude-x","usage":{"input_tokens":2}}})));
        assert_eq!(first.len(), 1); // role chunk immediately
        let mut rest = t.feed_str(&anth_event("content_block_delta",
            json!({"type":"content_block_delta","index":0,
                   "delta":{"type":"text_delta","text":"hi"}})));
        assert_eq!(rest.len(), 1);
        rest.extend(t.feed_str(&anth_event("message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},
                   "usage":{"output_tokens":3}}))));
        assert_eq!(rest.len(), 1); // no finish until message_stop
        rest.extend(t.feed_str(&anth_event("message_stop",
            json!({"type":"message_stop"}))));
        let p = payloads(&rest);
        assert_eq!(p[1]["choices"][0]["finish_reason"], json!("stop"));
        assert_eq!(rest.last().unwrap().data, "[DONE]");
        // include_usage=false: no usage-only chunk anywhere.
        assert!(p.iter().all(|v| v.get("usage").is_none()));
        assert_eq!(t.usage().unwrap().completion_tokens, 3);
    }

    #[test]
    fn ao_stop_mappings() {
        for (stop, finish) in [
            ("end_turn", "stop"),
            ("max_tokens", "length"),
            ("tool_use", "tool_calls"),
            ("refusal", "content_filter"),
            ("stop_sequence", "stop"),
            ("pause_turn", "stop"),
            ("model_context_window_exceeded", "length"),
        ] {
            let mut wire = anth_event("message_start", json!({"type":"message_start",
                "message":{"id":"m","model":"c","usage":{"input_tokens":1}}}));
            wire.push_str(&anth_event("message_delta", json!({"type":"message_delta",
                "delta":{"stop_reason":stop,"stop_sequence":"END"},
                "usage":{"output_tokens":2}})));
            wire.push_str(&anth_event("message_stop", json!({"type":"message_stop"})));
            let (events, t) = run_ao(wire.as_bytes());
            let p = payloads(&events);
            let fin = p
                .iter()
                .find(|v| !v["choices"][0]["finish_reason"].is_null())
                .unwrap();
            assert_eq!(fin["choices"][0]["finish_reason"], json!(finish), "{stop}");
            if stop == "stop_sequence" {
                // Normalized form preserves what OpenAI cannot.
                assert_eq!(
                    t.stop_reason(),
                    Some(&StopReason::StopSequence(Some("END".to_string())))
                );
            }
        }
    }

    #[test]
    fn ao_error_mid_stream_and_before_start() {
        let mut wire = anth_event("message_start", json!({"type":"message_start",
            "message":{"id":"m","model":"c","usage":{"input_tokens":1}}}));
        wire.push_str(&anth_event("content_block_delta",
            json!({"type":"content_block_delta","index":0,
                   "delta":{"type":"text_delta","text":"half"}})));
        wire.push_str(&anth_event("error", json!({"type":"error",
            "error":{"type":"overloaded_error","message":"overloaded"}})));
        let (events, t) = run_ao(wire.as_bytes());
        assert_eq!(events.last().unwrap().data, "[DONE]");
        let p = payloads(&events);
        let err = p.last().unwrap();
        assert_eq!(err["error"]["type"], json!("overloaded_error"));
        assert_eq!(err["error"]["message"], json!("overloaded"));
        assert_eq!(t.error(), Some("overloaded"));

        let (events, _) = run_ao(anth_event("error", json!({"type":"error",
            "error":{"type":"authentication_error","message":"bad key"}})).as_bytes());
        assert_eq!(events.len(), 2); // error + [DONE], no role chunk
        assert_eq!(payloads(&events)[0]["error"]["message"], json!("bad key"));
    }

    #[test]
    fn ao_truncation_empty_and_missing_message_stop() {
        let wire = anth_event("message_start", json!({"type":"message_start",
            "message":{"id":"m","model":"c","usage":{"input_tokens":1}}}));
        let (events, t) = run_ao(wire.as_bytes());
        assert_eq!(events.last().unwrap().data, "[DONE]");
        assert!(t.error().unwrap().contains("truncated"));
        let (events, _) = run_ao(b"");
        assert!(events.is_empty());
        // message_delta seen, then EOF: clean finish.
        let mut wire = anth_event("message_start", json!({"type":"message_start",
            "message":{"id":"m","model":"c","usage":{"input_tokens":1}}}));
        wire.push_str(&anth_event("message_delta", json!({"type":"message_delta",
            "delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":9}})));
        let (events, t) = run_ao(wire.as_bytes());
        assert!(t.error().is_none());
        assert_eq!(events.last().unwrap().data, "[DONE]");
        assert_eq!(t.stop_reason(), Some(&StopReason::MaxTokens));
    }

    #[test]
    fn ao_initial_block_content_redacted_and_full_tool_input() {
        let mut wire = anth_event("message_start", json!({"type":"message_start",
            "message":{"id":"m","model":"c","usage":{"input_tokens":1}}}));
        wire.push_str(&anth_event("content_block_start",
            json!({"type":"content_block_start","index":0,
                   "content_block":{"type":"redacted_thinking","data":"opaque"}})));
        wire.push_str(&anth_event("content_block_start",
            json!({"type":"content_block_start","index":1,
                   "content_block":{"type":"text","text":"prefilled"}})));
        wire.push_str(&anth_event("content_block_start",
            json!({"type":"content_block_start","index":2,
                   "content_block":{"type":"tool_use","id":"toolu_2","name":"f",
                                    "input":{"a":1}}})));
        wire.push_str(&anth_event("content_block_delta",
            json!({"type":"content_block_delta","index":1,
                   "delta":{"type":"citations_delta","citation":{"type":"x"}}})));
        wire.push_str(&anth_event("message_delta", json!({"type":"message_delta",
            "delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":2}})));
        wire.push_str(&anth_event("message_stop", json!({"type":"message_stop"})));
        let (events, t) = run_ao(wire.as_bytes());
        let p = payloads(&events);
        assert!(p.iter().any(|v| v["choices"][0]["delta"]["content"] == "prefilled"));
        assert!(p.iter().any(|v| {
            v["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"] == "{\"a\":1}"
        }));
        assert_eq!(t.dropped_redacted_thinking(), 1);
        assert_eq!(t.dropped_citations(), 1);
    }

    #[test]
    fn ao_cumulative_usage_replaces_not_adds() {
        let mut wire = anth_event("message_start", json!({"type":"message_start",
            "message":{"id":"m","model":"c","usage":{"input_tokens":10,"output_tokens":1}}}));
        for out_tokens in [5, 9] {
            wire.push_str(&anth_event("message_delta", json!({"type":"message_delta",
                "delta":{"stop_reason":null},"usage":{"output_tokens":out_tokens}})));
        }
        wire.push_str(&anth_event("message_delta", json!({"type":"message_delta",
            "delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":12}})));
        wire.push_str(&anth_event("message_stop", json!({"type":"message_stop"})));
        let (_, t) = run_ao(wire.as_bytes());
        assert_eq!(t.usage().unwrap().prompt_tokens, 10);
        assert_eq!(t.usage().unwrap().completion_tokens, 12);
    }

    // -- cross-cutting ------------------------------------------------

    #[test]
    fn round_trip_openai_anthropic_openai_preserves_content() {
        let (anthropic_events, _) = run_oa(openai_sample().as_bytes());
        let wire = render_events(&anthropic_events);
        let (back, t) = run_ao(wire.as_bytes());
        let p = payloads(&back);
        let text: String = p
            .iter()
            .filter_map(|v| v["choices"][0]["delta"]["content"].as_str())
            .collect();
        assert_eq!(text, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}");
        let thinking: String = p
            .iter()
            .filter_map(|v| v["choices"][0]["delta"]["reasoning_content"].as_str())
            .collect();
        assert_eq!(thinking, "\u{641}\u{6a9}\u{631} \u{645}\u{6cc}\u{200c}\u{6a9}\u{646}\u{645} 🤔");
        let mut args: HashMap<i64, String> = HashMap::new();
        for v in &p {
            if let Some(calls) = v["choices"][0]["delta"]["tool_calls"].as_array() {
                for call in calls {
                    if let Some(a) = call["function"]["arguments"].as_str() {
                        args.entry(call["index"].as_i64().unwrap())
                            .or_default()
                            .push_str(a);
                    }
                }
            }
        }
        let mut reassembled: Vec<&String> = args.values().collect();
        reassembled.sort();
        assert_eq!(
            reassembled,
            vec!["{\"city\":\"\u{6a9}\u{627}\u{628}\u{644}\"}", "{\"tz\":\"Asia/Kabul\"}"]
        );
        assert_eq!(t.usage().unwrap().prompt_tokens, 11);
        assert_eq!(t.usage().unwrap().completion_tokens, 22);
    }

    #[test]
    fn oversized_line_fails_closed_with_error_event() {
        let options = StreamTranslateOptions {
            max_buffer_bytes: 128,
            ..Default::default()
        };
        let mut t = OpenAiToAnthropic::with_options(options);
        let big = format!("data: {}\n\n", "x".repeat(500));
        // Feed in pieces so no single push contains a full line
        // until well past the cap.
        let mut out = Vec::new();
        for piece in big.as_bytes().chunks(64) {
            out.extend(t.feed(piece));
        }
        assert_eq!(names(&out), vec!["error"]);
        assert!(t.error().unwrap().contains("buffer limit"));
        assert!(t.is_terminal());
    }

    #[test]
    fn unknown_events_and_keepalives_ignored() {
        let mut wire = String::from(": keepalive\n\n");
        wire.push_str(&anth_event("some_future_event",
            json!({"type":"some_future_event","x":1})));
        wire.push_str(&anthropic_sample());
        let (events, t) = run_ao(wire.as_bytes());
        assert!(t.error().is_none());
        assert_eq!(events.last().unwrap().data, "[DONE]");
    }
}
