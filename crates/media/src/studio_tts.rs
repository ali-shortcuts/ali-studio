//! Real local text-to-speech for the video studio (wave 11, lane 2).
//!
//! Detection order (best local engine first, honest fallback last):
//! 1. Piper (neural, user-installed binary + voice model file),
//! 2. espeak-ng / espeak (multilingual formant synthesis),
//! 3. ffmpeg's built-in `flite` filter (CMU Flite, English voices) when
//!    the system ffmpeg was built with libflite,
//! 4. Festival's `text2wave`,
//! 5. a clearly labelled tone placeholder -- never claimed as speech.
//!
//! Nothing is downloaded and no cloud service is called. On a machine
//! without any engine (for example a stock Windows install) the seam
//! for Ali's machine is explicit: install Piper or espeak-ng, or point
//! `UNIFIED_PIPER_MODEL` / `UNIFIED_TTS_COMMAND` at a local engine; see
//! `docs/studio-wave11.md`. Synthesis always writes a WAV file through
//! an argv-only subprocess (no shell), and the measured duration of the
//! speech is returned so scene timing can be fitted to the real voice.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Environment variable naming a Piper voice model (`.onnx`) file.
pub const PIPER_MODEL_ENV: &str = "UNIFIED_PIPER_MODEL";
/// Environment variable naming a Piper binary (default: `piper` on PATH).
pub const PIPER_BIN_ENV: &str = "UNIFIED_PIPER_BIN";
/// Environment variable naming an external TTS command template, split on
/// whitespace, with `{text}` and `{out}` placeholders substituted per
/// argument (no shell is involved). Example:
/// `UNIFIED_TTS_COMMAND="my-tts --voice en --text {text} --out {out}"`.
pub const TTS_COMMAND_ENV: &str = "UNIFIED_TTS_COMMAND";

/// Voices shipped with CMU Flite / ffmpeg's flite filter.
pub const FLITE_VOICES: &[&str] = &["awb", "kal", "kal16", "rms", "slt"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TtsProvider {
    /// No speech engine: generated tone per scene, labelled as such.
    TonePlaceholder,
    /// Local espeak / espeak-ng binary.
    Espeak { program: String, voice: String, speed_wpm: u32 },
    /// ffmpeg `flite` filter (CMU Flite voices, English).
    Flite { voice: String },
    /// Local Piper binary + voice model file (neural TTS).
    Piper { program: String, model: String },
    /// Festival `text2wave` binary.
    Festival { program: String },
    /// External command template with `{text}` and `{out}` placeholders,
    /// executed argv-only (never through a shell).
    CommandTemplate { program: String, args: Vec<String> },
    /// Legacy external command, invoked as `program <text> <out.wav>`.
    ExternalCommand { program: String },
}

impl TtsProvider {
    pub fn label(&self) -> String {
        match self {
            TtsProvider::TonePlaceholder => "tone-placeholder (NOT speech)".into(),
            TtsProvider::Espeak { program, voice, .. } => format!("{program} voice={voice}"),
            TtsProvider::Flite { voice } => format!("ffmpeg-flite voice={voice}"),
            TtsProvider::Piper { model, .. } => {
                let name = Path::new(model)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| model.clone());
                format!("piper model={name}")
            }
            TtsProvider::Festival { program } => format!("{program} (festival)"),
            TtsProvider::CommandTemplate { program, .. } => format!("external-template:{program}"),
            TtsProvider::ExternalCommand { program } => format!("external:{program}"),
        }
    }

    /// Short engine id for APIs / UI badges.
    pub fn engine_id(&self) -> &'static str {
        match self {
            TtsProvider::TonePlaceholder => "tone",
            TtsProvider::Espeak { .. } => "espeak",
            TtsProvider::Flite { .. } => "flite",
            TtsProvider::Piper { .. } => "piper",
            TtsProvider::Festival { .. } => "festival",
            TtsProvider::CommandTemplate { .. } | TtsProvider::ExternalCommand { .. } => {
                "external"
            }
        }
    }

    pub fn is_speech(&self) -> bool {
        !matches!(self, TtsProvider::TonePlaceholder)
    }
}

/// Find an executable on PATH without shelling out to `which`
/// (works on Windows too, where `which` may not exist).
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    // A program containing a path separator is checked directly.
    if program.contains('/') || program.contains('\\') {
        let p = PathBuf::from(program);
        return if p.is_file() { Some(p) } else { None };
    }
    let path_var = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) { &["", ".exe", ".bat", ".cmd"] } else { &[""] };
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let cand = dir.join(format!("{program}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// True when the system ffmpeg exposes the `flite` audio source filter
/// (i.e. it was built with `--enable-libflite`).
pub fn ffmpeg_has_flite() -> bool {
    let out = match Command::new("ffmpeg").args(["-hide_banner", "-filters"]).output() {
        Ok(o) => o,
        Err(_) => return false,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().any(|line| {
        // Filter list rows look like: " .. flite             |->A  ..."
        let mut cols = line.split_whitespace();
        let _flags = cols.next();
        cols.next() == Some("flite")
    })
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Detect the best legitimately available local TTS engine. Detection
/// only *finds* engines; it never installs or downloads anything.
pub fn detect_tts_provider() -> TtsProvider {
    // Explicit external command seam wins: the user chose this engine.
    if let Some(template) = env_nonempty(TTS_COMMAND_ENV) {
        let mut parts = template.split_whitespace().map(|s| s.to_string());
        if let Some(program) = parts.next() {
            return TtsProvider::CommandTemplate { program, args: parts.collect() };
        }
    }
    // Piper: binary + an existing voice model file.
    if let Some(model) = env_nonempty(PIPER_MODEL_ENV) {
        let program = env_nonempty(PIPER_BIN_ENV).unwrap_or_else(|| "piper".to_string());
        if Path::new(&model).is_file() && find_on_path(&program).is_some() {
            return TtsProvider::Piper { program, model };
        }
    }
    for prog in ["espeak-ng", "espeak"] {
        if find_on_path(prog).is_some() {
            return TtsProvider::Espeak { program: prog.into(), voice: "en".into(), speed_wpm: 160 };
        }
    }
    if find_on_path("ffmpeg").is_some() && ffmpeg_has_flite() {
        return TtsProvider::Flite { voice: "slt".into() };
    }
    if find_on_path("text2wave").is_some() {
        return TtsProvider::Festival { program: "text2wave".into() };
    }
    TtsProvider::TonePlaceholder
}

/// One engine's availability, for the studio status API / doctor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TtsEngineStatus {
    pub engine: String,
    pub available: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TtsStatus {
    pub provider_label: String,
    pub engine: String,
    pub is_speech: bool,
    pub engines: Vec<TtsEngineStatus>,
    /// How to get real speech on a machine where only the tone was found.
    pub install_hint: String,
}

pub fn tts_status() -> TtsStatus {
    let provider = detect_tts_provider();
    let piper_model = env_nonempty(PIPER_MODEL_ENV);
    let piper_bin = env_nonempty(PIPER_BIN_ENV).unwrap_or_else(|| "piper".to_string());
    let engines = vec![
        TtsEngineStatus {
            engine: "piper".into(),
            available: piper_model
                .as_deref()
                .map(|m| Path::new(m).is_file())
                .unwrap_or(false)
                && find_on_path(&piper_bin).is_some(),
            detail: match &piper_model {
                Some(m) => format!("model {m}, binary {piper_bin}"),
                None => format!("set {PIPER_MODEL_ENV} to a Piper .onnx voice model"),
            },
        },
        TtsEngineStatus {
            engine: "espeak".into(),
            available: find_on_path("espeak-ng").is_some() || find_on_path("espeak").is_some(),
            detail: "espeak-ng / espeak on PATH (multilingual)".into(),
        },
        TtsEngineStatus {
            engine: "flite".into(),
            available: find_on_path("ffmpeg").is_some() && ffmpeg_has_flite(),
            detail: format!(
                "ffmpeg flite filter (CMU Flite, English voices: {})",
                FLITE_VOICES.join(", ")
            ),
        },
        TtsEngineStatus {
            engine: "festival".into(),
            available: find_on_path("text2wave").is_some(),
            detail: "festival text2wave on PATH".into(),
        },
        TtsEngineStatus {
            engine: "external".into(),
            available: env_nonempty(TTS_COMMAND_ENV).is_some(),
            detail: format!("{TTS_COMMAND_ENV} command template with {{text}} and {{out}}"),
        },
    ];
    TtsStatus {
        provider_label: provider.label(),
        engine: provider.engine_id().to_string(),
        is_speech: provider.is_speech(),
        engines,
        install_hint: "Install Piper (binary + one .onnx voice model, then set \
                       UNIFIED_PIPER_MODEL) or espeak-ng, or use an ffmpeg built \
                       with libflite; until then the voiceover is a labelled tone, \
                       never speech."
            .to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SynthResult {
    pub output_path: String,
    pub provider_label: String,
    /// Measured duration of the synthesized speech.
    pub duration_secs: f64,
    pub bytes: u64,
}

fn clean_text(text: &str) -> Result<String, String> {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return Err("narration text is empty; nothing to synthesize".to_string());
    }
    if cleaned.chars().count() > 4000 {
        return Err(format!(
            "narration text is {} chars; synthesize at most 4000 chars per scene",
            cleaned.chars().count()
        ));
    }
    Ok(cleaned)
}

fn valid_voice_token(voice: &str) -> bool {
    !voice.is_empty()
        && voice.len() <= 64
        && voice.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '.'))
}

fn escape_filter_value(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "/")
        .replace(':', "\\:")
        .replace('\'', "\\'")
}

fn run_checked(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{what}: cannot run: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let tail: String = String::from_utf8_lossy(&out.stderr)
            .lines()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        Err(format!("{what}: failed ({})\n{tail}", out.status))
    }
}

/// Duration of a WAV file parsed from its header (PCM / IEEE float),
/// without ffprobe. Returns `None` for non-WAV or truncated files.
pub fn wav_duration_secs(path: &Path) -> Option<f64> {
    let data = std::fs::read(path).ok()?;
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut byte_rate: Option<u32> = None;
    let mut data_bytes: Option<u64> = None;
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = pos + 8;
        if id == b"fmt " && body + 16 <= data.len() {
            byte_rate = Some(u32::from_le_bytes(data[body + 8..body + 12].try_into().ok()?));
        } else if id == b"data" {
            // Trust the chunk size, clamped to the actual file.
            data_bytes = Some(size.min(data.len().saturating_sub(body)) as u64);
        }
        // Chunks are word-aligned.
        pos = body + size + (size % 2);
    }
    match (byte_rate, data_bytes) {
        (Some(rate), Some(bytes)) if rate > 0 => Some(bytes as f64 / rate as f64),
        _ => None,
    }
}

/// Measured media duration: WAV header first (exact, no subprocess),
/// then ffprobe for anything else.
pub fn probe_duration_secs(path: &Path) -> Option<f64> {
    if let Some(d) = wav_duration_secs(path) {
        if d > 0.0 {
            return Some(d);
        }
    }
    let out = Command::new("ffprobe")
        .args([
            "-v", "error",
            "-show_entries", "format=duration",
            "-of", "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().ok().filter(|d| *d > 0.0)
}

/// Synthesize `text` to a WAV file with a speech provider.
/// `TonePlaceholder` is refused here: a tone is not speech, and the
/// renderer generates it through its own labelled path.
pub fn synthesize(provider: &TtsProvider, text: &str, out_wav: &Path) -> Result<SynthResult, String> {
    let text = clean_text(text)?;
    if let Some(parent) = out_wav.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    match provider {
        TtsProvider::TonePlaceholder => {
            return Err(
                "tone placeholder is not speech; synthesize() needs a real TTS engine"
                    .to_string(),
            );
        }
        TtsProvider::Espeak { program, voice, speed_wpm } => {
            if !valid_voice_token(voice) {
                return Err(format!("invalid espeak voice token: {voice:?}"));
            }
            run_checked(
                Command::new(program)
                    .args(["-v", voice, "-s", &speed_wpm.to_string(), "-w"])
                    .arg(out_wav)
                    .arg(&text),
                "espeak",
            )?;
        }
        TtsProvider::Flite { voice } => {
            if !valid_voice_token(voice) {
                return Err(format!("invalid flite voice token: {voice:?}"));
            }
            // textfile= avoids all filtergraph text-escaping pitfalls.
            let text_path = out_wav.with_extension("flite.txt");
            std::fs::write(&text_path, &text).map_err(|e| e.to_string())?;
            let filter = format!(
                "flite=textfile='{}':voice={voice}",
                escape_filter_value(&text_path)
            );
            let result = run_checked(
                Command::new("ffmpeg")
                    .args(["-y", "-v", "error", "-f", "lavfi", "-i", &filter])
                    .args(["-ar", "48000", "-ac", "1"])
                    .arg(out_wav),
                "ffmpeg flite",
            );
            let _ = std::fs::remove_file(&text_path);
            result?;
        }
        TtsProvider::Piper { program, model } => {
            if !Path::new(model).is_file() {
                return Err(format!("piper voice model not found: {model}"));
            }
            let mut child = Command::new(program)
                .args(["--model", model, "--output_file"])
                .arg(out_wav)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("piper: cannot run {program}: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(text.as_bytes())
                    .map_err(|e| format!("piper: cannot write text: {e}"))?;
            }
            let out = child.wait_with_output().map_err(|e| format!("piper: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "piper: failed ({})\n{}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")
                ));
            }
        }
        TtsProvider::Festival { program } => {
            let mut child = Command::new(program)
                .arg("-o")
                .arg(out_wav)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("festival: cannot run {program}: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(text.as_bytes())
                    .map_err(|e| format!("festival: cannot write text: {e}"))?;
            }
            let out = child.wait_with_output().map_err(|e| format!("festival: {e}"))?;
            if !out.status.success() {
                return Err(format!("festival: failed ({})", out.status));
            }
        }
        TtsProvider::CommandTemplate { program, args } => {
            let out_s = out_wav.to_string_lossy().into_owned();
            let substituted: Vec<String> = args
                .iter()
                .map(|a| a.replace("{text}", &text).replace("{out}", &out_s))
                .collect();
            if !args.iter().any(|a| a.contains("{out}")) {
                return Err(
                    "external TTS command template has no {out} placeholder".to_string(),
                );
            }
            run_checked(Command::new(program).args(&substituted), "external TTS")?;
        }
        TtsProvider::ExternalCommand { program } => {
            run_checked(
                Command::new(program).arg(&text).arg(out_wav),
                "external TTS",
            )?;
        }
    }
    let bytes = std::fs::metadata(out_wav).map(|m| m.len()).unwrap_or(0);
    if bytes == 0 {
        return Err(format!(
            "{} produced no audio file at {}",
            provider.label(),
            out_wav.display()
        ));
    }
    let duration_secs = probe_duration_secs(out_wav).ok_or_else(|| {
        format!("{} produced unreadable audio at {}", provider.label(), out_wav.display())
    })?;
    Ok(SynthResult {
        output_path: out_wav.to_string_lossy().into_owned(),
        provider_label: provider.label(),
        duration_secs,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("studio-tts-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detection_is_honest_and_status_lists_every_engine() {
        let provider = detect_tts_provider();
        let status = tts_status();
        assert_eq!(status.is_speech, provider.is_speech());
        assert_eq!(status.engines.len(), 5);
        if !provider.is_speech() {
            assert!(provider.label().contains("NOT speech"));
            assert!(status.install_hint.contains("Piper"));
        }
        // Serialisable for the status API.
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["engine"], provider.engine_id());
    }

    #[test]
    fn tone_and_bad_input_are_refused() {
        let dir = temp_dir("refuse");
        let out = dir.join("x.wav");
        assert!(synthesize(&TtsProvider::TonePlaceholder, "hello", &out).is_err());
        assert!(synthesize(&TtsProvider::Flite { voice: "slt".into() }, "   ", &out).is_err());
        // Filter-injection shaped voice tokens never reach ffmpeg.
        let evil = TtsProvider::Flite { voice: "slt:volume=9".into() };
        assert!(synthesize(&evil, "hello", &out).is_err());
        let no_out = TtsProvider::CommandTemplate {
            program: "true".into(),
            args: vec!["{text}".into()],
        };
        assert!(synthesize(&no_out, "hello", &out).unwrap_err().contains("{out}"));
        let missing_model = TtsProvider::Piper {
            program: "piper".into(),
            model: "/nonexistent/voice.onnx".into(),
        };
        assert!(synthesize(&missing_model, "hello", &out).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn wav_duration_parses_header_exactly() {
        // Minimal PCM WAV: 8000 Hz mono 16-bit = 16000 bytes/sec.
        let dir = temp_dir("wav");
        let path = dir.join("tone.wav");
        let data_len = 16000u32; // exactly 1.0 s
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes()); // byte rate
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.resize(wav.len() + data_len as usize, 0);
        std::fs::write(&path, &wav).unwrap();
        assert_eq!(wav_duration_secs(&path), Some(1.0));
        std::fs::write(dir.join("junk.wav"), b"not a wav").unwrap();
        assert_eq!(wav_duration_secs(&dir.join("junk.wav")), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn command_template_seam_runs_without_shell() {
        // The seam Ali's machine can use: any local engine behind
        // {text}/{out}. Here a tiny python-free stand-in: `cp` cannot
        // synthesize, so use ffmpeg itself as the external engine when
        // flite exists; otherwise just check substitution refusal above.
        if !ffmpeg_has_flite() {
            return;
        }
        let dir = temp_dir("template");
        let text_file = dir.join("in.txt");
        std::fs::write(&text_file, "Template seam speech works.").unwrap();
        let provider = TtsProvider::CommandTemplate {
            program: "ffmpeg".into(),
            args: vec![
                "-y".into(), "-v".into(), "error".into(),
                "-f".into(), "lavfi".into(),
                "-i".into(),
                format!("flite=textfile='{}':voice=kal", text_file.display()),
                "{out}".into(),
            ],
        };
        let result = synthesize(&provider, "ignored by this template", &dir.join("out.wav"))
            .expect("template synthesis");
        assert!(result.duration_secs > 0.5, "{result:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn flite_synthesizes_real_speech_when_present() {
        if !ffmpeg_has_flite() {
            // Honest skip: this ffmpeg has no libflite; detection must
            // then not claim the flite engine.
            assert_ne!(detect_tts_provider().engine_id(), "flite");
            return;
        }
        let dir = temp_dir("flite");
        let provider = TtsProvider::Flite { voice: "slt".into() };
        let result = synthesize(
            &provider,
            "Hello from the studio. This is real synthesized speech.",
            &dir.join("hello.wav"),
        )
        .expect("flite synthesis");
        assert!(result.duration_secs > 1.0, "{result:?}");
        assert!(result.bytes > 10_000, "{result:?}");
        assert!(result.provider_label.contains("flite"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
