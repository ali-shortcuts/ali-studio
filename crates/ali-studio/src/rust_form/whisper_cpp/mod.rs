//! The whisper.cpp subprocess driver.
//!
//! All facts about `whisper-cli` flags and the `-ojf` JSON shape come
//! from plain reading of `examples/cli/cli.cpp` (2026-12-02, HEAD
//! 1978877). Verified flags:
//!
//! ```text
//! -m / --model <path>        ggml model file (required)
//! -f / --file <path>         16-bit WAV input (may repeat)
//! -l / --language <code>     e.g. fa, en, auto (lowercased by the CLI)
//! -t / --threads <n>
//! -oj  / --output-json       write <out>.json (segments)
//! -ojf / --output-json-full  + per-token "tokens" array
//! -osrt / --output-srt       write <out>.srt
//! -ovtt / --output-vtt       write <out>.vtt
//! -owts / --output-words     word timestamps file
//! -of  / --output-file <p>   output stem
//! -sow / --split-on-word     split segments on word boundaries
//! -di  / --diarize           speaker labels (needs stereo input)
//! -tdrz/ --tinydiarize       local diarization (needs -tdrz model)
//! --vad                      VAD pre-processing (needs --vad-model)
//! -nf  / --no-fallback       disable fallback on failure
//! -np  / --no-prints         quiet
//! ```
//!
//! `-ojf` JSON shape (verified in cli.cpp `output_json`):
//! ```json
//! { "transcription": [
//!   { "timestamps": {"from": "00:00:00,000", "to": "00:00:01,500"},
//!     "offsets":    {"from": 0, "to": 1500},
//!     "text": " ...",
//!     "tokens": [ {"text": "...", "timestamps": {"from": "...", "to": "..."},
//!                   "offsets": {"from": 0, "to": 0},
//!                   "id": 123, "p": 0.9, "t_dtw_start": -1, "t_dtw": -1 } ] }
//! ]}
//! ```
//! Token `timestamps` are written ONLY when the token has timestamps
//! (`t0 > -1 && t1 > -1`); a token without them has no word timing.
//! `offsets` are milliseconds. Segment text is the raw decoder text
//! (leading space included) — this driver trims it for SRT output.

use crate::rust_form::whisper_cpp::json::parse as parse_json;
pub mod json;

use crate::driver_common::DriverError;
use crate::rust_form::{Result, Word};
use std::path::{Path, PathBuf};
use std::process::Command;

/// One transcribed segment (one `-ojf` transcription entry).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WhisperSegment {
    /// Segment start, milliseconds (from `offsets.from`).
    pub start_ms: u64,
    /// Segment end, milliseconds (from `offsets.to`).
    pub end_ms: u64,
    /// Segment text, trimmed.
    pub text: String,
    /// Per-token words. Empty when the model gave no token
    /// timestamps — timing is then segment-level only, `timing: "rough"`.
    pub words: Vec<Word>,
    /// `"word"` when every word has timestamps, `"rough"` otherwise.
    pub timing: &'static str,
}

/// Language for transcription.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Language {
    /// `auto` — let Whisper detect the language.
    Auto,
    /// ISO 639-1 code, e.g. `"fa"`, `"en"`.
    Code(String),
}

impl Language {
    fn as_flag(&self) -> String {
        match self {
            Language::Auto => "auto".to_string(),
            Language::Code(c) => c.to_lowercase(),
        }
    }
}

/// Options for one transcription run.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TranscribeOptions {
    /// Path to `whisper-cli` (or just `"whisper-cli"` on PATH).
    /// Resolved via `ALI_STUDIO_WHISPER_CPP` if not set here.
    pub binary: Option<PathBuf>,
    /// Path to a ggml model file, e.g. `models/ggml-base.bin`.
    /// Resolved via `ALI_STUDIO_WHISPER_MODEL` if not set here.
    pub model: Option<PathBuf>,
    pub language: Language,
    /// Split segments on word boundaries (`-sow`).
    pub split_on_word: bool,
    /// Threads (`-t`). 0 = let whisper.cpp decide.
    pub threads: usize,
    /// Hard timeout for the whole run, seconds. 0 = 600.
    pub timeout_secs: u64,
}

impl Default for TranscribeOptions {
    fn default() -> Self {
        TranscribeOptions {
            binary: None,
            model: None,
            language: Language::Auto,
            split_on_word: true,
            threads: 0,
            timeout_secs: 600,
        }
    }
}

/// The planned command + checks for one run. Built by
/// [`transcribe_plan`] without executing anything.
#[derive(Debug, Clone)]
pub struct TranscribePlan {
    /// Full argv for `whisper-cli` (argv[0] is the binary).
    pub argv: Vec<String>,
    /// The 16 kHz mono WAV the CLI will read.
    pub wav_path: PathBuf,
    /// The `-of` output stem; `<stem>.json` is the `-ojf` output.
    pub out_stem: PathBuf,
    /// Model file that will be used.
    pub model: PathBuf,
}

/// ggml model sizes from whisper.cpp `models/README.md`
/// (2026-12-02). Used only for the pre-flight disk/memory note.
pub fn model_size_mib(name: &str) -> Option<u64> {
    match name {
        "tiny" | "tiny.en" => Some(75),
        "base" | "base.en" => Some(142),
        "small" | "small.en" | "small.en-tdrz" => Some(466),
        "medium" | "medium.en" => Some(1536),
        "large-v1" | "large-v2" | "large-v3" => Some(2969),
        "large-v2-q5_0" | "large-v3-q5_0" => Some(1126),
        "large-v3-turbo" => Some(1536),
        "large-v3-turbo-q5_0" => Some(547),
        _ => None,
    }
}

/// Default model Ali Studio should ask for first: `base` — the
/// smallest multilingual model (142 MiB). `.en` models are
/// English-only and are refused for non-English languages.
pub fn default_model_name() -> &'static str {
    "base"
}

/// Locate the `whisper-cli` binary. Env var wins, then the given
/// path, then `whisper-cli` on PATH. Returns `MissingTool` when
/// nothing is found — the binary is never built or downloaded here.
pub fn locate_binary(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Ok(env) = std::env::var("ALI_STUDIO_WHISPER_CPP") {
        let p = PathBuf::from(&env);
        if p.exists() {
            return Ok(p);
        }
        return Err(DriverError::MissingTool(format!(
            "ALI_STUDIO_WHISPER_CPP points at missing binary: {}",
            env
        )));
    }
    if let Some(p) = explicit {
        if p.exists() {
            return Ok(p.to_path_buf());
        }
        return Err(DriverError::MissingTool(format!(
            "whisper-cli binary not found: {}",
            p.display()
        )));
    }
    // PATH lookup without spawning a shell: try `which` semantics by
    // hand over PATH entries.
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            let cand = Path::new(dir).join("whisper-cli");
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    Err(DriverError::MissingTool("whisper-cli not found: set ALI_STUDIO_WHISPER_CPP or build whisper.cpp (cmake -B build && cmake --build build -j --config Release)".to_string(),
    ))
}

/// Locate the ggml model file. Env var wins, then the given path.
/// The file is never downloaded here — weights need owner approval.
pub fn locate_model(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Ok(env) = std::env::var("ALI_STUDIO_WHISPER_MODEL") {
        let p = PathBuf::from(&env);
        if p.is_file() {
            return Ok(p);
        }
        return Err(DriverError::MissingTool(format!(
            "ALI_STUDIO_WHISPER_MODEL points at missing model file: {}",
            env
        )));
    }
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        return Err(DriverError::MissingTool(format!(
                "whisper ggml model file not found: {}. Download needs owner approval (e.g. base 142 MiB: ./models/download-ggml-model.sh base)",
                p.display()
            ),
        ));
    }
    Err(DriverError::MissingTool("no whisper model configured: set ALI_STUDIO_WHISPER_MODEL to a ggml model file (e.g. ggml-base.bin, 142 MiB)".to_string(),
    ))
}

/// Validate a request before any work: `.en` models are English-only.
/// A `.en` model + a non-English language is an `Input` error, never
/// a silent wrong-language run.
pub fn check_request(opts: &TranscribeOptions) -> Result<()> {
    if let Language::Code(code) = &opts.language {
        if code.to_lowercase() != "en" {
            if let Some(model) = &opts.model {
                if let Some(name) = model.file_name().and_then(|n| n.to_str()) {
                    if name.contains(".en") {
                        return Err(DriverError::Input(format!(
                                "model '{}' is English-only (.en) but language is '{}'; use a multilingual model (e.g. ggml-base.bin)",
                                name, code
                            ),
                        ));
                    }
                }
            }
            if let Ok(env) = std::env::var("ALI_STUDIO_WHISPER_MODEL") {
                if env.contains(".en") {
                    return Err(DriverError::Input(format!(
                            "model '{}' is English-only (.en) but language is '{}'; use a multilingual model",
                            env, code
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Build the exact `whisper-cli` argv for a run. Pure function —
/// no process is started. `wav` must already be 16 kHz mono s16le
/// (see [`wav_extract_args`]).
pub fn build_args(
    binary: &Path,
    model: &Path,
    wav: &Path,
    out_stem: &Path,
    opts: &TranscribeOptions,
) -> Vec<String> {
    let mut argv = vec![binary.to_string_lossy().into_owned()];
    argv.push("-m".to_string());
    argv.push(model.to_string_lossy().into_owned());
    argv.push("-f".to_string());
    argv.push(wav.to_string_lossy().into_owned());
    argv.push("-l".to_string());
    argv.push(opts.language.as_flag());
    if opts.threads > 0 {
        argv.push("-t".to_string());
        argv.push(opts.threads.to_string());
    }
    if opts.split_on_word {
        argv.push("-sow".to_string());
    }
    argv.push("-ojf".to_string());
    argv.push("-of".to_string());
    argv.push(out_stem.to_string_lossy().into_owned());
    argv.push("-np".to_string());
    argv
}

/// FFmpeg argv that converts any input to the 16-bit WAV
/// whisper-cli requires (`-ar 16000 -ac 1 -c:a pcm_s16le`), per the
/// whisper.cpp README. Pure function — nothing is run.
pub fn wav_extract_args(input: &Path, wav_out: &Path) -> Vec<String> {
    vec![
        "ffmpeg".to_string(),
        "-y".to_string(),
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-ar".to_string(),
        "16000".to_string(),
        "-ac".to_string(),
        "1".to_string(),
        "-c:a".to_string(),
        "pcm_s16le".to_string(),
        wav_out.to_string_lossy().into_owned(),
    ]
}

/// Full pre-flight: validate the request, locate binary + model,
/// and return the plan. No process is started here.
pub fn transcribe_plan(
    wav: &Path,
    out_stem: &Path,
    opts: &TranscribeOptions,
) -> Result<TranscribePlan> {
    check_request(opts)?;
    let binary = locate_binary(opts.binary.as_deref())?;
    let model = locate_model(opts.model.as_deref())?;
    let argv = build_args(&binary, &model, wav, out_stem, opts);
    Ok(TranscribePlan {
        argv,
        wav_path: wav.to_path_buf(),
        out_stem: out_stem.to_path_buf(),
        model,
    })
}

/// Parse a whisper-cli `-ojf` JSON document into segments.
///
/// `offsets` (milliseconds) are authoritative; `timestamps` strings
/// are ignored. Tokens without timestamps contribute no word — the
/// segment's `timing` is then `"rough"` and words stay empty, never
/// guessed.
pub fn parse_ojf(text: &str) -> Result<Vec<WhisperSegment>> {
    let doc = parse_json(text)
        .map_err(|e| DriverError::Input(format!("invalid whisper-cli -ojf JSON: {}", e)))?;
    let mut segments = Vec::new();
    let arr = doc
        .get("transcription")
        .and_then(|v| v.as_arr())
        .ok_or_else(|| {
            DriverError::Input("whisper-cli -ojf JSON has no 'transcription' array".to_string())
        })?;
    for entry in arr {
        let offsets = entry.get("offsets");
        let start_ms = offsets
            .and_then(|o| o.get("from"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .max(0) as u64;
        let end_ms = offsets
            .and_then(|o| o.get("to"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .max(0) as u64;
        let text = entry
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let mut words = Vec::new();
        let mut all_words_timed = true;
        if let Some(tokens) = entry.get("tokens").and_then(|v| v.as_arr()) {
            for tok in tokens {
                let wtext = tok.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let toff = tok.get("offsets");
                match (
                    toff.and_then(|o| o.get("from")).and_then(|v| v.as_i64()),
                    toff.and_then(|o| o.get("to")).and_then(|v| v.as_i64()),
                ) {
                    (Some(s), Some(e)) if s >= 0 && e >= s => words.push(Word {
                        start_ms: s as u64,
                        end_ms: e as u64,
                        text: wtext.to_string(),
                        is_filler: false,
                        is_restart: false,
                        is_repeat: false,
                    }),
                    _ => {
                        // Token without timestamps: it exists in the
                        // text but has no timing. Mark the segment
                        // rough instead of inventing a time.
                        all_words_timed = false;
                    }
                }
            }
        } else {
            all_words_timed = false;
        }
        // A segment whose tokens are all punctuation/whitespace with
        // no timing still counts as rough; an empty token list means
        // no word timing at all.
        let timing = if !words.is_empty() && all_words_timed {
            "word"
        } else {
            "rough"
        };
        segments.push(WhisperSegment {
            start_ms,
            end_ms,
            text,
            words,
            timing,
        });
    }
    Ok(segments)
}

/// Render segments as SRT (the format Ali Studio's merged `caption`
/// tool already burns/muxes). Timestamps are `HH:MM:SS,mmm`.
pub fn to_srt(segments: &[WhisperSegment]) -> String {
    let mut out = String::new();
    for (i, seg) in segments.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            fmt_srt_time(seg.start_ms),
            fmt_srt_time(seg.end_ms),
            seg.text
        ));
    }
    out
}

fn fmt_srt_time(ms: u64) -> String {
    let h = ms / 3_600_000;
    let m = (ms % 3_600_000) / 60_000;
    let s = (ms % 60_000) / 1_000;
    let milli = ms % 1_000;
    format!("{:02}:{:02}:{:02},{:03}", h, m, s, milli)
}

/// Run one transcription end-to-end (blocking): extract the WAV with
/// FFmpeg, run `whisper-cli`, parse the `-ojf` JSON. Returns
/// `MissingTool` when the binary or the model file is absent —
/// nothing is downloaded. The caller owns timeout/cancellation;
/// pass a pre-checked plan or use [`transcribe_plan`] first.
pub fn transcribe(
    input: &Path,
    wav_tmp: &Path,
    out_stem: &Path,
    opts: &TranscribeOptions,
) -> Result<Vec<WhisperSegment>> {
    let plan = transcribe_plan(wav_tmp, out_stem, opts)?;
    // 1. FFmpeg: any input -> 16 kHz mono s16le WAV.
    let wav_args = wav_extract_args(input, wav_tmp);
    let wav_status = Command::new(&wav_args[0])
        .args(&wav_args[1..])
        .output()
        .map_err(|e| DriverError::FfmpegError(format!("failed to run ffmpeg: {}", e)))?;
    if !wav_status.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg wav extract failed: {}",
            String::from_utf8_lossy(&wav_status.stderr).trim()
        )));
    }
    // 2. whisper-cli.
    let cli_status = Command::new(&plan.argv[0])
        .args(&plan.argv[1..])
        .output()
        .map_err(|e| DriverError::MissingTool(format!("failed to run whisper-cli: {}", e)))?;
    if !cli_status.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "whisper-cli failed (exit {:?}): {}",
            cli_status.status.code(),
            String::from_utf8_lossy(&cli_status.stderr).trim()
        )));
    }
    // 3. Parse <out_stem>.json.
    let json_path = out_stem.with_extension("json");
    let text = std::fs::read_to_string(&json_path).map_err(|e| {
        DriverError::NotMeasured(format!(
            "whisper-cli produced no {}: {}",
            json_path.display(),
            e
        ))
    })?;
    parse_ojf(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ojf() -> &'static str {
        r#"{"systeminfo":"n_threads = 4","transcription":[
          {"timestamps":{"from":"00:00:00,000","to":"00:00:01,500"},"offsets":{"from":0,"to":1500},"text":" hello world","tokens":[
            {"text":" hello","timestamps":{"from":"00:00:00,200","to":"00:00:00,700"},"offsets":{"from":200,"to":700},"id":123,"p":0.9,"t_dtw_start":-1,"t_dtw":-1},
            {"text":" world","timestamps":{"from":"00:00:00,800","to":"00:00:01,400"},"offsets":{"from":800,"to":1400},"id":456,"p":0.8,"t_dtw_start":-1,"t_dtw":-1}]},
          {"timestamps":{"from":"00:00:02,000","to":"00:00:03,000"},"offsets":{"from":2000,"to":3000},"text":" no timing here","tokens":[
            {"text":" no","id":789,"p":0.5,"t_dtw_start":-1,"t_dtw":-1}]}
        ]}"#
    }

    #[test]
    fn parses_segments_and_word_timings() {
        let segs = parse_ojf(sample_ojf()).unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].start_ms, 0);
        assert_eq!(segs[0].end_ms, 1500);
        assert_eq!(segs[0].text, "hello world");
        assert_eq!(segs[0].timing, "word");
        assert_eq!(segs[0].words.len(), 2);
        assert_eq!(segs[0].words[0].start_ms, 200);
        assert_eq!(segs[0].words[1].text, " world");
        // Second segment: token without timestamps -> rough, no words.
        assert_eq!(segs[1].timing, "rough");
        assert!(segs[1].words.is_empty());
        assert_eq!(segs[1].text, "no timing here");
    }

    #[test]
    fn rejects_json_without_transcription() {
        assert!(parse_ojf("{}").is_err());
        assert!(parse_ojf("not json").is_err());
    }

    #[test]
    fn argv_shape_matches_documented_flags() {
        let opts = TranscribeOptions {
            binary: Some(PathBuf::from("/opt/whisper-cli")),
            model: Some(PathBuf::from("models/ggml-base.bin")),
            language: Language::Code("fa".to_string()),
            ..Default::default()
        };
        let argv = build_args(
            Path::new("/opt/whisper-cli"),
            Path::new("models/ggml-base.bin"),
            Path::new("in.wav"),
            Path::new("out"),
            &opts,
        );
        assert_eq!(
            argv,
            vec![
                "/opt/whisper-cli",
                "-m",
                "models/ggml-base.bin",
                "-f",
                "in.wav",
                "-l",
                "fa",
                "-sow",
                "-ojf",
                "-of",
                "out",
                "-np",
            ]
        );
        assert!(!argv.iter().any(|a| a == "-osrt")); // SRT is Ali Studio's job
    }

    #[test]
    fn en_model_refused_for_persian() {
        let opts = TranscribeOptions {
            model: Some(PathBuf::from("models/ggml-base.en.bin")),
            language: Language::Code("fa".to_string()),
            ..Default::default()
        };
        let err = check_request(&opts).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn multilingual_model_ok_for_persian() {
        let opts = TranscribeOptions {
            model: Some(PathBuf::from("models/ggml-base.bin")),
            language: Language::Code("fa".to_string()),
            ..Default::default()
        };
        assert!(check_request(&opts).is_ok());
    }

    #[test]
    fn missing_binary_and_model_are_missing_tool() {
        std::env::remove_var("ALI_STUDIO_WHISPER_CPP");
        std::env::remove_var("ALI_STUDIO_WHISPER_MODEL");
        let err = locate_binary(Some(Path::new("/nonexistent/whisper-cli"))).unwrap_err();
        assert_eq!(err.mcp_kind(), "missing_tool");
        let err = locate_model(Some(Path::new("/nonexistent/ggml-base.bin"))).unwrap_err();
        assert_eq!(err.mcp_kind(), "missing_tool");
        assert!(err.message().contains("owner approval"));
    }

    #[test]
    fn wav_extract_is_16k_mono_s16le() {
        let args = wav_extract_args(Path::new("in.mp3"), Path::new("out.wav"));
        assert_eq!(
            args,
            vec![
                "ffmpeg",
                "-y",
                "-i",
                "in.mp3",
                "-ar",
                "16000",
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
                "out.wav"
            ]
        );
    }

    #[test]
    fn srt_rendering() {
        let segs = parse_ojf(sample_ojf()).unwrap();
        let srt = to_srt(&segs);
        assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:01,500\nhello world\n"));
        assert!(srt.contains("2\n00:00:02,000 --> 00:00:03,000\nno timing here\n"));
    }

    #[test]
    fn model_sizes_match_readme() {
        assert_eq!(model_size_mib("tiny"), Some(75));
        assert_eq!(model_size_mib("base"), Some(142));
        assert_eq!(model_size_mib("small"), Some(466));
        assert_eq!(model_size_mib("medium"), Some(1536));
        assert_eq!(model_size_mib("large-v3-turbo-q5_0"), Some(547));
        assert_eq!(model_size_mib("nope"), None);
    }
}

/// Request for a one-shot whisper.cpp transcription (CLI /
/// VideoEngine wrapper). The audio input is caller-supplied; the
/// binary and model are located via `TranscribeOptions` (explicit
/// paths win, then `ALI_STUDIO_WHISPER_CPP` /
/// `ALI_STUDIO_WHISPER_MODEL`, then `whisper-cli` on PATH).
/// Nothing is downloaded: a missing binary or model is
/// `MissingTool`, never a build or a download.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct TranscribeCppRequest {
    pub input: PathBuf,
    #[serde(default)]
    pub opts: TranscribeOptions,
    /// Write the SRT rendering here too, if given.
    #[serde(default)]
    pub out_srt: Option<PathBuf>,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

/// Result of a whisper.cpp transcription. Timing is DRAFT: a
/// segment's `timing` is `"word"` only when every token carried
/// timestamps, else `"rough"` (segment-level only). Persian (fa)
/// word timing from this driver is UNPROVEN until a real Persian
/// clip is hand-checked — never trusted blindly.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TranscribeCppResult {
    pub segments: Vec<WhisperSegment>,
    pub srt: String,
    pub word_timed_segments: usize,
    pub rough_segments: usize,
}

/// Run one transcription end-to-end (blocking): temp WAV + output
/// stem under the system temp dir, then [`transcribe`]. Temp files
/// are removed afterwards; the SRT is written to `req.out_srt` when
/// given. The caller owns the timeout (`opts.timeout_secs`, 0 = 600)
/// — the engine wraps this call in it.
pub fn run_transcribe_cpp(req: TranscribeCppRequest) -> Result<TranscribeCppResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "transcribe-cpp", req.execute_real,
        "transcription needs whisper.cpp binary + model weights (none downloaded; owner decision pending)")?;
    let tag = format!(
        "ali-studio-whisper-{}-{}",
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
    let wav_tmp = dir.join("in.wav");
    let out_stem = dir.join("out");
    let out = transcribe(&req.input, &wav_tmp, &out_stem, &req.opts);
    let result = out.map(|segments| {
        let word_timed_segments = segments.iter().filter(|s| s.timing == "word").count();
        let rough_segments = segments.len() - word_timed_segments;
        let srt = to_srt(&segments);
        TranscribeCppResult {
            segments,
            srt,
            word_timed_segments,
            rough_segments,
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
    let result = result?;
    if let Some(srt_path) = &req.out_srt {
        std::fs::write(srt_path, &result.srt).map_err(|e| {
            DriverError::Input(format!("cannot write SRT {}: {e}", srt_path.display()))
        })?;
    }
    Ok(result)
}
