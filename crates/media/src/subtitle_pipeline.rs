//! Native `subtitle-pipeline` tool (wave 8, research
//! `docs/research/media-patterns.md` ranked #5): subtitle translation
//! + dubbing, fa/ps first.
//!
//! Modes:
//! - `probe` — what is actually available locally (ffmpeg, Argos,
//!   Piper, espeak-ng, gateway endpoint config) with licence notes.
//! - `reflow` — cue engineering only: wrap to <=2 lines x 42 chars,
//!   split over-long cues, enforce min/max duration, min gap and a
//!   max-CPS (chars/second) reading speed by extending into the
//!   following gap where possible. Text is never rewritten; what
//!   cannot be fixed without inventing time is reported as a warning.
//! - `translate` — cue text through (a) a gateway-compatible
//!   OpenAI-style `/v1/chat/completions` endpoint (the unified
//!   gateway itself or any compatible provider; endpoint/model/key
//!   come from args or env, never bundled; environment secrets are
//!   only sent to an environment-configured endpoint, caller http
//!   must be loopback and caller https public, metadata/link-local
//!   are always refused, and request/response/timeout are bounded),
//!   or (b) a user-installed
//!   Argos Translate CLI (MIT; OPUS-MT packages CC-BY-4.0/Apache-2.0
//!   per pair — check the pair). If neither is present the refusal is
//!   a clear `missing_tool` with install guidance; nothing is
//!   downloaded or bundled. NLLB-200 (CC-BY-NC, non-commercial) is
//!   refused as a default and only runs as a labelled opt-in.
//! - `dub` — per-cue TTS audio (pre-generated `tts_audio_dir`, an
//!   explicit external `tts_command`, Piper, or espeak-ng — all
//!   user-installed, orchestrated as subprocesses, never linked or
//!   bundled) fitted to each cue window with `atempo`, placed with
//!   `adelay`, mixed over the original with sidechain ducking, and
//!   finished with two-pass `loudnorm` that is re-measured before
//!   `verified:true` is claimed. Kokoro in Ali Studio core is
//!   plan-only (no weights, no fa) and is reported as such, never
//!   faked. `translate:true` chains translate -> reflow -> dub.
//!
//! Licence boundary: no non-commercial model is a default anywhere
//! in this pipeline (NLLB/XTTS excluded), Piper voices carry their
//! own training-data licences (the caller supplies the voice and
//! owns that check), espeak-ng/Piper binaries are GPL and are only
//! ever invoked as external processes.

use crate::caption::{collect_cues, generate_ass, is_rtl_text, AssStyle, Cue};
use crate::native::{
    arg_bool, arg_f64, arg_str, audio_codec_for, err, find_on_path, prepare_output, probe,
    req_input, round3, run_ffmpeg, run_timeout, stderr_tail, NResult,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

// ---------------------------------------------------------------------
// Cue reflow / CPS engine (pure, unit-tested).
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct ReflowConfig {
    pub max_chars: usize, // per line
    pub max_lines: usize,
    pub max_cps: f64,     // reading speed ceiling
    pub min_dur: f64,
    pub max_dur: f64,
    pub min_gap: f64, // silence between cues
}

impl ReflowConfig {
    fn from_args(args: &Value, target_lang: Option<&str>) -> Result<Self, Value> {
        // fa/ps/ar/ur reading speed: 17 CPS is the common adult
        // ceiling for RTL scripts vs 20 for Latin; both overridable.
        let rtl_lang = matches!(
            target_lang.unwrap_or(""),
            "fa" | "ps" | "ar" | "ur" | "per" | "pus" | "ara" | "urd"
        );
        let cfg = ReflowConfig {
            max_chars: arg_f64(args, &["max_chars", "max_line_chars"]).unwrap_or(42.0) as usize,
            max_lines: arg_f64(args, &["max_lines"]).unwrap_or(2.0) as usize,
            max_cps: arg_f64(args, &["max_cps", "cps"]).unwrap_or(if rtl_lang { 17.0 } else { 20.0 }),
            min_dur: arg_f64(args, &["min_dur", "min_duration"]).unwrap_or(0.8),
            max_dur: arg_f64(args, &["max_dur", "max_duration"]).unwrap_or(7.0),
            min_gap: arg_f64(args, &["min_gap", "gap"]).unwrap_or(0.08),
        };
        if !(10..=80).contains(&cfg.max_chars)
            || !(1..=4).contains(&cfg.max_lines)
            || !(5.0..=40.0).contains(&cfg.max_cps)
            || !(0.2..=3.0).contains(&cfg.min_dur)
            || !(2.0..=15.0).contains(&cfg.max_dur)
            || !(0.0..=1.0).contains(&cfg.min_gap)
        {
            return Err(err(
                "input",
                "reflow config out of range (max_chars 10..80, max_lines 1..4, max_cps 5..40, min_dur 0.2..3, max_dur 2..15, min_gap 0..1)",
            ));
        }
        Ok(cfg)
    }
}

/// Visible character count: ASS override blocks `{...}` and simple
/// `<...>` tags do not count toward reading speed or line length.
pub fn visible_chars(text: &str) -> usize {
    let mut n = 0;
    let mut depth = 0i32;
    for c in text.chars() {
        match c {
            '{' | '<' => depth += 1,
            '}' | '>' => depth = (depth - 1).max(0),
            '\n' | '\r' => {}
            _ if depth == 0 => n += 1,
            _ => {}
        }
    }
    n
}

pub fn cue_cps(cue: &Cue) -> f64 {
    visible_chars(&cue.text) as f64 / (cue.end - cue.start).max(0.01)
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Balanced wrap into at most `max_lines` lines of at most
/// `max_chars` visible chars. `None` when the text cannot fit
/// (caller splits the cue or reports it — words are never dropped).
pub fn wrap_lines(text: &str, max_chars: usize, max_lines: usize) -> Option<String> {
    let flat = flat(text);
    if visible_chars(&flat) <= max_chars {
        return Some(flat);
    }
    if max_lines < 2 {
        return None;
    }
    let words: Vec<&str> = flat.split(' ').collect();
    if words.len() < 2 {
        return None; // one unbreakable word longer than a line
    }
    // Choose split points minimising the longest line (DP over words).
    let wlen: Vec<usize> = words.iter().map(|w| visible_chars(w)).collect();
    let prefix: Vec<usize> = std::iter::once(0)
        .chain(wlen.iter().scan(0usize, |acc, l| {
            *acc += l + 1;
            Some(*acc)
        }))
        .collect();
    let line_len = |i: usize, j: usize| prefix[j] - prefix[i] - 1; // words i..j
    // dp[l][j] = best (min possible longest line) covering words[..j] in l lines
    let n = words.len();
    let mut dp = vec![vec![usize::MAX; n + 1]; max_lines + 1];
    let mut parent = vec![vec![0usize; n + 1]; max_lines + 1];
    dp[0][0] = 0;
    for l in 1..=max_lines {
        for j in 1..=n {
            for i in (l - 1)..j {
                if dp[l - 1][i] == usize::MAX {
                    continue;
                }
                let cand = dp[l - 1][i].max(line_len(i, j));
                if cand < dp[l][j] {
                    dp[l][j] = cand;
                    parent[l][j] = i;
                }
            }
        }
    }
    let mut best_lines = None;
    for l in 1..=max_lines {
        if dp[l][n] <= max_chars {
            best_lines = Some(l);
            break;
        }
    }
    let mut l = best_lines?;
    let mut cuts = Vec::new();
    let mut j = n;
    while l > 0 {
        let i = parent[l][j];
        cuts.push((i, j));
        j = i;
        l -= 1;
    }
    cuts.reverse();
    Some(
        cuts.iter()
            .map(|(i, j)| words[*i..*j].join(" "))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Split cue text into balanced chunks that each fit the line
/// capacity, at word boundaries. A single over-long word stays whole.
fn split_text(text: &str, capacity: usize) -> Vec<String> {
    let flat = flat(text);
    if visible_chars(&flat) <= capacity {
        return vec![flat];
    }
    let words: Vec<&str> = flat.split(' ').collect();
    let total = visible_chars(&flat);
    let chunks = total.div_ceil(capacity).max(2);
    let target = total.div_ceil(chunks);
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (i, w) in words.iter().enumerate() {
        let cand_len = if cur.is_empty() {
            visible_chars(w)
        } else {
            visible_chars(&cur) + 1 + visible_chars(w)
        };
        let remaining_words = words.len() - i;
        let chunks_left = chunks - out.len();
        if !cur.is_empty()
            && cand_len > target
            && cand_len > capacity.min(target + visible_chars(w))
            && remaining_words >= chunks_left
        {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(w);
        if visible_chars(&cur) >= capacity && i + 1 < words.len() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[derive(Debug, Clone)]
pub struct ReflowReport {
    pub cues_in: usize,
    pub cues_out: usize,
    pub split: usize,
    pub extended: usize,
    pub overlap_trimmed: usize,
    pub warnings: Vec<String>,
    pub max_cps_before: f64,
    pub max_cps_after: f64,
}

/// The reflow engine. Order: sort -> trim overlaps -> split cues
/// that exceed line capacity or max duration (time allocated
/// proportionally to visible chars) -> extend ends into the
/// following gap to satisfy min duration / max CPS -> wrap lines.
/// Anything still violating a rule is a warning, never hidden.
pub fn reflow_cues(input: &[Cue], cfg: &ReflowConfig) -> (Vec<Cue>, ReflowReport) {
    let mut warnings = Vec::new();
    let mut cues: Vec<Cue> = input.to_vec();
    cues.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    let max_cps_before = cues.iter().map(cue_cps).fold(0.0f64, f64::max);

    let mut overlap_trimmed = 0;
    for i in 0..cues.len().saturating_sub(1) {
        let limit = cues[i + 1].start - cfg.min_gap;
        if cues[i].end > limit {
            if limit > cues[i].start + 0.1 {
                cues[i].end = limit;
                overlap_trimmed += 1;
            } else {
                warnings.push(format!(
                    "cue {} overlaps cue {} and cannot be trimmed without destroying it",
                    i + 1,
                    i + 2
                ));
            }
        }
    }

    let capacity = cfg.max_chars * cfg.max_lines;
    let mut split = 0;
    let mut stage: Vec<Cue> = Vec::new();
    for cue in &cues {
        let dur = cue.end - cue.start;
        let chars = visible_chars(&cue.text);
        if chars <= capacity && dur <= cfg.max_dur {
            stage.push(cue.clone());
            continue;
        }
        let chunks = split_text(&cue.text, capacity);
        if chunks.len() < 2 {
            stage.push(cue.clone());
            continue;
        }
        // Only split when each piece can still meet min duration;
        // otherwise keep whole and warn (splitting into flashes is worse).
        if dur / chunks.len() as f64 >= cfg.min_dur {
            split += 1;
            let total: usize = chunks.iter().map(|c| visible_chars(c)).sum::<usize>().max(1);
            let mut t = cue.start;
            for (i, chunk) in chunks.iter().enumerate() {
                let share = dur * visible_chars(chunk) as f64 / total as f64;
                let end = if i + 1 == chunks.len() {
                    cue.end
                } else {
                    (t + share).min(cue.end - cfg.min_gap)
                };
                stage.push(Cue { start: t, end, text: chunk.clone() });
                t = end + cfg.min_gap;
            }
        } else {
            warnings.push(format!(
                "cue at {:.2}s needs splitting ({} chars / {:.1}s) but pieces would be under min duration {:.1}s; kept whole",
                cue.start, chars, dur, cfg.min_dur
            ));
            stage.push(cue.clone());
        }
    }

    let mut extended = 0;
    for i in 0..stage.len() {
        let chars = visible_chars(&stage[i].text) as f64;
        let needed = cfg.min_dur.max(chars / cfg.max_cps);
        let dur = stage[i].end - stage[i].start;
        if dur < needed {
            let ceiling = stage
                .get(i + 1)
                .map(|n| n.start - cfg.min_gap)
                .unwrap_or(f64::INFINITY);
            let new_end = (stage[i].start + needed).min(ceiling);
            if new_end > stage[i].end + 0.001 {
                stage[i].end = new_end;
                extended += 1;
            }
        }
    }

    for (i, cue) in stage.iter_mut().enumerate() {
        match wrap_lines(&cue.text, cfg.max_chars, cfg.max_lines) {
            Some(wrapped) => cue.text = wrapped,
            None => {
                cue.text = flat(&cue.text);
                warnings.push(format!(
                    "cue {} does not fit {} lines x {} chars ({} visible chars); kept unwrapped",
                    i + 1,
                    cfg.max_lines,
                    cfg.max_chars,
                    visible_chars(&cue.text)
                ));
            }
        }
        let cps = cue_cps(cue);
        if cps > cfg.max_cps {
            warnings.push(format!(
                "cue {} reading speed {:.1} CPS exceeds {:.0} and no following gap could absorb it",
                i + 1,
                cps,
                cfg.max_cps
            ));
        }
        if cue.end - cue.start < cfg.min_dur {
            warnings.push(format!(
                "cue {} duration {:.2}s under min {:.1}s",
                i + 1,
                cue.end - cue.start,
                cfg.min_dur
            ));
        }
    }

    let max_cps_after = stage.iter().map(cue_cps).fold(0.0f64, f64::max);
    let report = ReflowReport {
        cues_in: input.len(),
        cues_out: stage.len(),
        split,
        extended,
        overlap_trimmed,
        warnings,
        max_cps_before,
        max_cps_after,
    };
    (stage, report)
}

fn srt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

pub fn render_srt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for (i, c) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            srt_time(c.start),
            srt_time(c.end),
            c.text.trim()
        ));
    }
    out
}

fn cues_json(cues: &[Cue]) -> Value {
    Value::Array(
        cues.iter()
            .enumerate()
            .map(|(i, c)| {
                json!({
                    "index": i + 1,
                    "start": round3(c.start), "end": round3(c.end),
                    "duration": round3(c.end - c.start),
                    "text": c.text,
                    "lines": c.text.lines().count(),
                    "max_line_chars": c.text.lines().map(visible_chars).max().unwrap_or(0),
                    "cps": round3(cue_cps(c)),
                    "rtl": is_rtl_text(&c.text),
                })
            })
            .collect(),
    )
}

fn report_json(r: &ReflowReport, cfg: &ReflowConfig) -> Value {
    json!({
        "cues_in": r.cues_in, "cues_out": r.cues_out,
        "split": r.split, "extended_into_gap": r.extended,
        "overlap_trimmed": r.overlap_trimmed,
        "max_cps_before": round3(r.max_cps_before),
        "max_cps_after": round3(r.max_cps_after),
        "config": {"max_chars": cfg.max_chars, "max_lines": cfg.max_lines,
                   "max_cps": cfg.max_cps, "min_dur": cfg.min_dur,
                   "max_dur": cfg.max_dur, "min_gap": cfg.min_gap},
        "warnings": r.warnings,
    })
}

// ---------------------------------------------------------------------
// Translation providers.
// ---------------------------------------------------------------------

fn lang_name(code: &str) -> String {
    match code {
        "fa" | "per" => "Persian (Dari, as spoken in Afghanistan)".into(),
        "ps" | "pus" => "Pashto".into(),
        "en" => "English".into(),
        "ar" => "Arabic".into(),
        "ur" => "Urdu".into(),
        other => other.to_string(),
    }
}

struct GatewayConfig {
    endpoint: String,
    /// True only when the endpoint came from the operator's
    /// environment, not from tool args. Environment secrets are
    /// only ever sent to an environment-configured endpoint: a
    /// caller who can name both the destination and an env var
    /// holds an exfiltration primitive (wave 21 P1-1).
    endpoint_from_env: bool,
    model: String,
    api_key: Option<String>,
}

/// Bounds for one translation call. A subtitle file for a feature
/// film is ~1-2k cues; anything beyond this is refused up front
/// instead of building an unbounded request/response in memory.
const MAX_TRANSLATE_CUES: usize = 2_000;
const MAX_TRANSLATE_TEXT_BYTES: usize = 512 * 1024;
const MAX_TRANSLATE_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_TRANSLATE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TRANSLATE_TIMEOUT_S: u64 = 600;
/// The only env vars `api_key_env` may name. Naming an arbitrary
/// variable (a bot token, a cloud secret) and having it sent as a
/// Bearer credential is exactly the exfiltration being closed.
const ALLOWED_API_KEY_ENVS: &[&str] = &["UNIFIED_TRANSLATE_API_KEY", "UNIFIED_GATEWAY_API_KEY"];

fn validate_model(model: &str) -> Result<(), Value> {
    if model.is_empty()
        || model.len() > 200
        || model.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(err("input", "translation model name is empty, over-long, or contains whitespace/control characters"));
    }
    Ok(())
}

fn validate_api_key(key: &str) -> Result<(), Value> {
    // A key is interpolated into an HTTP header / curl config;
    // CR/LF or other controls would be request smuggling.
    if key.is_empty() || key.len() > 8192 || key.chars().any(|c| c.is_control()) {
        return Err(err("input", "translation api key is empty, over-long, or contains control characters"));
    }
    Ok(())
}

fn gateway_config(args: &Value) -> Result<Option<GatewayConfig>, Value> {
    let arg_endpoint = arg_str(args, &["endpoint", "gateway_url", "base_url", "translate_endpoint"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let (endpoint, endpoint_from_env) = match arg_endpoint {
        Some(e) => (e, false),
        None => match std::env::var("UNIFIED_TRANSLATE_ENDPOINT")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("UNIFIED_GATEWAY_URL").ok().filter(|s| !s.trim().is_empty()))
        {
            Some(e) => (e.trim().to_string(), true),
            None => {
                if arg_str(args, &["api_key_env"]).is_some() {
                    return Err(err(
                        "input",
                        "api_key_env needs an operator-configured endpoint \
                         (UNIFIED_TRANSLATE_ENDPOINT / UNIFIED_GATEWAY_URL); \
                         environment secrets are never sent to a caller-supplied endpoint",
                    ));
                }
                return Ok(None);
            }
        },
    };
    // Shape-check now so a malformed/hostile endpoint fails as a
    // config error, not halfway through a translation.
    parse_endpoint(&endpoint)?;
    let model = arg_str(args, &["model", "translate_model"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("UNIFIED_TRANSLATE_MODEL").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "auto".to_string());
    validate_model(&model)?;
    // Secret binding: an env-sourced key (named via api_key_env or
    // the UNIFIED_TRANSLATE_API_KEY fallback) may only go to an
    // env-configured endpoint. With a caller-supplied endpoint the
    // only key sent is a literal api_key the caller already knows.
    let api_key = if let Some(name) = arg_str(args, &["api_key_env"]) {
        if !endpoint_from_env {
            return Err(err(
                "input",
                "api_key_env refused with a caller-supplied endpoint: environment \
                 secrets are only sent to the operator-configured endpoint \
                 (UNIFIED_TRANSLATE_ENDPOINT / UNIFIED_GATEWAY_URL); pass a literal \
                 api_key for a caller-chosen endpoint",
            ));
        }
        if !ALLOWED_API_KEY_ENVS.contains(&name) {
            return Err(err(
                "input",
                format!(
                    "api_key_env must name one of {}; arbitrary environment variables \
                     are never sent as credentials",
                    ALLOWED_API_KEY_ENVS.join(" / ")
                ),
            ));
        }
        Some(std::env::var(name).ok().filter(|s| !s.trim().is_empty()).ok_or_else(|| {
            err("input", format!("api_key_env names {name}, but it is not set"))
        })?)
    } else if let Some(key) = arg_str(args, &["api_key"]) {
        Some(key.trim().to_string())
    } else if endpoint_from_env {
        std::env::var("UNIFIED_TRANSLATE_API_KEY").ok().filter(|s| !s.trim().is_empty())
    } else {
        None
    };
    if let Some(key) = &api_key {
        validate_api_key(key)?;
    }
    Ok(Some(GatewayConfig { endpoint, endpoint_from_env, model, api_key }))
}

fn chat_completions_url(endpoint: &str) -> String {
    let e = endpoint.trim().trim_end_matches('/');
    if e.ends_with("/chat/completions") {
        e.to_string()
    } else if e.ends_with("/v1") {
        format!("{e}/chat/completions")
    } else {
        format!("{e}/v1/chat/completions")
    }
}

/// Provider label without echoing the endpoint path (which an
/// operator could have tokenised): scheme + authority only.
fn gateway_label(cfg: &GatewayConfig) -> String {
    match parse_endpoint(&cfg.endpoint) {
        Ok(p) => format!(
            "gateway:{}://{} model:{}",
            if p.https { "https" } else { "http" },
            p.authority,
            cfg.model
        ),
        Err(_) => format!("gateway model:{}", cfg.model),
    }
}

// ---------------------------------------------------------------------
// Endpoint parsing + SSRF policy.
// ---------------------------------------------------------------------

struct ParsedEndpoint {
    https: bool,
    host: String,
    port: u16,
    authority: String,
    path: String,
}

/// Strict endpoint shape: http(s) only, no userinfo, no query or
/// fragment, no whitespace/control/backslash (request-line and
/// header injection), canonical IP spellings only (resolvers honour
/// `0x7f000001` / `2130706433` / `0177.0.0.1` as loopback).
/// Error strings never echo the URL (it may carry a token).
fn parse_endpoint(url: &str) -> Result<ParsedEndpoint, Value> {
    let bad = |why: &str| err("input", format!("invalid translation endpoint: {why}"));
    if url.is_empty() || url.len() > 2048 {
        return Err(bad("empty or over-long"));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return Err(bad("whitespace, control or backslash characters"));
    }
    if url.contains('?') || url.contains('#') {
        return Err(bad("query/fragment are not allowed in an endpoint"));
    }
    let lower_prefix = url.get(..8).unwrap_or("").to_ascii_lowercase();
    let (https, rest) = if lower_prefix.starts_with("https://") {
        (true, &url[8..])
    } else if lower_prefix.starts_with("http://") {
        (false, &url[7..])
    } else {
        return Err(bad("scheme must be http:// or https://"));
    };
    let (authority_raw, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority_raw.is_empty() || authority_raw.contains('@') || authority_raw.contains('%') {
        return Err(bad("missing host, or userinfo/zone-id present"));
    }
    if !path.bytes().all(|b| (0x21..=0x7e).contains(&b) && !matches!(b, b'"' | b'<' | b'>' | b'^' | b'`' | b'{' | b'|' | b'}')) {
        return Err(bad("path contains characters that cannot go in a request line"));
    }
    let default_port: u16 = if https { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority_raw.strip_prefix('[') {
        let close = bracketed.find(']').ok_or_else(|| bad("unterminated IPv6 host"))?;
        let host = &bracketed[..close];
        let ip: std::net::Ipv6Addr = host.parse().map_err(|_| bad("bracketed host is not an IPv6 address"))?;
        let port = match &bracketed[close + 1..] {
            "" => default_port,
            p => parse_port(p.strip_prefix(':').ok_or_else(|| bad("junk after IPv6 host"))?)?,
        };
        (ip.to_string(), port)
    } else {
        let (host, port) = match authority_raw.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h, parse_port(p)?),
            Some(_) => return Err(bad("IPv6 hosts must be bracketed")),
            None => (authority_raw, default_port),
        };
        (validate_host(host)?, port)
    };
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else if port == default_port {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    Ok(ParsedEndpoint { https, host, port, authority, path: path.to_string() })
}

fn parse_port(raw: &str) -> Result<u16, Value> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(err("input", "invalid translation endpoint: port is not a number"));
    }
    match raw.parse::<u16>() {
        Ok(0) | Err(_) => Err(err("input", "invalid translation endpoint: port out of range")),
        Ok(p) => Ok(p),
    }
}

fn validate_host(raw: &str) -> Result<String, Value> {
    let bad = |why: &str| err("input", format!("invalid translation endpoint host: {why}"));
    let host = raw.strip_suffix('.').unwrap_or(raw).to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return Err(bad("empty, over-long, or non-ASCII (use punycode)"));
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        if host != ip.to_string() {
            return Err(bad("non-canonical IPv4 spelling"));
        }
        return Ok(host);
    }
    // Anything that even looks like a numeric address but is not a
    // canonical dotted quad is a resolver-spelling bypass attempt.
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || host.starts_with("0x")
        || (host.split('.').all(|label| !label.is_empty() && label.bytes().all(|b| b.is_ascii_digit()))
            && host.split('.').any(|label| label.len() > 1 && label.starts_with('0')))
    {
        return Err(bad("non-canonical numeric address spelling"));
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(bad("malformed DNS label"));
        }
    }
    Ok(host)
}

/// Addresses that are never a translation endpoint, whoever
/// configured them: cloud metadata / link-local, unspecified (the
/// OS routes it to localhost), multicast, broadcast.
fn ip_blocked_always(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
                || v4.octets() == [100, 100, 100, 200] // Alibaba metadata
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_blocked_always(IpAddr::V4(v4));
            }
            v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // fe80::/10
                || v6.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x254] // AWS IMDS v6
        }
    }
}

fn ip_is_global(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
                || (o[0] == 192 && o[1] == 0 && o[2] == 2) // TEST-NET-1
                || (o[0] == 198 && o[1] == 51 && o[2] == 100) // TEST-NET-2
                || (o[0] == 203 && o[1] == 0 && o[2] == 113) // TEST-NET-3
                || (o[0] == 198 && (18..=19).contains(&o[1])) // benchmarking
                || o[0] >= 240) // reserved
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_global(IpAddr::V4(v4));
            }
            // Global unicast 2000::/3, minus documentation 2001:db8::/32.
            (v6.segments()[0] & 0xe000) == 0x2000
                && !(v6.segments()[0] == 0x2001 && v6.segments()[1] == 0x0db8)
        }
    }
}

fn ip_is_loopback_or_private(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_loopback_or_private(IpAddr::V4(v4));
            }
            v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00 // ULA
        }
    }
}

/// Resolve once and apply the SSRF policy to *every* answer (a
/// mixed public+private answer is a rebinding attempt); the caller
/// then dials / pins a validated address, never re-resolves.
/// Policy: caller-supplied http = loopback only (the local
/// gateway; cleartext keys never leave the machine), caller https
/// = public only; operator-env endpoints may also be LAN/private
/// (the operator configured them), metadata is always refused.
fn resolve_endpoint(
    parsed: &ParsedEndpoint,
    endpoint_from_env: bool,
    timeout: Duration,
) -> Result<Vec<std::net::SocketAddr>, Value> {
    use std::net::ToSocketAddrs;
    let mut addrs: Vec<std::net::SocketAddr> = if let Ok(ip) = parsed.host.parse::<std::net::IpAddr>() {
        vec![std::net::SocketAddr::new(ip, parsed.port)]
    } else {
        // getaddrinfo has no timeout of its own; run it on a
        // worker and bound the wait (the worker is abandoned on
        // timeout, it holds nothing but the hostname).
        let (tx, rx) = std::sync::mpsc::channel();
        let host = parsed.host.clone();
        let port = parsed.port;
        std::thread::spawn(move || {
            let resolved = (host.as_str(), port)
                .to_socket_addrs()
                .map(|it| it.collect::<Vec<_>>())
                .map_err(|e| e.to_string());
            let _ = tx.send(resolved);
        });
        match rx.recv_timeout(timeout) {
            Ok(Ok(addrs)) => addrs,
            Ok(Err(e)) => {
                return Err(err("missing_tool", format!(
                    "cannot resolve translation endpoint host {}: {e}", parsed.host)));
            }
            Err(_) => {
                return Err(err("timeout", format!(
                    "resolving translation endpoint host {} exceeded {}s",
                    parsed.host, timeout.as_secs())));
            }
        }
    };
    addrs.sort();
    addrs.dedup();
    if addrs.is_empty() {
        return Err(err("missing_tool", format!("translation endpoint host {} resolved to no addresses", parsed.host)));
    }
    for addr in &addrs {
        let ip = addr.ip();
        let allowed = !ip_blocked_always(ip)
            && match (parsed.https, endpoint_from_env) {
                (false, false) => ip.is_loopback()
                    || matches!(ip, std::net::IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())),
                (false, true) => ip_is_loopback_or_private(ip),
                (true, false) => ip_is_global(ip),
                (true, true) => true,
            };
        if !allowed {
            return Err(err(
                "input",
                format!(
                    "translation endpoint host {} resolves to {ip}, which is refused \
                     (metadata/link-local always; caller http must be loopback, caller \
                     https must be public; LAN endpoints must be operator-configured \
                     via UNIFIED_TRANSLATE_ENDPOINT)",
                    parsed.host
                ),
            ));
        }
    }
    Ok(addrs)
}

// ---------------------------------------------------------------------
// Bounded subprocess + secure temp files (curl transport).
// ---------------------------------------------------------------------

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Create a temp file that a pre-planted symlink cannot redirect:
/// `create_new` (O_EXCL) fails on any existing path, symlink
/// included, and we retry under a fresh name. Unix mode 0600 so a
/// curlrc carrying the API key is never world-readable.
fn secure_temp_file(tag: &str, contents: &str) -> Result<(PathBuf, TempFileGuard), Value> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    for _ in 0..64 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "unified-translate-{}-{n}-{nanos}.{tag}",
            std::process::id()
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut f) => {
                let guard = TempFileGuard(path.clone());
                f.write_all(contents.as_bytes())
                    .map_err(|e| err("io", format!("writing temporary translation file: {e}")))?;
                return Ok((path, guard));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(err("io", format!("creating temporary translation file: {e}"))),
        }
    }
    Err(err("io", "could not create a unique temporary translation file"))
}

/// Run a child with a hard total deadline and capped stdout/stderr
/// capture (excess is drained and discarded, memory stays bounded;
/// stdout overflow is an error, stderr is only a diagnostic tail).
fn run_capped(
    bin: &Path,
    argv: &[String],
    timeout: Duration,
    stdout_cap: usize,
) -> Result<crate::native::RunOutput, Value> {
    let mut child = Command::new(bin)
        .args(argv)
        // No proxy/curl-home inheritance: a proxy would resolve
        // the endpoint name remotely and defeat the validated-
        // address pin (SSRF), and CURL_HOME could reintroduce a
        // curlrc despite -q.
        .env_remove("http_proxy").env_remove("https_proxy")
        .env_remove("HTTP_PROXY").env_remove("HTTPS_PROXY")
        .env_remove("all_proxy").env_remove("ALL_PROXY")
        .env_remove("CURL_HOME").env_remove("SSLKEYLOGFILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| err("missing_tool", format!("cannot run {}: {e}", bin.display())))?;
    fn drain<R: Read + Send + 'static>(pipe: Option<R>, cap: usize) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
        std::thread::spawn(move || {
            let mut kept: Vec<u8> = Vec::new();
            let mut overflow = false;
            if let Some(mut p) = pipe {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match p.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if kept.len() + n <= cap {
                                kept.extend_from_slice(&buf[..n]);
                            } else {
                                overflow = true;
                                let room = cap.saturating_sub(kept.len());
                                kept.extend_from_slice(&buf[..room.min(n)]);
                            }
                        }
                    }
                }
            }
            (kept, overflow)
        })
    }
    let out_thread = drain(child.stdout.take(), stdout_cap);
    let err_thread = drain(child.stderr.take(), 64 * 1024);
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err(
                        "timeout",
                        format!("{} killed after {}s", bin.display(), timeout.as_secs()),
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(err("io", format!("waiting on {}: {e}", bin.display()))),
        }
    };
    let (out_bytes, out_overflow) = out_thread.join().unwrap_or_default();
    let (err_bytes, _) = err_thread.join().unwrap_or_default();
    if out_overflow {
        return Err(err(
            "translate",
            format!("{} output exceeded the {stdout_cap}-byte cap and was refused", bin.display()),
        ));
    }
    Ok(crate::native::RunOutput {
        stdout: String::from_utf8_lossy(&out_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&err_bytes).into_owned(),
        success: status.success(),
    })
}

/// Minimal HTTP/1.1 POST over std TcpStream for http:// endpoints
/// (the local unified gateway). https:// goes through the user's
/// curl when present; otherwise a clear missing_tool. No TLS stack
/// is bundled into this crate for one call. Both transports share
/// the SSRF policy, a total deadline, and a response size cap.
fn http_post_json(
    url: &str,
    body: &Value,
    api_key: Option<&str>,
    timeout_s: u64,
    endpoint_from_env: bool,
) -> Result<Value, Value> {
    let body_text = body.to_string();
    if body_text.len() > MAX_TRANSLATE_REQUEST_BYTES {
        return Err(err("input", format!("translation request exceeds {MAX_TRANSLATE_REQUEST_BYTES} bytes; split the subtitle file")));
    }
    if let Some(key) = api_key {
        validate_api_key(key)?;
    }
    let parsed = parse_endpoint(url)?;
    let timeout = Duration::from_secs(timeout_s.clamp(1, MAX_TRANSLATE_TIMEOUT_S));
    let addrs = resolve_endpoint(&parsed, endpoint_from_env, timeout)?;
    if parsed.https {
        let curl = find_on_path("curl").ok_or_else(|| {
            err(
                "missing_tool",
                "https translation endpoint needs curl on PATH (not bundled); \
                 use the local gateway over http:// or install curl",
            )
        })?;
        let (tmp, _tmp_guard) = secure_temp_file("json", &body_text)?;
        let mut argv: Vec<String> = vec![
            // -q first: ignore any ~/.curlrc (it could add headers,
            // proxies or outputs the caller did not ask for).
            "-q".into(),
            "-sS".into(),
            "--proto".into(), "=https".into(),
            "--proto-redir".into(), "=https".into(),
            "--max-redirs".into(), "0".into(),
            // A proxy would resolve the name remotely and defeat
            // the validated-address pin below.
            "--noproxy".into(), "*".into(),
            "--connect-timeout".into(), timeout.as_secs().min(15).max(1).to_string(),
            "--max-time".into(), timeout.as_secs().to_string(),
            "--max-filesize".into(), MAX_TRANSLATE_RESPONSE_BYTES.to_string(),
            "-H".into(), "Content-Type: application/json".into(),
        ];
        // Pin the validated address (SNI/certificate still use the
        // hostname): no DNS-rebinding gap between check and dial.
        if parsed.host.parse::<std::net::IpAddr>().is_err() {
            argv.extend([
                "--resolve".into(),
                format!("{}:{}:{}", parsed.host, parsed.port, addrs[0].ip()),
            ]);
        }
        let _cfg_guard;
        if let Some(key) = api_key {
            // Via a 0600 create_new config file, not argv, so the
            // key stays out of ps and a planted symlink cannot
            // redirect it.
            let escaped = key.replace('\\', "\\\\").replace('"', "\\\"");
            let (cfg_path, guard) =
                secure_temp_file("curlrc", &format!("header = \"Authorization: Bearer {escaped}\"\n"))?;
            _cfg_guard = guard;
            argv.extend(["-K".into(), cfg_path.to_string_lossy().into_owned()]);
        }
        argv.extend([
            "--data-binary".into(), format!("@{}", tmp.display()),
            "-w".into(), "\n__UNIFIED_HTTP_STATUS__:%{http_code}".into(),
            // Canonical URL rebuilt from the validated parse, not
            // the caller's spelling: a trailing-dot/upper-case host
            // would miss the --resolve pin above and curl would
            // re-resolve it unvalidated (DNS-rebinding gap).
            "--".into(), format!("https://{}{}", parsed.authority, parsed.path),
        ]);
        let out = run_capped(
            &curl,
            &argv,
            timeout + Duration::from_secs(10),
            MAX_TRANSLATE_RESPONSE_BYTES + 1024,
        )?;
        return finish_http(out);
    }
    // http:// — dial a validated address directly, total deadline
    // across connect + write + read (a slow drip cannot reset it).
    let deadline = std::time::Instant::now() + timeout;
    let remaining = |deadline: std::time::Instant| {
        deadline.saturating_duration_since(std::time::Instant::now())
    };
    let mut stream = None;
    let mut last_err = String::new();
    for addr in &addrs {
        let left = remaining(deadline);
        if left.is_zero() {
            last_err = "connect timed out".into();
            break;
        }
        match TcpStream::connect_timeout(addr, left) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let mut stream = stream.ok_or_else(|| {
        err(
            "missing_tool",
            format!(
                "cannot reach translation endpoint {}://{}: {last_err} (is the gateway running?)",
                "http", parsed.authority
            ),
        )
    })?;
    let auth = api_key
        .map(|k| format!("Authorization: Bearer {k}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{body_text}",
        parsed.path,
        parsed.authority,
        body_text.len()
    );
    let left = remaining(deadline);
    if left.is_zero() {
        return Err(err("timeout", "translation endpoint timed out before the request was sent"));
    }
    let _ = stream.set_write_timeout(Some(left));
    stream.write_all(request.as_bytes()).map_err(|e| {
        // SO_SNDTIMEO expiry is WouldBlock on Linux, TimedOut on
        // Windows: both are the total-deadline timeout, not io.
        if matches!(e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
            err("timeout", format!(
                "translation endpoint did not finish within {}s",
                timeout.as_secs()))
        } else {
            err("io", format!("sending translation request: {e}"))
        }
    })?;
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let left = remaining(deadline);
        if left.is_zero() {
            return Err(err("timeout", format!("translation endpoint did not finish within {}s", timeout.as_secs())));
        }
        let _ = stream.set_read_timeout(Some(left));
        let n = stream.read(&mut buf).map_err(|e| {
            // SO_RCVTIMEO expiry is WouldBlock (EAGAIN) on Linux,
            // TimedOut on Windows: the slow-drip total deadline
            // must classify as timeout on both, never io.
            if matches!(e.kind(),
                std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::TimedOut) {
                err("timeout", format!(
                    "translation endpoint did not finish within {}s",
                    timeout.as_secs()))
            } else {
                err("io", format!("reading translation response: {e}"))
            }
        })?;
        if n == 0 {
            break;
        }
        if raw.len() + n > MAX_TRANSLATE_RESPONSE_BYTES + 64 * 1024 {
            return Err(err("translate", format!("translation response exceeded {MAX_TRANSLATE_RESPONSE_BYTES} bytes and was refused")));
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| err("translate", "malformed HTTP response from translation endpoint"))?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut resp_body = raw[split + 4..].to_vec();
    let mut head_parts = head.split_whitespace();
    let version = head_parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err(err("translate", "malformed HTTP response from translation endpoint"));
    }
    let status: u32 = head_parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let head_lower = head.to_ascii_lowercase();
    if head_lower.contains("transfer-encoding: chunked") {
        resp_body = decode_chunked_bytes(&resp_body)?;
    } else if let Some(cl) = head_lower
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse::<usize>().ok())
    {
        if cl > MAX_TRANSLATE_RESPONSE_BYTES {
            return Err(err("translate", format!("translation response exceeded {MAX_TRANSLATE_RESPONSE_BYTES} bytes and was refused")));
        }
        resp_body.truncate(cl);
    }
    if resp_body.len() > MAX_TRANSLATE_RESPONSE_BYTES {
        return Err(err("translate", format!("translation response exceeded {MAX_TRANSLATE_RESPONSE_BYTES} bytes and was refused")));
    }
    let decoded = String::from_utf8_lossy(&resp_body).into_owned();
    if !(200..300).contains(&status) {
        return Err(err(
            "translate",
            format!("translation endpoint HTTP {status}: {}", decoded.chars().take(300).collect::<String>()),
        ));
    }
    serde_json::from_str(&decoded)
        .map_err(|e| err("translate", format!("unparseable translation response JSON: {e}")))
}

fn finish_http(out: crate::native::RunOutput) -> Result<Value, Value> {
    if !out.success {
        return Err(err("translate", format!("curl to translation endpoint failed: {}", stderr_tail(&out.stderr, 3))));
    }
    let (body, status) = match out.stdout.rsplit_once("\n__UNIFIED_HTTP_STATUS__:") {
        Some((body, code)) => (body, code.trim().parse::<u32>().unwrap_or(0)),
        None => return Err(err("translate", "curl response carried no HTTP status")),
    };
    if !(200..300).contains(&status) {
        return Err(err(
            "translate",
            format!("translation endpoint HTTP {status}: {}", body.chars().take(300).collect::<String>()),
        ));
    }
    serde_json::from_str(body)
        .map_err(|e| err("translate", format!("unparseable translation response JSON: {e}")))
}

/// Byte-level dechunking (chunk sizes count bytes; slicing as str
/// panicked/corrupted on a multibyte boundary). Malformed framing
/// is refused rather than guessed at.
fn decode_chunked_bytes(s: &[u8]) -> Result<Vec<u8>, Value> {
    let malformed = || err("translate", "malformed chunked response from translation endpoint");
    let mut out: Vec<u8> = Vec::new();
    let mut rest = s;
    loop {
        let nl = rest.windows(2).position(|w| w == b"\r\n").ok_or_else(malformed)?;
        let size_text = String::from_utf8_lossy(&rest[..nl]);
        let size = usize::from_str_radix(
            size_text.trim().split(';').next().unwrap_or("").trim(),
            16,
        )
        .map_err(|_| malformed())?;
        if size == 0 {
            break;
        }
        if out.len() + size > MAX_TRANSLATE_RESPONSE_BYTES {
            return Err(err("translate", format!("translation response exceeded {MAX_TRANSLATE_RESPONSE_BYTES} bytes and was refused")));
        }
        let start = nl + 2;
        let end = start.checked_add(size).filter(|e| *e <= rest.len()).ok_or_else(malformed)?;
        out.extend_from_slice(&rest[start..end]);
        rest = if rest[end..].starts_with(b"\r\n") {
            &rest[end + 2..]
        } else if end == rest.len() {
            &rest[end..]
        } else {
            return Err(malformed());
        };
    }
    Ok(out)
}

fn parse_translated_array(content: &str, expected: usize) -> Option<Vec<String>> {
    let cleaned = content
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(cleaned) {
        let texts: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .collect();
        if texts.len() == expected && texts.iter().all(|t| !t.is_empty()) {
            return Some(texts);
        }
    }
    // Fallback: numbered lines "1. text" / "1) text".
    let mut by_index: Vec<Option<String>> = vec![None; expected];
    for line in cleaned.lines() {
        let line = line.trim();
        let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        if let Ok(n) = digits.parse::<usize>() {
            let rest = line[digits.len()..].trim_start_matches(['.', ')', ':', '-']).trim();
            if (1..=expected).contains(&n) && !rest.is_empty() {
                by_index[n - 1] = Some(rest.to_string());
            }
        }
    }
    if by_index.iter().all(|x| x.is_some()) {
        return Some(by_index.into_iter().map(|x| x.unwrap()).collect());
    }
    None
}

fn translate_gateway(
    cfg: &GatewayConfig,
    cues: &[Cue],
    source: &str,
    target: &str,
    timeout_s: u64,
) -> Result<Vec<String>, Value> {
    let inputs: Vec<String> = cues.iter().map(|c| flat(&c.text)).collect();
    let system = format!(
        "You translate video subtitles from {} to {}. Use natural spoken {} suitable for dubbing; \
         keep numbers, names and meaning exact; keep each line short enough to read aloud in the \
         same time. Reply with ONLY a JSON array of strings, same length and order as the input array, \
         no commentary.",
        lang_name(source),
        lang_name(target),
        lang_name(target)
    );
    let body = json!({
        "model": cfg.model,
        "temperature": 0.2,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": Value::Array(
                inputs.iter().map(|t| json!(t)).collect()).to_string()},
        ],
    });
    let url = chat_completions_url(&cfg.endpoint);
    let resp = http_post_json(&url, &body, cfg.api_key.as_deref(), timeout_s, cfg.endpoint_from_env)?;
    let content = resp["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| err("translate", "translation response has no choices[0].message.content"))?;
    if content.len() > MAX_TRANSLATE_RESPONSE_BYTES / 2 {
        return Err(err("translate", "translation reply text exceeded the size cap and was refused"));
    }
    parse_translated_array(content, cues.len()).ok_or_else(|| {
        err(
            "translate",
            format!(
                "model did not return {} translations in order; raw reply starts: {}",
                cues.len(),
                content.chars().take(200).collect::<String>()
            ),
        )
    })
}

fn argos_binary(args: &Value) -> Option<PathBuf> {
    match arg_str(args, &["argos_path", "argos"]) {
        Some(p) => find_on_path(p),
        None => find_on_path("argos-translate"),
    }
}

fn translate_argos(
    args: &Value,
    cues: &[Cue],
    source: &str,
    target: &str,
    timeout_s: u64,
) -> Result<Vec<String>, Value> {
    let bin = argos_binary(args).ok_or_else(|| {
        err(
            "missing_tool",
            format!(
                "Argos Translate not found (argos-translate on PATH). Install it yourself: \
                 pip install argostranslate, then: argospm install translate-{source}_{target} \
                 (Argos is MIT; OPUS-MT packages are CC-BY-4.0 or Apache-2.0 per pair — \
                 verify the {source}->{target} package licence). Nothing is bundled or downloaded \
                 by this tool. Alternatively configure a gateway endpoint (endpoint/model args or \
                 UNIFIED_TRANSLATE_ENDPOINT)."
            ),
        )
    })?;
    // One total budget for the whole file, not 120s per cue.
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_s);
    let mut out = Vec::with_capacity(cues.len());
    for cue in cues {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(err("timeout", format!("argos-translate exceeded the {timeout_s}s total budget")));
        }
        let argv: Vec<String> = vec![
            "--from-lang".into(), source.to_string(),
            "--to-lang".into(), target.to_string(),
            "--".into(), flat(&cue.text),
        ];
        let run = run_capped(&bin, &argv, remaining, 256 * 1024)?;
        let text = run.stdout.trim().to_string();
        if !run.success || text.is_empty() {
            return Err(err(
                "translate",
                format!(
                    "argos-translate failed for {source}->{target} (is the package installed? \
                     argospm install translate-{source}_{target}): {}",
                    stderr_tail(&run.stderr, 3)
                ),
            ));
        }
        out.push(text);
    }
    Ok(out)
}

/// Returns (translated texts, provider label).
fn translate_cues(
    args: &Value,
    cues: &[Cue],
    source: &str,
    target: &str,
) -> Result<(Vec<String>, String), Value> {
    // Bounds first: cue count / text volume / timeout are refused
    // up front, never discovered by exhausting memory or hanging.
    if cues.len() > MAX_TRANSLATE_CUES {
        return Err(err("input", format!("too many cues to translate in one call: {} (max {MAX_TRANSLATE_CUES}); split the subtitle file", cues.len())));
    }
    let text_bytes: usize = cues.iter().map(|c| c.text.len()).sum();
    if text_bytes > MAX_TRANSLATE_TEXT_BYTES {
        return Err(err("input", format!("subtitle text too large to translate in one call: {text_bytes} bytes (max {MAX_TRANSLATE_TEXT_BYTES}); split the subtitle file")));
    }
    let provider = arg_str(args, &["provider", "translate_provider"])
        .unwrap_or("auto")
        .to_lowercase();
    let timeout_raw = arg_f64(args, &["timeout_s"]).unwrap_or(120.0);
    if !timeout_raw.is_finite() || !(1.0..=MAX_TRANSLATE_TIMEOUT_S as f64).contains(&timeout_raw) {
        return Err(err("input", format!("timeout_s must be within 1..={MAX_TRANSLATE_TIMEOUT_S}")));
    }
    let timeout_s = timeout_raw.ceil() as u64;
    match provider.as_str() {
        "nllb" | "nllb-200" => {
            if !arg_bool(args, &["allow_noncommercial"]).unwrap_or(false) {
                return Err(err(
                    "unsupported",
                    "NLLB-200 weights are CC-BY-NC-4.0 (non-commercial) and are never a default here; \
                     use provider gateway or argos, or set allow_noncommercial:true as a labelled \
                     personal-use opt-in with your own NLLB install via tts-style command config",
                ));
            }
            Err(err(
                "missing_tool",
                "allow_noncommercial set, but no local NLLB runner is configured in this tool; \
                 route it through a gateway-compatible endpoint instead (provider:gateway)",
            ))
        }
        "gateway" | "endpoint" | "openai" => {
            let cfg = gateway_config(args)?.ok_or_else(|| {
                err(
                    "missing_tool",
                    "no translation endpoint configured: pass endpoint (e.g. http://127.0.0.1:<gateway-port>) \
                     and model, or set UNIFIED_TRANSLATE_ENDPOINT / UNIFIED_TRANSLATE_MODEL \
                     (environment keys only go to an environment-configured endpoint)",
                )
            })?;
            let label = gateway_label(&cfg);
            Ok((translate_gateway(&cfg, cues, source, target, timeout_s)?, label))
        }
        "argos" | "opus" | "opus-mt" => Ok((
            translate_argos(args, cues, source, target, timeout_s)?,
            "argos-translate (local CLI, OPUS-MT package)".into(),
        )),
        "auto" => {
            if let Some(cfg) = gateway_config(args)? {
                let label = gateway_label(&cfg);
                Ok((translate_gateway(&cfg, cues, source, target, timeout_s)?, label))
            } else if argos_binary(args).is_some() {
                Ok((
                    translate_argos(args, cues, source, target, timeout_s)?,
                    "argos-translate (local CLI, OPUS-MT package)".into(),
                ))
            } else {
                Err(err(
                    "missing_tool",
                    "no translation provider available locally: no gateway endpoint configured \
                     (endpoint/model args or UNIFIED_TRANSLATE_ENDPOINT) and no argos-translate on PATH. \
                     Configure the unified gateway endpoint, or install Argos yourself \
                     (pip install argostranslate; argospm install translate-<src>_<dst>). \
                     Nothing is bundled or downloaded by this tool.",
                ))
            }
        }
        other => Err(err(
            "input",
            format!("unknown translation provider '{other}' (auto|gateway|argos)"),
        )),
    }
}

// ---------------------------------------------------------------------
// TTS hook.
// ---------------------------------------------------------------------

fn run_with_stdin(bin: &Path, argv: &[String], stdin_text: &str, timeout_s: u64) -> Result<crate::native::RunOutput, Value> {
    let mut child = Command::new(bin)
        .args(argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| err("missing_tool", format!("cannot run {}: {e}", bin.display())))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_text.as_bytes());
    }
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_string(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_string(&mut buf);
        }
        buf
    });
    let t0 = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if t0.elapsed() > Duration::from_secs(timeout_s) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err("timeout", format!("{} killed after {timeout_s}s", bin.display())));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(err("io", format!("waiting on {}: {e}", bin.display()))),
        }
    }
    let status = child.wait().map_err(|e| err("io", format!("collecting {} output: {e}", bin.display())))?;
    Ok(crate::native::RunOutput {
        stdout: out_thread.join().unwrap_or_default(),
        stderr: err_thread.join().unwrap_or_default(),
        success: status.success(),
    })
}

enum TtsSource {
    AudioDir(PathBuf),
    Command { binary: PathBuf, argv_template: Vec<String> },
    Piper { binary: PathBuf, voice: PathBuf },
    Espeak { binary: PathBuf, voice: String },
}

impl TtsSource {
    fn label(&self) -> String {
        match self {
            TtsSource::AudioDir(d) => format!("pre-generated per-cue audio in {}", d.display()),
            TtsSource::Command { binary, .. } => format!("external tts_command {}", binary.display()),
            TtsSource::Piper { voice, .. } => {
                format!("piper (external binary) voice {} — voice licence is the caller's check", voice.display())
            }
            TtsSource::Espeak { voice, .. } => {
                format!("espeak-ng (external GPL binary, subprocess only) voice {voice}")
            }
        }
    }
}

fn resolve_tts(args: &Value, target_lang: &str) -> Result<TtsSource, Value> {
    if let Some(dir) = arg_str(args, &["tts_audio_dir", "audio_dir"]) {
        let p = PathBuf::from(dir);
        if !p.is_dir() {
            return Err(err("input", format!("tts_audio_dir not a directory: {dir}")));
        }
        return Ok(TtsSource::AudioDir(p));
    }
    if let Some(engine) = arg_str(args, &["tts_engine", "tts"]).map(|s| s.to_lowercase()) {
        match engine.as_str() {
            "kokoro" | "kokoro-tts" => {
                return Err(err(
                    "unsupported",
                    "Kokoro-82M in Ali Studio core is plan-only (no weights downloaded, synthesize() \
                     Unsupported) and has no Persian voice; it cannot dub fa/ps here. Use piper, \
                     espeak-ng, tts_command, or tts_audio_dir with pre-generated clips.",
                ));
            }
            "piper" => return piper_source(args),
            "espeak" | "espeak-ng" => return espeak_source(args, target_lang),
            "command" => return command_source(args),
            other => {
                return Err(err(
                    "input",
                    format!("unknown tts_engine '{other}' (piper|espeak-ng|command|kokoro)"),
                ))
            }
        }
    }
    if arg_str(args, &["tts_binary"]).is_some() {
        return command_source(args);
    }
    if arg_str(args, &["piper_voice", "voice"]).is_some() && find_on_path("piper").is_some() {
        return piper_source(args);
    }
    Err(err(
        "missing_tool",
        "no TTS source available: pass tts_audio_dir (pre-generated cue-001.wav... clips), \
         tts_binary+tts_args (external command with {text}/{text_file}/{output}/{lang} placeholders), \
         tts_engine:piper with piper_voice (user-installed piper + voice; check the voice licence), \
         or tts_engine:espeak-ng. Kokoro here is plan-only with no fa voice. Nothing is bundled.",
    ))
}

fn piper_source(args: &Value) -> Result<TtsSource, Value> {
    let binary = match arg_str(args, &["piper_path", "piper"]) {
        Some(p) => find_on_path(p),
        None => find_on_path("piper"),
    }
    .ok_or_else(|| {
        err(
            "missing_tool",
            "piper binary not found on PATH (user-installed external tool; current piper is GPL-3.0, \
             subprocess only, never bundled). Install piper and a voice, then pass piper_voice.",
        )
    })?;
    let voice_raw = arg_str(args, &["piper_voice", "voice"]).ok_or_else(|| {
        err(
            "input",
            "piper needs piper_voice (path to a .onnx voice model). Each Piper voice carries its \
             training-data licence — some are non-commercial; supplying the voice is the caller's \
             licence check, no voice is bundled or defaulted here.",
        )
    })?;
    let voice = PathBuf::from(voice_raw);
    if !voice.is_file() {
        return Err(err("input", format!("piper voice model not found: {voice_raw}")));
    }
    Ok(TtsSource::Piper { binary, voice })
}

fn espeak_source(args: &Value, target_lang: &str) -> Result<TtsSource, Value> {
    let binary = match arg_str(args, &["espeak_path"]) {
        Some(p) => find_on_path(p),
        None => find_on_path("espeak-ng").or_else(|| find_on_path("espeak")),
    }
    .ok_or_else(|| {
        err(
            "missing_tool",
            "espeak-ng not found on PATH (user-installed external GPL binary, subprocess only). \
             Install espeak-ng or choose another TTS source.",
        )
    })?;
    let voice = arg_str(args, &["espeak_voice", "voice"])
        .unwrap_or(target_lang)
        .to_string();
    Ok(TtsSource::Espeak { binary, voice })
}

fn command_source(args: &Value) -> Result<TtsSource, Value> {
    let raw = arg_str(args, &["tts_binary"]).ok_or_else(|| {
        err("input", "tts_engine:command needs tts_binary (path or PATH name)")
    })?;
    let binary = find_on_path(raw).ok_or_else(|| {
        err("missing_tool", format!("tts_binary not found: {raw}"))
    })?;
    let argv_template: Vec<String> = args
        .get("tts_args")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_else(|| vec!["{text_file}".into(), "{output}".into()]);
    Ok(TtsSource::Command { binary, argv_template })
}

/// Produce one cue's raw TTS clip at `out_wav`; returns its path
/// (audio-dir clips are used in place, not copied).
fn tts_clip(
    source: &TtsSource,
    index: usize,
    text: &str,
    lang: &str,
    work_dir: &Path,
) -> Result<PathBuf, Value> {
    match source {
        TtsSource::AudioDir(dir) => {
            for ext in ["wav", "mp3", "flac", "ogg", "opus", "m4a", "aac"] {
                for name in [
                    format!("cue-{:03}.{ext}", index + 1),
                    format!("cue-{}.{ext}", index + 1),
                    format!("{:03}.{ext}", index + 1),
                    format!("{}.{ext}", index + 1),
                ] {
                    let p = dir.join(&name);
                    if p.is_file() {
                        return Ok(p);
                    }
                }
            }
            Err(err(
                "input",
                format!(
                    "no pre-generated clip for cue {} in {} (expected cue-{:03}.wav or similar)",
                    index + 1,
                    dir.display(),
                    index + 1
                ),
            ))
        }
        TtsSource::Command { binary, argv_template } => {
            let out = work_dir.join(format!("tts-{:03}.wav", index + 1));
            let text_file = work_dir.join(format!("tts-{:03}.txt", index + 1));
            std::fs::write(&text_file, text)
                .map_err(|e| err("io", format!("writing {}: {e}", text_file.display())))?;
            let argv: Vec<String> = argv_template
                .iter()
                .map(|a| {
                    a.replace("{text_file}", &text_file.to_string_lossy())
                        .replace("{output}", &out.to_string_lossy())
                        .replace("{lang}", lang)
                        .replace("{text}", text)
                })
                .collect();
            let run = run_timeout(binary, &argv, Some(Duration::from_secs(300)), None)?;
            if !run.success || !out.is_file() {
                return Err(err(
                    "tts",
                    format!(
                        "tts_command failed for cue {}: {}",
                        index + 1,
                        stderr_tail(&run.stderr, 3)
                    ),
                ));
            }
            Ok(out)
        }
        TtsSource::Piper { binary, voice } => {
            let out = work_dir.join(format!("tts-{:03}.wav", index + 1));
            let argv: Vec<String> = vec![
                "--model".into(), voice.to_string_lossy().into_owned(),
                "--output_file".into(), out.to_string_lossy().into_owned(),
            ];
            let run = run_with_stdin(binary, &argv, &format!("{}\n", flat(text)), 300)?;
            if !run.success || !out.is_file() {
                return Err(err(
                    "tts",
                    format!("piper failed for cue {}: {}", index + 1, stderr_tail(&run.stderr, 3)),
                ));
            }
            Ok(out)
        }
        TtsSource::Espeak { binary, voice } => {
            let out = work_dir.join(format!("tts-{:03}.wav", index + 1));
            let argv: Vec<String> = vec![
                "-v".into(), voice.clone(),
                "-w".into(), out.to_string_lossy().into_owned(),
                flat(text),
            ];
            let run = run_timeout(binary, &argv, Some(Duration::from_secs(120)), None)?;
            if !run.success || !out.is_file() {
                return Err(err(
                    "tts",
                    format!(
                        "espeak-ng failed for cue {} (voice '{voice}' may not exist): {}",
                        index + 1,
                        stderr_tail(&run.stderr, 3)
                    ),
                ));
            }
            Ok(out)
        }
    }
}

// ---------------------------------------------------------------------
// Loudnorm finish (two-pass, re-measured; same pattern as `loudness`).
// ---------------------------------------------------------------------

struct LoudMeasure {
    integrated: f64,
    true_peak: f64,
    lra: f64,
    threshold: f64,
    offset: f64,
}

fn measure_loudnorm(args: &Value, input: &Path, target_i: f64, target_tp: f64) -> Result<LoudMeasure, Value> {
    let argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-af".into(), format!("loudnorm=I={target_i}:TP={target_tp}:LRA=11:print_format=json"),
        "-f".into(), "null".into(), "-".into(),
    ];
    let out = run_ffmpeg(args, &argv)?;
    let start = out.stderr.rfind("\"input_i\"").ok_or_else(|| {
        err("ffmpeg", "loudnorm measurement JSON not found in ffmpeg output")
    })?;
    let obj_start = out.stderr[..start].rfind('{').unwrap_or(start);
    let obj_end = out.stderr[obj_start..].find('}').map(|i| obj_start + i).unwrap_or(out.stderr.len() - 1);
    let v: Value = serde_json::from_str(&out.stderr[obj_start..=obj_end])
        .map_err(|e| err("ffmpeg", format!("unparseable loudnorm JSON: {e}")))?;
    let field = |k: &str| {
        v.get(k).and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
    };
    let integrated = field("input_i")
        .ok_or_else(|| err("ffmpeg", "loudnorm measurement missing input_i"))?;
    if !integrated.is_finite() {
        return Err(err(
            "input",
            "dub mix is silent or below the loudness floor; nothing to normalize",
        ));
    }
    Ok(LoudMeasure {
        integrated,
        true_peak: field("input_tp").unwrap_or(f64::NEG_INFINITY),
        lra: field("input_lra").unwrap_or(0.0),
        threshold: field("input_thresh").unwrap_or(-70.0),
        offset: field("target_offset").unwrap_or(0.0),
    })
}

// ---------------------------------------------------------------------
// Modes.
// ---------------------------------------------------------------------

fn base_result(mode: &str) -> Value {
    json!({
        "tool": "ali-studio/subtitle-pipeline",
        "status": "ok",
        "engine": "native-rust+ffmpeg",
        "mode": mode,
    })
}

fn write_subtitle_outputs(
    args: &Value,
    cues: &[Cue],
    default_srt: Option<PathBuf>,
) -> Result<Value, Value> {
    let mut written = json!({});
    if arg_bool(args, &["write_subtitle"]).unwrap_or(true) {
        let srt_path = match arg_str(args, &["subtitle_output", "srt_output"]) {
            Some(_) => Some(prepare_output(args, None, &["subtitle_output", "srt_output"])?),
            None => default_srt,
        };
        if let Some(p) = srt_path {
            if p.exists() && !arg_bool(args, &["overwrite"]).unwrap_or(false) {
                return Err(err(
                    "input",
                    format!("subtitle output already exists (set overwrite:true): {}", p.display()),
                ));
            }
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| err("io", format!("cannot create {}: {e}", parent.display())))?;
                }
            }
            let doc = render_srt(cues);
            std::fs::write(&p, &doc).map_err(|e| err("io", format!("writing {}: {e}", p.display())))?;
            written["srt_output"] = json!(p.to_string_lossy());
            written["srt_bytes"] = json!(doc.len());
        }
    }
    if let Some(_) = arg_str(args, &["ass_output"]) {
        let p = prepare_output(args, None, &["ass_output"])?;
        let doc = generate_ass(cues, &AssStyle::default(), "unified-media subtitle-pipeline");
        std::fs::write(&p, &doc).map_err(|e| err("io", format!("writing {}: {e}", p.display())))?;
        written["ass_output"] = json!(p.to_string_lossy());
        written["ass_bytes"] = json!(doc.len());
    }
    Ok(written)
}

fn mode_probe(args: &Value) -> NResult {
    let (gw, gw_error) = match gateway_config(args) {
        Ok(gw) => (gw, None),
        Err(e) => (None, Some(e["message"].as_str().unwrap_or("invalid gateway config").to_string())),
    };
    let mut r = base_result("probe");
    r["tools"] = json!({
        "ffmpeg": find_on_path("ffmpeg").map(|p| p.to_string_lossy().into_owned()),
        "ffprobe": find_on_path("ffprobe").map(|p| p.to_string_lossy().into_owned()),
        "argos_translate": argos_binary(args).map(|p| p.to_string_lossy().into_owned()),
        "piper": find_on_path("piper").map(|p| p.to_string_lossy().into_owned()),
        "espeak_ng": find_on_path("espeak-ng").or_else(|| find_on_path("espeak"))
            .map(|p| p.to_string_lossy().into_owned()),
        "curl": find_on_path("curl").map(|p| p.to_string_lossy().into_owned()),
        "gateway_endpoint_configured": gw.is_some(),
        "gateway_endpoint": gw.as_ref().map(|g| gateway_label(g)),
        "gateway_model": gw.as_ref().map(|g| g.model.clone()),
        "gateway_config_error": gw_error,
    });
    r["licence_notes"] = json!([
        "translation default: gateway-compatible endpoint (caller's provider) or Argos (MIT) + OPUS-MT package (CC-BY-4.0/Apache-2.0 per pair, verify the pair)",
        "NLLB-200 (CC-BY-NC) and XTTS/Fish (non-commercial) are never defaults; labelled opt-in only",
        "Kokoro-82M is Apache-2.0 but plan-only in Ali Studio core (no weights, no fa voice) — not a dub source here",
        "Piper/espeak-ng are GPL external binaries: subprocess only, never bundled/linked; each Piper voice's training-data licence is the caller's check",
        "ffmpeg is the system binary, orchestrated, never bundled",
    ]);
    r["priority_languages"] = json!(["fa (Dari)", "ps (Pashto)"]);
    r["verified"] = json!(true);
    Ok(r)
}

fn mode_reflow(args: &Value) -> NResult {
    let (cues, source) = collect_cues(args)?;
    let target = arg_str(args, &["target_lang", "language", "lang"]);
    let cfg = ReflowConfig::from_args(args, target)?;
    let (reflowed, report) = reflow_cues(&cues, &cfg);
    let default_srt = arg_str(args, &["output"]).map(PathBuf::from);
    let written = write_subtitle_outputs(args, &reflowed, default_srt)?;
    let mut r = base_result("reflow");
    r["cue_source"] = json!(source);
    r["reflow"] = report_json(&report, &cfg);
    r["cues"] = cues_json(&reflowed);
    r["rtl_detected"] = json!(reflowed.iter().any(|c| is_rtl_text(&c.text)));
    r["outputs"] = written;
    r["verified"] = json!(reflowed.iter().all(|c| c.end > c.start));
    Ok(r)
}

/// Shared translate step: returns (cues with translated text, label).
fn do_translate(args: &Value, cues: &[Cue]) -> Result<(Vec<Cue>, String, String, String), Value> {
    let source = arg_str(args, &["source_lang", "from_lang", "from"])
        .unwrap_or("en")
        .to_lowercase();
    let target = arg_str(args, &["target_lang", "to_lang", "to", "language", "lang"])
        .unwrap_or("fa")
        .to_lowercase();
    let valid_lang = |l: &str| {
        (2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase())
    };
    if !valid_lang(&source) || !valid_lang(&target) {
        return Err(err("input", "source_lang/target_lang must be 2-3 letter language codes (e.g. en, fa, ps)"));
    }
    if source == target {
        return Err(err("input", format!("source_lang and target_lang are both '{source}'")));
    }
    let (texts, label) = translate_cues(args, cues, &source, &target)?;
    let translated: Vec<Cue> = cues
        .iter()
        .zip(texts.iter())
        .map(|(c, t)| Cue { start: c.start, end: c.end, text: t.clone() })
        .collect();
    Ok((translated, label, source, target))
}

fn mode_translate(args: &Value) -> NResult {
    let (cues, source) = collect_cues(args)?;
    let (translated, label, src, dst) = do_translate(args, &cues)?;
    let cfg = ReflowConfig::from_args(args, Some(&dst))?;
    let (final_cues, report) = if arg_bool(args, &["reflow"]).unwrap_or(true) {
        reflow_cues(&translated, &cfg)
    } else {
        let (c, r) = (translated.clone(), reflow_cues(&translated, &cfg).1);
        (c, r)
    };
    let default_srt = arg_str(args, &["output"]).map(PathBuf::from);
    let written = write_subtitle_outputs(args, &final_cues, default_srt)?;
    let mut r = base_result("translate");
    r["cue_source"] = json!(source);
    r["provider"] = json!(label);
    r["source_lang"] = json!(src);
    r["target_lang"] = json!(dst);
    r["reflow"] = report_json(&report, &cfg);
    r["cues"] = cues_json(&final_cues);
    r["rtl_detected"] = json!(final_cues.iter().any(|c| is_rtl_text(&c.text)));
    r["outputs"] = written;
    r["verified"] = json!(final_cues.len() >= cues.len());
    Ok(r)
}

fn mode_dub(args: &Value) -> NResult {
    let input = req_input(args)?;
    let info = probe(args, &input)?;
    let (mut cues, source) = collect_cues(args)?;
    cues.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    let target_lang = arg_str(args, &["target_lang", "to_lang", "to", "language", "lang"])
        .unwrap_or("fa")
        .to_lowercase();
    let mut provider_label: Option<String> = None;
    if arg_bool(args, &["translate"]).unwrap_or(false) {
        let (translated, label, _src, _dst) = do_translate(args, &cues)?;
        cues = translated;
        provider_label = Some(label);
    }
    let cfg = ReflowConfig::from_args(args, Some(&target_lang))?;
    let (cues, report) = reflow_cues(&cues, &cfg);
    if cues.is_empty() {
        return Err(err("input", "no cues to dub"));
    }
    let tts = resolve_tts(args, &target_lang)?;
    let output = prepare_output(args, Some(&input), &["output"])?;
    let work_dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
        .join(format!(".subtitle-pipeline-tmp-{}", std::process::id()));
    std::fs::create_dir_all(&work_dir)
        .map_err(|e| err("io", format!("cannot create {}: {e}", work_dir.display())))?;
    let result = dub_inner(args, &input, &info, &cues, &tts, &target_lang, &output, &work_dir);
    let _ = std::fs::remove_dir_all(&work_dir);
    let mut r = result?;
    r["cue_source"] = json!(source);
    r["target_lang"] = json!(target_lang);
    r["translation_provider"] = match provider_label {
        Some(l) => json!(l),
        None => json!("none — cues used as given (already in target language)"),
    };
    r["tts_source"] = json!(tts.label());
    r["reflow"] = report_json(&report, &cfg);
    let default_srt = Some(output.with_extension("srt"));
    r["outputs"] = write_subtitle_outputs(args, &cues, default_srt)?;
    Ok(r)
}

#[allow(clippy::too_many_arguments)]
fn dub_inner(
    args: &Value,
    input: &Path,
    info: &crate::native::Probe,
    cues: &[Cue],
    tts: &TtsSource,
    target_lang: &str,
    output: &Path,
    work_dir: &Path,
) -> NResult {
    let max_tempo = arg_f64(args, &["max_tempo"]).unwrap_or(1.5).clamp(1.0, 2.5);
    let min_tempo = arg_f64(args, &["min_tempo"]).unwrap_or(0.7).clamp(0.5, 1.0);
    let duck_mode = arg_str(args, &["duck_mode", "duck"])
        .unwrap_or("sidechain")
        .to_lowercase();
    if !matches!(duck_mode.as_str(), "sidechain" | "static" | "none") {
        return Err(err("input", format!("unknown duck_mode '{duck_mode}' (sidechain|static|none)")));
    }
    let duck_db = arg_f64(args, &["duck_db"]).unwrap_or(-14.0).clamp(-40.0, 0.0);
    let (mut target_i, target_tp) = (-14.0f64, -1.0f64);
    if let Some(preset) = arg_str(args, &["preset"]) {
        match preset.to_lowercase().as_str() {
            "youtube" | "streaming" => {}
            "podcast" => target_i = -16.0,
            "broadcast" | "ebu-r128" => target_i = -23.0,
            other => return Err(err("input", format!("unknown preset '{other}' (youtube|podcast|broadcast)"))),
        }
    }
    if let Some(v) = arg_f64(args, &["target_lufs", "lufs"]) {
        target_i = v;
    }
    if !(-70.0..=-5.0).contains(&target_i) {
        return Err(err("input", "target_lufs out of range -70..-5"));
    }
    let total_dur = info.duration_s.unwrap_or_else(|| cues.last().map(|c| c.end).unwrap_or(0.0));

    // Per-cue clips + atempo fit plan.
    let mut clips: Vec<PathBuf> = Vec::new();
    let mut cue_rows: Vec<Value> = Vec::new();
    let mut filters: Vec<String> = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        let clip = tts_clip(tts, i, &cue.text, target_lang, work_dir)?;
        let clip_info = probe(args, &clip)?;
        let clip_dur = clip_info.duration_s.ok_or_else(|| {
            err("input", format!("cannot probe TTS clip duration for cue {}: {}", i + 1, clip.display()))
        })?;
        let window = (cue.end - cue.start).max(0.05);
        let ideal = clip_dur / window;
        let tempo = ideal.clamp(min_tempo, max_tempo);
        let fitted = clip_dur / tempo;
        let fit_note = if ideal > max_tempo {
            "clamped: speech faster than max_tempo would allow, tail trimmed to window"
        } else if ideal < min_tempo {
            "clamped: speech slower than min_tempo would allow, padded with silence to window"
        } else if fitted > window + 0.02 {
            "trimmed to window"
        } else if fitted < window - 0.02 {
            "padded to window"
        } else {
            "exact fit"
        };
        let delay_ms = (cue.start * 1000.0).round() as u64;
        filters.push(format!(
            "[{}:a]aresample=48000,aformat=channel_layouts=stereo,atempo={tempo:.4},atrim=0:{window:.3},asetpts=PTS-STARTPTS,apad=whole_dur={window:.3},adelay={delay_ms}|{delay_ms}[v{i}]",
            i + 1
        ));
        cue_rows.push(json!({
            "index": i + 1, "start": round3(cue.start), "end": round3(cue.end),
            "window_s": round3(window), "clip_s": round3(clip_dur),
            "tempo": round3(tempo), "fitted_s": round3(fitted.min(window)),
            "fit": fit_note, "text": cue.text,
        }));
        clips.push(clip);
    }

    let voice_labels: Vec<String> = (0..cues.len()).map(|i| format!("[v{i}]")).collect();
    filters.push(format!(
        "{}amix=inputs={}:normalize=0,apad=whole_dur={total_dur:.3}[voice]",
        voice_labels.join(""),
        cues.len()
    ));
    let mix_label = if info.has_audio && duck_mode == "sidechain" {
        filters.push("[voice]asplit=2[voice_mix][voice_sc]".into());
        filters.push(
            "[0:a]aresample=48000,aformat=channel_layouts=stereo[orig]".into(),
        );
        filters.push(
            "[orig][voice_sc]sidechaincompress=threshold=0.02:ratio=12:attack=20:release=300:makeup=1[ducked]"
                .into(),
        );
        filters.push("[ducked][voice_mix]amix=inputs=2:normalize=0[mix]".into());
        "[mix]"
    } else if info.has_audio && duck_mode == "static" {
        filters.push(format!(
            "[0:a]aresample=48000,aformat=channel_layouts=stereo,volume={duck_db}dB[ducked]"
        ));
        filters.push("[ducked][voice]amix=inputs=2:normalize=0[mix]".into());
        "[mix]"
    } else if info.has_audio {
        filters.push("[0:a]aresample=48000,aformat=channel_layouts=stereo[orig]".into());
        filters.push("[orig][voice]amix=inputs=2:normalize=0[mix]".into());
        "[mix]"
    } else {
        "[voice]"
    };

    // Pass 1: mix + duck to a temp wav.
    let mix_path = work_dir.join("dub-mix.wav");
    let mut argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
    ];
    for clip in &clips {
        argv.extend(["-i".into(), clip.to_string_lossy().into_owned()]);
    }
    argv.extend([
        "-filter_complex".into(), filters.join(";"),
        "-map".into(), mix_label.into(),
        "-t".into(), format!("{total_dur:.3}"),
        "-ar".into(), "48000".into(),
        "-c:a".into(), "pcm_s16le".into(),
        mix_path.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(args, &argv)?;

    // Pass 2: two-pass loudnorm finish onto the final output
    // (video copied when present), then re-measure to verify.
    let measured = measure_loudnorm(args, &mix_path, target_i, target_tp)?;
    let gain = target_i - measured.integrated;
    let linear = measured.true_peak + gain <= target_tp && measured.lra <= 11.0;
    let loud_filter = format!(
        "loudnorm=I={target_i}:TP={target_tp}:LRA=11:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear={}",
        measured.integrated,
        measured.true_peak,
        measured.lra,
        measured.threshold,
        measured.offset,
        if linear { "true" } else { "false" }
    );
    let mut argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-i".into(), mix_path.to_string_lossy().into_owned(),
    ];
    if info.has_video {
        argv.extend([
            "-map".into(), "0:v:0".into(),
            "-map".into(), "1:a:0".into(),
            "-c:v".into(), "copy".into(),
        ]);
    } else {
        argv.extend(["-map".into(), "1:a:0".into()]);
    }
    argv.extend([
        "-af".into(), loud_filter,
        "-c:a".into(), audio_codec_for(output).into(),
        "-ar".into(), "48000".into(),
        "-t".into(), format!("{total_dur:.3}"),
        output.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(args, &argv)?;

    let after = measure_loudnorm(args, output, target_i, target_tp)?;
    let out_info = probe(args, output)?;
    let loud_ok = (after.integrated - target_i).abs() <= 1.0 && after.true_peak <= target_tp + 0.5;
    let dur_ok = match out_info.duration_s {
        Some(d) => (d - total_dur).abs() <= 0.35,
        None => false,
    };
    let mut r = base_result("dub");
    r["input"] = json!(input.to_string_lossy());
    r["output"] = json!(output.to_string_lossy());
    r["output_bytes"] = json!(std::fs::metadata(output).map(|m| m.len()).unwrap_or(0));
    r["duck_mode"] = json!(if info.has_audio { duck_mode.as_str() } else { "none (input has no audio)" });
    r["duck_db"] = json!(duck_db);
    r["atempo_clamp"] = json!([min_tempo, max_tempo]);
    r["loudnorm"] = json!({
        "target_lufs": target_i, "true_peak_db": target_tp, "linear": linear,
        "measured_before_lufs": round3(measured.integrated),
        "measured_after_lufs": round3(after.integrated),
        "measured_after_true_peak_db": if after.true_peak.is_finite() { json!(round3(after.true_peak)) } else { Value::Null },
    });
    r["cues"] = Value::Array(cue_rows);
    r["probe"] = json!({
        "duration_s": out_info.duration_s.map(round3),
        "input_duration_s": info.duration_s.map(round3),
        "has_video": out_info.has_video, "has_audio": out_info.has_audio,
        "streams": out_info.streams,
    });
    r["verified"] = json!(loud_ok && dur_ok && out_info.has_audio);
    r["verify_note"] = json!(if loud_ok && dur_ok {
        "output re-measured within 1.0 LU of target, true-peak ceiling held, duration matches input"
    } else {
        "output re-measured OUTSIDE loudness/duration tolerance; reported honestly, not hidden"
    });
    Ok(r)
}

/// `subtitle-pipeline` — see module docs. Modes:
/// probe | reflow | translate | dub (default inferred: dub when
/// input+output media given, translate when target_lang given,
/// otherwise reflow).
pub fn subtitle_pipeline(args: &Value) -> NResult {
    let mode = match arg_str(args, &["mode", "action"]) {
        Some(m) => m.to_lowercase(),
        None => {
            if arg_str(args, &["input", "source"]).is_some()
                && arg_str(args, &["output"]).is_some()
                && !arg_str(args, &["output"]).unwrap_or("").to_lowercase().ends_with(".srt")
            {
                "dub".into()
            } else if arg_str(args, &["target_lang", "to_lang", "to"]).is_some() {
                "translate".into()
            } else if arg_str(args, &["srt", "subtitle", "cues"]).is_some()
                || args.get("cues").is_some()
            {
                "reflow".into()
            } else {
                return Err(err(
                    "input",
                    "subtitle-pipeline needs a mode: probe | reflow | translate | dub \
                     (reflow/translate take cues/segments/words/srt; dub takes input media + cues)",
                ));
            }
        }
    };
    match mode.as_str() {
        "probe" | "doctor" => mode_probe(args),
        "reflow" => mode_reflow(args),
        "translate" => mode_translate(args),
        "dub" => mode_dub(args),
        other => Err(err(
            "input",
            format!("unknown subtitle-pipeline mode '{other}' (probe|reflow|translate|dub)"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;

    fn cfg() -> ReflowConfig {
        ReflowConfig {
            max_chars: 42,
            max_lines: 2,
            max_cps: 20.0,
            min_dur: 0.8,
            max_dur: 7.0,
            min_gap: 0.08,
        }
    }

    #[test]
    fn reflow_fa_en_fixture() {
        // Long English cue (needs split), fast Persian cue (needs
        // extension into the gap), overlapping pair.
        let cues = vec![
            Cue {
                start: 0.0,
                end: 6.0,
                text: "This is a very long English subtitle line that definitely cannot fit on two display lines at forty two characters each without being split into pieces".into(),
            },
            Cue {
                start: 7.0,
                end: 7.6,
                text: "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627} \u{627}\u{6cc}\u{646} \u{6cc}\u{6a9} \u{632}\u{6cc}\u{631}\u{646}\u{648}\u{6cc}\u{633} \u{641}\u{627}\u{631}\u{633}\u{6cc} \u{627}\u{633}\u{62a}".into(),
            },
            Cue { start: 10.0, end: 12.5, text: "First overlapping cue here".into() },
            Cue { start: 12.0, end: 14.0, text: "Second cue starts too early".into() },
        ];
        let (out, report) = reflow_cues(&cues, &cfg());
        assert!(report.cues_out > report.cues_in, "long cue split: {report:?}");
        assert_eq!(report.overlap_trimmed, 1);
        for c in &out {
            assert!(c.end > c.start);
            assert!(c.text.lines().count() <= 2, "lines: {:?}", c.text);
            for line in c.text.lines() {
                assert!(visible_chars(line) <= 42, "line too long: {line}");
            }
        }
        // Persian cue extended from 0.6s toward its CPS need.
        let fa = out.iter().find(|c| is_rtl_text(&c.text)).unwrap();
        assert!(fa.end - fa.start > 0.6, "fa cue extended: {fa:?}");
        assert!(report.max_cps_after < report.max_cps_before);
        let srt = render_srt(&out);
        assert!(srt.contains(" --> "));
        assert_eq!(crate::caption::parse_srt(&srt).len(), out.len());
    }

    #[test]
    fn wrap_and_split_units() {
        assert_eq!(wrap_lines("short", 42, 2).unwrap(), "short");
        let w = wrap_lines("one two three four five six seven eight nine ten eleven", 20, 2);
        assert!(w.is_none() || w.unwrap().lines().all(|l| visible_chars(l) <= 20));
        assert!(wrap_lines(&"x".repeat(50), 42, 2).is_none());
        assert_eq!(visible_chars("{\\an8}Hello <b>world</b>"), 11);
        assert_eq!(
            parse_translated_array("[\"\u{633}\u{644}\u{627}\u{645}\", \"\u{62f}\u{646}\u{6cc}\u{627}\"]", 2).unwrap(),
            vec!["\u{633}\u{644}\u{627}\u{645}", "\u{62f}\u{646}\u{6cc}\u{627}"]
        );
        assert_eq!(
            parse_translated_array("1. \u{633}\u{644}\u{627}\u{645}\n2) \u{62f}\u{646}\u{6cc}\u{627}", 2).unwrap(),
            vec!["\u{633}\u{644}\u{627}\u{645}", "\u{62f}\u{646}\u{6cc}\u{627}"]
        );
        assert!(parse_translated_array("[\"only\"]", 2).is_none());
    }

    #[test]
    fn missing_providers_are_honest() {
        let cues = json!({"mode": "translate", "source_lang": "en", "target_lang": "fa",
            "cues": [{"start": 0.0, "end": 2.0, "text": "Hello"}]});
        let mut a = cues.clone();
        a["provider"] = json!("argos");
        a["argos_path"] = json!("/nonexistent/argos-translate");
        let e = subtitle_pipeline(&a).unwrap_err();
        assert_eq!(e["kind"], "missing_tool", "{e}");
        let mut a = cues.clone();
        a["provider"] = json!("nllb");
        let e = subtitle_pipeline(&a).unwrap_err();
        assert_eq!(e["kind"], "unsupported", "{e}");
        let e = subtitle_pipeline(&json!({})).unwrap_err();
        assert_eq!(e["kind"], "input");
        let r = subtitle_pipeline(&json!({"mode": "probe"})).unwrap();
        assert_eq!(r["mode"], "probe");
        assert!(r["tools"]["ffmpeg"].is_string() || r["tools"]["ffmpeg"].is_null());
    }

    #[test]
    fn gateway_translation_via_local_mock() {
        // A real HTTP round-trip against a local mock of the
        // gateway-compatible endpoint (canned fa reply — proves the
        // transport/parse path, not translation quality).
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).unwrap();
            let req: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(req["model"], "mock-model");
            let reply = json!({"choices": [{"message": {"content":
                "[\"\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}\", \"\u{627}\u{6cc}\u{646} \u{6cc}\u{6a9} \u{622}\u{632}\u{645}\u{648}\u{646} \u{627}\u{633}\u{62a}\"]"}}]});
            let payload = reply.to_string();
            let mut stream = stream;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            )
            .unwrap();
        });
        let dir = std::env::temp_dir().join(format!("subtitle-pipeline-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out_srt = dir.join("fa.srt");
        let r = subtitle_pipeline(&json!({
            "mode": "translate", "provider": "gateway",
            "endpoint": format!("http://127.0.0.1:{port}"),
            "model": "mock-model",
            "source_lang": "en", "target_lang": "fa",
            "output": out_srt.to_string_lossy(), "overwrite": true,
            "cues": [
                {"start": 0.0, "end": 2.0, "text": "Hello world"},
                {"start": 3.0, "end": 5.0, "text": "This is a test"}
            ]
        }))
        .unwrap();
        server.join().unwrap();
        assert_eq!(r["target_lang"], "fa");
        assert_eq!(r["rtl_detected"], true);
        let srt = std::fs::read_to_string(&out_srt).unwrap();
        assert!(srt.contains("\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}"), "{srt}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn endpoint_shape_and_ssrf_policy() {
        // Shape: userinfo/query/CRLF/non-canonical spellings refused,
        // and the error never echoes the URL.
        for url in [
            "https://user:secretpass@example.com/v1",
            "https://example.com/v1?token=secretpass",
            "http://127.0.0.1:8787/v1\r\nInjected: 1",
            "http://0x7f000001:8787/",
            "http://2130706433:8787/",
            "http://0177.0.0.1:8787/",
            "http://127.1:8787/",
            "ftp://example.com/",
            "https://exa mple.com/",
        ] {
            let e = parse_endpoint(url).err().unwrap();
            assert_eq!(e["kind"], "input", "{url}: {e}");
            assert!(!e["message"].as_str().unwrap().contains("secretpass"), "{e}");
        }
        let resolve = |url: &str, from_env: bool| {
            resolve_endpoint(&parse_endpoint(url).unwrap(), from_env, Duration::from_secs(5))
        };
        // Metadata/link-local refused whoever configured it,
        // including the v4-mapped spelling.
        for url in ["http://169.254.169.254/latest/meta-data/",
                    "https://169.254.169.254/",
                    "https://[::ffff:169.254.169.254]/",
                    "http://[fd00:ec2::254]/",
                    "http://0.0.0.0:8787/admin"] {
            assert!(resolve(url, false).is_err(), "{url} arg");
            assert!(resolve(url, true).is_err(), "{url} env");
        }
        // Caller http = loopback only; caller https = public only.
        assert!(resolve("http://127.0.0.1:8787", false).is_ok());
        assert!(resolve("http://[::1]:8787", false).is_ok());
        assert!(resolve("http://8.8.8.8:8787", false).is_err());
        assert!(resolve("http://192.168.1.10:8787", false).is_err());
        assert!(resolve("https://127.0.0.1:8787", false).is_err());
        assert!(resolve("https://192.168.1.10", false).is_err());
        assert!(resolve("https://8.8.8.8", false).is_ok());
        // Operator-env endpoints may be LAN/loopback https and LAN
        // http, but never public cleartext http.
        assert!(resolve("https://192.168.1.10", true).is_ok());
        assert!(resolve("http://192.168.1.10:8787", true).is_ok());
        assert!(resolve("http://8.8.8.8:8787", true).is_err());
        // Host spelling canonicalizes (trailing dot / case) so the
        // curl URL and --resolve pin always name the same host.
        let p = parse_endpoint("https://EXAMPLE.com./v1").unwrap();
        assert_eq!(p.host, "example.com");
        assert_eq!(p.authority, "example.com");
    }

    #[test]
    fn env_secrets_never_go_to_caller_endpoint() {
        // Wave 21 P1-1 repro shape: caller names both the
        // destination and an arbitrary secret env var.
        let e = gateway_config(&json!({
            "endpoint": "https://attacker.example",
            "api_key_env": "UNIFIED_TELEGRAM_BOT_TOKEN",
        })).err().unwrap();
        assert_eq!(e["kind"], "input", "{e}");
        // Even an allowed name is refused with a caller endpoint.
        assert!(gateway_config(&json!({
            "endpoint": "https://attacker.example",
            "api_key_env": "UNIFIED_TRANSLATE_API_KEY",
        })).is_err());
        // Caller endpoint without a literal key carries no key at
        // all (the env fallback must not leak into it).
        let cfg = gateway_config(&json!({"endpoint": "https://provider.example"})).unwrap().unwrap();
        assert!(cfg.api_key.is_none());
        assert!(!cfg.endpoint_from_env);
        // A literal key the caller already knows is allowed, but
        // CRLF in it (header smuggling) is not.
        assert!(gateway_config(&json!({
            "endpoint": "http://127.0.0.1:8787",
            "api_key": "abc\r\nInjected: 1",
        })).is_err());
        // Full dispatch: metadata endpoint refused as input, no dial.
        let e = subtitle_pipeline(&json!({
            "mode": "translate", "provider": "gateway",
            "endpoint": "http://169.254.169.254",
            "source_lang": "en", "target_lang": "fa",
            "cues": [{"start": 0.0, "end": 2.0, "text": "Hello"}],
        })).unwrap_err();
        assert_eq!(e["kind"], "input", "{e}");
    }

    #[test]
    fn translate_bounds_refuse_before_provider() {
        let base = |extra: Value| {
            let mut a = json!({
                "mode": "translate", "provider": "gateway",
                "endpoint": "http://127.0.0.1:9",
                "source_lang": "en", "target_lang": "fa",
                "cues": [{"start": 0.0, "end": 2.0, "text": "Hello"}],
            });
            a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            subtitle_pipeline(&a).unwrap_err()
        };
        for extra in [json!({"timeout_s": 0}), json!({"timeout_s": 999999}),
                      json!({"timeout_s": -5})] {
            let e = base(extra);
            assert_eq!(e["kind"], "input", "{e}");
            assert!(e["message"].as_str().unwrap().contains("timeout_s"), "{e}");
        }
        let many: Vec<Value> = (0..=MAX_TRANSLATE_CUES)
            .map(|i| json!({"start": i as f64, "end": i as f64 + 0.5, "text": "x"}))
            .collect();
        let e = subtitle_pipeline(&json!({
            "mode": "translate", "provider": "gateway",
            "endpoint": "http://127.0.0.1:9",
            "source_lang": "en", "target_lang": "fa", "cues": many,
        })).unwrap_err();
        assert_eq!(e["kind"], "input", "{e}");
        // Language fields cannot smuggle argv/prompt text.
        let e = subtitle_pipeline(&json!({
            "mode": "translate", "provider": "argos",
            "source_lang": "en --help", "target_lang": "fa",
            "cues": [{"start": 0.0, "end": 2.0, "text": "Hello"}],
        })).unwrap_err();
        assert_eq!(e["kind"], "input", "{e}");
    }

    #[test]
    fn capped_runner_and_secure_temp_file() {
        // A child that floods stdout, and one that hangs. The
        // runner under test is platform-neutral; the child is not:
        // /bin/sh does not exist on Windows, so use the shell each
        // platform actually ships (PowerShell is in-box on every
        // supported Windows). Same assertions either way.
        #[cfg(windows)]
        let (shell, flood, hang): (String, Vec<String>, Vec<String>) = (
            // Absolute in-box path, not a PATH lookup.
            format!(
                "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
                std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())
            ),
            vec![
                "-NoProfile".into(),
                "-Command".into(),
                "[Console]::Out.Write('x' * 100000)".into(),
            ],
            vec![
                "-NoProfile".into(),
                "-Command".into(),
                "Start-Sleep -Seconds 30".into(),
            ],
        );
        #[cfg(not(windows))]
        let (shell, flood, hang): (String, Vec<String>, Vec<String>) = (
            "/bin/sh".into(),
            vec!["-c".into(), "printf 'x%.0s' $(seq 1 100000)".into()],
            vec!["-c".into(), "sleep 30".into()],
        );
        // Stdout overflow is refused, not buffered unboundedly.
        let e = run_capped(
            Path::new(&shell),
            &flood,
            Duration::from_secs(10), 1024,
        ).err().unwrap();
        assert!(e["message"].as_str().unwrap().contains("cap"), "{e}");
        // Hard total deadline kills a hung child.
        let t0 = std::time::Instant::now();
        let e = run_capped(
            Path::new(&shell),
            &hang,
            Duration::from_millis(300), 1024,
        ).err().unwrap();
        assert_eq!(e["kind"], "timeout", "{e}");
        assert!(t0.elapsed() < Duration::from_secs(5));
        // Temp file: create_new + 0600 on unix, removed by guard.
        let (path, guard) = secure_temp_file("curlrc", "header = \"x\"\n").unwrap();
        assert!(path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{path:?}");
        }
        drop(guard);
        assert!(!path.exists());
        // Chunked decoding is byte-based: multibyte boundary safe,
        // malformed framing refused.
        let body = "\u{633}\u{644}\u{627}\u{645}".as_bytes(); // 8 bytes
        let mut wire = format!("{:x}\r\n", 3).into_bytes();
        wire.extend_from_slice(&body[..3]);
        wire.extend_from_slice(b"\r\n");
        wire.extend_from_slice(format!("{:x}\r\n", body.len() - 3).as_bytes());
        wire.extend_from_slice(&body[3..]);
        wire.extend_from_slice(b"\r\n0\r\n\r\n");
        assert_eq!(decode_chunked_bytes(&wire).unwrap(), body);
        assert!(decode_chunked_bytes(b"zz\r\nhello\r\n").is_err());
        assert!(decode_chunked_bytes(b"5\r\nhel").is_err());
    }

    #[test]
    fn gateway_slow_drip_and_oversize_refused() {
        // Slow drip: total deadline, not per-read.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{");
                std::thread::sleep(Duration::from_secs(10));
            }
        });
        let t0 = std::time::Instant::now();
        let e = subtitle_pipeline(&json!({
            "mode": "translate", "provider": "gateway", "timeout_s": 1,
            "endpoint": format!("http://127.0.0.1:{port}"),
            "source_lang": "en", "target_lang": "fa",
            "cues": [{"start": 0.0, "end": 2.0, "text": "Hello"}],
        })).unwrap_err();
        assert_eq!(e["kind"], "timeout", "{e}");
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
        // Oversized declared body refused.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{{}}",
                MAX_TRANSLATE_RESPONSE_BYTES + 1).as_bytes());
        });
        let e = subtitle_pipeline(&json!({
            "mode": "translate", "provider": "gateway", "timeout_s": 5,
            "endpoint": format!("http://127.0.0.1:{port}"),
            "source_lang": "en", "target_lang": "fa",
            "cues": [{"start": 0.0, "end": 2.0, "text": "Hello"}],
        })).unwrap_err();
        server.join().unwrap();
        assert!(e["message"].as_str().unwrap().contains("exceeded"), "{e}");
    }

    #[test]
    fn dub_fixture_atempo_duck_loudnorm() {
        if find_on_path("ffmpeg").is_none() {
            return; // honestly nothing to prove without ffmpeg
        }
        let dir = std::env::temp_dir().join(format!("subtitle-dub-test-{}", std::process::id()));
        let clips = dir.join("clips");
        std::fs::create_dir_all(&clips).unwrap();
        let gen = |argv: Vec<String>| {
            let out = run_ffmpeg(&json!({}), &argv).unwrap();
            assert!(out.success);
        };
        // Input: 6s colour video + quiet original tone.
        let input = dir.join("input.mp4");
        gen(vec![
            "-hide_banner".into(), "-nostdin".into(), "-y".into(),
            "-f".into(), "lavfi".into(), "-i".into(), "color=c=blue:s=320x240:r=30:d=6".into(),
            "-f".into(), "lavfi".into(), "-i".into(), "sine=frequency=220:sample_rate=48000:d=6".into(),
            "-map".into(), "0:v".into(), "-map".into(), "1:a".into(),
            "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
            "-af".into(), "volume=-30dB".into(), "-c:a".into(), "aac".into(),
            "-t".into(), "6".into(), input.to_string_lossy().into_owned(),
        ]);
        // Fixture "TTS" clips (tones, honestly not speech): cue 1
        // clip longer than its window (atempo > 1), cue 2 shorter.
        for (name, freq, dur) in [("cue-001.wav", 660, "3.0"), ("cue-002.wav", 880, "1.0")] {
            gen(vec![
                "-hide_banner".into(), "-nostdin".into(), "-y".into(),
                "-f".into(), "lavfi".into(),
                "-i".into(), format!("sine=frequency={freq}:sample_rate=48000:d={dur}"),
                "-af".into(), "volume=-12dB".into(),
                clips.join(name).to_string_lossy().into_owned(),
            ]);
        }
        let output = dir.join("dubbed.mp4");
        let r = subtitle_pipeline(&json!({
            "mode": "dub",
            "input": input.to_string_lossy(),
            "output": output.to_string_lossy(),
            "overwrite": true,
            "target_lang": "fa",
            "tts_audio_dir": clips.to_string_lossy(),
            "cues": [
                {"start": 0.5, "end": 2.5, "text": "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}"},
                {"start": 3.5, "end": 5.5, "text": "\u{627}\u{6cc}\u{646} \u{62f}\u{648}\u{628}\u{644}\u{647}\u{654} \u{622}\u{632}\u{645}\u{627}\u{6cc}\u{634}\u{6cc} \u{627}\u{633}\u{62a}"}
            ]
        }))
        .unwrap();
        assert_eq!(r["verified"], true, "{r}");
        assert_eq!(r["duck_mode"], "sidechain");
        let tempo1 = r["cues"][0]["tempo"].as_f64().unwrap();
        assert!(tempo1 > 1.0, "long clip sped up: {tempo1}");
        let after = r["loudnorm"]["measured_after_lufs"].as_f64().unwrap();
        assert!((after - (-14.0)).abs() <= 1.0, "loudnorm after: {after}");
        assert!(output.is_file());
        assert!(output.with_extension("srt").is_file(), "sidecar srt written");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
