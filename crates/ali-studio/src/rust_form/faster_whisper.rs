//! Rust-form faster-whisper transcribe driver for Ali Studio.
//!
//! Shape (subprocess, draft only):
//!   input media -> ffmpeg extract 16 kHz mono s16le WAV
//!             -> python3 transcribe.py (faster-whisper, cpu/int8)
//!             -> segments JSON -> SRT for the already-merged `caption` tool.
//!
//! Timing rule: every segment is flagged `timing: "rough"`. faster-whisper
//! word timestamps come from the decoder, not from an alignment model like
//! WhisperX's wav2vec2 alignment, so they must never be treated as
//! word-exact. Plain Whisper has the same weakness; WhisperX stays the
//! primary caption source when word-level trust is needed.
//!
//! Honest refusals: a model path that does not exist locally is
//! `MissingTool` — this driver never downloads a model. No model weights
//! were downloaded in this VM; `transcribe` in Ali Studio stays
//! `Unsupported` until an owner-approved model exists.

use std::path::Path;

/// DEDUP (Agent U merge): the work-dir `DriverError` enum (7 MCP
/// kinds, with its `Display`/`Error` impls) is dropped — the name
/// clashes with the crate's `driver_common::DriverError`, which is
/// the single error type. `DriverError` is kept as an alias so
/// existing call sites keep working. The work-dir `FwWord`
/// (`{start_ms, end_ms, word}`) is a genuinely different shape from
/// the shared `FwWord`, so it is kept under its own name, `FwWord`.
pub use crate::driver_common::DriverError;

/// Timing trust for a segment. faster-whisper only ever produces `Rough`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TimingKind {
    Rough,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FwWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub word: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub timing: TimingKind,
    pub words: Vec<FwWord>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Transcript {
    pub model: String,
    pub language: String,
    pub segments: Vec<Segment>,
}

/// ffmpeg args to extract a 16 kHz mono s16le WAV for the transcriber.
pub fn extract_wav_args(input: &str, out_wav: &str) -> Vec<String> {
    vec![
        "-y".into(),
        "-i".into(),
        input.into(),
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        "16000".into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        out_wav.into(),
    ]
}

/// Build the sidecar command. Refuses when the model path does not exist
/// locally — a model name that is not cached would make faster-whisper
/// download it, which this driver must never trigger on its own.
pub fn transcribe_command(
    python: &str,
    sidecar: &str,
    model: &str,
    wav: &str,
    lang: Option<&str>,
    out_json: &str,
) -> super::Result<Vec<String>> {
    if !Path::new(model).exists() {
        return Err(DriverError::MissingTool(format!(
            "faster-whisper model not present locally: {model} (no download; owner approval needed)"
        )));
    }
    if !Path::new(wav).exists() {
        return Err(DriverError::Input(format!("wav input not found: {wav}")));
    }
    let mut cmd = vec![
        python.to_string(),
        sidecar.to_string(),
        "--model".to_string(),
        model.to_string(),
        "--wav".to_string(),
        wav.to_string(),
        "--out".to_string(),
        out_json.to_string(),
    ];
    if let Some(l) = lang {
        cmd.push("--lang".to_string());
        cmd.push(l.to_string());
    }
    Ok(cmd)
}

// --- minimal JSON parsing (std-only; the sidecar JSON is small) ---

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        if let Json::Obj(pairs) = self {
            pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    fn as_f64(&self) -> Option<f64> {
        if let Json::Num(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    fn as_arr(&self) -> Option<&[Json]> {
        if let Json::Arr(a) = self {
            Some(a)
        } else {
            None
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.pos += 1;
        }
    }

    fn parse(&mut self) -> super::Result<Json> {
        self.ws();
        let v = self.value()?;
        self.ws();
        if self.pos != self.bytes.len() {
            return Err(DriverError::Input("trailing bytes after JSON value".into()));
        }
        Ok(v)
    }

    fn value(&mut self) -> super::Result<Json> {
        self.ws();
        match self.bytes.get(self.pos) {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.lit("true", Json::Bool(true)),
            Some(b'f') => self.lit("false", Json::Bool(false)),
            Some(b'n') => self.lit("null", Json::Null),
            Some(c) if *c == b'-' || c.is_ascii_digit() => self.number(),
            _ => Err(DriverError::Input("unexpected character in JSON".into())),
        }
    }

    fn lit(&mut self, word: &str, v: Json) -> super::Result<Json> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(v)
        } else {
            Err(DriverError::Input(format!("bad literal, expected {word}")))
        }
    }

    fn number(&mut self) -> super::Result<Json> {
        let start = self.pos;
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
            )
        {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| DriverError::Input("bad number encoding".into()))?;
        s.parse::<f64>()
            .map(Json::Num)
            .map_err(|_| DriverError::Input(format!("bad number: {s}")))
    }

    fn string(&mut self) -> super::Result<String> {
        // assumes current byte is '"'
        self.pos += 1;
        let mut out = String::new();
        loop {
            let b = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| DriverError::Input("unterminated string".into()))?;
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| DriverError::Input("bad escape".into()))?;
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'u' => {
                            let hex = std::str::from_utf8(
                                self.bytes
                                    .get(self.pos..self.pos + 4)
                                    .ok_or_else(|| DriverError::Input("bad \\u escape".into()))?,
                            )
                            .map_err(|_| DriverError::Input("bad \\u escape".into()))?;
                            let cp = u32::from_str_radix(hex, 16)
                                .map_err(|_| DriverError::Input("bad \\u escape".into()))?;
                            self.pos += 4;
                            out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                        }
                        _ => {
                            return Err(DriverError::Input("unknown escape".into()));
                        }
                    }
                }
                _ => {
                    // UTF-8: collect the full char from the raw bytes.
                    let rest = &self.bytes[self.pos - 1..];
                    let s = std::str::from_utf8(rest)
                        .map_err(|_| DriverError::Input("bad utf-8 in string".into()))?;
                    let ch = s
                        .chars()
                        .next()
                        .ok_or_else(|| DriverError::Input("empty string tail".into()))?;
                    self.pos += ch.len_utf8() - 1;
                    out.push(ch);
                }
            }
        }
    }

    fn object(&mut self) -> super::Result<Json> {
        self.pos += 1; // '{'
        let mut pairs = Vec::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(Json::Obj(pairs));
        }
        loop {
            self.ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err(DriverError::Input("expected object key".into()));
            }
            let key = self.string()?;
            self.ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(DriverError::Input("expected ':' in object".into()));
            }
            self.pos += 1;
            let v = self.value()?;
            pairs.push((key, v));
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(pairs));
                }
                _ => return Err(DriverError::Input("expected ',' or '}'".into())),
            }
        }
    }

    fn array(&mut self) -> super::Result<Json> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(DriverError::Input("expected ',' or ']'".into())),
            }
        }
    }
}

fn secs_to_ms(v: f64) -> u64 {
    (v * 1000.0).round().max(0.0) as u64
}

/// Parse sidecar JSON into a Transcript. Every segment is `timing: Rough`.
pub fn parse_transcript(json: &str) -> super::Result<Transcript> {
    let root = Parser::new(json).parse()?;
    let model = root
        .get("model")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    let language = root
        .get("language")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    let mut segments = Vec::new();
    if let Some(arr) = root.get("segments").and_then(Json::as_arr) {
        for item in arr {
            let start = item
                .get("start")
                .and_then(Json::as_f64)
                .ok_or_else(|| DriverError::Input("segment missing start".into()))?;
            let end = item
                .get("end")
                .and_then(Json::as_f64)
                .ok_or_else(|| DriverError::Input("segment missing end".into()))?;
            let text = item
                .get("text")
                .and_then(Json::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let mut words = Vec::new();
            if let Some(warr) = item.get("words").and_then(Json::as_arr) {
                for w in warr {
                    let ws = w.get("start").and_then(Json::as_f64).unwrap_or(start);
                    let we = w.get("end").and_then(Json::as_f64).unwrap_or(end);
                    let word = w
                        .get("word")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    words.push(FwWord {
                        start_ms: secs_to_ms(ws),
                        end_ms: secs_to_ms(we),
                        word,
                    });
                }
            }
            segments.push(Segment {
                start_ms: secs_to_ms(start),
                end_ms: secs_to_ms(end),
                text,
                timing: TimingKind::Rough,
                words,
            });
        }
    }
    Ok(Transcript {
        model,
        language,
        segments,
    })
}

fn srt_time(ms: u64) -> String {
    let h = ms / 3_600_000;
    let m = (ms % 3_600_000) / 60_000;
    let s = (ms % 60_000) / 1000;
    let rem = ms % 1000;
    format!("{h:02}:{m:02}:{s:02},{rem:03}")
}

/// Render a Transcript as SRT text for the merged `caption` tool.
pub fn srt_from_transcript(t: &Transcript) -> String {
    let mut out = String::new();
    for (i, seg) in t.segments.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            srt_time(seg.start_ms),
            srt_time(seg.end_ms),
            seg.text
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "model": "base", "language": "fa", "language_probability": 0.99,
        "segments": [
            {"start": 0.0, "end": 2.4, "text": "\u0633\u0644\u0627\u0645 \u062f\u0646\u06cc\u0627",
             "words": [{"start": 0.0, "end": 0.8, "word": "\u0633\u0644\u0627\u0645"},
                       {"start": 0.8, "end": 2.4, "word": "\u062f\u0646\u06cc\u0627"}]},
            {"start": 3.0, "end": 5.0, "text": "\u0627\u06cc\u0646 \u06cc\u06a9 \u062a\u0633\u062a \u0627\u0633\u062a", "words": []}
        ]
    }"#;

    #[test]
    fn parses_segments_and_flags_timing_rough() {
        let t = parse_transcript(SAMPLE).unwrap();
        assert_eq!(t.language, "fa");
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.segments[0].timing, TimingKind::Rough);
        assert_eq!(t.segments[0].start_ms, 0);
        assert_eq!(t.segments[0].end_ms, 2400);
        assert_eq!(t.segments[0].text, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}");
        assert_eq!(t.segments[0].words.len(), 2);
        assert_eq!(t.segments[0].words[0].word, "\u{633}\u{644}\u{627}\u{645}");
        assert_eq!(t.segments[1].timing, TimingKind::Rough);
    }

    #[test]
    fn srt_output_matches_expected() {
        let t = parse_transcript(SAMPLE).unwrap();
        let srt = srt_from_transcript(&t);
        assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:02,400\n\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}\n\n"));
        assert!(srt.contains("2\n00:00:03,000 --> 00:00:05,000\n\u{627}\u{6cc}\u{646} \u{6cc}\u{6a9} \u{62a}\u{633}\u{62a} \u{627}\u{633}\u{62a}\n"));
    }

    #[test]
    fn missing_model_is_refused_not_downloaded() {
        let err = transcribe_command(
            "python3",
            "transcribe.py",
            "/nonexistent/models/base",
            "/tmp/x.wav",
            Some("fa"),
            "/tmp/out.json",
        )
        .unwrap_err();
        assert!(matches!(err, DriverError::MissingTool(_)));
    }

    #[test]
    fn missing_wav_is_input_error() {
        // model path must exist for this branch: use the crate dir itself.
        let err = transcribe_command(
            "python3",
            "transcribe.py",
            ".",
            "/nonexistent/x.wav",
            None,
            "/tmp/out.json",
        )
        .unwrap_err();
        assert!(matches!(err, DriverError::Input(_)));
    }

    #[test]
    fn malformed_json_is_input_error() {
        assert!(parse_transcript("{not json").is_err());
        assert!(parse_transcript("").is_err());
    }

    #[test]
    fn extract_wav_args_are_16k_mono() {
        let args = extract_wav_args("in.mp4", "out.wav");
        assert!(args.contains(&"-ar".to_string()));
        assert!(args.contains(&"16000".to_string()));
        assert!(args.contains(&"-ac".to_string()));
        assert!(args.contains(&"1".to_string()));
        assert!(args.contains(&"pcm_s16le".to_string()));
    }
}

/// CLI request for one faster-whisper draft transcription.
/// The model is a LOCAL path only — a missing model is
/// `MissingTool`, never downloaded. The sidecar defaults to the
/// work-dir script (`ALI_STUDIO_FW_SIDECAR` overrides) and the
/// Python defaults to the work-dir venv that has faster-whisper
/// 1.2.1 installed (`ALI_STUDIO_FW_PYTHON` overrides).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct TranscribeFastRequest {
    /// Input media path (ffmpeg extracts 16 kHz mono WAV from it).
    pub input: String,
    /// Local faster-whisper model path (e.g. models/base).
    pub model: String,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub python: Option<String>,
    #[serde(default)]
    pub sidecar: Option<String>,
    #[serde(default)]
    pub timeout_secs: u64,
    #[serde(default)]
    pub out_srt: Option<String>,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

/// Result of one faster-whisper draft transcription. Every
/// segment is `timing: "rough"` — decoder word timestamps, NOT
/// WhisperX alignment timestamps; never treat them as word-exact.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TranscribeFastResult {
    pub command: Vec<String>,
    pub transcript: Transcript,
    pub srt: String,
}

/// Run the faster-whisper draft driver end to end: ffmpeg extracts
/// a 16 kHz mono WAV -> the python sidecar runs faster-whisper
/// (CPU, int8) -> the segments JSON is parsed -> SRT is rendered
/// for the merged `caption` tool. Refuses `MissingTool` when the
/// model path does not exist locally, when the sidecar is missing,
/// or when the sidecar exits 2 (model load / transcribe failure);
/// refuses `Input` when the WAV is missing. Nothing is downloaded.
/// Rust-form workflow shape, NOT a port of faster-whisper's code.
pub fn run_transcribe_fast(req: TranscribeFastRequest) -> super::Result<TranscribeFastResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "transcribe-fast", req.execute_real,
        "transcription needs faster-whisper model weights (none downloaded; owner decision pending)")?;
    let tag = format!(
        "ali-studio-fw-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let dir = std::env::temp_dir().join(&tag);
    std::fs::create_dir_all(&dir).map_err(|e| {
        DriverError::Input(format!("cannot create temp dir {}: {e}", dir.display()))
    })?;
    let result = run_transcribe_fast_in(&req, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    let result = result?;
    if let Some(srt_path) = &req.out_srt {
        std::fs::write(srt_path, &result.srt)
            .map_err(|e| DriverError::Input(format!("cannot write SRT {srt_path}: {e}")))?;
    }
    Ok(result)
}

fn run_transcribe_fast_in(
    req: &TranscribeFastRequest,
    dir: &std::path::Path,
) -> super::Result<TranscribeFastResult> {
    let python = match &req.python {
        Some(p) => p.clone(),
        None => match std::env::var("ALI_STUDIO_FW_PYTHON") {
            Ok(p) if !p.is_empty() => p,
            _ => {
                let venv = crate::driver_common::venv_program(
                    std::path::Path::new("work/per-tool/faster-whisper/venv"),
                    "python",
                );
                if venv.exists() {
                    venv.to_string_lossy().into_owned()
                } else {
                    crate::driver_common::python_program()
                }
            }
        },
    };
    let sidecar = match &req.sidecar {
        Some(s) => s.clone(),
        None => match std::env::var("ALI_STUDIO_FW_SIDECAR") {
            Ok(s) if !s.is_empty() => s,
            _ => "work/per-tool/faster-whisper/transcribe.py".to_string(),
        },
    };
    if !std::path::Path::new(&sidecar).exists() {
        return Err(DriverError::MissingTool(format!(
            "faster-whisper sidecar not found: {sidecar}"
        )));
    }
    let wav = dir.join("in.wav");
    let wav_str = wav.to_string_lossy().to_string();
    let out_json = dir.join("segments.json");
    let out_json_str = out_json.to_string_lossy().to_string();
    let wav_args = extract_wav_args(&req.input, &wav_str);
    let (code, _out, err) =
        crate::driver_common::run_with_timeout("ffmpeg", &wav_args, None, 120, None)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg WAV extract failed (exit {code}): {}",
            err.trim()
        )));
    }
    let command = transcribe_command(
        &python,
        &sidecar,
        &req.model,
        &wav_str,
        req.lang.as_deref(),
        &out_json_str,
    )?;
    let timeout = if req.timeout_secs == 0 {
        600
    } else {
        req.timeout_secs
    };
    let (code, _out, err) =
        crate::driver_common::run_with_timeout(&command[0], &command[1..], None, timeout, None)?;
    if code != 0 {
        return Err(DriverError::MissingTool(format!(
            "faster-whisper sidecar exited {code} (model load/transcribe failed; no download attempted): {}",
            err.trim()
        )));
    }
    let json = std::fs::read_to_string(&out_json).map_err(|e| {
        DriverError::Input(format!(
            "cannot read sidecar output {}: {e}",
            out_json.display()
        ))
    })?;
    let transcript = parse_transcript(&json)?;
    let srt = srt_from_transcript(&transcript);
    Ok(TranscribeFastResult {
        command,
        transcript,
        srt,
    })
}
