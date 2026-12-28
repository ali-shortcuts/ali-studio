//! Streaming (SSE) formatting and token estimation for the gateway.
//!
//! Two wire formats are supported, matching the two ingress shapes in
//! [`super::Gateway`]:
//!
//! * **OpenAI** Chat Completions streaming: a sequence of
//!   `data: {...chat.completion.chunk...}` lines terminated by
//!   `data: [DONE]`.
//! * **Anthropic** Messages streaming: named SSE events
//!   (`message_start`, `content_block_start`, `content_block_delta`,
//!   `content_block_stop`, `message_delta`, `message_stop`).
//!
//! Providers that return a whole reply at once (echo, website sections)
//! can be presented as a stream by splitting the text with [`chunk_text`]
//! and feeding the pieces to [`openai_stream`] / [`anthropic_stream`].
//! Real upstream providers are proxied incrementally instead:
//! [`open_upstream_stream`] + [`pump_stream`] forward each chunk as it
//! arrives, with bounded-channel backpressure, prompt cancellation on
//! client disconnect, terminal error events in the client's shape, and
//! partial usage accounting at stream end.
//!
//! Token counts are *estimates* from a chars/words heuristic (see
//! [`estimate_tokens`]); they are for usage reporting, budgeting and
//! context-window guard rails, not billing-grade counts. The heuristic is
//! script-aware: Persian/Arabic text tokenizes far less efficiently than
//! English in common BPE vocabularies, so it is weighted accordingly.

use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Generic SSE framing
// ---------------------------------------------------------------------------

/// Frame one SSE event. `data` is serialized as single-line JSON, so
/// embedded newlines/quotes in model text can never break the framing.
/// The returned string ends with the blank line that terminates an event.
pub fn sse_event(event: Option<&str>, data: &Value) -> String {
    let mut out = String::new();
    if let Some(name) = event {
        out.push_str("event: ");
        out.push_str(name);
        out.push('\n');
    }
    out.push_str("data: ");
    out.push_str(&data.to_string());
    out.push_str("\n\n");
    out
}

/// An SSE comment line, usable as a keep-alive heartbeat. Clients ignore it.
pub fn sse_comment(text: &str) -> String {
    // A comment must stay on one line; drop any newlines in the text.
    let one_line: String = text.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
    format!(": {one_line}\n\n")
}

/// The OpenAI stream terminator.
pub fn sse_done() -> &'static str {
    "data: [DONE]\n\n"
}

/// Parse one SSE block (the text between blank lines) into
/// `(event_name, data)`. Comment lines are ignored and multiple `data:`
/// lines are joined with `\n`, per the SSE specification. Returns `None`
/// for a block with no data (e.g. a lone heartbeat comment).
pub fn parse_sse_block(block: &str) -> Option<(Option<String>, String)> {
    let mut event: Option<String> = None;
    let mut data_lines: Vec<&str> = Vec::new();
    for line in block.lines() {
        if line.starts_with(':') {
            continue; // comment / heartbeat
        } else if let Some(rest) = line.strip_prefix("event:") {
            event = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if data_lines.is_empty() {
        None
    } else {
        Some((event, data_lines.join("\n")))
    }
}

/// Split `text` into pieces of at most `max_chars` characters each,
/// never splitting a Unicode scalar value. Concatenating the pieces
/// reproduces `text` exactly. `max_chars == 0` yields the whole text as
/// one piece (or nothing, for empty text).
pub fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if max_chars == 0 {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        cur.push(ch);
        count += 1;
        if count == max_chars {
            out.push(std::mem::take(&mut cur));
            count = 0;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ---------------------------------------------------------------------------
// Usage / token estimation
// ---------------------------------------------------------------------------

/// Prompt/completion token counts for one exchange.
///
/// Wave 11 semantics (one meaning in both dialects): `prompt_tokens`
/// is the **total** prompt size, with cache read/creation as subsets
/// of it. Anthropic reports `input_tokens` as the *uncached* part
/// only, so parsing adds the cache fields; rendering subtracts them
/// back out. Before this, Anthropic cache tokens were missing from
/// prompt/total (quota and TPM under-counted) and OpenAI cached
/// tokens were double-counted on the Anthropic render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    /// Total prompt tokens, cache read/creation included.
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    /// Prompt-cache read tokens (Anthropic `cache_read_input_tokens`,
    /// OpenAI `prompt_tokens_details.cached_tokens`).
    pub cache_read_tokens: usize,
    /// Prompt-cache creation tokens (Anthropic only).
    pub cache_creation_tokens: usize,
}

impl Usage {
    pub fn new(prompt_tokens: usize, completion_tokens: usize) -> Self {
        Self { prompt_tokens, completion_tokens, cache_read_tokens: 0, cache_creation_tokens: 0 }
    }

    pub fn with_cache(mut self, read: usize, creation: usize) -> Self {
        self.cache_read_tokens = read;
        self.cache_creation_tokens = creation;
        self
    }

    pub fn total_tokens(&self) -> usize {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }

    /// Prompt tokens that were neither cache-read nor cache-written
    /// (Anthropic `input_tokens`).
    pub fn uncached_prompt_tokens(&self) -> usize {
        self.prompt_tokens
            .saturating_sub(self.cache_read_tokens)
            .saturating_sub(self.cache_creation_tokens)
    }

    /// Build from Anthropic's split reporting (uncached input plus
    /// cache read/creation) into the total-prompt representation.
    pub fn from_anthropic_parts(
        input_tokens: usize,
        output_tokens: usize,
        cache_read: usize,
        cache_creation: usize,
    ) -> Self {
        Self::new(
            input_tokens
                .saturating_add(cache_read)
                .saturating_add(cache_creation),
            output_tokens,
        )
        .with_cache(cache_read, cache_creation)
    }

    /// OpenAI `usage` object shape.
    pub fn to_openai_json(&self) -> Value {
        let mut v = json!({
            "prompt_tokens": self.prompt_tokens,
            "completion_tokens": self.completion_tokens,
            "total_tokens": self.total_tokens(),
        });
        if self.cache_read_tokens > 0 {
            v["prompt_tokens_details"] = json!({"cached_tokens": self.cache_read_tokens});
        }
        v
    }

    /// Anthropic `usage` object shape.
    pub fn to_anthropic_json(&self) -> Value {
        let mut v = json!({
            "input_tokens": self.uncached_prompt_tokens(),
            "output_tokens": self.completion_tokens,
        });
        if self.cache_read_tokens > 0 {
            v["cache_read_input_tokens"] = json!(self.cache_read_tokens);
        }
        if self.cache_creation_tokens > 0 {
            v["cache_creation_input_tokens"] = json!(self.cache_creation_tokens);
        }
        v
    }

    /// Parse an OpenAI usage object (cache details included).
    /// Both sides must be reported (or derivable from a reported
    /// `total_tokens`): a missing side is unknown, not zero —
    /// returning `Some(usage)` with a fabricated 0 suppressed the
    /// caller's estimate and under-billed quota/ledger.
    pub fn from_openai_json(v: &Value) -> Option<Self> {
        let cached =
            v["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0) as usize;
        let total = v["total_tokens"].as_u64().map(|n| n as usize);
        let prompt = match (v["prompt_tokens"].as_u64(), total, v["completion_tokens"].as_u64()) {
            (Some(p), _, _) => p as usize,
            (None, Some(t), Some(c)) => t.saturating_sub(c as usize),
            _ => return None,
        };
        let completion = match (v["completion_tokens"].as_u64(), total) {
            (Some(c), _) => c as usize,
            (None, Some(t)) => t.saturating_sub(prompt),
            _ => return None,
        };
        // prompt_tokens already includes cached tokens; an upstream
        // reporting cached > prompt is inconsistent — clamp the
        // total up so the subset invariant always holds.
        Some(Self::new(prompt.max(cached), completion).with_cache(cached, 0))
    }

    /// Parse an Anthropic usage object (cache fields included).
    /// `None` when input or output was not reported at all (an
    /// empty/absent usage object is unknown usage, never 0/0).
    /// Prompt-side Anthropic usage from a `message_start` event,
    /// where output tokens are not final yet. Completion is left
    /// 0 for the caller to fill from `message_delta`; this is a
    /// partial merge input, never a complete reported usage.
    pub fn from_anthropic_prompt_json(v: &Value) -> Self {
        Self::from_anthropic_parts(
            v["input_tokens"].as_u64().unwrap_or(0) as usize,
            0,
            v["cache_read_input_tokens"].as_u64().unwrap_or(0) as usize,
            v["cache_creation_input_tokens"].as_u64().unwrap_or(0) as usize,
        )
    }

    pub fn from_anthropic_json(v: &Value) -> Option<Self> {
        Some(Self::from_anthropic_parts(
            v["input_tokens"].as_u64()? as usize,
            v["output_tokens"].as_u64()? as usize,
            v["cache_read_input_tokens"].as_u64().unwrap_or(0) as usize,
            v["cache_creation_input_tokens"].as_u64().unwrap_or(0) as usize,
        ))
    }
}

/// Breakdown behind [`estimate_tokens`], for debugging and tests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenEstimate {
    /// Final estimate: `max(ceil(weighted_chars), words)`, at least 1 for
    /// non-empty text, 0 for empty text.
    pub tokens: usize,
    /// Number of Unicode scalar values in the text.
    pub chars: usize,
    /// Whitespace-separated word count.
    pub words: usize,
    /// Script-weighted character sum before rounding/flooring.
    pub weighted_chars: f64,
}

/// Approximate tokens-per-character weight for one character.
///
/// Rough calibration against common BPE tokenizers:
/// * ASCII letters average ~4 chars/token in English prose.
/// * Persian/Arabic script fragments much more (~1.8 chars/token):
///   most words split into several tokens, and characters such as the
///   ZWNJ (U+200C) often start a new token. Diacritics are cheap
///   because they usually merge with the preceding letter.
/// * CJK characters are roughly one token each; Hangul slightly less.
/// * Digits group up to three per token; punctuation/symbols and emoji
///   are expensive relative to their length (code tokenizes poorly).
fn char_weight(c: char) -> f64 {
    let cp = c as u32;
    match cp {
        // Whitespace usually merges with the following word.
        0x20 | 0x09 => 0.05,
        0x0A | 0x0D => 0.25,
        // ASCII letters / digits / punctuation.
        0x41..=0x5A | 0x61..=0x7A => 0.25,
        0x30..=0x39 => 0.333,
        0x21..=0x2F | 0x3A..=0x40 | 0x5B..=0x60 | 0x7B..=0x7E => 0.5,
        // Combining marks and joiners ride along with their base letter.
        0x0300..=0x036F | 0x200C | 0x200D | 0xFE00..=0xFE0F => 0.05,
        // Arabic vowel marks / diacritics (harakat) similarly merge.
        0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7 | 0x06E8
        | 0x06EA..=0x06ED => 0.1,
        // Persian/Arabic script: Arabic, Arabic Supplement, Arabic
        // Extended-A, and the presentation forms.
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF
        | 0xFE70..=0xFEFF => 0.55,
        // Hebrew.
        0x0590..=0x05FF => 0.5,
        // Cyrillic and Greek tokenize worse than Latin, better than Arabic.
        0x0370..=0x03FF | 0x0400..=0x04FF => 0.4,
        // Latin Extended (accented European text).
        0x00C0..=0x024F => 0.35,
        // Devanagari and other Indic scripts.
        0x0900..=0x097F => 0.6,
        // CJK ideographs / kana: ~1 token per character.
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF => 1.0,
        // Hangul syllables.
        0xAC00..=0xD7AF => 0.8,
        // Emoji and pictographs often take multiple tokens.
        0x1F000..=0x1FAFF | 0x2600..=0x27BF => 1.5,
        // Everything else (other scripts, symbols, general punctuation).
        _ => 0.5,
    }
}

/// Estimate the token count of `text` with a script-aware chars/words
/// heuristic. See [`TokenEstimate`] for the formula.
pub fn estimate_tokens_detailed(text: &str) -> TokenEstimate {
    let chars = text.chars().count();
    let words = text.split_whitespace().count();
    let weighted_chars: f64 = text.chars().map(char_weight).sum();
    let tokens = if chars == 0 {
        0
    } else {
        // Each whitespace-separated word costs at least one token (catches
        // spaced-out letters/code that the char weight under-counts).
        (weighted_chars.ceil() as usize).max(words).max(1)
    };
    TokenEstimate { tokens, chars, words, weighted_chars }
}

/// Estimate the token count of `text`. Empty text is 0; any non-empty
/// text is at least 1.
pub fn estimate_tokens(text: &str) -> usize {
    estimate_tokens_detailed(text).tokens
}

/// Estimate prompt tokens for a chat request: per-message framing
/// overhead (role + separators, ~4 tokens) plus the reply priming
/// overhead (~3 tokens), on top of the content estimates. `messages` is
/// `(role, text)` pairs, as in [`super::ChatRequest`].
pub fn estimate_chat_tokens(messages: &[(String, String)], system: Option<&str>) -> usize {
    let system = system.filter(|s| !s.is_empty());
    if messages.is_empty() && system.is_none() {
        return 0;
    }
    let mut total = 3; // reply priming
    if let Some(s) = system {
        total += 4 + estimate_tokens(s);
    }
    for (_role, text) in messages {
        total += 4 + estimate_tokens(text);
    }
    total
}

/// Estimate [`Usage`] for a prompt/completion text pair.
pub fn estimate_usage(prompt: &str, completion: &str) -> Usage {
    Usage::new(estimate_tokens(prompt), estimate_tokens(completion))
}

// ---------------------------------------------------------------------------
// Finish/stop reason mapping between the two formats
// ---------------------------------------------------------------------------

/// Normalized stop/finish reason. The two dialects overlap but are
/// not identical: Anthropic `pause_turn` and `stop_sequence` (with the
/// matched sequence) have no OpenAI twin and render lossily as
/// `"stop"` there; the enum preserves them for Anthropic-side replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    ToolUse,
    Refusal,
    StopSequence(Option<String>),
    PauseTurn,
    ContextWindowExceeded,
    Unknown(String),
}

impl StopReason {
    pub fn from_openai(finish_reason: &str) -> Self {
        match finish_reason {
            "stop" => Self::EndTurn,
            "length" => Self::MaxTokens,
            "tool_calls" | "function_call" => Self::ToolUse,
            "content_filter" => Self::Refusal,
            "stop_sequence" => Self::StopSequence(None),
            other => Self::Unknown(other.to_string()),
        }
    }
    pub fn from_anthropic(stop_reason: &str, stop_sequence: Option<&str>) -> Self {
        match stop_reason {
            "end_turn" => Self::EndTurn,
            "max_tokens" => Self::MaxTokens,
            "tool_use" => Self::ToolUse,
            "refusal" => Self::Refusal,
            "stop_sequence" => Self::StopSequence(stop_sequence.map(|s| s.to_string())),
            "pause_turn" => Self::PauseTurn,
            "model_context_window_exceeded" => Self::ContextWindowExceeded,
            other => Self::Unknown(other.to_string()),
        }
    }
    pub fn to_openai(&self) -> &'static str {
        match self {
            Self::MaxTokens | Self::ContextWindowExceeded => "length",
            Self::ToolUse => "tool_calls",
            Self::Refusal => "content_filter",
            // EndTurn, StopSequence, PauseTurn, Unknown: lossy "stop".
            _ => "stop",
        }
    }
    pub fn to_anthropic(&self) -> &'static str {
        match self {
            Self::MaxTokens => "max_tokens",
            Self::ToolUse => "tool_use",
            Self::Refusal => "refusal",
            Self::StopSequence(_) => "stop_sequence",
            Self::PauseTurn => "pause_turn",
            Self::ContextWindowExceeded => "model_context_window_exceeded",
            _ => "end_turn",
        }
    }
    pub fn stop_sequence(&self) -> Option<&str> {
        match self {
            Self::StopSequence(seq) => seq.as_deref(),
            _ => None,
        }
    }
}

/// Map an OpenAI `finish_reason` to the Anthropic `stop_reason`.
pub fn anthropic_stop_reason(finish_reason: &str) -> &'static str {
    StopReason::from_openai(finish_reason).to_anthropic()
}

/// Map an Anthropic `stop_reason` to the OpenAI `finish_reason`.
pub fn openai_finish_reason(stop_reason: &str) -> &'static str {
    StopReason::from_anthropic(stop_reason, None).to_openai()
}

// ---------------------------------------------------------------------------
// OpenAI chat.completion.chunk streaming
// ---------------------------------------------------------------------------

/// One `chat.completion.chunk` object. Pass `role: true` for the opening
/// chunk (delta carries `{"role":"assistant","content":""}`), a
/// `content` piece for text chunks, and a `finish_reason` for the final
/// chunk. All three may be combined, but the usual sequence keeps them
/// separate.
pub fn openai_chunk(
    id: &str,
    model: &str,
    created: u64,
    role: bool,
    content: Option<&str>,
    finish_reason: Option<&str>,
) -> Value {
    let mut delta = json!({});
    if role {
        delta["role"] = json!("assistant");
        delta["content"] = json!("");
    }
    if let Some(text) = content {
        delta["content"] = json!(text);
    }
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": delta,
            "logprobs": null,
            "finish_reason": finish_reason,
        }],
    })
}

/// SSE-framed [`openai_chunk`].
pub fn openai_sse_chunk(
    id: &str,
    model: &str,
    created: u64,
    role: bool,
    content: Option<&str>,
    finish_reason: Option<&str>,
) -> String {
    sse_event(None, &openai_chunk(id, model, created, role, content, finish_reason))
}

/// The trailing usage chunk OpenAI sends when the client asked for
/// `stream_options.include_usage`: empty `choices`, populated `usage`.
pub fn openai_usage_chunk(id: &str, model: &str, created: u64, usage: Usage) -> Value {
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [],
        "usage": usage.to_openai_json(),
    })
}

/// SSE-framed error in OpenAI shape (`{"error": {...}}`).
pub fn openai_error_sse(message: &str, error_type: &str) -> String {
    sse_event(None, &json!({
        "error": { "message": message, "type": error_type, "param": null, "code": null }
    }))
}

/// A complete OpenAI stream for `chunks` of assistant text: opening role
/// chunk, one chunk per text piece (empty pieces skipped), final chunk
/// with `finish_reason`, an optional usage chunk, and `data: [DONE]`.
pub fn openai_stream(
    id: &str,
    model: &str,
    created: u64,
    chunks: &[&str],
    finish_reason: &str,
    usage: Option<Usage>,
) -> String {
    let mut out = openai_sse_chunk(id, model, created, true, None, None);
    for piece in chunks {
        if !piece.is_empty() {
            out.push_str(&openai_sse_chunk(id, model, created, false, Some(piece), None));
        }
    }
    out.push_str(&openai_sse_chunk(id, model, created, false, None, Some(finish_reason)));
    if let Some(usage) = usage {
        out.push_str(&sse_event(None, &openai_usage_chunk(id, model, created, usage)));
    }
    out.push_str(sse_done());
    out
}

// ---------------------------------------------------------------------------
// Anthropic Messages streaming
// ---------------------------------------------------------------------------

/// `message_start` event value. Output tokens start at 0 here; the real
/// count arrives in `message_delta`.
pub fn anthropic_message_start(id: &str, model: &str, input_tokens: usize) -> Value {
    json!({
        "type": "message_start",
        "message": {
            "id": id,
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [],
            "stop_reason": null,
            "stop_sequence": null,
            "usage": { "input_tokens": input_tokens, "output_tokens": 0 },
        },
    })
}

/// `content_block_start` event value for a text block at `index`.
pub fn anthropic_content_block_start(index: usize) -> Value {
    json!({
        "type": "content_block_start",
        "index": index,
        "content_block": { "type": "text", "text": "" },
    })
}

/// `content_block_delta` event value carrying one piece of text.
pub fn anthropic_text_delta(index: usize, text: &str) -> Value {
    json!({
        "type": "content_block_delta",
        "index": index,
        "delta": { "type": "text_delta", "text": text },
    })
}

/// `content_block_stop` event value.
pub fn anthropic_content_block_stop(index: usize) -> Value {
    json!({ "type": "content_block_stop", "index": index })
}

/// `message_delta` event value: final stop reason and output token count.
pub fn anthropic_message_delta(stop_reason: &str, output_tokens: usize) -> Value {
    anthropic_message_delta_full(&StopReason::from_anthropic(stop_reason, None), output_tokens)
}

/// `message_delta` carrying the matched stop sequence, when any.
pub fn anthropic_message_delta_full(stop: &StopReason, output_tokens: usize) -> Value {
    json!({
        "type": "message_delta",
        "delta": { "stop_reason": stop.to_anthropic(), "stop_sequence": stop.stop_sequence() },
        "usage": { "output_tokens": output_tokens },
    })
}

/// `message_stop` event value.
pub fn anthropic_message_stop() -> Value {
    json!({ "type": "message_stop" })
}

/// `ping` keep-alive event, SSE-framed.
pub fn anthropic_ping_sse() -> String {
    sse_event(Some("ping"), &json!({ "type": "ping" }))
}

/// SSE-framed error in Anthropic shape (`{"type":"error","error":{...}}`).
pub fn anthropic_error_sse(error_type: &str, message: &str) -> String {
    sse_event(Some("error"), &json!({
        "type": "error",
        "error": { "type": error_type, "message": message },
    }))
}

/// A complete Anthropic stream for `chunks` of assistant text, in the
/// canonical event order: `message_start`, `content_block_start`, one
/// `content_block_delta` per non-empty piece, `content_block_stop`,
/// `message_delta`, `message_stop`.
pub fn anthropic_stream(
    id: &str,
    model: &str,
    chunks: &[&str],
    input_tokens: usize,
    output_tokens: usize,
    stop_reason: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&sse_event(Some("message_start"), &anthropic_message_start(id, model, input_tokens)));
    out.push_str(&sse_event(Some("content_block_start"), &anthropic_content_block_start(0)));
    for piece in chunks {
        if !piece.is_empty() {
            out.push_str(&sse_event(Some("content_block_delta"), &anthropic_text_delta(0, piece)));
        }
    }
    out.push_str(&sse_event(Some("content_block_stop"), &anthropic_content_block_stop(0)));
    out.push_str(&sse_event(Some("message_delta"), &anthropic_message_delta(stop_reason, output_tokens)));
    out.push_str(&sse_event(Some("message_stop"), &anthropic_message_stop()));
    out
}

// ---------------------------------------------------------------------------
// Tool-call streaming (both shapes)
// ---------------------------------------------------------------------------

use crate::tools::ToolCall;

/// One OpenAI chunk carrying a tool-call delta. The first delta for a
/// call carries `id`/`type`/`function.name` with empty `arguments`;
/// following deltas carry argument-string fragments only.
pub fn openai_tool_call_chunk(
    id: &str,
    model: &str,
    created: u64,
    index: usize,
    call_id: Option<&str>,
    name: Option<&str>,
    arguments_fragment: &str,
) -> Value {
    let mut call = json!({"index": index, "function": {"arguments": arguments_fragment}});
    if let Some(cid) = call_id {
        call["id"] = json!(cid);
        call["type"] = json!("function");
    }
    if let Some(n) = name {
        call["function"]["name"] = json!(n);
    }
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": {"tool_calls": [call]},
            "logprobs": null,
            "finish_reason": null,
        }],
    })
}

/// `content_block_start` for an Anthropic `tool_use` block. `input`
/// starts empty; the real arguments arrive as `input_json_delta`s.
pub fn anthropic_tool_block_start(index: usize, call: &ToolCall) -> Value {
    json!({
        "type": "content_block_start",
        "index": index,
        "content_block": {"type": "tool_use", "id": call.id, "name": call.name, "input": {}},
    })
}

/// `content_block_delta` carrying a fragment of the tool input JSON.
pub fn anthropic_input_json_delta(index: usize, partial_json: &str) -> Value {
    json!({
        "type": "content_block_delta",
        "index": index,
        "delta": {"type": "input_json_delta", "partial_json": partial_json},
    })
}

/// Complete OpenAI stream for a reply with text and/or tool calls:
/// role chunk, text chunks, per-call header+argument fragments, final
/// chunk (`finish_reason` = `"tool_calls"` when calls are present and
/// the caller passes it), optional usage chunk, `[DONE]`.
pub fn openai_stream_full(
    id: &str,
    model: &str,
    created: u64,
    text_chunks: &[&str],
    tool_calls: &[ToolCall],
    finish_reason: &str,
    usage: Option<Usage>,
) -> String {
    let mut out = openai_sse_chunk(id, model, created, true, None, None);
    for piece in text_chunks {
        if !piece.is_empty() {
            out.push_str(&openai_sse_chunk(id, model, created, false, Some(piece), None));
        }
    }
    for (index, call) in tool_calls.iter().enumerate() {
        out.push_str(&sse_event(
            None,
            &openai_tool_call_chunk(id, model, created, index, Some(&call.id), Some(&call.name), ""),
        ));
        let args = call.arguments_string();
        for fragment in chunk_text(&args, 24) {
            out.push_str(&sse_event(
                None,
                &openai_tool_call_chunk(id, model, created, index, None, None, &fragment),
            ));
        }
    }
    out.push_str(&openai_sse_chunk(id, model, created, false, None, Some(finish_reason)));
    if let Some(usage) = usage {
        out.push_str(&sse_event(None, &openai_usage_chunk(id, model, created, usage)));
    }
    out.push_str(sse_done());
    out
}

/// Complete Anthropic stream for a reply with text and/or tool calls.
/// Block indices are sequential: text block (if any text, or no calls)
/// first, then one `tool_use` block per call, each closed before the
/// next opens, then `message_delta` + `message_stop`.
pub fn anthropic_stream_full(
    id: &str,
    model: &str,
    text_chunks: &[&str],
    tool_calls: &[ToolCall],
    input_tokens: usize,
    output_tokens: usize,
    stop_reason: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&sse_event(Some("message_start"), &anthropic_message_start(id, model, input_tokens)));
    let mut index = 0usize;
    let has_text = text_chunks.iter().any(|c| !c.is_empty());
    if has_text || tool_calls.is_empty() {
        out.push_str(&sse_event(Some("content_block_start"), &anthropic_content_block_start(index)));
        for piece in text_chunks {
            if !piece.is_empty() {
                out.push_str(&sse_event(Some("content_block_delta"), &anthropic_text_delta(index, piece)));
            }
        }
        out.push_str(&sse_event(Some("content_block_stop"), &anthropic_content_block_stop(index)));
        index += 1;
    }
    for call in tool_calls {
        out.push_str(&sse_event(Some("content_block_start"), &anthropic_tool_block_start(index, call)));
        let args = call.arguments_string();
        for fragment in chunk_text(&args, 24) {
            out.push_str(&sse_event(
                Some("content_block_delta"),
                &anthropic_input_json_delta(index, &fragment),
            ));
        }
        out.push_str(&sse_event(Some("content_block_stop"), &anthropic_content_block_stop(index)));
        index += 1;
    }
    out.push_str(&sse_event(Some("message_delta"), &anthropic_message_delta(stop_reason, output_tokens)));
    out.push_str(&sse_event(Some("message_stop"), &anthropic_message_stop()));
    out
}


// ---------------------------------------------------------------------------
// Incremental SSE decoding + upstream stream reassembly
//
// The gateway emits streams; these are the inverse: parse a provider's
// stream (possibly split across network reads at arbitrary byte
// boundaries, with CRLF framing, heartbeats and empty deltas) back
// into one reply. Ordering violations are errors, never silently
// merged: content after the finish chunk, a second finish, deltas for
// unopened Anthropic blocks, events after message_stop.
// ---------------------------------------------------------------------------

/// Incremental SSE decoder: feed text fragments as they arrive, get
/// completed `(event_name, data)` pairs. Handles `\n\n`, `\r\n\r\n`
/// and mixed framing; a trailing partial block stays buffered until
/// [`SseDecoder::finish`].
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: String,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&mut self, fragment: &str) -> Vec<(Option<String>, String)> {
        self.buffer.push_str(fragment);
        let mut out = Vec::new();
        loop {
            // Find the earliest blank-line boundary in either framing.
            let lf = self.buffer.find("\n\n").map(|i| (i, 2));
            let crlf = self.buffer.find("\r\n\r\n").map(|i| (i, 4));
            let (idx, len) = match (lf, crlf) {
                (Some(a), Some(b)) => if a.0 <= b.0 { a } else { b },
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => break,
            };
            let block: String = self.buffer.drain(..idx + len).collect();
            if let Some(ev) = parse_sse_block(block.trim_end_matches(['\r', '\n'])) {
                out.push(ev);
            }
        }
        out
    }
    /// Flush a final block that arrived without its blank line.
    pub fn finish(mut self) -> Vec<(Option<String>, String)> {
        let rest = std::mem::take(&mut self.buffer);
        let rest = rest.trim_end_matches(['\r', '\n']);
        if rest.trim().is_empty() {
            Vec::new()
        } else {
            parse_sse_block(rest).into_iter().collect()
        }
    }
}

/// Parse a complete SSE stream text into `(event_name, data)` pairs.
pub fn parse_sse_stream(text: &str) -> Vec<(Option<String>, String)> {
    let mut dec = SseDecoder::new();
    let mut out = dec.push(text);
    out.extend(dec.finish());
    out
}

/// One reassembled assistant reply from either streaming dialect.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StreamedReply {
    pub text: String,
    pub refusal: Option<String>,
    pub reasoning: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub stop: Option<StopReason>,
    pub usage: Option<Usage>,
}

/// Why a stream could not be reassembled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamError(pub String);

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stream error: {}", self.0)
    }
}
impl std::error::Error for StreamError {}

fn parse_partial_arguments(raw: &str) -> Value {
    // Empty fragments / no delta at all mean `{}` (some providers send
    // no input_json_delta for empty input). Invalid final JSON is
    // preserved as {"_raw": ...}, matching non-streaming handling.
    let raw = raw.trim();
    if raw.is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(v @ Value::Object(_)) => v,
        _ => json!({"_raw": raw}),
    }
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

/// Reassembles an OpenAI `chat.completion.chunk` stream. Parallel
/// tool calls may interleave by `index`; id/name may arrive late or
/// fragmented; empty/null deltas are ignored; a usage chunk
/// (`choices: []`) may follow the finish chunk, then `[DONE]`.
#[derive(Default)]
pub struct OpenAiStreamAccumulator {
    text: String,
    refusal: String,
    reasoning: String,
    calls: std::collections::BTreeMap<usize, PartialCall>,
    finish: Option<StopReason>,
    usage: Option<Usage>,
    done: bool,
}

impl OpenAiStreamAccumulator {
    pub fn new() -> Self {
        Self::default()
    }
    /// Feed one SSE data payload (`[DONE]` or a chunk JSON object).
    pub fn push_data(&mut self, data: &str) -> Result<(), StreamError> {
        if data.trim() == "[DONE]" {
            if self.done {
                return Err(StreamError("duplicate [DONE]".into()));
            }
            self.done = true;
            return Ok(());
        }
        let v: Value = serde_json::from_str(data)
            .map_err(|e| StreamError(format!("chunk is not valid JSON: {e}")))?;
        self.push_chunk(&v)
    }
    pub fn push_chunk(&mut self, v: &Value) -> Result<(), StreamError> {
        if self.done {
            return Err(StreamError("chunk after [DONE]".into()));
        }
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return Err(StreamError(format!(
                "upstream stream error: {}",
                err["message"].as_str().unwrap_or("unknown")
            )));
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            // Usage chunk is legal after finish; content is not.
            self.usage = Usage::from_openai_json(u).or(self.usage);
        }
        let Some(choice) = v["choices"].as_array().and_then(|c| c.first()) else {
            return Ok(()); // usage-only chunk
        };
        let delta = &choice["delta"];
        let has_content = delta["content"].as_str().map(|s| !s.is_empty()).unwrap_or(false)
            || delta["refusal"].as_str().map(|s| !s.is_empty()).unwrap_or(false)
            || (delta["reasoning_content"].as_str().or_else(|| delta["reasoning"].as_str())).map(|s| !s.is_empty()).unwrap_or(false)
            || delta["tool_calls"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
        if self.finish.is_some() && has_content {
            return Err(StreamError("content delta after finish_reason".into()));
        }
        if let Some(t) = delta["content"].as_str() {
            self.text.push_str(t);
        }
        if let Some(t) = delta["refusal"].as_str() {
            self.refusal.push_str(t);
        }
        if let Some(t) = delta["reasoning_content"].as_str()
            .or_else(|| delta["reasoning"].as_str())
        {
            self.reasoning.push_str(t);
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for c in calls {
                let index = c["index"].as_u64().unwrap_or(0) as usize;
                let entry = self.calls.entry(index).or_default();
                if let Some(id) = c["id"].as_str().filter(|v| !v.is_empty()) {
                    entry.id = id.to_string();
                }
                if let Some(name) = c["function"]["name"].as_str() {
                    entry.name.push_str(name);
                }
                if let Some(args) = c["function"]["arguments"].as_str() {
                    entry.arguments.push_str(args);
                }
            }
        }
        if let Some(finish) = choice["finish_reason"].as_str() {
            if self.finish.is_some() {
                return Err(StreamError("duplicate finish_reason".into()));
            }
            self.finish = Some(StopReason::from_openai(finish));
        }
        Ok(())
    }
    pub fn finish(self) -> StreamedReply {
        StreamedReply {
            text: self.text,
            refusal: Some(self.refusal).filter(|s| !s.is_empty()),
            reasoning: Some(self.reasoning).filter(|s| !s.is_empty()),
            tool_calls: self
                .calls
                .into_values()
                .map(|c| ToolCall {
                    id: c.id,
                    name: c.name,
                    arguments: parse_partial_arguments(&c.arguments),
                })
                .collect(),
            stop: self.finish,
            usage: self.usage,
        }
    }
}

#[derive(Default)]
struct PartialBlock {
    kind: String,
    text: String,
    id: String,
    name: String,
    arguments: String,
    open: bool,
}

/// Reassembles an Anthropic Messages stream: `message_start`,
/// per-index content blocks (`text_delta`, `input_json_delta` with
/// partial JSON, `thinking_delta`, `signature_delta`), `message_delta`
/// (stop reason + cumulative output tokens), `message_stop`. `ping`
/// events are ignored; `error` events fail.
#[derive(Default)]
pub struct AnthropicStreamAccumulator {
    blocks: std::collections::BTreeMap<usize, PartialBlock>,
    stop: Option<StopReason>,
    input_tokens: usize,
    output_tokens: usize,
    cache_read: usize,
    cache_creation: usize,
    started: bool,
    stopped: bool,
}

impl AnthropicStreamAccumulator {
    pub fn new() -> Self {
        Self::default()
    }
    /// Feed one SSE `(event_name, data)` pair.
    pub fn push_event(&mut self, event: Option<&str>, data: &str) -> Result<(), StreamError> {
        let v: Value = serde_json::from_str(data)
            .map_err(|e| StreamError(format!("event is not valid JSON: {e}")))?;
        let kind = event.or_else(|| v["type"].as_str()).unwrap_or("");
        if kind == "ping" {
            return Ok(()); // heartbeat may race the terminal events
        }
        if self.stopped {
            return Err(StreamError(format!("event {kind:?} after message_stop")));
        }
        match kind {
            "ping" => Ok(()),
            "error" => Err(StreamError(format!(
                "upstream stream error: {}",
                v["error"]["message"].as_str().unwrap_or("unknown")
            ))),
            "message_start" => {
                if self.started {
                    return Err(StreamError("duplicate message_start".into()));
                }
                self.started = true;
                let usage = &v["message"]["usage"];
                self.input_tokens = usage["input_tokens"].as_u64().unwrap_or(0) as usize;
                self.cache_read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0) as usize;
                self.cache_creation =
                    usage["cache_creation_input_tokens"].as_u64().unwrap_or(0) as usize;
                Ok(())
            }
            "content_block_start" => {
                let index = v["index"].as_u64().unwrap_or(0) as usize;
                if self.blocks.get(&index).map(|b| b.open).unwrap_or(false) {
                    return Err(StreamError(format!("content block {index} already open")));
                }
                let block = &v["content_block"];
                let mut partial = PartialBlock {
                    kind: block["type"].as_str().unwrap_or("").to_string(),
                    open: true,
                    ..Default::default()
                };
                // Non-streamed initial payload (e.g. text already present).
                if let Some(t) = block["text"].as_str() {
                    partial.text.push_str(t);
                }
                if partial.kind == "tool_use" {
                    partial.id = block["id"].as_str().unwrap_or("").to_string();
                    partial.name = block["name"].as_str().unwrap_or("").to_string();
                    if block["input"].is_object()
                        && !block["input"].as_object().map(|o| o.is_empty()).unwrap_or(true)
                    {
                        partial.arguments = block["input"].to_string();
                    }
                }
                if partial.kind == "thinking" {
                    if let Some(t) = block["thinking"].as_str() {
                        partial.text.push_str(t);
                    }
                }
                self.blocks.insert(index, partial);
                Ok(())
            }
            "content_block_delta" => {
                let index = v["index"].as_u64().unwrap_or(0) as usize;
                let block = self
                    .blocks
                    .get_mut(&index)
                    .filter(|b| b.open)
                    .ok_or_else(|| StreamError(format!("delta for unopened block {index}")))?;
                match v["delta"]["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(t) = v["delta"]["text"].as_str() {
                            block.text.push_str(t);
                        }
                    }
                    Some("input_json_delta") => {
                        if let Some(t) = v["delta"]["partial_json"].as_str() {
                            block.arguments.push_str(t); // may be "" — a no-op
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(t) = v["delta"]["thinking"].as_str() {
                            block.text.push_str(t);
                        }
                    }
                    // signature_delta / citations_delta: no reply text.
                    _ => {}
                }
                Ok(())
            }
            "content_block_stop" => {
                let index = v["index"].as_u64().unwrap_or(0) as usize;
                let block = self
                    .blocks
                    .get_mut(&index)
                    .filter(|b| b.open)
                    .ok_or_else(|| StreamError(format!("stop for unopened block {index}")))?;
                block.open = false;
                Ok(())
            }
            "message_delta" => {
                if self.blocks.values().any(|b| b.open) {
                    return Err(StreamError("message_delta with open content blocks".into()));
                }
                if let Some(reason) = v["delta"]["stop_reason"].as_str() {
                    self.stop = Some(StopReason::from_anthropic(
                        reason,
                        v["delta"]["stop_sequence"].as_str(),
                    ));
                }
                // Cumulative, not incremental: last value wins.
                if let Some(n) = v["usage"]["output_tokens"].as_u64() {
                    self.output_tokens = n as usize;
                }
                Ok(())
            }
            "message_stop" => {
                if self.stop.is_none() {
                    return Err(StreamError("message_stop before message_delta".into()));
                }
                self.stopped = true;
                Ok(())
            }
            other => Err(StreamError(format!("unknown Anthropic stream event {other:?}"))),
        }
    }
    pub fn finish(self) -> StreamedReply {
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        for block in self.blocks.into_values() {
            match block.kind.as_str() {
                "tool_use" => tool_calls.push(ToolCall {
                    id: block.id,
                    name: block.name,
                    arguments: parse_partial_arguments(&block.arguments),
                }),
                "thinking" | "redacted_thinking" => reasoning.push_str(&block.text),
                _ => text.push_str(&block.text),
            }
        }
        StreamedReply {
            text,
            refusal: None,
            reasoning: Some(reasoning).filter(|s| !s.is_empty()),
            tool_calls,
            stop: self.stop,
            usage: Some(Usage::from_anthropic_parts(
                self.input_tokens,
                self.output_tokens,
                self.cache_read,
                self.cache_creation,
            )),
        }
    }
}

/// Reassemble a whole OpenAI SSE stream text.
pub fn reassemble_openai_stream(text: &str) -> Result<StreamedReply, StreamError> {
    let mut acc = OpenAiStreamAccumulator::new();
    for (_, data) in parse_sse_stream(text) {
        acc.push_data(&data)?;
    }
    Ok(acc.finish())
}

/// Reassemble a whole Anthropic SSE stream text.
pub fn reassemble_anthropic_stream(text: &str) -> Result<StreamedReply, StreamError> {
    let mut acc = AnthropicStreamAccumulator::new();
    for (event, data) in parse_sse_stream(text) {
        acc.push_event(event.as_deref(), &data)?;
    }
    Ok(acc.finish())
}

// ---------------------------------------------------------------------------
// Incremental chunk-by-chunk translation between the streaming dialects
//
// Reassembly (above) + whole-stream rendering loses incrementality: a
// proxied stream must forward each upstream chunk as it arrives.
// These translators are stateful push machines: feed one upstream SSE
// payload, get zero or more downstream SSE frames. Terminal handling:
// OpenAI sends the usage chunk AFTER finish_reason, so the Anthropic
// message_delta/message_stop are held until [DONE] (or finish());
// Anthropic sends usage in message_delta, so the OpenAI finish chunk
// goes out there and [DONE] waits for message_stop (or finish()).
// ---------------------------------------------------------------------------

impl Default for StopReason {
    fn default() -> Self { Self::EndTurn }
}

/// OpenAI chunk carrying a `reasoning_content` delta.
pub fn openai_reasoning_chunk(id: &str, model: &str, created: u64, text: &str) -> Value {
    json!({
        "id": id, "object": "chat.completion.chunk", "created": created, "model": model,
        "choices": [{"index": 0, "delta": {"reasoning_content": text},
                     "logprobs": null, "finish_reason": null}],
    })
}

#[derive(Debug)]
pub struct OpenAiToAnthropicStream {
    id: String,
    model: String,
    started: bool,
    next_index: usize,
    text_block: Option<usize>,
    thinking_block: Option<usize>,
    tool_blocks: std::collections::BTreeMap<usize, usize>,
    /// Deferred tool starts (fragmented/late name or id), in
    /// first-seen order: (openai index, id, name, buffered args).
    pending_tools: Vec<(usize, Option<String>, String, String)>,
    open_blocks: Vec<usize>,
    pending_stop: Option<StopReason>,
    usage: Option<Usage>,
    prompt_estimate: usize,
    output_chars: usize,
    terminated: bool,
}

impl OpenAiToAnthropicStream {
    pub fn new(id: &str, model: &str) -> Self {
        Self {
            id: id.to_string(), model: model.to_string(), started: false,
            next_index: 0, text_block: None, thinking_block: None,
            tool_blocks: Default::default(), pending_tools: Vec::new(),
            open_blocks: Vec::new(),
            pending_stop: None, usage: None, prompt_estimate: 0,
            output_chars: 0, terminated: false,
        }
    }
    /// Prompt-token estimate shown in `message_start` until the
    /// upstream's real usage chunk arrives at the end of the stream.
    pub fn with_prompt_estimate(mut self, tokens: usize) -> Self {
        self.prompt_estimate = tokens;
        self
    }
    fn ensure_started(&mut self, out: &mut Vec<String>) {
        if !self.started {
            self.started = true;
            let input = self.usage.map(|u| u.prompt_tokens)
                .filter(|n| *n > 0).unwrap_or(self.prompt_estimate);
            out.push(sse_event(Some("message_start"),
                &anthropic_message_start(&self.id, &self.model, input)));
        }
    }
    fn open_block(&mut self, out: &mut Vec<String>, block: Value) -> usize {
        let index = self.next_index;
        self.next_index += 1;
        self.open_blocks.push(index);
        out.push(sse_event(Some("content_block_start"),
            &json!({"type": "content_block_start", "index": index, "content_block": block})));
        index
    }
    fn close_block(&mut self, out: &mut Vec<String>, index: usize) {
        if let Some(pos) = self.open_blocks.iter().position(|i| *i == index) {
            self.open_blocks.remove(pos);
            out.push(sse_event(Some("content_block_stop"), &anthropic_content_block_stop(index)));
        }
    }
    fn close_text_and_thinking(&mut self, out: &mut Vec<String>) {
        if let Some(i) = self.thinking_block.take() { self.close_block(out, i); }
        if let Some(i) = self.text_block.take() { self.close_block(out, i); }
    }
    fn flush_pending_tools(&mut self, upto: Option<usize>, out: &mut Vec<String>) {
        loop {
            if self.pending_tools.is_empty() { break; }
            let (index, id, name, args) = self.pending_tools.remove(0);
            self.close_text_and_thinking(out);
            let call = ToolCall {
                id: id.unwrap_or_else(|| format!("call_{index}")),
                name,
                arguments: json!({}),
            };
            let block_index = self.next_index;
            self.next_index += 1;
            self.open_blocks.push(block_index);
            self.tool_blocks.insert(index, block_index);
            out.push(sse_event(Some("content_block_start"),
                &anthropic_tool_block_start(block_index, &call)));
            if !args.is_empty() {
                out.push(sse_event(Some("content_block_delta"),
                    &anthropic_input_json_delta(block_index, &args)));
            }
            if upto == Some(index) { break; }
        }
    }
    fn terminate(&mut self, out: &mut Vec<String>) {
        if self.terminated { return; }
        self.terminated = true;
        self.ensure_started(out);
        self.flush_pending_tools(None, out);
        // A reply with no blocks at all still needs one text block.
        if self.next_index == 0 {
            let i = self.open_block(out, json!({"type": "text", "text": ""}));
            self.text_block = Some(i);
        }
        let mut open = std::mem::take(&mut self.open_blocks);
        open.sort_unstable();
        for i in open {
            out.push(sse_event(Some("content_block_stop"), &anthropic_content_block_stop(i)));
        }
        self.text_block = None;
        self.thinking_block = None;
        let stop = self.pending_stop.clone().unwrap_or_default();
        let output = self.usage.map(|u| u.completion_tokens)
            .unwrap_or_else(|| estimate_tokens(&"x".repeat(self.output_chars.min(100_000))));
        out.push(sse_event(Some("message_delta"), &anthropic_message_delta_full(&stop, output)));
        out.push(sse_event(Some("message_stop"), &anthropic_message_stop()));
    }

    /// Feed one OpenAI SSE data payload; returns Anthropic SSE frames.
    pub fn push_data(&mut self, data: &str) -> Result<Vec<String>, StreamError> {
        if data.trim() == "[DONE]" {
            let mut out = Vec::new();
            self.terminate(&mut out);
            return Ok(out);
        }
        let v: Value = serde_json::from_str(data)
            .map_err(|e| StreamError(format!("chunk is not valid JSON: {e}")))?;
        self.push_chunk(&v)
    }

    pub fn push_chunk(&mut self, v: &Value) -> Result<Vec<String>, StreamError> {
        let mut out = Vec::new();
        if self.terminated {
            return Err(StreamError("chunk after stream termination".into()));
        }
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            self.terminated = true;
            out.push(anthropic_error_sse(
                err["type"].as_str().unwrap_or("api_error"),
                err["message"].as_str().unwrap_or("upstream stream error")));
            return Ok(out);
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            self.usage = Usage::from_openai_json(u).or(self.usage);
        }
        let Some(choice) = v["choices"].as_array().and_then(|c| c.first()) else {
            return Ok(out); // usage-only chunk; terminal waits for [DONE]
        };
        self.ensure_started(&mut out);
        let delta = &choice["delta"];
        if delta["content"].as_str().is_some_and(|t| !t.is_empty())
            || delta["refusal"].as_str().is_some_and(|t| !t.is_empty())
            || delta["reasoning_content"].as_str()
                .or_else(|| delta["reasoning"].as_str())
                .is_some_and(|t| !t.is_empty())
        {
            self.flush_pending_tools(None, &mut out);
        }
        let reasoning = delta["reasoning_content"].as_str()
            .or_else(|| delta["reasoning"].as_str()).unwrap_or("");
        if !reasoning.is_empty() {
            if self.thinking_block.is_none() {
                if let Some(i) = self.text_block.take() { self.close_block(&mut out, i); }
                let i = self.open_block(&mut out, json!({"type": "thinking", "thinking": ""}));
                self.thinking_block = Some(i);
            }
            let i = self.thinking_block.unwrap();
            self.output_chars += reasoning.chars().count();
            out.push(sse_event(Some("content_block_delta"), &json!({
                "type": "content_block_delta", "index": i,
                "delta": {"type": "thinking_delta", "thinking": reasoning}})));
        }
        // Refusal has no Anthropic block; it streams as text.
        let text = delta["content"].as_str().unwrap_or("");
        let refusal = delta["refusal"].as_str().unwrap_or("");
        let text = if text.is_empty() { refusal } else { text };
        if !text.is_empty() {
            if self.text_block.is_none() {
                if let Some(i) = self.thinking_block.take() { self.close_block(&mut out, i); }
                let i = self.open_block(&mut out, json!({"type": "text", "text": ""}));
                self.text_block = Some(i);
            }
            let i = self.text_block.unwrap();
            self.output_chars += text.chars().count();
            out.push(sse_event(Some("content_block_delta"), &anthropic_text_delta(i, text)));
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for c in calls {
                let index = c["index"].as_u64().unwrap_or(0) as usize;
                let args = c["function"]["arguments"].as_str().unwrap_or("");
                if let Some(&block_index) = self.tool_blocks.get(&index) {
                    if !args.is_empty() {
                        self.output_chars += args.chars().count();
                        out.push(sse_event(Some("content_block_delta"),
                            &anthropic_input_json_delta(block_index, args)));
                    }
                    continue;
                }
                let name = c["function"]["name"].as_str().unwrap_or("");
                let id = c["id"].as_str().filter(|v| !v.is_empty());
                if name.is_empty() && id.is_none() && args.is_empty()
                    && !self.pending_tools.iter().any(|t| t.0 == index)
                {
                    continue;
                }
                let pos = match self.pending_tools.iter().position(|t| t.0 == index) {
                    Some(pos) => pos,
                    None => {
                        self.pending_tools.push((index, None, String::new(), String::new()));
                        self.pending_tools.len() - 1
                    }
                };
                self.pending_tools[pos].2.push_str(name);
                if let Some(id) = id {
                    self.pending_tools[pos].1 = Some(id.to_string());
                }
                self.pending_tools[pos].3.push_str(args);
                if !args.is_empty() {
                    self.output_chars += args.chars().count();
                    self.flush_pending_tools(Some(index), &mut out);
                }
            }
        }
        if let Some(finish) = choice["finish_reason"].as_str() {
            if self.pending_stop.is_some() {
                return Err(StreamError("duplicate finish_reason".into()));
            }
            self.pending_stop = Some(StopReason::from_openai(finish));
        }
        Ok(out)
    }

    /// Flush terminal events if the upstream ended without `[DONE]`.
    pub fn finish(mut self) -> Vec<String> {
        let mut out = Vec::new();
        self.terminate(&mut out);
        out
    }
}

#[derive(Debug)]
pub struct AnthropicToOpenAiStream {
    id: String,
    model: String,
    created: u64,
    include_usage: bool,
    role_sent: bool,
    tool_indices: std::collections::BTreeMap<usize, usize>,
    block_kinds: std::collections::BTreeMap<usize, String>,
    next_tool_index: usize,
    usage: Usage,
    prompt_estimate: usize,
    finish_sent: bool,
    terminated: bool,
}

impl AnthropicToOpenAiStream {
    pub fn new(id: &str, model: &str, created: u64, include_usage: bool) -> Self {
        Self {
            id: id.to_string(), model: model.to_string(), created, include_usage,
            role_sent: false, tool_indices: Default::default(),
            block_kinds: Default::default(), next_tool_index: 0,
            usage: Usage::default(), prompt_estimate: 0,
            finish_sent: false, terminated: false,
        }
    }
    pub fn with_prompt_estimate(mut self, tokens: usize) -> Self {
        self.prompt_estimate = tokens;
        self
    }
    fn ensure_role(&mut self, out: &mut Vec<String>) {
        if !self.role_sent {
            self.role_sent = true;
            out.push(openai_sse_chunk(&self.id, &self.model, self.created, true, None, None));
        }
    }
    fn terminate(&mut self, out: &mut Vec<String>) {
        if self.terminated { return; }
        self.terminated = true;
        self.ensure_role(out);
        if !self.finish_sent {
            self.finish_sent = true;
            out.push(openai_sse_chunk(&self.id, &self.model, self.created, false, None, Some("stop")));
        }
        if self.include_usage {
            let mut usage = self.usage;
            if usage.prompt_tokens == 0 {
                usage.prompt_tokens = self.prompt_estimate;
            }
            out.push(sse_event(None, &openai_usage_chunk(&self.id, &self.model, self.created, usage)));
        }
        out.push(sse_done().to_string());
    }

    /// Feed one Anthropic SSE `(event, data)` pair; returns OpenAI frames.
    pub fn push_event(&mut self, event: Option<&str>, data: &str) -> Result<Vec<String>, StreamError> {
        let v: Value = serde_json::from_str(data)
            .map_err(|e| StreamError(format!("event is not valid JSON: {e}")))?;
        let kind = event.or_else(|| v["type"].as_str()).unwrap_or("");
        let mut out = Vec::new();
        if kind == "ping" {
            out.push(sse_comment("keep-alive"));
            return Ok(out);
        }
        if self.terminated {
            return Err(StreamError(format!("event {kind:?} after stream termination")));
        }
        match kind {
            "error" => {
                self.terminated = true;
                out.push(openai_error_sse(
                    v["error"]["message"].as_str().unwrap_or("upstream stream error"),
                    v["error"]["type"].as_str().unwrap_or("api_error")));
            }
            "message_start" => {
                let u = &v["message"]["usage"];
                let parsed = Usage::from_anthropic_prompt_json(u);
                self.usage.prompt_tokens = parsed.prompt_tokens;
                self.usage.cache_read_tokens = parsed.cache_read_tokens;
                self.usage.cache_creation_tokens = parsed.cache_creation_tokens;
                self.ensure_role(&mut out);
            }
            "content_block_start" => {
                self.ensure_role(&mut out);
                let index = v["index"].as_u64().unwrap_or(0) as usize;
                let block = &v["content_block"];
                let block_type = block["type"].as_str().unwrap_or("").to_string();
                self.block_kinds.insert(index, block_type.clone());
                if block_type == "tool_use" {
                    let tool_index = self.next_tool_index;
                    self.next_tool_index += 1;
                    self.tool_indices.insert(index, tool_index);
                    out.push(sse_event(None, &openai_tool_call_chunk(
                        &self.id, &self.model, self.created, tool_index,
                        block["id"].as_str(), block["name"].as_str(), "")));
                    // Non-empty initial input (non-streamed upstream).
                    if block["input"].is_object()
                        && !block["input"].as_object().map(|o| o.is_empty()).unwrap_or(true)
                    {
                        out.push(sse_event(None, &openai_tool_call_chunk(
                            &self.id, &self.model, self.created, tool_index,
                            None, None, &block["input"].to_string())));
                    }
                } else if let Some(t) = block["text"].as_str().filter(|s| !s.is_empty()) {
                    out.push(openai_sse_chunk(&self.id, &self.model, self.created, false, Some(t), None));
                }
            }
            "content_block_delta" => {
                self.ensure_role(&mut out);
                let index = v["index"].as_u64().unwrap_or(0) as usize;
                match v["delta"]["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(t) = v["delta"]["text"].as_str().filter(|s| !s.is_empty()) {
                            out.push(openai_sse_chunk(
                                &self.id, &self.model, self.created, false, Some(t), None));
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(t) = v["delta"]["thinking"].as_str().filter(|s| !s.is_empty()) {
                            out.push(sse_event(None, &openai_reasoning_chunk(
                                &self.id, &self.model, self.created, t)));
                        }
                    }
                    Some("input_json_delta") => {
                        let tool_index = *self.tool_indices.get(&index).ok_or_else(|| {
                            StreamError(format!("input_json_delta for unopened tool block {index}"))
                        })?;
                        let frag = v["delta"]["partial_json"].as_str().unwrap_or("");
                        if !frag.is_empty() {
                            out.push(sse_event(None, &openai_tool_call_chunk(
                                &self.id, &self.model, self.created, tool_index, None, None, frag)));
                        }
                    }
                    // signature_delta / citations_delta: no OpenAI twin.
                    _ => {}
                }
            }
            "content_block_stop" => {}
            "message_delta" => {
                if let Some(n) = v["usage"]["output_tokens"].as_u64() {
                    self.usage.completion_tokens = n as usize;
                }
                if let Some(reason) = v["delta"]["stop_reason"].as_str() {
                    if self.finish_sent {
                        return Err(StreamError("duplicate message_delta stop_reason".into()));
                    }
                    self.ensure_role(&mut out);
                    self.finish_sent = true;
                    let finish = StopReason::from_anthropic(
                        reason, v["delta"]["stop_sequence"].as_str()).to_openai();
                    out.push(openai_sse_chunk(
                        &self.id, &self.model, self.created, false, None, Some(finish)));
                }
            }
            "message_stop" => self.terminate(&mut out),
            other => return Err(StreamError(format!("unknown Anthropic stream event {other:?}"))),
        }
        Ok(out)
    }

    /// Flush `[DONE]` if the upstream ended without `message_stop`.
    pub fn finish(mut self) -> Vec<String> {
        let mut out = Vec::new();
        self.terminate(&mut out);
        out
    }
}

/// Translate a whole OpenAI SSE stream to Anthropic SSE (via the
/// incremental machine, so both paths share one implementation).
pub fn translate_openai_stream_to_anthropic(
    text: &str, id: &str, model: &str,
) -> Result<String, StreamError> {
    let mut tr = OpenAiToAnthropicStream::new(id, model);
    let mut out = String::new();
    for (_, data) in parse_sse_stream(text) {
        for frame in tr.push_data(&data)? { out.push_str(&frame); }
    }
    for frame in tr.finish() { out.push_str(&frame); }
    Ok(out)
}

/// Translate a whole Anthropic SSE stream to OpenAI SSE.
pub fn translate_anthropic_stream_to_openai(
    text: &str, id: &str, model: &str, created: u64, include_usage: bool,
) -> Result<String, StreamError> {
    let mut tr = AnthropicToOpenAiStream::new(id, model, created, include_usage);
    let mut out = String::new();
    for (event, data) in parse_sse_stream(text) {
        for frame in tr.push_event(event.as_deref(), &data)? { out.push_str(&frame); }
    }
    for frame in tr.finish() { out.push_str(&frame); }
    Ok(out)
}


// ---------------------------------------------------------------------------
// True incremental upstream streaming: transport + pump
//
// The buffered path (`tls::http_or_https_request_with_headers`) reads a
// whole upstream reply before the client sees a byte. This section is
// the streaming counterpart:
//
// * [`open_upstream_stream`] connects (plain HTTP or verified HTTPS),
//   sends the request, and returns as soon as the response *head* is
//   parsed; the body is an incremental [`std::io::Read`] that decodes
//   chunked / Content-Length / EOF framing as bytes arrive.
// * [`pump_stream`] forwards each upstream chunk to the client sink
//   as it arrives, through a bounded channel so a slow client
//   back-pressures the upstream socket instead of buffering the
//   reply in memory. Same-dialect frames pass through untouched;
//   cross-dialect bytes are fed incrementally to the
//   [`super::stream_translate`] state machines and each translated
//   event is written+flushed as soon as it is produced (wave 7 —
//   the older per-event translators above remain for buffered
//   rendering, not for the live pump).
// * When `StreamPumpConfig::monitor` is set, one bug-monitor
//   `StreamGuard` covers the whole streamed response: `stream-open`
//   at pump start, `stream-first-chunk` on the first frame written,
//   throttled `stream-chunk` progress snapshots, stall observations
//   (upstream silence / downstream backpressure), and exactly one
//   terminal `stream-end` whose fault distinguishes client
//   disconnect, upstream mid-stream error, first-chunk/stall
//   timeout and protocol-translation drift. Only frame/byte counts
//   and timings are recorded — never chunk text.
// * A sink write failure (client disconnect) or [`CancelToken::cancel`]
//   shuts the upstream socket down promptly; the reader thread is
//   joined before returning, so usage accounting at stream end (see
//   [`StreamPumpOutcome`]) happens after the upstream really stopped.
// * A mid-stream upstream error — an error event in either dialect, a
//   transport failure, invalid UTF-8/JSON, or EOF before the terminal
//   marker — produces one terminal SSE error event in the *client's*
//   shape (OpenAI: `{"error":...}` then `[DONE]`; Anthropic:
//   `event: error`, no `message_stop`).
// ---------------------------------------------------------------------------

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use unified_core::bug_monitor::{Section, StreamFault, StreamGuard};
use unified_core::BugMonitor;

/// Bounded-channel depth between the upstream reader thread and the
/// client writer. With [`STREAM_READ_CHUNK`] reads this caps in-flight
/// buffered upstream bytes at ~40 KiB regardless of reply size.
pub const STREAM_CHANNEL_CAPACITY: usize = 4;
/// Upstream socket read size per channel message.
pub const STREAM_READ_CHUNK: usize = 8192;
/// Default cap on total upstream stream bytes (runaway provider guard).
pub const STREAM_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Cooperative cancellation for one upstream stream. Cloning shares
/// the flag and the socket handle; [`CancelToken::cancel`] shuts the
/// attached upstream socket down, which unblocks a reader thread
/// parked in `read` and signals the provider to stop generating.
#[derive(Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
    /// Wave 15 streaming hedging: an external [`crate::tls::RequestCancel`]
    /// held by the hedge coordinator. Cancelling either side cancels
    /// both (one socket shutdown), and the request-cancel side tracks
    /// whether the request was fully sent for monitor accounting.
    linked: Option<crate::tls::RequestCancel>,
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    /// A token linked to an external hedge [`crate::tls::RequestCancel`]:
    /// the coordinator cancelling that token (loser / client gone)
    /// cancels this stream, and this stream cancelling (client
    /// disconnect in the pump) cancels that token too.
    pub fn linked_to(request_cancel: crate::tls::RequestCancel) -> Self {
        Self { linked: Some(request_cancel), ..Self::default() }
    }
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
            || self.linked.as_ref().is_some_and(|c| c.is_cancelled())
    }
    /// Cancel: set the flag and shut the upstream socket (if any)
    /// down in both directions. Idempotent.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Some(sock) = self.socket.lock().unwrap().as_ref() {
            let _ = sock.shutdown(Shutdown::Both);
        }
        if let Some(linked) = &self.linked {
            linked.cancel();
        }
    }
    /// Attach the upstream socket so `cancel` can shut it down. If
    /// the token is already cancelled the socket is shut down at once.
    pub fn attach_socket(&self, sock: &TcpStream) {
        if let Some(linked) = &self.linked {
            linked.register_socket(sock);
        }
        if let Ok(clone) = sock.try_clone() {
            if self.is_cancelled() {
                let _ = clone.shutdown(Shutdown::Both);
            }
            *self.socket.lock().unwrap() = Some(clone);
        }
    }
}

/// Which SSE dialect one side of a proxied stream speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamDialect {
    OpenAi,
    Anthropic,
}

/// How a pumped stream ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamTerminal {
    /// Terminal marker seen (`[DONE]` / `message_stop`, or a finish
    /// marker followed by clean EOF) and forwarded to the client.
    Completed,
    /// The client sink failed (disconnect) or the cancel token fired;
    /// the upstream request was cancelled. Usage is partial.
    ClientDisconnected,
    /// Upstream error event / transport failure / truncated stream;
    /// a terminal error event in the client's shape was sent (unless
    /// the client had already gone). Usage is partial.
    UpstreamError,
}

/// Precise fault behind a non-clean stream terminal, for the bug
/// monitor (see [`StreamGuardTap`]). `StreamTerminal` stays the
/// coarse accounting signal; this names the exact particle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamFaultKind {
    /// Client sink failed / cancel token fired.
    ClientDisconnect,
    /// Upstream error event, transport failure, truncation, or a
    /// completed-but-empty stream.
    UpstreamMidStream,
    /// Upstream idle timeout before the first frame was written.
    FirstChunkTimeout,
    /// Upstream idle timeout / silence after streaming had begun.
    StreamStall,
    /// Upstream stream shape drifted: malformed JSON/UTF-8 chunk or
    /// a marker from the wrong dialect — translation cannot map it.
    TranslationDrift,
}

impl StreamFaultKind {
    /// The bug-monitor fault vocabulary twin.
    pub fn monitor_fault(&self) -> StreamFault {
        match self {
            StreamFaultKind::ClientDisconnect => StreamFault::ClientDisconnect,
            StreamFaultKind::UpstreamMidStream => StreamFault::UpstreamMidStream,
            StreamFaultKind::FirstChunkTimeout => StreamFault::FirstChunkTimeout,
            StreamFaultKind::StreamStall => StreamFault::StreamStall,
            StreamFaultKind::TranslationDrift => StreamFault::TranslationDrift,
        }
    }
}

/// Default upstream-silence / sink-block duration after which the
/// pump records a monitor stall observation (the stream itself is
/// still bounded by the transport idle timeout).
pub const STREAM_STALL_THRESHOLD: Duration = Duration::from_secs(30);
/// Progress-snapshot throttle: emit at most one `stream-chunk`
/// event per this many frames…
pub const STREAM_PROGRESS_FRAMES: u64 = 16;
/// …or per this much wall time, whichever comes first.
pub const STREAM_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// One streamed response's bug-monitor lifecycle, tapped at the
/// frame sink: open on construction, first-chunk on the first frame
/// actually written, throttled progress after that, stall
/// observations on demand, and exactly one terminal via
/// [`StreamGuardTap::finish`] (the guard is taken, so a second call
/// is impossible; dropping without finishing self-records
/// `STREAM_MISSING_TERMINAL` in the monitor). Byte counts only —
/// frame text never reaches the monitor. With no monitor configured
/// every method is a no-op, so tests/offline callers stay silent.
pub struct StreamGuardTap {
    guard: Option<StreamGuard>,
    frames: u64,
    since_progress: u64,
    last_progress: Instant,
}

impl StreamGuardTap {
    /// Open the stream in the monitor (`stream-open` written now).
    /// `site` is the provider id; `model` the client-facing model.
    pub fn new(monitor: Option<&BugMonitor>, site: Option<&str>, model: &str) -> Self {
        Self {
            guard: monitor.map(|m| {
                m.begin_stream(Section::Gateway, site, "gateway-stream")
                    .model(model.to_string())
            }),
            frames: 0,
            since_progress: 0,
            last_progress: Instant::now(),
        }
    }

    /// Record one frame successfully written+flushed to the client.
    pub fn frame_written(&mut self, frame_bytes: usize) {
        let Some(guard) = &mut self.guard else { return };
        self.frames += 1;
        if self.frames == 1 {
            guard.first_chunk(frame_bytes);
            self.last_progress = Instant::now();
            return;
        }
        guard.record_chunk(frame_bytes);
        self.since_progress += 1;
        if self.since_progress >= STREAM_PROGRESS_FRAMES
            || self.last_progress.elapsed() >= STREAM_PROGRESS_INTERVAL
        {
            guard.progress();
            self.since_progress = 0;
            self.last_progress = Instant::now();
        }
    }

    /// Observe a non-terminal stall (upstream silence, first-chunk
    /// wait, or downstream backpressure).
    pub fn stall(&mut self, fault: StreamFault, stall_ms: u64) {
        if let Some(guard) = &mut self.guard {
            guard.stall(fault, None, stall_ms);
        }
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The exactly-one terminal `stream-end`. A `Completed` stream
    /// that still carries a fault (completed-but-empty) fails with
    /// that fault; a disconnect always maps to client-disconnect,
    /// whatever the upstream was doing when the client left.
    pub fn finish(mut self, terminal: StreamTerminal, fault: Option<StreamFaultKind>) {
        let Some(guard) = self.guard.take() else { return };
        match (terminal, fault) {
            (StreamTerminal::Completed, None) => {
                guard.finish();
            }
            (StreamTerminal::ClientDisconnected, _) => {
                guard.fail(StreamFault::ClientDisconnect);
            }
            (_, Some(fault)) => {
                guard.fail(fault.monitor_fault());
            }
            (StreamTerminal::UpstreamError, None) => {
                guard.fail(StreamFault::UpstreamMidStream);
            }
        }
    }
}

/// Configuration for [`pump_stream`].
#[derive(Clone)]
pub struct StreamPumpConfig {
    pub upstream: StreamDialect,
    pub client: StreamDialect,
    /// Client-facing message id (`chatcmpl-…` / `msg_…`).
    pub id: String,
    pub model: String,
    pub created: u64,
    /// OpenAI client asked for `stream_options.include_usage`.
    pub include_usage: bool,
    /// Prompt-token estimate, used until/unless the upstream reports
    /// real usage (OpenAI reports it only at the very end).
    pub prompt_tokens_estimate: usize,
    /// Sanitized upstream tool name -> client-original name.
    pub name_restore: HashMap<String, String>,
    /// Runaway-stream byte cap; 0 = [`STREAM_MAX_BYTES`].
    pub max_bytes: u64,
    /// Extra cancellation hook for non-socket readers (tests, pipes):
    /// called once when the pump stops the upstream early. Socket
    /// readers are stopped via the [`CancelToken`] shutdown instead.
    pub cancel_hook: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Bug monitor for the per-response [`StreamGuardTap`]; `None`
    /// (tests, offline callers) records nothing.
    pub monitor: Option<BugMonitor>,
    /// Provider id recorded as the monitor `site`.
    pub monitor_site: Option<String>,
    /// Upstream-silence / sink-block duration that records a stall
    /// observation; zero disables stall observations.
    pub stall_threshold: Duration,
}

impl std::fmt::Debug for StreamPumpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamPumpConfig")
            .field("upstream", &self.upstream)
            .field("client", &self.client)
            .field("id", &self.id)
            .field("model", &self.model)
            .field("include_usage", &self.include_usage)
            .finish()
    }
}

impl StreamPumpConfig {
    pub fn new(upstream: StreamDialect, client: StreamDialect, id: &str, model: &str) -> Self {
        Self {
            upstream,
            client,
            id: id.to_string(),
            model: model.to_string(),
            created: 0,
            include_usage: false,
            prompt_tokens_estimate: 0,
            name_restore: HashMap::new(),
            max_bytes: 0,
            cancel_hook: None,
            monitor: None,
            monitor_site: None,
            stall_threshold: STREAM_STALL_THRESHOLD,
        }
    }
}

/// Result of one pumped stream, for usage accounting and health
/// recording at stream end. `usage` merges upstream-reported counts
/// with estimates for whatever the upstream never reported, so a
/// disconnect or mid-stream error still records partial usage.
#[derive(Debug, Clone)]
pub struct StreamPumpOutcome {
    pub terminal: StreamTerminal,
    pub usage: Usage,
    pub stop: Option<StopReason>,
    /// Assistant text seen so far, capped at 256 KiB (the client got
    /// the full stream; this copy is for outcome/monitor use only).
    pub text: String,
    pub saw_content: bool,
    /// Sanitized upstream error message, when `terminal` is
    /// [`StreamTerminal::UpstreamError`].
    pub error: Option<String>,
    pub frames_sent: usize,
    pub bytes_sent: u64,
    pub upstream_bytes: u64,
    /// Precise fault behind a non-clean terminal (`None` on a clean
    /// completion with content). A completed-but-empty stream keeps
    /// `terminal == Completed` for accounting compatibility but
    /// carries `UpstreamMidStream` here and in the monitor.
    pub fault: Option<StreamFaultKind>,
}

fn sanitize_stream_error(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    if out.trim().is_empty() {
        out = "upstream stream error".to_string();
    }
    out
}

/// Cross-dialect incremental translator (wave 7): raw upstream
/// bytes in via `feed`, client-dialect events out immediately.
enum CrossTranslator {
    OpenAiToAnthropic(super::stream_translate::OpenAiToAnthropic),
    AnthropicToOpenAi(super::stream_translate::AnthropicToOpenAi),
}

impl CrossTranslator {
    fn feed(&mut self, bytes: &[u8]) -> Vec<super::stream_translate::SseEvent> {
        match self {
            CrossTranslator::OpenAiToAnthropic(tr) => tr.feed(bytes),
            CrossTranslator::AnthropicToOpenAi(tr) => tr.feed(bytes),
        }
    }
    fn finish(&mut self) -> Vec<super::stream_translate::SseEvent> {
        match self {
            CrossTranslator::OpenAiToAnthropic(tr) => tr.finish(),
            CrossTranslator::AnthropicToOpenAi(tr) => tr.finish(),
        }
    }
    fn is_terminal(&self) -> bool {
        match self {
            CrossTranslator::OpenAiToAnthropic(tr) => tr.is_terminal(),
            CrossTranslator::AnthropicToOpenAi(tr) => tr.is_terminal(),
        }
    }
    fn error(&self) -> Option<&str> {
        match self {
            CrossTranslator::OpenAiToAnthropic(tr) => tr.error(),
            CrossTranslator::AnthropicToOpenAi(tr) => tr.error(),
        }
    }
    fn error_code(&self) -> Option<&str> {
        match self {
            CrossTranslator::OpenAiToAnthropic(tr) => tr.error_code(),
            CrossTranslator::AnthropicToOpenAi(tr) => tr.error_code(),
        }
    }
    fn usage(&self) -> Option<Usage> {
        match self {
            CrossTranslator::OpenAiToAnthropic(tr) => tr.usage(),
            CrossTranslator::AnthropicToOpenAi(tr) => tr.usage(),
        }
    }
    fn stop_reason(&self) -> Option<StopReason> {
        match self {
            CrossTranslator::OpenAiToAnthropic(tr) => tr.stop_reason().cloned(),
            CrossTranslator::AnthropicToOpenAi(tr) => tr.stop_reason().cloned(),
        }
    }
}

struct Pump {
    cfg: StreamPumpConfig,
    /// `Some` only for cross-dialect pairs; same-dialect frames
    /// pass through `process` untouched.
    translator: Option<CrossTranslator>,
    fault: Option<StreamFaultKind>,
    reported: Option<Usage>,
    completion_estimate: usize,
    text: String,
    saw_content: bool,
    saw_finish: bool,
    saw_message_delta: bool,
    usage_chunk_forwarded: bool,
    stop: Option<StopReason>,
    error: Option<String>,
}

impl Pump {
    fn new(cfg: StreamPumpConfig) -> Self {
        use super::stream_translate::{
            AnthropicToOpenAi, AnthropicToOpenAiOptions, OpenAiToAnthropic,
            StreamTranslateOptions,
        };
        let shared = StreamTranslateOptions {
            fallback_id: cfg.id.clone(),
            fallback_model: cfg.model.clone(),
            prompt_tokens_estimate: cfg.prompt_tokens_estimate,
            ..Default::default()
        };
        let translator = match (cfg.upstream, cfg.client) {
            (StreamDialect::OpenAi, StreamDialect::Anthropic) => Some(
                CrossTranslator::OpenAiToAnthropic(
                    OpenAiToAnthropic::with_options(shared),
                ),
            ),
            (StreamDialect::Anthropic, StreamDialect::OpenAi) => Some(
                CrossTranslator::AnthropicToOpenAi(AnthropicToOpenAi::with_options(
                    AnthropicToOpenAiOptions {
                        shared,
                        include_usage: cfg.include_usage,
                        created: Some(cfg.created),
                    },
                )),
            ),
            _ => None,
        };
        Self {
            cfg,
            translator,
            fault: None,
            reported: None,
            completion_estimate: 0,
            text: String::new(),
            saw_content: false,
            saw_finish: false,
            saw_message_delta: false,
            usage_chunk_forwarded: false,
            stop: None,
            error: None,
        }
    }

    fn note_text(&mut self, text: &str, count_as_content: bool) {
        if text.is_empty() {
            return;
        }
        if count_as_content {
            self.saw_content = true;
            if self.text.len() < 256 * 1024 {
                let room = 256 * 1024 - self.text.len();
                let mut end = room.min(text.len());
                while end > 0 && !text.is_char_boundary(end) {
                    end -= 1;
                }
                self.text.push_str(&text[..end]);
            }
        }
        self.completion_estimate += estimate_tokens(text);
    }

    fn final_usage(&self) -> Usage {
        let reported = self.reported.unwrap_or_default();
        Usage {
            prompt_tokens: if reported.prompt_tokens > 0 {
                reported.prompt_tokens
            } else {
                self.cfg.prompt_tokens_estimate
            },
            completion_tokens: if reported.completion_tokens > 0 {
                reported.completion_tokens
            } else {
                self.completion_estimate
            },
            cache_read_tokens: reported.cache_read_tokens,
            cache_creation_tokens: reported.cache_creation_tokens,
        }
    }

    /// Terminal error frames in the client's shape.
    fn error_frames(&self, message: &str, error_type: &str) -> Vec<String> {
        match self.cfg.client {
            StreamDialect::OpenAi => {
                vec![openai_error_sse(message, error_type), sse_done().to_string()]
            }
            StreamDialect::Anthropic => vec![anthropic_error_sse(error_type, message)],
        }
    }

    fn fail(&mut self, message: &str, error_type: &str) -> (Vec<String>, Option<StreamTerminal>) {
        self.fail_with(message, error_type, StreamFaultKind::UpstreamMidStream)
    }

    fn fail_with(
        &mut self,
        message: &str,
        error_type: &str,
        fault: StreamFaultKind,
    ) -> (Vec<String>, Option<StreamTerminal>) {
        let message = sanitize_stream_error(message);
        self.error = Some(message.clone());
        if self.fault.is_none() {
            self.fault = Some(fault);
        }
        (self.error_frames(&message, error_type), Some(StreamTerminal::UpstreamError))
    }

    /// Restore client-original tool names in one upstream payload.
    /// Returns true when the payload was modified. Fragmented OpenAI
    /// names only restore when a fragment is the whole sanitized
    /// name (the common case: providers send the name in one delta).
    fn restore_names(&self, v: &mut Value) -> bool {
        if self.cfg.name_restore.is_empty() {
            return false;
        }
        let mut changed = false;
        if let Some(calls) = v["choices"][0]["delta"]["tool_calls"].as_array_mut() {
            for call in calls {
                if let Some(name) = call["function"]["name"].as_str() {
                    if let Some(original) = self.cfg.name_restore.get(name) {
                        call["function"]["name"] = json!(original);
                        changed = true;
                    }
                }
            }
        }
        if v["content_block"]["type"] == "tool_use" {
            if let Some(name) = v["content_block"]["name"].as_str() {
                if let Some(original) = self.cfg.name_restore.get(name) {
                    v["content_block"]["name"] = json!(original);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Track usage/content/stop from one upstream payload; returns
    /// `Some((message, type))` for an upstream error event.
    fn track(&mut self, event: Option<&str>, v: &Value) -> Option<(String, String)> {
        match self.cfg.upstream {
            StreamDialect::OpenAi => {
                if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                    return Some((
                        err["message"].as_str().unwrap_or("upstream stream error").to_string(),
                        err["type"].as_str().unwrap_or("api_error").to_string(),
                    ));
                }
                if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                    if let Some(usage) = Usage::from_openai_json(u) {
                        self.reported = Some(usage);
                    }
                }
                let choice = &v["choices"][0];
                let delta = &choice["delta"];
                for key in ["content", "refusal"] {
                    if let Some(t) = delta[key].as_str() {
                        let t = t.to_string();
                        self.note_text(&t, true);
                    }
                }
                for key in ["reasoning_content", "reasoning"] {
                    if let Some(t) = delta[key].as_str() {
                        let t = t.to_string();
                        self.note_text(&t, false);
                    }
                }
                if let Some(calls) = delta["tool_calls"].as_array() {
                    for call in calls {
                        if call["function"]["name"].as_str().map(|s| !s.is_empty()).unwrap_or(false) {
                            self.saw_content = true;
                        }
                        if let Some(args) = call["function"]["arguments"].as_str() {
                            let args = args.to_string();
                            self.note_text(&args, false);
                            if !args.is_empty() {
                                self.saw_content = true;
                            }
                        }
                    }
                }
                if let Some(finish) = choice["finish_reason"].as_str() {
                    self.saw_finish = true;
                    self.stop = Some(StopReason::from_openai(finish));
                }
                None
            }
            StreamDialect::Anthropic => {
                let kind = event.or_else(|| v["type"].as_str()).unwrap_or("");
                match kind {
                    "error" => Some((
                        v["error"]["message"].as_str().unwrap_or("upstream stream error").to_string(),
                        v["error"]["type"].as_str().unwrap_or("api_error").to_string(),
                    )),
                    "message_start" => {
                        let u = &v["message"]["usage"];
                        let mut usage = self.reported.unwrap_or_default();
                        let parsed = Usage::from_anthropic_prompt_json(u);
                        usage.prompt_tokens = parsed.prompt_tokens;
                        usage.cache_read_tokens = parsed.cache_read_tokens;
                        usage.cache_creation_tokens = parsed.cache_creation_tokens;
                        self.reported = Some(usage);
                        None
                    }
                    "content_block_start" => {
                        if v["content_block"]["type"] == "tool_use" {
                            self.saw_content = true;
                        }
                        if let Some(t) = v["content_block"]["text"].as_str() {
                            let t = t.to_string();
                            self.note_text(&t, true);
                        }
                        None
                    }
                    "content_block_delta" => {
                        match v["delta"]["type"].as_str() {
                            Some("text_delta") => {
                                if let Some(t) = v["delta"]["text"].as_str() {
                                    let t = t.to_string();
                                    self.note_text(&t, true);
                                }
                            }
                            Some("thinking_delta") => {
                                if let Some(t) = v["delta"]["thinking"].as_str() {
                                    let t = t.to_string();
                                    self.note_text(&t, false);
                                }
                            }
                            Some("input_json_delta") => {
                                if let Some(t) = v["delta"]["partial_json"].as_str() {
                                    let t = t.to_string();
                                    if !t.is_empty() {
                                        self.saw_content = true;
                                    }
                                    self.note_text(&t, false);
                                }
                            }
                            _ => {}
                        }
                        None
                    }
                    "message_delta" => {
                        self.saw_message_delta = true;
                        if let Some(reason) = v["delta"]["stop_reason"].as_str() {
                            self.stop = Some(StopReason::from_anthropic(
                                reason,
                                v["delta"]["stop_sequence"].as_str(),
                            ));
                        }
                        if let Some(n) = v["usage"]["output_tokens"].as_u64() {
                            let mut usage = self.reported.unwrap_or_default();
                            usage.completion_tokens = n as usize;
                            self.reported = Some(usage);
                        }
                        None
                    }
                    _ => None,
                }
            }
        }
    }

    /// Accounting-only tracking for the cross-dialect path: the
    /// translator owns the wire, this keeps usage/text/stop/content
    /// for the outcome. Malformed payloads are left to the
    /// translator, which renders the terminal error event.
    fn track_only(&mut self, event: Option<&str>, data: &str) {
        if data.trim() == "[DONE]" {
            if self.cfg.upstream == StreamDialect::OpenAi {
                self.saw_finish = true;
            }
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return };
        if let Some((message, _)) = self.track(event, &v) {
            self.error = Some(sanitize_stream_error(&message));
        }
    }

    /// Render translated events to wire frames, restoring the
    /// client-facing id/model (the upstream's own ids belong to the
    /// other dialect) and any sanitized tool names. Everything else
    /// is the translator's output verbatim.
    fn render_translated(
        &self,
        events: Vec<super::stream_translate::SseEvent>,
    ) -> Vec<String> {
        events
            .into_iter()
            .map(|event| {
                if event.data.trim() == "[DONE]" {
                    return event.render();
                }
                let Ok(mut v) = serde_json::from_str::<Value>(&event.data) else {
                    return event.render();
                };
                if v.get("id").is_some() {
                    v["id"] = json!(self.cfg.id);
                }
                if v.get("model").is_some() {
                    v["model"] = json!(self.cfg.model);
                }
                if v["message"].is_object() {
                    if v["message"].get("id").is_some() {
                        v["message"]["id"] = json!(self.cfg.id);
                    }
                    if v["message"].get("model").is_some() {
                        v["message"]["model"] = json!(self.cfg.model);
                    }
                }
                if !self.cfg.name_restore.is_empty() {
                    if let Some(name) = v["content_block"]["name"].as_str() {
                        if let Some(original) = self.cfg.name_restore.get(name) {
                            v["content_block"]["name"] = json!(original);
                        }
                    }
                    let calls = v
                        .get_mut("choices")
                        .and_then(Value::as_array_mut)
                        .and_then(|choices| choices.first_mut())
                        .and_then(|choice| choice.get_mut("delta"))
                        .and_then(|delta| delta.get_mut("tool_calls"))
                        .and_then(Value::as_array_mut);
                    if let Some(calls) = calls {
                        for call in calls {
                            if let Some(name) =
                                call["function"]["name"].as_str().map(str::to_string)
                            {
                                if let Some(original) =
                                    self.cfg.name_restore.get(&name)
                                {
                                    call["function"]["name"] = json!(original);
                                }
                            }
                        }
                    }
                }
                super::stream_translate::SseEvent {
                    event: event.event,
                    data: v.to_string(),
                }
                .render()
            })
            .collect()
    }

    /// Merge the translator's usage/stop into the accounting state
    /// (it merges cache fields the event tracker may have missed).
    fn sync_translator(&mut self) {
        if let Some(tr) = &self.translator {
            if let Some(usage) = tr.usage() {
                let reported = self.reported.unwrap_or_default();
                self.reported = Some(Usage {
                    prompt_tokens: if usage.prompt_tokens > 0 {
                        usage.prompt_tokens
                    } else {
                        reported.prompt_tokens
                    },
                    completion_tokens: if usage.completion_tokens > 0 {
                        usage.completion_tokens
                    } else {
                        reported.completion_tokens
                    },
                    cache_read_tokens: usage.cache_read_tokens.max(reported.cache_read_tokens),
                    cache_creation_tokens: usage
                        .cache_creation_tokens
                        .max(reported.cache_creation_tokens),
                });
            }
            if self.stop.is_none() {
                self.stop = tr.stop_reason();
            }
        }
    }

    /// Terminal classification once the cross translator is done:
    /// its error (drift when the shape was malformed, upstream
    /// otherwise) or a clean completion.
    fn cross_terminal(&mut self) -> Option<StreamTerminal> {
        let tr = self.translator.as_ref()?;
        if !tr.is_terminal() {
            return None;
        }
        match tr.error() {
            Some(message) => {
                self.error = Some(sanitize_stream_error(message));
                if self.fault.is_none() {
                    self.fault = Some(match tr.error_code() {
                        Some("malformed_chunk") | Some("malformed_event") => {
                            StreamFaultKind::TranslationDrift
                        }
                        _ => StreamFaultKind::UpstreamMidStream,
                    });
                }
                Some(StreamTerminal::UpstreamError)
            }
            None => Some(StreamTerminal::Completed),
        }
    }

    /// Feed one upstream body chunk to the cross-dialect translator
    /// (incrementally — events come back as soon as the chunk
    /// completes them) and track it for accounting in parallel.
    fn feed_cross(
        &mut self,
        bytes: &[u8],
        tracking: &mut super::stream_translate::SseDecoder,
    ) -> (Vec<String>, Option<StreamTerminal>) {
        for event in tracking.push(bytes) {
            self.track_only(event.event.as_deref(), &event.data);
        }
        let events = self.translator.as_mut().expect("cross path").feed(bytes);
        let frames = self.render_translated(events);
        self.sync_translator();
        let terminal = self.cross_terminal();
        (frames, terminal)
    }

    /// Upstream EOF on the cross path: flush the tracking decoder
    /// and the translator (`finish()` renders the terminal sequence,
    /// or a truncation error when no finish/stop was seen). A stream
    /// that never started emits nothing there, so the pump still
    /// owes the client a terminal error event.
    fn finish_cross(
        &mut self,
        tracking: &mut super::stream_translate::SseDecoder,
    ) -> (Vec<String>, StreamTerminal) {
        for event in tracking.finish() {
            self.track_only(event.event.as_deref(), &event.data);
        }
        let events = self.translator.as_mut().expect("cross path").finish();
        let mut frames = self.render_translated(events);
        self.sync_translator();
        if let Some(terminal) = self.cross_terminal() {
            return (frames, terminal);
        }
        let (error_frames, terminal) =
            self.fail("upstream stream ended before completion", "api_error");
        frames.extend(error_frames);
        (frames, terminal.unwrap())
    }

    /// Process one upstream SSE event on the same-dialect path:
    /// frames pass through untouched (usage-chunk stripping and
    /// tool-name restoration aside). Returns frames to write and,
    /// when the stream is over, how it ended.
    fn process(
        &mut self,
        event: Option<String>,
        data: String,
    ) -> (Vec<String>, Option<StreamTerminal>) {
        debug_assert!(self.translator.is_none(), "cross path uses feed_cross");
        if data.trim() == "[DONE]" {
            if self.cfg.upstream != StreamDialect::OpenAi {
                return self.fail_with(
                    "upstream sent [DONE] in an Anthropic stream",
                    "api_error",
                    StreamFaultKind::TranslationDrift,
                );
            }
            let mut frames = Vec::new();
            // Client asked for usage but the upstream never sent a
            // usage chunk: synthesize one from the merged
            // reported/estimated counts.
            if self.cfg.include_usage && !self.usage_chunk_forwarded {
                frames.push(sse_event(
                    None,
                    &openai_usage_chunk(
                        &self.cfg.id,
                        &self.cfg.model,
                        self.cfg.created,
                        self.final_usage(),
                    ),
                ));
            }
            frames.push(sse_done().to_string());
            return (frames, Some(StreamTerminal::Completed));
        }
        let mut v: Value = match serde_json::from_str(&data) {
            Ok(v) => v,
            Err(e) => {
                return self.fail_with(
                    &format!("upstream stream chunk is not valid JSON: {e}"),
                    "api_error",
                    StreamFaultKind::TranslationDrift,
                )
            }
        };
        if let Some((message, _error_type)) = self.track(event.as_deref(), &v) {
            // Upstream error event: terminal in the client's shape.
            // Same dialect passes the original frame (plus [DONE]
            // for OpenAI clients so they do not hang waiting for it).
            self.error = Some(sanitize_stream_error(&message));
            if self.fault.is_none() {
                self.fault = Some(StreamFaultKind::UpstreamMidStream);
            }
            let mut frames = vec![frame_event(event.as_deref(), &data)];
            if self.cfg.client == StreamDialect::OpenAi {
                frames.push(sse_done().to_string());
            }
            return (frames, Some(StreamTerminal::UpstreamError));
        }
        let kind = event.as_deref().or_else(|| v["type"].as_str()).unwrap_or("").to_string();
        let is_message_stop =
            self.cfg.upstream == StreamDialect::Anthropic && kind == "message_stop";
        let renamed = self.restore_names(&mut v);
        // OpenAI client that did not ask for usage must not receive
        // the usage chunk we requested from the upstream for
        // accounting; strip it (or the usage field) here.
        let mut stripped = false;
        if self.cfg.upstream == StreamDialect::OpenAi
            && self.cfg.client == StreamDialect::OpenAi
            && v.get("usage").map(|u| !u.is_null()).unwrap_or(false)
        {
            let choices_empty =
                v["choices"].as_array().map(|c| c.is_empty()).unwrap_or(true);
            if choices_empty {
                if self.cfg.include_usage {
                    self.usage_chunk_forwarded = true;
                } else {
                    return (Vec::new(), None);
                }
            } else if !self.cfg.include_usage {
                if let Some(obj) = v.as_object_mut() {
                    obj.remove("usage");
                    stripped = true;
                }
            } else {
                self.usage_chunk_forwarded = true;
            }
        }
        let payload = if renamed || stripped { v.to_string() } else { data.clone() };
        let frames = vec![frame_event(event.as_deref(), &payload)];
        if is_message_stop {
            (frames, Some(StreamTerminal::Completed))
        } else {
            (frames, None)
        }
    }

    /// Upstream EOF (or a clean close) without a terminal marker on
    /// the same-dialect path: complete the stream when a finish
    /// marker was seen, otherwise it was truncated
    /// mid-generation — a terminal error event.
    fn finish_eof(&mut self) -> (Vec<String>, StreamTerminal) {
        debug_assert!(self.translator.is_none(), "cross path uses finish_cross");
        let saw_finish_marker = match self.cfg.upstream {
            StreamDialect::OpenAi => self.saw_finish,
            StreamDialect::Anthropic => self.saw_message_delta,
        };
        if !saw_finish_marker {
            let (frames, terminal) =
                self.fail("upstream stream ended before completion", "api_error");
            return (frames, terminal.unwrap());
        }
        let frames = match self.cfg.client {
            StreamDialect::OpenAi => {
                let mut frames = Vec::new();
                if self.cfg.include_usage && !self.usage_chunk_forwarded {
                    frames.push(sse_event(
                        None,
                        &openai_usage_chunk(
                            &self.cfg.id,
                            &self.cfg.model,
                            self.cfg.created,
                            self.final_usage(),
                        ),
                    ));
                }
                frames.push(sse_done().to_string());
                frames
            }
            StreamDialect::Anthropic => {
                vec![sse_event(Some("message_stop"), &anthropic_message_stop())]
            }
        };
        (frames, StreamTerminal::Completed)
    }

}

/// Re-frame one SSE event exactly as `event:`/`data:` lines (multi-line
/// data preserved line by line).
fn frame_event(event: Option<&str>, data: &str) -> String {
    let mut out = String::new();
    if let Some(name) = event {
        out.push_str("event: ");
        out.push_str(name);
        out.push('\n');
    }
    for line in data.lines() {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
    if data.is_empty() {
        out.push_str("data:\n");
    }
    out.push('\n');
    out
}

enum ReadMsg {
    Bytes(Vec<u8>),
    Eof,
    Err(String),
}

/// Pump one upstream SSE stream to the client sink, chunk by chunk.
///
/// `reader` is read on a dedicated thread through a bounded channel
/// ([`STREAM_CHANNEL_CAPACITY`] × [`STREAM_READ_CHUNK`]): when the
/// sink blocks (slow client socket), the reader blocks on the channel
/// and TCP backpressure reaches the provider — the reply is never
/// buffered whole. `sink` must write *and flush* each frame; a sink
/// error means the client disconnected: the cancel token shuts the
/// upstream socket down, the reader thread is joined, and the outcome
/// carries partial usage. The same join happens on every terminal
/// path, so when this returns the upstream request is really over.
pub fn pump_stream<R, S>(
    reader: R,
    cfg: StreamPumpConfig,
    cancel: &CancelToken,
    sink: &mut S,
) -> StreamPumpOutcome
where
    R: Read + Send + 'static,
    S: FnMut(&str) -> io::Result<()> + ?Sized,
{
    let max_bytes = if cfg.max_bytes == 0 { STREAM_MAX_BYTES } else { cfg.max_bytes };
    let cancel_hook = cfg.cancel_hook.clone();
    let stall_threshold = cfg.stall_threshold;
    // One monitor guard per streamed response, opened before the
    // first upstream byte is consumed (stream-open) and terminated
    // exactly once below, after the reader thread is joined.
    let mut guard = StreamGuardTap::new(
        cfg.monitor.as_ref(),
        cfg.monitor_site.as_deref(),
        &cfg.model,
    );
    let cross = cfg.upstream != cfg.client;
    let mut pump = Pump::new(cfg);
    let (tx, rx) = mpsc::sync_channel::<ReadMsg>(STREAM_CHANNEL_CAPACITY);
    let reader_cancel = cancel.clone();
    let reader_thread = std::thread::spawn(move || {
        let mut reader = reader;
        let mut buf = vec![0u8; STREAM_READ_CHUNK];
        loop {
            if reader_cancel.is_cancelled() {
                break;
            }
            match reader.read(&mut buf) {
                Ok(0) => {
                    let _ = tx.send(ReadMsg::Eof);
                    break;
                }
                Ok(n) => {
                    if tx.send(ReadMsg::Bytes(buf[..n].to_vec())).is_err() {
                        break; // pump stopped: client gone / terminal
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let _ = tx.send(ReadMsg::Err(e.to_string()));
                    break;
                }
            }
        }
    });

    // Same-dialect event decoder; cross-dialect accounting decoder
    // (the translator has its own). Only one is ever fed.
    let mut decoder = Some(SseDecoder::new());
    let mut tracking = super::stream_translate::SseDecoder::new();
    let mut utf8_carry: Vec<u8> = Vec::new();
    let mut frames_sent = 0usize;
    let mut bytes_sent = 0u64;
    let mut upstream_bytes = 0u64;
    let mut terminal: Option<StreamTerminal> = None;
    let mut last_upstream_at = Instant::now();
    let mut stall_reported = false;
    // Poll cadence for cancel + stall observation while the upstream
    // is silent; bounded so a silent stream still notices both.
    let poll = if stall_threshold.is_zero() {
        Duration::from_millis(250)
    } else {
        (stall_threshold / 4).clamp(Duration::from_millis(5), Duration::from_millis(250))
    };

    // Write frames (each sink call writes+flushes one frame);
    // false = client disconnected mid-write. Successful writes tap
    // the monitor guard (first-chunk / throttled progress); a sink
    // call that blocks past the stall threshold is a downstream
    // backpressure observation.
    macro_rules! write_frames {
        ($frames:expr) => {{
            let mut ok = true;
            for frame in $frames {
                let write_started = Instant::now();
                match sink(&frame) {
                    Ok(()) => {
                        frames_sent += 1;
                        bytes_sent += frame.len() as u64;
                        guard.frame_written(frame.len());
                        let blocked = write_started.elapsed();
                        if !stall_threshold.is_zero() && blocked >= stall_threshold {
                            guard.stall(
                                StreamFault::BackpressureStall,
                                blocked.as_millis() as u64,
                            );
                        }
                    }
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            ok
        }};
    }

    while terminal.is_none() {
        if cancel.is_cancelled() {
            terminal = Some(StreamTerminal::ClientDisconnected);
            break;
        }
        let msg = match rx.recv_timeout(poll) {
            Ok(msg) => msg,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Upstream silence: observe the stall once per
                // silent period (first-chunk wait vs mid-stream).
                let silent = last_upstream_at.elapsed();
                if !stall_threshold.is_zero()
                    && silent >= stall_threshold
                    && !stall_reported
                {
                    stall_reported = true;
                    guard.stall(
                        if frames_sent == 0 {
                            StreamFault::FirstChunkTimeout
                        } else {
                            StreamFault::StreamStall
                        },
                        silent.as_millis() as u64,
                    );
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                ReadMsg::Eof // reader thread ended without a word
            }
        };
        match msg {
            ReadMsg::Bytes(bytes) => {
                last_upstream_at = Instant::now();
                stall_reported = false;
                upstream_bytes += bytes.len() as u64;
                if upstream_bytes > max_bytes {
                    let (frames, t) = pump.fail("upstream stream exceeded size limit", "api_error");
                    if !write_frames!(frames) {
                        terminal = Some(StreamTerminal::ClientDisconnected);
                    } else {
                        terminal = t;
                    }
                    break;
                }
                if cross {
                    // Feed the chunk to the translator as it arrived
                    // and flush every event it produces, now.
                    let (frames, t) = pump.feed_cross(&bytes, &mut tracking);
                    if !write_frames!(frames) {
                        terminal = Some(StreamTerminal::ClientDisconnected);
                    } else if t.is_some() {
                        terminal = t;
                    }
                    continue;
                }
                utf8_carry.extend_from_slice(&bytes);
                // Incremental UTF-8: hold back an incomplete trailing
                // sequence; genuinely invalid bytes are an upstream
                // protocol error, not something to lossy-replace.
                let text = match std::str::from_utf8(&utf8_carry) {
                    Ok(s) => {
                        let s = s.to_string();
                        utf8_carry.clear();
                        s
                    }
                    Err(e) if e.error_len().is_none() => {
                        let valid = e.valid_up_to();
                        let s = String::from_utf8_lossy(&utf8_carry[..valid]).into_owned();
                        utf8_carry.drain(..valid);
                        s
                    }
                    Err(_) => {
                        let (frames, t) = pump.fail_with(
                            "upstream stream is not valid UTF-8",
                            "api_error",
                            StreamFaultKind::TranslationDrift,
                        );
                        if !write_frames!(frames) {
                            terminal = Some(StreamTerminal::ClientDisconnected);
                        } else {
                            terminal = t;
                        }
                        break;
                    }
                };
                for (event, data) in decoder.as_mut().unwrap().push(&text) {
                    let (frames, t) = pump.process(event, data);
                    if !write_frames!(frames) {
                        terminal = Some(StreamTerminal::ClientDisconnected);
                        break;
                    }
                    if t.is_some() {
                        terminal = t;
                        break;
                    }
                }
            }
            ReadMsg::Eof => {
                if cancel.is_cancelled() {
                    terminal = Some(StreamTerminal::ClientDisconnected);
                    break;
                }
                if cross {
                    let (frames, t) = pump.finish_cross(&mut tracking);
                    if !write_frames!(frames) {
                        terminal = Some(StreamTerminal::ClientDisconnected);
                    } else {
                        terminal = Some(t);
                    }
                    break;
                }
                // Flush a final event that arrived without its blank
                // line, then complete-or-truncate at EOF.
                let mut done = false;
                for (event, data) in decoder.take().unwrap().finish() {
                    let (frames, t) = pump.process(event, data);
                    if !write_frames!(frames) {
                        terminal = Some(StreamTerminal::ClientDisconnected);
                        done = true;
                        break;
                    }
                    if t.is_some() {
                        terminal = t;
                        done = true;
                        break;
                    }
                }
                if !done {
                    let (frames, t) = pump.finish_eof();
                    if !write_frames!(frames) {
                        terminal = Some(StreamTerminal::ClientDisconnected);
                    } else {
                        terminal = Some(t);
                    }
                }
            }
            ReadMsg::Err(message) => {
                if cancel.is_cancelled() {
                    terminal = Some(StreamTerminal::ClientDisconnected);
                    break;
                }
                // An idle-read timeout is a stall (or a first-chunk
                // timeout before anything was written), not a
                // generic upstream error — the monitor must say so.
                // Core classifier, not phrase matching: the Windows
                // WSAETIMEDOUT (os error 10060) sentence contains
                // neither "timed out" nor "timeout".
                let timed_out = unified_core::net::is_timeout_error_text(&message)
                    || message.to_ascii_lowercase().contains("deadline");
                let fault = if timed_out && frames_sent == 0 {
                    StreamFaultKind::FirstChunkTimeout
                } else if timed_out {
                    StreamFaultKind::StreamStall
                } else {
                    StreamFaultKind::UpstreamMidStream
                };
                let (frames, t) = pump.fail_with(
                    &format!("upstream stream transport error: {message}"),
                    "api_error",
                    fault,
                );
                if !write_frames!(frames) {
                    terminal = Some(StreamTerminal::ClientDisconnected);
                } else {
                    terminal = t;
                }
            }
        }
    }

    // Stop the upstream promptly on every path and prove it: shutdown
    // the socket (unblocks the reader), drop the channel (unblocks a
    // reader parked on a full bounded channel), then join.
    cancel.cancel();
    if let Some(hook) = &cancel_hook {
        hook();
    }
    drop(rx);
    let _ = reader_thread.join();

    let terminal = terminal.unwrap_or(StreamTerminal::UpstreamError);
    // Completed-but-empty is an upstream failure in the monitor (and
    // in `fault`), even though `terminal` stays Completed for the
    // accounting compatibility the gateway relies on.
    if terminal == StreamTerminal::Completed && !pump.saw_content && pump.fault.is_none() {
        pump.fault = Some(StreamFaultKind::UpstreamMidStream);
    }
    let fault = match terminal {
        StreamTerminal::ClientDisconnected => Some(StreamFaultKind::ClientDisconnect),
        StreamTerminal::UpstreamError => {
            Some(pump.fault.unwrap_or(StreamFaultKind::UpstreamMidStream))
        }
        StreamTerminal::Completed => pump.fault,
    };
    // Exactly-one monitor terminal, after the upstream really stopped.
    guard.finish(terminal, fault);

    StreamPumpOutcome {
        terminal,
        usage: pump.final_usage(),
        stop: pump.stop.clone(),
        text: std::mem::take(&mut pump.text),
        saw_content: pump.saw_content,
        error: pump.error.clone(),
        frames_sent,
        bytes_sent,
        upstream_bytes,
        fault,
    }
}

// ---------------------------------------------------------------------------
// Incremental HTTP/HTTPS upstream client (head-first, body streaming)
// ---------------------------------------------------------------------------

/// An upstream response whose head is parsed and whose body streams.
pub struct UpstreamStreamHead {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Protocol that carried the call: `h2` when an HTTPS provider
    /// negotiated it over ALPN (wave 10), otherwise `http/1.1`.
    pub protocol: crate::tls::NegotiatedProtocol,
    pub body: Box<dyn Read + Send>,
    /// Cancelling shuts the upstream socket down.
    pub cancel: CancelToken,
}

impl UpstreamStreamHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn is_sse(&self) -> bool {
        self.header("content-type")
            .map(|ct| {
                ct.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream")
            })
            .unwrap_or(false)
    }
    pub fn retry_after_ms(&self) -> Option<u64> {
        crate::tls::HttpResponse::new(
            self.status,
            self.headers.clone(),
            String::new(),
        )
        .retry_after_ms()
    }
}

enum BodyMode {
    Chunked,
    Length(u64),
    Eof,
}

/// Incremental HTTP body decoder: chunked (extensions + trailers),
/// Content-Length, or read-to-EOF. Bytes already read past the head
/// are served first. A single chunk over 16 MiB is a protocol error.
struct HttpBodyReader {
    inner: Box<dyn Read + Send>,
    buf: std::collections::VecDeque<u8>,
    mode: BodyMode,
    chunk_remaining: u64,
    state: ChunkState,
    done: bool,
}

#[derive(PartialEq)]
enum ChunkState {
    Size,
    Data,
    Trailer,
}

impl HttpBodyReader {
    fn new(inner: Box<dyn Read + Send>, leftover: Vec<u8>, mode: BodyMode) -> Self {
        Self {
            inner,
            buf: leftover.into(),
            mode,
            chunk_remaining: 0,
            state: ChunkState::Size,
            done: false,
        }
    }

    fn fill(&mut self) -> io::Result<usize> {
        let mut tmp = [0u8; STREAM_READ_CHUNK];
        let n = self.inner.read(&mut tmp)?;
        self.buf.extend(&tmp[..n]);
        Ok(n)
    }

    /// One CRLF/LF-terminated line from the buffered stream.
    fn read_line(&mut self) -> io::Result<Option<String>> {
        loop {
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                return Ok(Some(
                    String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string(),
                ));
            }
            if self.buf.len() > 65_536 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP line too long"));
            }
            if self.fill()? == 0 {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                let line: Vec<u8> = self.buf.drain(..).collect();
                return Ok(Some(String::from_utf8_lossy(&line).trim().to_string()));
            }
        }
    }
}

impl Read for HttpBodyReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.done {
            return Ok(0);
        }
        match self.mode {
            BodyMode::Eof => {
                if !self.buf.is_empty() {
                    let n = out.len().min(self.buf.len());
                    for slot in &mut out[..n] {
                        *slot = self.buf.pop_front().unwrap();
                    }
                    return Ok(n);
                }
                self.inner.read(out)
            }
            BodyMode::Length(ref mut remaining) => {
                if *remaining == 0 {
                    self.done = true;
                    return Ok(0);
                }
                if !self.buf.is_empty() {
                    let n = (out.len() as u64).min(*remaining).min(self.buf.len() as u64) as usize;
                    for slot in &mut out[..n] {
                        *slot = self.buf.pop_front().unwrap();
                    }
                    *remaining -= n as u64;
                    return Ok(n);
                }
                let cap = (out.len() as u64).min(*remaining) as usize;
                let n = self.inner.read(&mut out[..cap])?;
                *remaining -= n as u64;
                Ok(n)
            }
            BodyMode::Chunked => loop {
                match self.state {
                    ChunkState::Size => {
                        let Some(line) = self.read_line()? else {
                            self.done = true;
                            return Ok(0);
                        };
                        let size_str = line.split(';').next().unwrap_or("").trim();
                        let size = u64::from_str_radix(size_str, 16).map_err(|_| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!("bad chunk size {size_str:?}"),
                            )
                        })?;
                        if size > 16 * 1024 * 1024 {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "upstream chunk too large",
                            ));
                        }
                        if size == 0 {
                            self.state = ChunkState::Trailer;
                        } else {
                            self.chunk_remaining = size;
                            self.state = ChunkState::Data;
                        }
                    }
                    ChunkState::Data => {
                        if self.chunk_remaining == 0 {
                            // Consume the CRLF after the chunk data.
                            let _ = self.read_line()?;
                            self.state = ChunkState::Size;
                            continue;
                        }
                        if !self.buf.is_empty() {
                            let n = (out.len() as u64)
                                .min(self.chunk_remaining)
                                .min(self.buf.len() as u64) as usize;
                            for slot in &mut out[..n] {
                                *slot = self.buf.pop_front().unwrap();
                            }
                            self.chunk_remaining -= n as u64;
                            return Ok(n);
                        }
                        let cap = (out.len() as u64).min(self.chunk_remaining) as usize;
                        let n = self.inner.read(&mut out[..cap])?;
                        if n == 0 {
                            self.done = true; // truncated chunk: EOF
                            return Ok(0);
                        }
                        self.chunk_remaining -= n as u64;
                        return Ok(n);
                    }
                    ChunkState::Trailer => {
                        // Trailer lines until a blank line (or EOF).
                        loop {
                            match self.read_line()? {
                                Some(line) if !line.is_empty() => continue,
                                _ => break,
                            }
                        }
                        self.done = true;
                        return Ok(0);
                    }
                }
            },
        }
    }
}

fn find_head_end(buf: &[u8]) -> Option<(usize, usize)> {
    // (head_len_without_terminator, terminator_len)
    let crlf = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| (i, 4));
    let lf = buf.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2));
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Open an upstream HTTP/HTTPS request and return once the response
/// head is parsed; the body then streams incrementally. `timeout`
/// bounds connect, request write, head read, and each body read
/// (idle), *not* the total stream duration — a long generation that
/// keeps sending chunks is never cut off by it. HTTPS verifies
/// against the web roots plus optional `extra_ca_pem`, exactly like
/// the buffered transport; there is no skip-verification mode.
/// HTTPS offers ALPN `h2, http/1.1` and streams over whichever the
/// provider negotiates ([`crate::tls::open_https_stream`]); plain
/// HTTP stays HTTP/1.1 below.
pub fn open_upstream_stream(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<UpstreamStreamHead, String> {
    open_upstream_stream_cancellable(method, url, headers, body, timeout, extra_ca_pem, None)
}

/// [`open_upstream_stream`] with an external hedge cancellation
/// token (wave 15): cancelling it before or during connect, request
/// write, head read, or body streaming shuts the upstream socket
/// down promptly and the attempt fails with
/// [`crate::tls::REQUEST_CANCELLED`] instead of running to the
/// upstream timeout. A request cancelled before its write is never
/// submitted; `request_fully_sent` on the token says honestly when
/// it was. DNS resolution is not interruptible.
#[allow(clippy::too_many_arguments)]
pub fn open_upstream_stream_cancellable(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    request_cancel: Option<&crate::tls::RequestCancel>,
) -> Result<UpstreamStreamHead, String> {
    open_upstream_stream_proxied(
        method, url, headers, body, timeout, extra_ca_pem, request_cancel, None)
}

/// [`open_upstream_stream_cancellable`] through a per-provider
/// proxy (wave 18): HTTPS tunnels then verifies TLS to the origin;
/// plain HTTP uses absolute-URI form for HTTP proxies and a
/// SOCKS5 tunnel otherwise. Cancellation semantics unchanged.
#[allow(clippy::too_many_arguments)]
pub fn open_upstream_stream_proxied(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    request_cancel: Option<&crate::tls::RequestCancel>,
    proxy: Option<&crate::wave18::ProxyConfig>,
) -> Result<UpstreamStreamHead, String> {
    if let Some(rc) = request_cancel {
        rc.check()?;
    }
    if url.starts_with("https://") {
        let stream = crate::tls::open_https_stream_proxied(
            method, url, headers, body, timeout, extra_ca_pem,
            request_cancel.cloned(), proxy.cloned(),
        )?;
        let cancel = match request_cancel {
            Some(rc) => CancelToken::linked_to(rc.clone()),
            None => CancelToken::new(),
        };
        cancel.attach_socket(&stream.socket);
        return Ok(UpstreamStreamHead {
            status: stream.status,
            headers: stream.headers,
            protocol: stream.protocol,
            body: stream.body,
            cancel,
        });
    }
    if !url.starts_with("http://") {
        return Err(format!("unsupported URL scheme: {url}"));
    }
    let (host, port, path) = crate::tls::parse_http_url(url)?;
    if let Some(proxy) = proxy {
        // Proxied plain HTTP: HTTP proxy gets absolute-URI form on
        // a direct connection to the proxy; SOCKS5 tunnels and the
        // origin form is used. Both share the head/body machinery
        // below via `proxied_sock` + `request_target`.
        let absolute = !proxy.is_socks();
        let sock = if absolute {
            crate::tls::proxy_connect_http_form(proxy, timeout, request_cancel)?
        } else {
            crate::tls::proxy_connect(proxy, &host, port, timeout, request_cancel)?
        };
        return finish_plain_stream(
            sock, method, url, &host, port, &path, headers, body, timeout,
            request_cancel, absolute.then_some(proxy),
        );
    }
    let addrs: Vec<std::net::SocketAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve {host}:{port}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("resolve {host}:{port}: no addresses"));
    }
    // One overall connect budget across resolved addresses.
    let deadline = std::time::Instant::now() + timeout;
    let mut last_err = String::new();
    let mut sock = None;
    for addr in &addrs {
        loop {
            if let Some(rc) = request_cancel {
                rc.check()?;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            // With a hedge cancel token, connect in short slices so
            // a loser stuck connecting aborts within ~50 ms; a slice
            // timeout retries the same address, a refusal moves on.
            let slice = if request_cancel.is_some() {
                remaining.min(Duration::from_millis(50))
            } else {
                remaining
            };
            match TcpStream::connect_timeout(addr, slice) {
                Ok(s) => {
                    sock = Some(s);
                    break;
                }
                Err(e) => {
                    last_err = format!("connect {host}:{port}: {e}");
                    let timed_out = matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    );
                    if request_cancel.is_none() || !timed_out {
                        break;
                    }
                }
            }
        }
        if sock.is_some() {
            break;
        }
    }
    let sock = sock.ok_or_else(|| {
        if last_err.is_empty() {
            format!("connect {host}:{port}: timed out after {}ms", timeout.as_millis())
        } else {
            last_err
        }
    })?;
    finish_plain_stream(
        sock, method, url, &host, port, &path, headers, body, timeout,
        request_cancel, None,
    )
}

/// Shared plain-HTTP streaming tail (direct, absolute-URI proxy
/// form, or SOCKS5 tunnel): write the request, parse the head,
/// hand back the incremental body reader.
#[allow(clippy::too_many_arguments)]
fn finish_plain_stream(
    sock: TcpStream,
    method: &str,
    url: &str,
    host: &str,
    port: u16,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    request_cancel: Option<&crate::tls::RequestCancel>,
    absolute_proxy: Option<&crate::wave18::ProxyConfig>,
) -> Result<UpstreamStreamHead, String> {
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    let _ = sock.set_nodelay(true);
    let cancel = match request_cancel {
        Some(rc) => CancelToken::linked_to(rc.clone()),
        None => CancelToken::new(),
    };
    cancel.attach_socket(&sock);
    if let Some(rc) = request_cancel {
        // Cancelled while connecting: never submit the request.
        rc.check()?;
    }

    let host_header = if host.contains(':') {
        format!("[{host}]:{port}")
    } else if port == 80 {
        host.to_string()
    } else {
        format!("{host}:{port}")
    };
    let body = body.unwrap_or("");
    let target = if absolute_proxy.is_some() { url } else { path };
    let mut req = format!(
        "{method} {target} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nAccept: text/event-stream, application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        let clean = |s: &str| -> String {
            s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
        };
        req.push_str(&format!("{}: {}\r\n", clean(k), clean(v)));
    }
    if let Some(proxy) = absolute_proxy {
        if let Some(auth) = proxy.basic_auth() {
            req.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
        }
        req.push_str("Proxy-Connection: close\r\n");
    }
    req.push_str("\r\n");
    req.push_str(body);

    let mut plain = sock;
    plain.write_all(req.as_bytes()).map_err(|e| {
        if request_cancel.is_some_and(|rc| rc.is_cancelled()) {
            crate::tls::REQUEST_CANCELLED.to_string()
        } else {
            format!("write to {host}:{port}: {e}")
        }
    })?;
    if let Some(rc) = request_cancel {
        rc.mark_fully_sent();
    }
    let _ = plain.flush();
    let mut stream: Box<dyn Read + Send> = Box::new(plain);

    // Read the head (skipping interim 1xx), keeping any body bytes
    // that arrived in the same read for the body decoder.
    let mut buf: Vec<u8> = Vec::new();
    let (status, resp_headers, leftover) = loop {
        let (head_len, term_len) = loop {
            if let Some(found) = find_head_end(&buf) {
                break found;
            }
            if buf.len() > 65_536 {
                return Err(format!("upstream response head too large from {host}:{port}"));
            }
            let mut tmp = [0u8; STREAM_READ_CHUNK];
            match stream.read(&mut tmp) {
                Ok(0) => {
                    if request_cancel.is_some_and(|rc| rc.is_cancelled()) {
                        return Err(crate::tls::REQUEST_CANCELLED.to_string());
                    }
                    return Err(format!(
                        "upstream {host}:{port} closed before response head ({} bytes)",
                        buf.len()
                    ));
                }
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(e) => {
                    if request_cancel.is_some_and(|rc| rc.is_cancelled()) {
                        return Err(crate::tls::REQUEST_CANCELLED.to_string());
                    }
                    return Err(format!("read from {host}:{port}: {e}"));
                }
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_len]).into_owned();
        let rest: Vec<u8> = buf.drain(..head_len + term_len).collect();
        let leftover: Vec<u8> = buf.clone();
        drop(rest);
        let mut lines = head.lines();
        let status_line = lines.next().unwrap_or("");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| {
                format!(
                    "malformed HTTP response from {host}:{port}: {}",
                    status_line.chars().take(120).collect::<String>()
                )
            })?;
        if (100..200).contains(&status) && status != 101 {
            buf = leftover;
            continue;
        }
        let mut resp_headers = Vec::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let k = k.trim();
                if !k.is_empty() {
                    resp_headers.push((k.to_string(), v.trim().to_string()));
                }
            }
        }
        break (status, resp_headers, leftover);
    };

    let header = |name: &str| {
        resp_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let mode = if matches!(status, 204 | 304) {
        BodyMode::Length(0)
    } else if header("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        BodyMode::Chunked
    } else if let Some(len) = header("content-length").and_then(|v| v.trim().parse::<u64>().ok()) {
        BodyMode::Length(len)
    } else {
        BodyMode::Eof
    };
    Ok(UpstreamStreamHead {
        status,
        headers: resp_headers,
        protocol: crate::tls::NegotiatedProtocol::Http11,
        body: Box::new(HttpBodyReader::new(stream, leftover, mode)),
        cancel,
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Split a stream into its SSE blocks and parse each one.
    fn blocks(stream: &str) -> Vec<(Option<String>, String)> {
        stream
            .split("\n\n")
            .filter(|b| !b.is_empty())
            .map(|b| parse_sse_block(b).expect("every block carries data"))
            .collect()
    }

    #[test]
    fn sse_framing_and_parsing_roundtrip() {
        let framed = sse_event(Some("ping"), &json!({"type": "ping"}));
        assert_eq!(framed, "event: ping\ndata: {\"type\":\"ping\"}\n\n");
        let (event, data) = parse_sse_block(framed.trim_end()).unwrap();
        assert_eq!(event.as_deref(), Some("ping"));
        assert_eq!(data, "{\"type\":\"ping\"}");

        // Unnamed event, heartbeat comment, and [DONE] sentinel.
        assert!(sse_event(None, &json!({"a": 1})).starts_with("data: "));
        assert_eq!(parse_sse_block(": keep-alive"), None);
        assert_eq!(sse_comment("hi\nthere"), ": hi there\n\n");
        assert_eq!(sse_done(), "data: [DONE]\n\n");
        let (event, data) = parse_sse_block("data: [DONE]").unwrap();
        assert_eq!(event, None);
        assert_eq!(data, "[DONE]");
    }

    #[test]
    fn sse_escapes_newlines_quotes_and_persian() {
        let text = "\u{62e}\u{637} \u{627}\u{648}\u{644}\n\"\u{646}\u{642}\u{644}\u{200c}\u{642}\u{648}\u{644}\" \\ \u{67e}\u{627}\u{6cc}\u{627}\u{646}";
        let framed = openai_sse_chunk("chatcmpl-1", "m", 1, false, Some(text), None);
        // Exactly one data line: the embedded newline must be JSON-escaped.
        assert_eq!(framed.matches('\n').count(), 2); // line end + blank line
        let (_, data) = parse_sse_block(framed.trim_end()).unwrap();
        let v: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(v["choices"][0]["delta"]["content"], text);
    }

    #[test]
    fn openai_chunk_shape() {
        let role = openai_chunk("chatcmpl-9", "echo-1", 42, true, None, None);
        assert_eq!(role["object"], "chat.completion.chunk");
        assert_eq!(role["created"], 42);
        assert_eq!(role["choices"][0]["delta"]["role"], "assistant");
        assert_eq!(role["choices"][0]["finish_reason"], Value::Null);

        let fin = openai_chunk("chatcmpl-9", "echo-1", 42, false, None, Some("stop"));
        assert_eq!(fin["choices"][0]["delta"], json!({}));
        assert_eq!(fin["choices"][0]["finish_reason"], "stop");
    }

    #[test]
    fn openai_stream_order_and_content() {
        let stream = openai_stream(
            "chatcmpl-1", "echo-1", 7, &["\u{633}\u{644}\u{627}\u{645} ", "", "\u{62f}\u{646}\u{6cc}\u{627}"], "stop",
            Some(Usage::new(10, 5)),
        );
        let parsed = blocks(&stream);
        // role, 2 content (empty skipped), finish, usage, [DONE]
        assert_eq!(parsed.len(), 6);
        assert_eq!(parsed[5].1, "[DONE]");

        let values: Vec<Value> = parsed[..5]
            .iter()
            .map(|(_, d)| serde_json::from_str(d).unwrap())
            .collect();
        assert_eq!(values[0]["choices"][0]["delta"]["role"], "assistant");
        let content: String = values[1..3]
            .iter()
            .map(|v| v["choices"][0]["delta"]["content"].as_str().unwrap())
            .collect();
        assert_eq!(content, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}");
        assert_eq!(values[3]["choices"][0]["finish_reason"], "stop");
        assert_eq!(values[4]["choices"], json!([]));
        assert_eq!(values[4]["usage"]["total_tokens"], 15);
        for v in &values {
            assert_eq!(v["id"], "chatcmpl-1");
            assert_eq!(v["object"], "chat.completion.chunk");
        }
    }

    #[test]
    fn anthropic_stream_order_and_content() {
        let stream = anthropic_stream("msg_1", "echo-1", &["Hel", "lo"], 12, 3, "end_turn");
        let parsed = blocks(&stream);
        let names: Vec<&str> = parsed.iter().map(|(e, _)| e.as_deref().unwrap()).collect();
        assert_eq!(
            names,
            ["message_start", "content_block_start", "content_block_delta",
             "content_block_delta", "content_block_stop", "message_delta", "message_stop"]
        );
        let values: Vec<Value> = parsed
            .iter()
            .map(|(_, d)| serde_json::from_str(d).unwrap())
            .collect();
        // Event name and payload "type" always agree.
        for ((name, _), v) in parsed.iter().zip(&values) {
            assert_eq!(v["type"], name.as_deref().unwrap());
        }
        assert_eq!(values[0]["message"]["usage"]["input_tokens"], 12);
        assert_eq!(values[0]["message"]["content"], json!([]));
        let content: String = values[2..4]
            .iter()
            .map(|v| v["delta"]["text"].as_str().unwrap())
            .collect();
        assert_eq!(content, "Hello");
        assert_eq!(values[5]["delta"]["stop_reason"], "end_turn");
        assert_eq!(values[5]["usage"]["output_tokens"], 3);
    }

    #[test]
    fn error_and_ping_shapes() {
        let (_, data) = blocks(&openai_error_sse("boom", "gateway_error")).remove(0);
        let v: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(v["error"]["message"], "boom");
        assert_eq!(v["error"]["type"], "gateway_error");

        let (event, data) = blocks(&anthropic_error_sse("api_error", "boom")).remove(0);
        assert_eq!(event.as_deref(), Some("error"));
        let v: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(v["type"], "error");
        assert_eq!(v["error"]["type"], "api_error");

        let (event, _) = blocks(&anthropic_ping_sse()).remove(0);
        assert_eq!(event.as_deref(), Some("ping"));
    }

    #[test]
    fn stop_reason_mapping_both_ways() {
        assert_eq!(anthropic_stop_reason("stop"), "end_turn");
        assert_eq!(anthropic_stop_reason("length"), "max_tokens");
        assert_eq!(anthropic_stop_reason("tool_calls"), "tool_use");
        assert_eq!(openai_finish_reason("end_turn"), "stop");
        assert_eq!(openai_finish_reason("max_tokens"), "length");
        assert_eq!(openai_finish_reason("tool_use"), "tool_calls");
        assert_eq!(openai_finish_reason("stop_sequence"), "stop");
    }

    #[test]
    fn chunk_text_reconstructs_and_respects_limit() {
        assert!(chunk_text("", 4).is_empty());
        assert_eq!(chunk_text("abc", 0), ["abc"]);
        let pieces = chunk_text("\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627} hello", 3);
        assert!(pieces.iter().all(|p| p.chars().count() <= 3));
        assert_eq!(pieces.concat(), "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627} hello");
    }

    #[test]
    fn token_estimate_basics() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("hi"), 1);
        // ~4 chars/token for English prose: 44 chars -> about 11.
        let english = "the quick brown fox jumps over the lazy dog";
        let est = estimate_tokens(english);
        assert!((9..=14).contains(&est), "english estimate {est}");
        // Monotonic: more text, more tokens.
        assert!(estimate_tokens(&english.repeat(4)) > est);
        // Word floor: spaced single letters are one token each.
        assert_eq!(estimate_tokens("a b c d"), 4);
    }

    #[test]
    fn token_estimate_persian_costs_more_than_english() {
        // Same letter count, different script: Persian must estimate
        // clearly higher, mirroring real BPE behaviour.
        let persian = "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627} \u{627}\u{6cc}\u{646} \u{6cc}\u{6a9} \u{645}\u{62a}\u{646} \u{641}\u{627}\u{631}\u{633}\u{6cc} \u{628}\u{631}\u{627}\u{6cc} \u{622}\u{632}\u{645}\u{627}\u{6cc}\u{634} \u{627}\u{633}\u{62a}";
        let english = "salam donya in yek matn farsi baraye azmayesh ast";
        assert!(estimate_tokens(persian) > estimate_tokens(english));
        // ZWNJ and diacritics do not explode the count.
        let plain = estimate_tokens("\u{645}\u{6cc}\u{631}\u{648}\u{645}");
        let joined = estimate_tokens("\u{645}\u{6cc}\u{200c}\u{631}\u{648}\u{645}");
        assert!(joined <= plain + 1);
    }

    #[test]
    fn token_estimate_digits_cjk_emoji() {
        // Digits group ~3 per token.
        assert_eq!(estimate_tokens("123456"), 2);
        // CJK is roughly one token per character.
        assert_eq!(estimate_tokens("你好世界"), 4);
        // Emoji are expensive but bounded.
        assert_eq!(estimate_tokens("😀"), 2);
    }

    #[test]
    fn token_estimate_detailed_breakdown() {
        let d = estimate_tokens_detailed("hello world");
        assert_eq!(d.chars, 11);
        assert_eq!(d.words, 2);
        assert_eq!(d.tokens, 3); // 10 letters * 0.25 + space, rounded up
        assert_eq!(estimate_tokens_detailed("").tokens, 0);
    }

    #[test]
    fn chat_and_usage_estimates() {
        assert_eq!(estimate_chat_tokens(&[], None), 0);
        let msgs = vec![("user".to_string(), "hello".to_string())];
        // 3 priming + 4 framing + 2 content ("hello" -> ceil(1.25)).
        assert_eq!(estimate_chat_tokens(&msgs, None), 9);
        assert!(estimate_chat_tokens(&msgs, Some("be brief")) > 9);

        let usage = estimate_usage("hello world", "hi");
        assert_eq!(usage.prompt_tokens, 3);
        assert_eq!(usage.completion_tokens, 1);
        assert_eq!(usage.total_tokens(), 4);
        assert_eq!(usage.to_openai_json()["total_tokens"], 4);
        assert_eq!(usage.to_anthropic_json()["input_tokens"], 3);
        assert_eq!(usage.to_anthropic_json()["output_tokens"], 1);
    }

    fn weather_call() -> ToolCall {
        ToolCall {
            id: "call_1".into(),
            name: "get_weather".into(),
            arguments: json!({"city": "Kabul", "units": "metric"}),
        }
    }

    #[test]
    fn openai_tool_stream_reassembles() {
        let stream = openai_stream_full(
            "chatcmpl-1", "echo-1", 7, &[], &[weather_call()], "tool_calls",
            Some(Usage::new(10, 5)),
        );
        let parsed = blocks(&stream);
        assert_eq!(parsed.last().unwrap().1, "[DONE]");
        let values: Vec<Value> = parsed[..parsed.len() - 1]
            .iter()
            .map(|(_, d)| serde_json::from_str(d).unwrap())
            .collect();
        assert_eq!(values[0]["choices"][0]["delta"]["role"], "assistant");
        // Header delta carries id/name and empty arguments.
        let header = &values[1]["choices"][0]["delta"]["tool_calls"][0];
        assert_eq!(header["id"], "call_1");
        assert_eq!(header["type"], "function");
        assert_eq!(header["function"]["name"], "get_weather");
        assert_eq!(header["function"]["arguments"], "");
        // Argument fragments reassemble to the exact JSON string.
        let args: String = values[2..values.len() - 2]
            .iter()
            .map(|v| {
                v["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"]
                    .as_str()
                    .unwrap()
            })
            .collect();
        let parsed_args: Value = serde_json::from_str(&args).unwrap();
        assert_eq!(parsed_args["city"], "Kabul");
        let finish = &values[values.len() - 2];
        assert_eq!(finish["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(values[values.len() - 1]["usage"]["total_tokens"], 15);
    }

    #[test]
    fn anthropic_tool_stream_reassembles() {
        let stream = anthropic_stream_full(
            "msg_1", "echo-1", &["checking"], &[weather_call()], 12, 8, "tool_use",
        );
        let parsed = blocks(&stream);
        let names: Vec<&str> = parsed.iter().map(|(e, _)| e.as_deref().unwrap()).collect();
        assert_eq!(names.first().copied(), Some("message_start"));
        assert_eq!(names.last().copied(), Some("message_stop"));
        let values: Vec<Value> = parsed
            .iter()
            .map(|(_, d)| serde_json::from_str(d).unwrap())
            .collect();
        // Text block is index 0, tool block index 1, opened after text closes.
        let tool_start = values
            .iter()
            .find(|v| v["content_block"]["type"] == "tool_use")
            .unwrap();
        assert_eq!(tool_start["index"], 1);
        assert_eq!(tool_start["content_block"]["input"], json!({}));
        let partial: String = values
            .iter()
            .filter(|v| v["delta"]["type"] == "input_json_delta")
            .map(|v| v["delta"]["partial_json"].as_str().unwrap())
            .collect();
        assert_eq!(serde_json::from_str::<Value>(&partial).unwrap()["units"], "metric");
        let delta = values.iter().find(|v| v["type"] == "message_delta").unwrap();
        assert_eq!(delta["delta"]["stop_reason"], "tool_use");
        assert_eq!(delta["usage"]["output_tokens"], 8);
    }

    #[test]
    fn anthropic_tool_only_stream_has_no_empty_text_block() {
        let stream = anthropic_stream_full("msg_1", "m", &[], &[weather_call()], 1, 1, "tool_use");
        let values: Vec<Value> = blocks(&stream)
            .iter()
            .map(|(_, d)| serde_json::from_str(d).unwrap())
            .collect();
        let starts: Vec<&Value> = values
            .iter()
            .filter(|v| v["type"] == "content_block_start")
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["index"], 0);
        assert_eq!(starts[0]["content_block"]["type"], "tool_use");
    }

    #[test]
    fn openai_stream_without_usage_has_no_usage_chunk() {
        let stream = openai_stream_full("id", "m", 1, &["hi"], &[], "stop", None);
        assert!(!stream.contains("\"usage\""));
        assert!(stream.ends_with("data: [DONE]\n\n"));
    }

    #[test]
    fn stop_reason_full_matrix() {
        assert_eq!(StopReason::from_anthropic("pause_turn", None).to_openai(), "stop"); // lossy
        assert_eq!(StopReason::from_anthropic("pause_turn", None).to_anthropic(), "pause_turn");
        assert_eq!(anthropic_stop_reason("function_call"), "tool_use");
        assert_eq!(anthropic_stop_reason("content_filter"), "refusal");
        assert_eq!(openai_finish_reason("refusal"), "content_filter");
        assert_eq!(openai_finish_reason("model_context_window_exceeded"), "length");
        let stop = StopReason::from_anthropic("stop_sequence", Some("END"));
        assert_eq!(stop.stop_sequence(), Some("END"));
        let delta = anthropic_message_delta_full(&stop, 9);
        assert_eq!(delta["delta"]["stop_sequence"], "END");
        // Unknown reasons survive in the enum, render as defaults.
        let unknown = StopReason::from_openai("weird");
        assert_eq!(unknown, StopReason::Unknown("weird".into()));
        assert_eq!(unknown.to_anthropic(), "end_turn");
    }

    #[test]
    fn usage_cache_tokens_both_shapes() {
        // prompt_tokens is the total (100 = 10 uncached + 80 read + 10 write).
        let u = Usage::new(100, 20).with_cache(80, 10);
        assert_eq!(u.uncached_prompt_tokens(), 10);
        assert_eq!(u.to_openai_json()["prompt_tokens"], 100);
        assert_eq!(u.to_openai_json()["prompt_tokens_details"]["cached_tokens"], 80);
        assert_eq!(u.to_anthropic_json()["input_tokens"], 10);
        assert_eq!(u.to_anthropic_json()["cache_read_input_tokens"], 80);
        assert_eq!(u.to_anthropic_json()["cache_creation_input_tokens"], 10);
        assert_eq!(Usage::from_openai_json(&u.to_openai_json()).unwrap().cache_read_tokens, 80);
        assert_eq!(Usage::from_anthropic_json(&u.to_anthropic_json()).unwrap(), u);
        assert!(Usage::new(1, 1).to_openai_json().get("prompt_tokens_details").is_none());
    }

    #[test]
    fn sse_decoder_split_and_crlf() {
        let stream = "event: ping\r\ndata: {\"type\":\"ping\"}\r\n\r\n: heartbeat\n\ndata: [DONE]\n\n";
        // Feed one char at a time: boundaries must not matter.
        let mut dec = SseDecoder::new();
        let mut events = Vec::new();
        for ch in stream.chars() {
            events.extend(dec.push(&ch.to_string()));
        }
        events.extend(dec.finish());
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0.as_deref(), Some("ping"));
        assert_eq!(events[1].1, "[DONE]");
        // Missing trailing blank line still flushes.
        assert_eq!(parse_sse_stream("data: {\"a\":1}").len(), 1);
        // Multi-line data joins with newline; id/retry ignored.
        let ev = parse_sse_stream("id: 7\nretry: 100\ndata: line1\ndata:line2\n\n");
        assert_eq!(ev[0].1, "line1\nline2");
    }

    #[test]
    fn openai_reassembly_interleaved_parallel_calls() {
        // Two parallel calls interleaved by index, fragmented name,
        // partial JSON split inside a string escape and a Persian word,
        // empty deltas, usage after finish, then [DONE].
        let chunks = [
            json!({"choices":[{"delta":{"role":"assistant","content":""},"finish_reason":null}]}),
            json!({"choices":[{"delta":{"content":null},"finish_reason":null}]}),
            json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"call_a","type":"function","function":{"name":"get_wea","arguments":""}}]},
                "finish_reason":null}]}),
            json!({"choices":[{"delta":{"tool_calls":[
                {"index":1,"id":"call_b","type":"function","function":{"name":"get_time","arguments":"{\"tz\":"}}]},
                "finish_reason":null}]}),
            json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"function":{"name":"ther","arguments":"{\"city\":\"\u{6a9}\u{627}\u{628}"}}]},
                "finish_reason":null}]}),
            json!({"choices":[{"delta":{"tool_calls":[
                {"index":1,"function":{"arguments":"\"Asia/Kabul\"}"}},
                {"index":0,"function":{"arguments":"\u{644}\",\"q\":\"a\\\"b\"}"}}]},
                "finish_reason":null}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
        ];
        let mut stream = String::new();
        for c in &chunks {
            stream.push_str(&sse_event(None, c));
        }
        stream.push_str(sse_done());
        let reply = reassemble_openai_stream(&stream).unwrap();
        assert_eq!(reply.tool_calls.len(), 2);
        assert_eq!(reply.tool_calls[0].name, "get_weather");
        assert_eq!(reply.tool_calls[0].arguments["city"], "\u{6a9}\u{627}\u{628}\u{644}");
        assert_eq!(reply.tool_calls[0].arguments["q"], "a\"b");
        assert_eq!(reply.tool_calls[1].arguments["tz"], "Asia/Kabul");
        assert_eq!(reply.stop, Some(StopReason::ToolUse));
        assert_eq!(reply.usage.unwrap().total_tokens(), 15);
    }

    #[test]
    fn openai_reassembly_ordering_violations() {
        let finish = sse_event(None, &json!({"choices":[{"delta":{},"finish_reason":"stop"}]}));
        let content = sse_event(None, &json!({"choices":[{"delta":{"content":"late"},"finish_reason":null}]}));
        assert!(reassemble_openai_stream(&format!("{finish}{content}")).is_err());
        assert!(reassemble_openai_stream(&format!("{finish}{finish}")).is_err());
        assert!(reassemble_openai_stream(&format!("{}{content}", sse_done())).is_err());
        // Empty delta after finish is fine (some providers send one).
        let empty = sse_event(None, &json!({"choices":[{"delta":{"content":""},"finish_reason":null}]}));
        assert!(reassemble_openai_stream(&format!("{finish}{empty}{}", sse_done())).is_ok());
        // Error chunk fails; invalid final arguments preserved as _raw.
        let err = sse_event(None, &json!({"error":{"message":"boom","type":"api_error"}}));
        assert!(reassemble_openai_stream(&err).is_err());
        let bad = format!(
            "{}{}",
            sse_event(None, &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"c","function":{"name":"f","arguments":"{oops"}}]},
                "finish_reason":"tool_calls"}]})),
            sse_done()
        );
        assert_eq!(reassemble_openai_stream(&bad).unwrap().tool_calls[0].arguments,
                   json!({"_raw": "{oops"}));
        // Refusal + reasoning deltas.
        let stream = format!(
            "{}{}{}",
            sse_event(None, &json!({"choices":[{"delta":{"reasoning_content":"think "},"finish_reason":null}]})),
            sse_event(None, &json!({"choices":[{"delta":{"refusal":"cannot"},"finish_reason":"content_filter"}]})),
            sse_done()
        );
        let reply = reassemble_openai_stream(&stream).unwrap();
        assert_eq!(reply.refusal.as_deref(), Some("cannot"));
        assert_eq!(reply.reasoning.as_deref(), Some("think "));
        assert_eq!(reply.stop, Some(StopReason::Refusal));
    }

    #[test]
    fn anthropic_reassembly_partial_json_and_empty_deltas() {
        let mut stream = String::new();
        stream.push_str(&anthropic_ping_sse());
        stream.push_str(&sse_event(Some("message_start"),
            &anthropic_message_start("msg_1", "m", 42)));
        stream.push_str(&sse_event(Some("content_block_start"),
            &json!({"type":"content_block_start","index":0,
                    "content_block":{"type":"thinking","thinking":""}})));
        stream.push_str(&sse_event(Some("content_block_delta"),
            &json!({"type":"content_block_delta","index":0,
                    "delta":{"type":"thinking_delta","thinking":"plan"}})));
        stream.push_str(&sse_event(Some("content_block_delta"),
            &json!({"type":"content_block_delta","index":0,
                    "delta":{"type":"signature_delta","signature":"sig"}})));
        stream.push_str(&sse_event(Some("content_block_stop"), &anthropic_content_block_stop(0)));
        let call = weather_call();
        stream.push_str(&sse_event(Some("content_block_start"), &anthropic_tool_block_start(1, &call)));
        // Empty partial_json first (real Anthropic sends this), then
        // fragments splitting inside a string.
        for frag in ["", "{\"city\": \"Kab", "ul\", \"units\": \"metric\"}"] {
            stream.push_str(&sse_event(Some("content_block_delta"), &anthropic_input_json_delta(1, frag)));
        }
        stream.push_str(&sse_event(Some("content_block_stop"), &anthropic_content_block_stop(1)));
        stream.push_str(&sse_event(Some("message_delta"), &anthropic_message_delta("tool_use", 8)));
        stream.push_str(&sse_event(Some("message_stop"), &anthropic_message_stop()));
        let reply = reassemble_anthropic_stream(&stream).unwrap();
        assert_eq!(reply.reasoning.as_deref(), Some("plan"));
        assert_eq!(reply.tool_calls[0].arguments["city"], "Kabul");
        assert_eq!(reply.stop, Some(StopReason::ToolUse));
        assert_eq!(reply.usage.unwrap().prompt_tokens, 42);
        assert_eq!(reply.usage.unwrap().completion_tokens, 8);
    }

    #[test]
    fn anthropic_reassembly_ordering_violations() {
        let start = sse_event(Some("message_start"), &anthropic_message_start("m", "x", 1));
        // Delta for unopened block.
        let delta = sse_event(Some("content_block_delta"), &anthropic_text_delta(0, "hi"));
        assert!(reassemble_anthropic_stream(&format!("{start}{delta}")).is_err());
        // message_stop before message_delta.
        let stop = sse_event(Some("message_stop"), &anthropic_message_stop());
        assert!(reassemble_anthropic_stream(&format!("{start}{stop}")).is_err());
        // Event after message_stop; error event; unknown event.
        let full = anthropic_stream("m", "x", &["hi"], 1, 1, "end_turn");
        assert!(reassemble_anthropic_stream(&format!("{full}{}", anthropic_ping_sse())).is_ok());
        let late = sse_event(Some("content_block_delta"), &anthropic_text_delta(0, "late"));
        assert!(reassemble_anthropic_stream(&format!("{full}{late}")).is_err());
        assert!(reassemble_anthropic_stream(&anthropic_error_sse("api_error", "boom")).is_err());
        let unknown = sse_event(Some("mystery"), &json!({"type":"mystery"}));
        assert!(reassemble_anthropic_stream(&format!("{start}{unknown}")).is_err());
        // message_delta while a block is still open.
        let open = sse_event(Some("content_block_start"), &anthropic_content_block_start(0));
        let mdelta = sse_event(Some("message_delta"), &anthropic_message_delta("end_turn", 1));
        assert!(reassemble_anthropic_stream(&format!("{start}{open}{mdelta}")).is_err());
        // No input_json_delta at all -> empty-object arguments.
        let call = weather_call();
        let stream = format!(
            "{}{}{}{}{}",
            start,
            sse_event(Some("content_block_start"), &anthropic_tool_block_start(0, &call)),
            sse_event(Some("content_block_stop"), &anthropic_content_block_stop(0)),
            sse_event(Some("message_delta"), &anthropic_message_delta("tool_use", 1)),
            sse_event(Some("message_stop"), &anthropic_message_stop()),
        );
        assert_eq!(reassemble_anthropic_stream(&stream).unwrap().tool_calls[0].arguments, json!({}));
    }

    #[test]
    fn emitted_streams_reassemble_to_same_reply() {
        // Round-trip: our own full streams through the accumulators.
        let call = weather_call();
        let openai = openai_stream_full("id", "m", 1, &["checking "], &[call.clone()],
                                        "tool_calls", Some(Usage::new(3, 4)));
        let reply = reassemble_openai_stream(&openai).unwrap();
        assert_eq!(reply.text, "checking ");
        assert_eq!(reply.tool_calls, vec![call.clone()]);
        let anthropic = anthropic_stream_full("id", "m", &["checking "], &[call.clone()], 3, 4, "tool_use");
        let reply = reassemble_anthropic_stream(&anthropic).unwrap();
        assert_eq!(reply.text, "checking ");
        assert_eq!(reply.tool_calls, vec![call]);
        // Empty reply both dialects.
        assert_eq!(reassemble_openai_stream(&openai_stream("i", "m", 1, &[], "stop", None))
                       .unwrap().text, "");
        assert_eq!(reassemble_anthropic_stream(&anthropic_stream("i", "m", &[], 1, 0, "end_turn"))
                       .unwrap().stop, Some(StopReason::EndTurn));
    }
}

#[cfg(test)]
mod lane_b_tests {
    use super::*;

    fn oa_chunk(delta: Value, finish: Option<&str>) -> String {
        json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7,
               "model": "m1", "choices": [{"index": 0, "delta": delta,
               "logprobs": null, "finish_reason": finish}]}).to_string()
    }

    #[test]
    fn openai_stream_translates_chunk_by_chunk_to_anthropic() {
        let mut tr = OpenAiToAnthropicStream::new("msg_1", "m1");
        let mut frames: Vec<String> = Vec::new();
        // Incrementality: first content chunk yields frames immediately.
        let first = tr.push_data(&oa_chunk(json!({"role": "assistant", "content": ""}), None)).unwrap();
        assert!(first.iter().any(|f| f.contains("message_start")));
        frames.extend(first);
        for data in [
            oa_chunk(json!({"reasoning_content": "think"}), None),
            oa_chunk(json!({"content": "\u{633}\u{644}\u{627}\u{645} "}), None),
            oa_chunk(json!({"content": "\u{62f}\u{646}\u{6cc}\u{627}"}), None),
            // Two parallel calls, argument fragments interleaved.
            oa_chunk(json!({"tool_calls": [{"index": 0, "id": "call_a", "type": "function",
                "function": {"name": "get_weather", "arguments": "{\"ci"}}]}), None),
            oa_chunk(json!({"tool_calls": [{"index": 1, "id": "call_b", "type": "function",
                "function": {"name": "get_time", "arguments": "{\"tz\":"}}]}), None),
            oa_chunk(json!({"tool_calls": [{"index": 0,
                "function": {"arguments": "ty\":\"Kabul\"}"}}]}), None),
            oa_chunk(json!({"tool_calls": [{"index": 1,
                "function": {"arguments": "\"Asia/Kabul\"}"}}]}), None),
            oa_chunk(json!({}), Some("tool_calls")),
            // Usage chunk after finish, before [DONE].
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7,
                   "model": "m1", "choices": [],
                   "usage": {"prompt_tokens": 50, "completion_tokens": 12, "total_tokens": 62,
                             "prompt_tokens_details": {"cached_tokens": 40}}}).to_string(),
        ] {
            frames.extend(tr.push_data(&data).unwrap());
        }
        // Terminal events held until [DONE] so usage is included.
        assert!(!frames.iter().any(|f| f.contains("message_stop")));
        frames.extend(tr.push_data("[DONE]").unwrap());
        let stream = frames.concat();
        let reply = reassemble_anthropic_stream(&stream).unwrap();
        assert_eq!(reply.text, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}");
        assert_eq!(reply.reasoning.as_deref(), Some("think"));
        assert_eq!(reply.tool_calls.len(), 2);
        assert_eq!(reply.tool_calls[0].name, "get_weather");
        assert_eq!(reply.tool_calls[0].arguments["city"], "Kabul");
        assert_eq!(reply.tool_calls[1].arguments["tz"], "Asia/Kabul");
        assert_eq!(reply.stop, Some(StopReason::ToolUse));
        assert_eq!(reply.usage.unwrap().completion_tokens, 12);
        // Block indices: thinking 0, text 1, tools 2 and 3.
        assert!(stream.contains("\"index\":3"));
    }

    #[test]
    fn anthropic_stream_translates_chunk_by_chunk_to_openai() {
        let events: Vec<(Option<&str>, Value)> = vec![
            (Some("message_start"), json!({"type": "message_start", "message": {
                "id": "msg_1", "type": "message", "role": "assistant", "model": "m2",
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 80, "output_tokens": 1,
                          "cache_read_input_tokens": 60}}})),
            (Some("ping"), json!({"type": "ping"})),
            (Some("content_block_start"), json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "thinking", "thinking": ""}})),
            (Some("content_block_delta"), json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "thinking_delta", "thinking": "hmm"}})),
            (Some("content_block_delta"), json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "signature_delta", "signature": "sig"}})),
            (Some("content_block_stop"), json!({"type": "content_block_stop", "index": 0})),
            (Some("content_block_start"), json!({"type": "content_block_start", "index": 1,
                "content_block": {"type": "text", "text": ""}})),
            (Some("content_block_delta"), json!({"type": "content_block_delta", "index": 1,
                "delta": {"type": "text_delta", "text": "calling"}})),
            (Some("content_block_stop"), json!({"type": "content_block_stop", "index": 1})),
            (Some("content_block_start"), json!({"type": "content_block_start", "index": 2,
                "content_block": {"type": "tool_use", "id": "toolu_1",
                                  "name": "get_weather", "input": {}}})),
            (Some("content_block_delta"), json!({"type": "content_block_delta", "index": 2,
                "delta": {"type": "input_json_delta", "partial_json": "{\"city\":"}})),
            (Some("content_block_delta"), json!({"type": "content_block_delta", "index": 2,
                "delta": {"type": "input_json_delta", "partial_json": "\"Herat\"}"}})),
            (Some("content_block_stop"), json!({"type": "content_block_stop", "index": 2})),
            (Some("message_delta"), json!({"type": "message_delta",
                "delta": {"stop_reason": "tool_use", "stop_sequence": null},
                "usage": {"output_tokens": 25}})),
            (Some("message_stop"), json!({"type": "message_stop"})),
        ];
        let mut tr = AnthropicToOpenAiStream::new("chatcmpl-1", "m2", 7, true);
        let mut frames = Vec::new();
        for (event, data) in &events {
            frames.extend(tr.push_event(*event, &data.to_string()).unwrap());
        }
        let stream = frames.concat();
        assert!(stream.ends_with("data: [DONE]\n\n"));
        let reply = reassemble_openai_stream(&stream).unwrap();
        assert_eq!(reply.text, "calling");
        assert_eq!(reply.reasoning.as_deref(), Some("hmm"));
        assert_eq!(reply.tool_calls[0].id, "toolu_1");
        assert_eq!(reply.tool_calls[0].arguments["city"], "Herat");
        assert_eq!(reply.stop, Some(StopReason::ToolUse));
        let usage = reply.usage.unwrap();
        // Anthropic input 80 uncached + 60 cache-read = prompt 140.
        assert_eq!((usage.prompt_tokens, usage.completion_tokens), (140, 25));
        assert_eq!(usage.cache_read_tokens, 60);
    }

    #[test]
    fn whole_stream_translation_and_error_and_flush() {
        let openai = openai_stream_full("chatcmpl-1", "m", 7, &["hi"],
            &[ToolCall { id: "c1".into(), name: "f".into(), arguments: json!({"a": 1}) }],
            "tool_calls", Some(Usage::new(9, 4)));
        let anthropic = translate_openai_stream_to_anthropic(&openai, "msg_1", "m").unwrap();
        let reply = reassemble_anthropic_stream(&anthropic).unwrap();
        assert_eq!(reply.text, "hi");
        assert_eq!(reply.tool_calls[0].arguments["a"], 1);
        let back = translate_anthropic_stream_to_openai(&anthropic, "chatcmpl-1", "m", 7, true).unwrap();
        let reply = reassemble_openai_stream(&back).unwrap();
        assert_eq!(reply.text, "hi");
        assert_eq!(reply.tool_calls[0].name, "f");

        // Mid-stream errors render in the client's shape, not as Err.
        let mut tr = OpenAiToAnthropicStream::new("msg_1", "m");
        let frames = tr.push_data(
            r#"{"error":{"message":"boom","type":"api_error","param":null,"code":null}}"#).unwrap();
        assert!(frames[0].starts_with("event: error"));
        assert!(frames[0].contains("\"type\":\"error\""));
        let mut tr = AnthropicToOpenAiStream::new("chatcmpl-1", "m", 7, false);
        let frames = tr.push_event(Some("error"),
            r#"{"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#).unwrap();
        assert!(frames[0].contains("\"error\"") && frames[0].contains("busy"));

        // finish() flushes terminals when upstream just ends.
        let mut tr = OpenAiToAnthropicStream::new("msg_1", "m");
        tr.push_data(&oa_chunk(json!({"content": "x"}), Some("stop"))).unwrap();
        assert!(tr.finish().concat().contains("message_stop"));
        let mut tr = AnthropicToOpenAiStream::new("chatcmpl-1", "m", 7, false);
        tr.push_event(Some("message_start"),
            r#"{"type":"message_start","message":{"usage":{"input_tokens":3}}}"#).unwrap();
        assert!(tr.finish().concat().ends_with("data: [DONE]\n\n"));
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicUsize;

    fn oa(content: &str) -> String {
        sse_event(None, &json!({"id":"chatcmpl-1","object":"chat.completion.chunk",
            "created":7,"model":"m","choices":[{"index":0,
            "delta":{"content":content},"finish_reason":null}]}))
    }
    fn oa_finish() -> String {
        sse_event(None, &json!({"id":"chatcmpl-1","object":"chat.completion.chunk",
            "created":7,"model":"m","choices":[{"index":0,"delta":{},
            "finish_reason":"stop"}]}))
    }
    fn oa_usage() -> String {
        sse_event(None, &json!({"id":"chatcmpl-1","object":"chat.completion.chunk",
            "created":7,"model":"m","choices":[],
            "usage":{"prompt_tokens":11,"completion_tokens":7,"total_tokens":18}}))
    }
    fn cfg(up: StreamDialect, client: StreamDialect) -> StreamPumpConfig {
        let mut c = StreamPumpConfig::new(up, client, "chatcmpl-1", "m");
        c.created = 7;
        c.prompt_tokens_estimate = 5;
        c
    }
    fn run(
        input: &str,
        c: StreamPumpConfig,
    ) -> (StreamPumpOutcome, Vec<String>) {
        let mut frames = Vec::new();
        let outcome = pump_stream(
            Cursor::new(input.as_bytes().to_vec()),
            c,
            &CancelToken::new(),
            &mut |f: &str| {
                frames.push(f.to_string());
                Ok(())
            },
        );
        (outcome, frames)
    }

    #[test]
    fn pump_same_dialect_passthrough_and_usage_strip() {
        let input = format!("{}{}{}{}", oa("\u{633}\u{644}\u{627}\u{645} "), oa("\u{62f}\u{646}\u{6cc}\u{627}"), oa_finish(), oa_usage())
            + sse_done();
        // Client did not ask for usage: usage chunk stripped, but
        // accounting still uses the upstream-reported counts.
        let (outcome, frames) = run(&input, cfg(StreamDialect::OpenAi, StreamDialect::OpenAi));
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert_eq!(outcome.text, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}");
        assert_eq!((outcome.usage.prompt_tokens, outcome.usage.completion_tokens), (11, 7));
        let joined = frames.concat();
        assert!(!joined.contains("\"usage\""), "{joined}");
        assert!(joined.ends_with("data: [DONE]\n\n"));
        // Client asked: usage chunk forwarded exactly once.
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::OpenAi);
        c.include_usage = true;
        let (_, frames) = run(&input, c);
        assert_eq!(frames.concat().matches("\"usage\"").count(), 1);
        // Upstream sent no usage: synthesized from estimate+reported.
        let input = format!("{}{}", oa("hi there"), oa_finish()) + sse_done();
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::OpenAi);
        c.include_usage = true;
        let (outcome, frames) = run(&input, c);
        assert!(frames.concat().contains("\"prompt_tokens\":5"));
        assert!(outcome.usage.completion_tokens > 0);
    }

    #[test]
    fn pump_cross_dialect_both_ways() {
        let input = format!("{}{}{}", oa("hi"), oa_finish(), oa_usage()) + sse_done();
        let (outcome, frames) = run(&input, cfg(StreamDialect::OpenAi, StreamDialect::Anthropic));
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        let joined = frames.concat();
        assert!(joined.contains("event: message_start"), "{joined}");
        assert!(joined.contains("\"input_tokens\":5"), "estimate in message_start: {joined}");
        assert!(joined.contains("event: message_stop"));
        assert_eq!(reassemble_anthropic_stream(&joined).unwrap().text, "hi");

        let input = anthropic_stream("msg_1", "m", &["hi"], 9, 3, "end_turn");
        let (outcome, frames) = run(&input, cfg(StreamDialect::Anthropic, StreamDialect::OpenAi));
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert_eq!((outcome.usage.prompt_tokens, outcome.usage.completion_tokens), (9, 3));
        assert!(frames.concat().ends_with("data: [DONE]\n\n"));
    }

    #[test]
    fn pump_midstream_error_terminal_shapes() {
        // OpenAI upstream error -> Anthropic client: event: error, no stop.
        let input = format!(
            "{}{}",
            oa("partial"),
            sse_event(None, &json!({"error":{"message":"boom","type":"api_error"}}))
        );
        let (outcome, frames) = run(&input, cfg(StreamDialect::OpenAi, StreamDialect::Anthropic));
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
        assert_eq!(outcome.text, "partial");
        assert!(outcome.usage.completion_tokens > 0, "partial usage");
        let joined = frames.concat();
        assert!(joined.contains("event: error") && joined.contains("boom"), "{joined}");
        assert!(!joined.contains("message_stop"));

        // Anthropic upstream error -> OpenAI client: error object + [DONE].
        let input = format!(
            "{}{}",
            sse_event(Some("message_start"), &anthropic_message_start("msg_1", "m", 9)),
            anthropic_error_sse("overloaded_error", "busy")
        );
        let (outcome, frames) = run(&input, cfg(StreamDialect::Anthropic, StreamDialect::OpenAi));
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
        assert_eq!(outcome.usage.prompt_tokens, 9);
        let joined = frames.concat();
        assert!(joined.contains("\"error\"") && joined.contains("busy"), "{joined}");
        assert!(joined.ends_with("data: [DONE]\n\n"));

        // Same-dialect OpenAI error also terminates with [DONE].
        let (outcome, frames) = run(&input.replace("busy", "busy"), cfg(StreamDialect::Anthropic, StreamDialect::Anthropic));
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
        assert!(frames.concat().contains("event: error"));
    }

    #[test]
    fn pump_truncated_and_finish_then_eof() {
        // EOF with no finish marker: truncated -> terminal error.
        let (outcome, frames) = run(&oa("half"), cfg(StreamDialect::OpenAi, StreamDialect::OpenAi));
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
        assert!(frames.concat().contains("ended before completion"));
        assert!(frames.concat().ends_with("data: [DONE]\n\n"));
        // Anthropic truncation: event: error, no message_stop.
        let input = sse_event(Some("message_start"), &anthropic_message_start("msg_1", "m", 3));
        let (outcome, frames) = run(&input, cfg(StreamDialect::Anthropic, StreamDialect::Anthropic));
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
        assert!(frames.concat().contains("event: error"));
        // Finish marker then clean EOF (no [DONE]): completed.
        let input = format!("{}{}", oa("done"), oa_finish());
        let (outcome, frames) = run(&input, cfg(StreamDialect::OpenAi, StreamDialect::OpenAi));
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert!(frames.concat().ends_with("data: [DONE]\n\n"));
        // message_delta then EOF (no message_stop): completed.
        let mut input = anthropic_stream("msg_1", "m", &["hi"], 3, 2, "end_turn");
        input.truncate(input.find("event: message_stop").unwrap());
        let (outcome, frames) = run(&input, cfg(StreamDialect::Anthropic, StreamDialect::Anthropic));
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert!(frames.concat().contains("message_stop"));
        // Invalid JSON chunk: terminal error, not a hang.
        let (outcome, _) = run("data: {oops\n\n", cfg(StreamDialect::OpenAi, StreamDialect::OpenAi));
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
    }

    /// Reader that yields one chunk, then blocks until released.
    struct BlockingReader {
        first: Option<Vec<u8>>,
        release: mpsc::Receiver<()>,
        reads: Arc<AtomicUsize>,
    }
    impl Read for BlockingReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if let Some(data) = self.first.take() {
                out[..data.len()].copy_from_slice(&data);
                return Ok(data.len());
            }
            let _ = self.release.recv();
            Ok(0)
        }
    }

    #[test]
    fn pump_client_disconnect_cancels_upstream_partial_usage() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_tx = Arc::new(Mutex::new(Some(release_tx)));
        let hook_tx = release_tx.clone();
        let reads = Arc::new(AtomicUsize::new(0));
        let reader = BlockingReader {
            first: Some(oa("first chunk here").into_bytes()),
            release: release_rx,
            reads: reads.clone(),
        };
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::OpenAi);
        c.cancel_hook = Some(Arc::new(move || {
            if let Some(tx) = hook_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
        }));
        let started = std::time::Instant::now();
        let outcome = pump_stream(reader, c, &CancelToken::new(), &mut |_f: &str| {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "client gone"))
        });
        assert_eq!(outcome.terminal, StreamTerminal::ClientDisconnected);
        assert!(started.elapsed() < Duration::from_secs(2), "disconnect must be prompt");
        assert_eq!(outcome.text, "first chunk here");
        assert_eq!(outcome.usage.prompt_tokens, 5);
        assert!(outcome.usage.completion_tokens > 0, "partial usage recorded");
    }

    #[test]
    fn pump_backpressure_bounds_buffered_bytes() {
        // ~256 KiB of SSE; sink blocks on the first frame. The reader
        // thread must stall on the bounded channel instead of reading
        // the whole reply into memory.
        let mut input = String::new();
        for _ in 0..256 {
            input.push_str(&oa(&"x".repeat(1000)));
        }
        input.push_str(&oa_finish());
        input.push_str(sse_done());
        let total = input.len();
        struct CountingReader {
            inner: Cursor<Vec<u8>>,
            read_bytes: Arc<AtomicUsize>,
        }
        impl Read for CountingReader {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let n = self.inner.read(out)?;
                self.read_bytes.fetch_add(n, Ordering::SeqCst);
                Ok(n)
            }
        }
        let read_bytes = Arc::new(AtomicUsize::new(0));
        let reader = CountingReader {
            inner: Cursor::new(input.into_bytes()),
            read_bytes: read_bytes.clone(),
        };
        let (blocked_tx, blocked_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let pump_thread = std::thread::spawn(move || {
            let mut first = true;
            pump_stream(
                reader,
                cfg(StreamDialect::OpenAi, StreamDialect::OpenAi),
                &CancelToken::new(),
                &mut |_f: &str| {
                    if first {
                        first = false;
                        let _ = blocked_tx.send(());
                        let _ = release_rx.lock().unwrap().recv();
                    }
                    Ok(())
                },
            )
        });
        blocked_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let buffered = read_bytes.load(Ordering::SeqCst);
        assert!(
            buffered <= (STREAM_CHANNEL_CAPACITY + 2) * STREAM_READ_CHUNK,
            "reader ran ahead: {buffered} of {total} bytes while client blocked"
        );
        release_tx.send(()).unwrap();
        let outcome = pump_thread.join().unwrap();
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert_eq!(outcome.upstream_bytes as usize, total);
    }

    #[test]
    fn pump_restores_sanitized_tool_names() {
        let input = format!(
            "{}{}",
            sse_event(None, &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"c1","type":"function",
                 "function":{"name":"mcp_server_tool","arguments":"{}"}}]},
                "finish_reason":"tool_calls"}]})),
            sse_done()
        );
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::OpenAi);
        c.name_restore.insert("mcp_server_tool".into(), "mcp:server.tool".into());
        let (outcome, frames) = run(&input, c);
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert!(frames.concat().contains("mcp:server.tool"), "{}", frames.concat());
    }

    /// Reader that dribbles at most `step` bytes per read, splitting
    /// SSE events at arbitrary byte boundaries.
    struct DribbleReader {
        inner: Cursor<Vec<u8>>,
        step: usize,
    }
    impl Read for DribbleReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.step.min(out.len());
            self.inner.read(&mut out[..n])
        }
    }

    #[test]
    fn pump_cross_dialect_feeds_translator_incrementally() {
        // OpenAI upstream -> Anthropic client, 3 bytes at a time:
        // the stream_translate machine must reassemble split events
        // and still emit the full Anthropic sequence, with the
        // client-facing id/model and prompt estimate restored.
        let input = format!("{}{}{}", oa("\u{633}\u{644}\u{627}\u{645} "), oa("\u{62f}\u{646}\u{6cc}\u{627}"), oa_finish())
            + &oa_usage() + sse_done();
        let mut frames = Vec::new();
        let outcome = pump_stream(
            DribbleReader { inner: Cursor::new(input.into_bytes()), step: 3 },
            cfg(StreamDialect::OpenAi, StreamDialect::Anthropic),
            &CancelToken::new(),
            &mut |f: &str| { frames.push(f.to_string()); Ok(()) },
        );
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert_eq!(outcome.fault, None);
        assert_eq!(outcome.text, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}");
        assert_eq!((outcome.usage.prompt_tokens, outcome.usage.completion_tokens), (11, 7));
        let joined = frames.concat();
        assert!(joined.contains("event: message_start"), "{joined}");
        assert!(joined.contains("\"id\":\"chatcmpl-1\""), "client id: {joined}");
        assert!(joined.contains("\"input_tokens\":5"), "estimate: {joined}");
        assert!(joined.contains("event: message_stop"), "{joined}");
        assert_eq!(reassemble_anthropic_stream(&joined).unwrap().text, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}");

        // Anthropic upstream -> OpenAI client, same dribble, with a
        // sanitized tool name restored on the translated chunk.
        let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"usage\":{\"input_tokens\":9,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"mcp_server_tool\",\"input\":{}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":3}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let mut c = cfg(StreamDialect::Anthropic, StreamDialect::OpenAi);
        c.include_usage = true;
        c.name_restore.insert("mcp_server_tool".into(), "mcp:server.tool".into());
        let mut frames = Vec::new();
        let outcome = pump_stream(
            DribbleReader { inner: Cursor::new(input.as_bytes().to_vec()), step: 3 },
            c,
            &CancelToken::new(),
            &mut |f: &str| { frames.push(f.to_string()); Ok(()) },
        );
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert_eq!((outcome.usage.prompt_tokens, outcome.usage.completion_tokens), (9, 3));
        let joined = frames.concat();
        assert!(joined.contains("mcp:server.tool"), "restored name: {joined}");
        assert!(joined.contains("\"id\":\"chatcmpl-1\""), "client id: {joined}");
        assert!(joined.contains("\"prompt_tokens\":9"), "usage chunk: {joined}");
        assert!(joined.ends_with("data: [DONE]\n\n"));
    }

    #[test]
    fn pump_cross_first_frame_arrives_while_upstream_blocked() {
        // Incrementality: the first translated content frame must
        // reach the sink while the upstream is still blocked before
        // its second chunk — not after the whole stream lands.
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_tx = Arc::new(Mutex::new(Some(release_tx)));
        let hook_tx = release_tx.clone();
        let rest = format!("{}{}", oa_finish(), oa_usage()) + sse_done();
        struct TwoPhaseReader {
            first: Option<Vec<u8>>,
            rest: Option<Vec<u8>>,
            release: mpsc::Receiver<()>,
        }
        impl Read for TwoPhaseReader {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if let Some(data) = self.first.take() {
                    out[..data.len()].copy_from_slice(&data);
                    return Ok(data.len());
                }
                if self.rest.is_some() {
                    let _ = self.release.recv();
                    let data = self.rest.take().unwrap();
                    out[..data.len()].copy_from_slice(&data);
                    return Ok(data.len());
                }
                Ok(0)
            }
        }
        let reader = TwoPhaseReader {
            first: Some(oa("early ").into_bytes()),
            rest: Some(rest.into_bytes()),
            release: release_rx,
        };
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::Anthropic);
        c.cancel_hook = Some(Arc::new(move || {
            if let Some(tx) = hook_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
        }));
        let (frame_tx, frame_rx) = mpsc::channel::<String>();
        let pump_thread = std::thread::spawn(move || {
            pump_stream(reader, c, &CancelToken::new(), &mut |f: &str| {
                let _ = frame_tx.send(f.to_string());
                Ok(())
            })
        });
        // Content delta arrives before we release the upstream.
        let mut seen = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !seen.contains("early ") {
            let frame = frame_rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .expect("first translated frame while upstream blocked");
            seen.push_str(&frame);
        }
        assert!(seen.contains("content_block_delta"), "{seen}");
        if let Some(tx) = release_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let outcome = pump_thread.join().unwrap();
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        assert_eq!(outcome.text, "early ");
    }

    fn temp_monitor(tag: &str) -> (BugMonitor, std::path::PathBuf) {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "unified-stream-guard-{}-{}-{}.jsonl",
            std::process::id(),
            tag,
            SEQ.fetch_add(1, Ordering::SeqCst),
        ));
        let _ = std::fs::remove_file(&path);
        (BugMonitor::with_path(path.clone()), path)
    }

    fn monitor_events(path: &std::path::Path) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    fn kinds(events: &[Value]) -> Vec<&str> {
        events.iter().filter_map(|e| e["kind"].as_str()).collect()
    }

    #[test]
    fn pump_monitor_guard_lifecycle_completed_no_text_leak() {
        let (monitor, path) = temp_monitor("completed");
        let mut input = String::new();
        for i in 0..20 {
            input.push_str(&oa(&format!("SECRET-TEXT-{i} ")));
        }
        input.push_str(&oa_finish());
        input.push_str(&oa_usage());
        input.push_str(sse_done());
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::Anthropic);
        c.monitor = Some(monitor);
        c.monitor_site = Some("up-a".into());
        let (outcome, _frames) = run(&input, c);
        assert_eq!(outcome.terminal, StreamTerminal::Completed);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("SECRET-TEXT"), "chunk text leaked: {raw}");
        let events = monitor_events(&path);
        let ks = kinds(&events);
        assert_eq!(ks.iter().filter(|k| **k == "stream-open").count(), 1, "{ks:?}");
        assert_eq!(ks.iter().filter(|k| **k == "stream-first-chunk").count(), 1, "{ks:?}");
        assert!(ks.contains(&"stream-chunk"), "throttled progress: {ks:?}");
        assert_eq!(ks.iter().filter(|k| **k == "stream-end").count(), 1, "{ks:?}");
        assert_eq!(ks.first(), Some(&"stream-open"));
        assert_eq!(ks.last(), Some(&"stream-end"));
        // One correlation for the whole lifecycle, site = provider.
        let corr = events[0]["correlation_id"].as_str().unwrap();
        assert!(events.iter().all(|e| e["correlation_id"].as_str() == Some(corr)));
        assert!(events.iter().all(|e| e["site"].as_str() == Some("up-a")));
        let end = events.last().unwrap();
        assert_eq!(end["phase"], "finish");
        assert_eq!(end["outcome"], "ok");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn pump_monitor_guard_fault_mapping() {
        // Client disconnect mid-stream.
        let (monitor, path) = temp_monitor("disconnect");
        let input = format!("{}{}{}", oa("one "), oa("two "), oa("three "));
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::Anthropic);
        c.monitor = Some(monitor);
        let mut frames = 0usize;
        let outcome = pump_stream(
            Cursor::new(input.into_bytes()),
            c,
            &CancelToken::new(),
            &mut |_f: &str| {
                frames += 1;
                if frames >= 2 {
                    Err(io::Error::new(io::ErrorKind::BrokenPipe, "client gone"))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(outcome.terminal, StreamTerminal::ClientDisconnected);
        assert_eq!(outcome.fault, Some(StreamFaultKind::ClientDisconnect));
        let events = monitor_events(&path);
        let ends: Vec<&Value> =
            events.iter().filter(|e| e["kind"] == "stream-end").collect();
        assert_eq!(ends.len(), 1, "exactly one terminal: {events:?}");
        assert_eq!(ends[0]["cause"]["code"], "STREAM_CLIENT_DISCONNECT");
        let _ = std::fs::remove_file(&path);

        // Upstream mid-stream error event (cross-dialect).
        let (monitor, path) = temp_monitor("upstream");
        let input = format!(
            "{}{}",
            oa("partial"),
            sse_event(None, &json!({"error":{"message":"boom","type":"api_error"}}))
        );
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::Anthropic);
        c.monitor = Some(monitor);
        let (outcome, _frames) = run(&input, c);
        assert_eq!(outcome.fault, Some(StreamFaultKind::UpstreamMidStream));
        let events = monitor_events(&path);
        let ends: Vec<&Value> =
            events.iter().filter(|e| e["kind"] == "stream-end").collect();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0]["cause"]["code"], "STREAM_UPSTREAM_MID_STREAM_ERROR");
        let _ = std::fs::remove_file(&path);

        // Malformed chunk shape = translation drift, not upstream.
        let (monitor, path) = temp_monitor("drift");
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::Anthropic);
        c.monitor = Some(monitor);
        let (outcome, frames) = run("data: {oops\n\n", c);
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
        assert_eq!(outcome.fault, Some(StreamFaultKind::TranslationDrift));
        assert!(frames.concat().contains("event: error"));
        let events = monitor_events(&path);
        let ends: Vec<&Value> =
            events.iter().filter(|e| e["kind"] == "stream-end").collect();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0]["cause"]["code"], "STREAM_TRANSLATION_DRIFT");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn pump_monitor_guard_stall_observation_and_timeout_faults() {
        // Upstream goes silent past the threshold, then EOFs
        // truncated: a stream-stall observation, then exactly one
        // upstream terminal.
        struct SlowReader {
            first: Option<Vec<u8>>,
        }
        impl Read for SlowReader {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if let Some(data) = self.first.take() {
                    out[..data.len()].copy_from_slice(&data);
                    return Ok(data.len());
                }
                std::thread::sleep(Duration::from_millis(300));
                Ok(0)
            }
        }
        let (monitor, path) = temp_monitor("stall");
        let mut c = cfg(StreamDialect::OpenAi, StreamDialect::OpenAi);
        c.monitor = Some(monitor);
        c.stall_threshold = Duration::from_millis(50);
        let mut frames = Vec::new();
        let outcome = pump_stream(
            SlowReader { first: Some(oa("slow ").into_bytes()) },
            c,
            &CancelToken::new(),
            &mut |f: &str| { frames.push(f.to_string()); Ok(()) },
        );
        assert_eq!(outcome.terminal, StreamTerminal::UpstreamError);
        let events = monitor_events(&path);
        let ks = kinds(&events);
        assert!(ks.contains(&"stream-stall"), "stall observed: {ks:?}");
        assert_eq!(ks.iter().filter(|k| **k == "stream-end").count(), 1, "{ks:?}");
        let _ = std::fs::remove_file(&path);

        // Transport idle timeout: after content = stream stall,
        // before any frame = first-chunk timeout.
        struct ErrReader {
            first: Option<Vec<u8>>,
        }
        impl Read for ErrReader {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if let Some(data) = self.first.take() {
                    out[..data.len()].copy_from_slice(&data);
                    return Ok(data.len());
                }
                Err(io::Error::new(io::ErrorKind::TimedOut, "read timed out"))
            }
        }
        for (tag, first, want_fault, want_code) in [
            ("stall-timeout", Some(oa("hi ").into_bytes()),
             StreamFaultKind::StreamStall, "STREAM_STALL_TIMEOUT"),
            ("first-chunk-timeout", None,
             StreamFaultKind::FirstChunkTimeout, "STREAM_FIRST_CHUNK_TIMEOUT"),
        ] {
            let (monitor, path) = temp_monitor(tag);
            let mut c = cfg(StreamDialect::OpenAi, StreamDialect::OpenAi);
            c.monitor = Some(monitor);
            let mut frames = Vec::new();
            let outcome = pump_stream(
                ErrReader { first },
                c,
                &CancelToken::new(),
                &mut |f: &str| { frames.push(f.to_string()); Ok(()) },
            );
            assert_eq!(outcome.terminal, StreamTerminal::UpstreamError, "{tag}");
            assert_eq!(outcome.fault, Some(want_fault), "{tag}");
            let events = monitor_events(&path);
            let ends: Vec<&Value> =
                events.iter().filter(|e| e["kind"] == "stream-end").collect();
            assert_eq!(ends.len(), 1, "{tag}");
            assert_eq!(ends[0]["cause"]["code"], want_code, "{tag}");
            let _ = std::fs::remove_file(&path);
        }
    }

    fn spawn_raw_server(response: Vec<u8>, byte_by_byte: bool) -> u16 {
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                if byte_by_byte {
                    for b in response.chunks(1) {
                        if sock.write_all(b).is_err() {
                            break;
                        }
                    }
                } else {
                    let _ = sock.write_all(&response);
                }
            }
        });
        port
    }

    #[test]
    fn open_upstream_stream_chunked_length_and_eof() {
        let sse = format!("{}{}", oa("hi"), sse_done());
        // Chunked with extension + trailer, dribbled byte by byte:
        // head/body/chunk boundaries must not matter.
        let half = sse.len() / 2;
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x};ext=1\r\n{}\r\n{:x}\r\n{}\r\n0\r\nX-Trailer: 1\r\n\r\n",
            half, &sse[..half], sse.len() - half, &sse[half..]
        );
        let port = spawn_raw_server(raw.into_bytes(), true);
        let mut head = open_upstream_stream(
            "POST", &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            &[], Some("{}"), Duration::from_secs(5), None,
        ).unwrap();
        assert_eq!(head.status, 200);
        assert!(head.is_sse());
        let mut body = String::new();
        head.body.read_to_string(&mut body).unwrap();
        assert_eq!(body, sse);

        // Content-Length framing.
        let raw = format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 3\r\nContent-Length: {}\r\n\r\n{{\"error\":{{}}}}",
            12
        );
        let port = spawn_raw_server(raw.into_bytes(), false);
        let mut head = open_upstream_stream(
            "POST", &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            &[], Some("{}"), Duration::from_secs(5), None,
        ).unwrap();
        assert_eq!(head.status, 429);
        assert_eq!(head.retry_after_ms(), Some(3000));
        let mut body = String::new();
        head.body.read_to_string(&mut body).unwrap();
        assert_eq!(body, "{\"error\":{}}");

        // EOF framing (no length, no chunking).
        let raw = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n{sse}");
        let port = spawn_raw_server(raw.into_bytes(), false);
        let mut head = open_upstream_stream(
            "POST", &format!("http://127.0.0.1:{port}/v1/messages"),
            &[], Some("{}"), Duration::from_secs(5), None,
        ).unwrap();
        let mut body = String::new();
        head.body.read_to_string(&mut body).unwrap();
        assert_eq!(body, sse);
    }

    #[test]
    fn open_upstream_stream_https_verified_with_local_ca() {
        use std::net::TcpListener;
        let hosts = vec!["localhost".to_string(), "127.0.0.1".to_string()];
        let bundle = crate::tls::generate_ca_and_leaf(&hosts).unwrap();
        let config =
            crate::tls::server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let sse = format!("{}{}", oa("secure hi"), sse_done());
        let sse_server = sse.clone();
        std::thread::spawn(move || {
            if let Ok((sock, _)) = listener.accept() {
                if let Ok(mut stream) = crate::tls::accept_tls(sock, config) {
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse_server}",
                        sse_server.len()).as_bytes());
                    let _ = stream.flush();
                    stream.conn.send_close_notify();
                    let _ = stream.conn.complete_io(&mut stream.sock);
                }
            }
        });
        let mut head = open_upstream_stream(
            "POST", &format!("https://127.0.0.1:{port}/v1/chat/completions"),
            &[], Some("{}"), Duration::from_secs(5), Some(&bundle.ca_cert_pem),
        ).unwrap();
        assert_eq!(head.status, 200);
        assert!(head.is_sse());
        let mut body = String::new();
        head.body.read_to_string(&mut body).unwrap();
        assert_eq!(body, sse);
    }

    #[test]
    fn cancel_token_shuts_down_socket() {
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 64];
            // Blocks until the client shuts the socket down.
            sock.read(&mut buf).unwrap_or(0)
        });
        let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let token = CancelToken::new();
        token.attach_socket(&sock);
        assert!(!token.is_cancelled());
        token.cancel();
        token.cancel(); // idempotent
        assert!(token.is_cancelled());
        assert_eq!(server.join().unwrap(), 0);
    }
}
