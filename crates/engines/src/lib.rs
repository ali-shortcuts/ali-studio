//! Engine integration (wave 11, lane 17): FFmpeg + Blender inside the
//! unified native Rust tool, labelled honestly.
//!
//! Honest engineering statement: FFmpeg and Blender are huge C/C++
//! engines. They are **not** rewritten in Rust here, and nothing in
//! this crate claims otherwise. What is native Rust is the pipeline
//! around them:
//!
//! * engine detection (bundled directory, environment override, PATH),
//!   version and capability probing, licence-build classification;
//! * a safe subprocess runner (argv only, never a shell; timeouts;
//!   bounded stdout/stderr; progress parsing);
//! * typed job builders that turn validated parameters into an exact
//!   argv plan (FFmpeg) or a generated, validated Python script plus a
//!   headless command plan (Blender);
//! * parsing of engine output (ffprobe JSON, loudnorm measurements,
//!   progress lines) into structured Rust values, and the decisions
//!   made from those measurements.
//!
//! Wave 12 adds a native slice: uncompressed WAV audio and
//! PPM/BMP still images are processed in Rust (see [`wav`] and
//! [`image`]), with compressed formats honestly refused. Wave 13
//! adds native PNG encoding (stored deflate), histogram/palette
//! extraction, tone synthesis and spectrum peaks. Wave 15 adds
//! native PNG decoding (own DEFLATE [`inflate`]), SRT/WebVTT
//! [`subtitles`], an MP4/image-header [`container`] probe subset,
//! and an [`inventory`] of known media engines with a bundling
//! audit and native-conversion roadmap. Wave 16 adds native
//! [`timeline`] interchange authoring (EDL/OTIO/MLT/FCPXML/OBS/
//! Blender-VSE documents) and measurement analysis (scene/silence
//! detection over supplied scores/levels, loudness gain decision,
//! tween/exposure/sprite math). JPEG/WebP, compressed
//! audio/video codecs and 3D rendering stay engine-driven.
//!
//! What is engine-driven is the remaining media work: transcoding,
//! filtering, mixing, loudness processing, caption burn-in and 3D
//! rendering all happen inside the FFmpeg/Blender binaries. If an
//! engine is absent, jobs for it are labelled
//! [`Execution::EngineAbsentUnproven`] and refused at execution time —
//! never silently replaced by a fake native implementation.
//!
//! Engines are only ever run as separate subprocesses. Nothing is
//! linked (no libav*, no Blender C API), which is the licence-relevant
//! boundary; see [`license`] and `docs/engines-wave11.md`.
//!
//! Relationship to existing code: `crates/media/src/studio_render.rs`
//! already drives the system ffmpeg with ad-hoc `Command` calls for
//! studio scene rendering, and `crates/media/src/native.rs` does
//! analysis-then-act over ffmpeg. This crate is the general, typed,
//! reusable engine layer those callers can migrate onto; it does not
//! modify them.

pub mod blender;
pub mod container;
pub mod detect;
pub mod ffmpeg;
pub mod image;
pub mod inflate;
pub mod inventory;
pub mod license;
pub mod native_audio;
pub mod native_frames;
pub mod native_graph;
pub mod native_media;
pub mod native_mp4;
pub mod native_webm;
pub mod runner;
pub mod subtitles;
pub mod timeline;
pub mod wav;
pub mod wave19;
pub mod wave20;

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// How a capability is actually executed. This label travels with
/// every job plan and report so the UI can never over-claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Execution {
    /// Implemented in this Rust crate; no external engine involved.
    NativeRust,
    /// Performed by an external engine binary run as a subprocess.
    /// The Rust side plans, supervises and parses — it does not do
    /// the media work itself.
    EngineDriven { engine: String },
    /// The plan/script can be produced and validated natively, but
    /// the engine binary is not present on this machine, so actual
    /// execution is unproven here.
    EngineAbsentUnproven { engine: String },
}

impl Execution {
    pub fn label(&self) -> String {
        match self {
            Execution::NativeRust => "native Rust".to_string(),
            Execution::EngineDriven { engine } => {
                format!("engine-driven ({engine} subprocess, not native)")
            }
            Execution::EngineAbsentUnproven { engine } => {
                format!("UNPROVEN: {engine} not installed; plan/script only")
            }
        }
    }
    pub fn is_native(&self) -> bool {
        matches!(self, Execution::NativeRust)
    }
}

/// One row of the honest capability table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capability {
    pub capability: String,
    pub execution: Execution,
    pub notes: String,
}

/// The capability table, given which engines were detected. Blender
/// rows flip to unproven automatically when no blender binary exists.
pub fn capability_table(ffmpeg_present: bool, blender_present: bool) -> Vec<Capability> {
    let ff = if ffmpeg_present {
        Execution::EngineDriven { engine: "ffmpeg".into() }
    } else {
        Execution::EngineAbsentUnproven { engine: "ffmpeg".into() }
    };
    let bl = if blender_present {
        Execution::EngineDriven { engine: "blender".into() }
    } else {
        Execution::EngineAbsentUnproven { engine: "blender".into() }
    };
    let row = |capability: &str, execution: Execution, notes: &str| Capability {
        capability: capability.into(),
        execution,
        notes: notes.into(),
    };
    vec![
        row("engine detection, version + capability probe", Execution::NativeRust,
            "Rust searches bundled dir / env override / PATH and parses -version, -encoders, -filters output."),
        row("safe subprocess runner (argv, timeout, bounded output, progress)", Execution::NativeRust,
            "No shell is ever involved; arguments cannot become shell syntax."),
        row("job planning and parameter validation", Execution::NativeRust,
            "Typed builders reject invalid dimensions, times, codecs before any process starts."),
        row("ffprobe output parsing / media inspection decisions", Execution::NativeRust,
            "ffprobe produces the data; Rust parses JSON and decides. Probing itself is engine work (next row)."),
        row("media probing (ffprobe)", ff.clone(),
            "Container/stream parsing is done by ffprobe, not reimplemented."),
        row("transcode / scale / fps conversion", ff.clone(), "libx264/AAC etc. inside ffmpeg."),
        row("trim (accurate re-encode or keyframe copy)", ff.clone(),
            "Copy mode is keyframe-approximate and labelled as such in the plan."),
        row("concat (demuxer, stream copy)", ff.clone(),
            "Requires matching codecs/parameters; Rust writes the escaped list file."),
        row("caption burn-in (SRT/ASS rendered into frames)", ff.clone(),
            "Requires an ffmpeg build with libass (subtitles/ass filters); checked at plan time."),
        row("audio mix (amix) and voice-over-music ducking (sidechaincompress)", ff.clone(),
            "Filter graph is generated natively; sample processing is ffmpeg's."),
        row("thumbnail extraction", ff.clone(), "Frame decode + JPEG encode inside ffmpeg."),
        row("loudness measurement + normalization (loudnorm)", ff.clone(),
            "Measurement and processing are ffmpeg's; the linear-vs-dynamic decision from the measurement is native Rust."),
        row("WAV analysis and editing (PCM/float: peak/RMS/silence/waveform, trim, gain, fade, peak-normalize, concat, mix, mono, linear resample)", Execution::NativeRust,
            "Wave 12 native slice (wav.rs). Compressed audio, LUFS loudness and mastering-quality resampling stay engine-driven."),
        row("still-image decode/edit for PPM and uncompressed BMP (resize, thumbnail, crop, flip, rotate, grayscale, brightness/contrast)", Execution::NativeRust,
            "Wave 12 native slice (image.rs). JPEG/WebP decode and video frame extraction stay engine-driven."),
        row("PNG encode (stored-deflate), image histogram and palette extraction", Execution::NativeRust,
            "Wave 13 native slice (image.rs): valid 8-bit RGB PNG with uncompressed DEFLATE blocks, so files are larger than filtered/compressed PNG."),
        row("tone synthesis and spectrum peak analysis (WAV)", Execution::NativeRust,
            "Wave 13 native slice (wav.rs): sine/square/triangle/sawtooth synthesis and Hann-windowed DFT peaks over decoded WAV. Compressed audio stays engine-driven."),
        row("PNG decode (non-interlaced, 8/16-bit, grey/RGB/palette/alpha; alpha dropped)", Execution::NativeRust,
            "Wave 15 native slice (image.rs + inflate.rs): own DEFLATE inflate, all row filters, CRC-checked. Adam7 and sub-8-bit depths stay engine-driven."),
        row("subtitle parse/convert/shift/validate (SRT, WebVTT)", Execution::NativeRust,
            "Wave 15 native slice (subtitles.rs). Caption burn-in into frames stays engine-driven (libass)."),
        row("MP4/MOV container probe subset + PNG/JPEG/GIF header dimensions", Execution::NativeRust,
            "Wave 15 native slice (container.rs): brands, duration, track kind/size/codec fourcc, faststart. Full probing stays ffprobe."),
        row("media-engine inventory, bundling audit, conversion roadmap", Execution::NativeRust,
            "Wave 15/17/20 (inventory.rs): 13 known engines inventoried (incl. licence-gated Remotion, never invoked; whisper.cpp/faster-whisper/yt-dlp licence-labelled wave 20), ffmpeg/ffprobe/blender/whisper engines used as subprocesses; a bundle is claimed only when binaries are really present."),
        row("timeline interchange authoring (EDL/OTIO/MLT/FCPXML/OBS/VSE documents)", Execution::NativeRust,
            "Wave 16 native slice (timeline.rs): documents authored from supplied clip lists; opening/rendering stays with the editor/engine."),
        row("scene/silence detection over supplied scores/levels + loudness gain decision", Execution::NativeRust,
            "Wave 16 native slice (timeline.rs): analysis of caller-supplied measurements; decoding frames/audio to measure stays engine work."),
        row("animation tween sampling, exposure sheets, sprite-sheet layout", Execution::NativeRust,
            "Wave 16 native slice (timeline.rs): keyframe/timing/grid math; drawing and rendering stay with the animation tool/engine."),
        row("native probe/demux MP4/MOV, WebM/Matroska, WAV, MP3 (+AVI/image headers)", Execution::NativeRust,
            "Wave 17 (native_media/native_mp4/native_webm): sample tables, EBML tracks/clusters, MP3 frame table + ID3, exact packet offsets/timestamps/keyframes."),
        row("native mux/remux/trim/concat MP4/MOV + WebM/Matroska + MP3 (packet level)", Execution::NativeRust,
            "Wave 17: rebuilt faststart MP4 / EBML WebM / frame-exact MP3; codec payloads copied from the user's file, never decoded. Video trim pre-rolls to keyframe."),
        row("filter-graph model: parse/validate/render + native execution subset", Execution::NativeRust,
            "Wave 17 (native_graph): FFmpeg-style graph syntax, registry labels every node native vs engine; renders back to ffmpeg syntax for fallback."),
        row("native video filters on decoded frames (scale/crop/pad/eq/hue/blur/fade/overlay/xfade/stack/drawbox/drawtext)", Execution::NativeRust,
            "Wave 17 (native_frames). Getting frames out of / into compressed codecs stays engine work."),
        row("frame interpolation (minterpolate-equivalent: blend + motion-compensated)", Execution::NativeRust,
            "Wave 17 own block-matching algorithm; equivalent operation, not FFmpeg's code or a quality-parity claim."),
        row("native subtitle burn-in (plain SRT/WebVTT, bitmap font)", Execution::NativeRust,
            "Wave 17. Styled ASS rendering stays libass/engine."),
        row("native transcode to PNG/PPM sequence, raw RGB24, YUV420P, uncompressed AVI, PCM WAV", Execution::NativeRust,
            "Wave 17: targets needing no compressed codec."),
        row("native audio filters (amix/ducking/acrossfade/atempo WSOLA/echo/EQ/pan/silence trim)", Execution::NativeRust,
            "Wave 17 (native_audio) on decoded PCM; wave20 loudnorm native equivalent (BS.1770-style gated, labelled estimate)."),
        row("compressed codec decode/encode (H.264/HEVC/VP9/AV1/AAC/Opus/JPEG...)", ff.clone(),
            "Not reimplemented; labelled ffmpeg fallback chosen by native_media::route after capability probe (version + minterpolate + encoders/filters)."),
        row("Blender Python script generation + validation", Execution::NativeRust,
            "Scene/text/3D-title scripts are generated and statically validated in Rust; user text is JSON-encoded, never interpolated raw."),
        row("3D scene / 3D title rendering", bl,
            "Rendering is Blender's (Eevee/Cycles). Without a blender binary this is unproven on this machine."),
    ]
}

/// Structured error. `kind` uses the same vocabulary as
/// `crates/media` (`missing_tool`, `input`, ...) plus engine kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineError {
    pub kind: String,
    pub message: String,
}

impl EngineError {
    pub fn new(kind: &str, message: impl Into<String>) -> Self {
        EngineError { kind: kind.into(), message: message.into() }
    }
    pub fn input(message: impl Into<String>) -> Self {
        Self::new("input", message)
    }
    pub fn missing_tool(tool: &str) -> Self {
        Self::new(
            "missing_tool",
            format!("{tool} not found (bundled engines dir, env override, or PATH); install it or bundle it — this job cannot run natively"),
        )
    }
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"kind": self.kind, "message": self.message})
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}
impl std::error::Error for EngineError {}

pub type EResult<T> = Result<T, EngineError>;

/// A file the plan needs written before execution (concat list,
/// Blender script). Content is generated natively and shown in the
/// plan, so nothing is hidden from review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuxFile {
    pub path: PathBuf,
    pub content: String,
}

/// An executable plan: one or more engine invocations, in order,
/// plus auxiliary files and the honest execution label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobPlan {
    /// Stable job kind id, e.g. "ffmpeg.transcode".
    pub kind: String,
    pub execution: Execution,
    pub description: String,
    pub steps: Vec<runner::CommandSpec>,
    pub aux_files: Vec<AuxFile>,
    /// Files the job is expected to produce (checked after execution).
    pub outputs: Vec<PathBuf>,
    /// Honesty notes the caller should surface (approximations,
    /// placeholders, unproven paths).
    pub notes: Vec<String>,
}

impl JobPlan {
    /// Write aux files, run every step in order, verify outputs exist
    /// and are non-empty. Refuses plans labelled unproven.
    pub fn execute(
        &self,
        on_progress: Option<&mut (dyn FnMut(&runner::ProgressEvent) + '_)>,
    ) -> EResult<Vec<runner::RunOutcome>> {
        if let Execution::EngineAbsentUnproven { engine } = &self.execution {
            return Err(EngineError::missing_tool(engine));
        }
        for aux in &self.aux_files {
            if let Some(parent) = aux.path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| EngineError::new("io", e.to_string()))?;
                }
            }
            std::fs::write(&aux.path, &aux.content)
                .map_err(|e| EngineError::new("io", e.to_string()))?;
        }
        let mut outcomes = Vec::new();
        let mut progress: Option<&mut (dyn FnMut(&runner::ProgressEvent) + '_)> = on_progress;
        for (i, step) in self.steps.iter().enumerate() {
            let outcome = runner::run(step, progress.as_mut().map(|cb| &mut **cb))?;
            if outcome.timed_out {
                return Err(EngineError::new(
                    "timeout",
                    format!("{} step {} timed out after {:?}", self.kind, i + 1, step.timeout),
                ));
            }
            if !outcome.success {
                return Err(EngineError::new(
                    "engine_failed",
                    format!(
                        "{} step {} failed (exit {:?}): {}",
                        self.kind,
                        i + 1,
                        outcome.exit_code,
                        outcome.stderr_tail(8)
                    ),
                ));
            }
            outcomes.push(outcome);
        }
        for out in &self.outputs {
            match std::fs::metadata(out) {
                Ok(m) if m.len() > 0 => {}
                Ok(_) => {
                    return Err(EngineError::new(
                        "engine_failed",
                        format!("{} produced an empty output: {}", self.kind, out.display()),
                    ))
                }
                Err(e) => {
                    return Err(EngineError::new(
                        "engine_failed",
                        format!("{} did not produce {}: {e}", self.kind, out.display()),
                    ))
                }
            }
        }
        Ok(outcomes)
    }
}

/// Validate a user-supplied path argument so it can never be read by
/// ffmpeg/blender as an option (option injection). Relative paths
/// starting with `-` get a `./` prefix; empty/NUL paths are rejected.
pub fn safe_path_arg(path: &std::path::Path) -> EResult<String> {
    let s = path.to_string_lossy();
    if s.trim().is_empty() || s.contains('\0') {
        return Err(EngineError::input("path must not be empty or contain NUL"));
    }
    if s.starts_with('-') {
        Ok(format!("./{s}"))
    } else {
        Ok(s.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_table_labels_are_honest() {
        let table = capability_table(true, false);
        let blender_row = table.iter().find(|c| c.capability.contains("3D scene")).unwrap();
        assert!(matches!(blender_row.execution, Execution::EngineAbsentUnproven { .. }));
        assert!(blender_row.execution.label().contains("UNPROVEN"));
        let transcode = table.iter().find(|c| c.capability.starts_with("transcode")).unwrap();
        assert!(!transcode.execution.is_native());
        assert!(transcode.execution.label().contains("not native"));
        // No media-processing row may claim to be native.
        for row in &table {
            if row.execution.is_native() {
                assert!(
                    !row.capability.starts_with("transcode")
                        && !row.capability.starts_with("3D"),
                    "native claim on engine work: {}",
                    row.capability
                );
            }
        }
        let both = capability_table(true, true);
        assert!(both.iter().all(|c| !matches!(c.execution, Execution::EngineAbsentUnproven { .. })));
        let neither = capability_table(false, false);
        assert!(neither.iter().filter(|c| !c.execution.is_native())
            .all(|c| matches!(c.execution, Execution::EngineAbsentUnproven { .. })));
    }

    #[test]
    fn safe_path_arg_blocks_option_injection() {
        assert_eq!(safe_path_arg(std::path::Path::new("-i")).unwrap(), "./-i");
        assert_eq!(safe_path_arg(std::path::Path::new("a b.mp4")).unwrap(), "a b.mp4");
        assert!(safe_path_arg(std::path::Path::new("")).is_err());
    }

    #[test]
    fn unproven_plan_refuses_to_execute() {
        let plan = JobPlan {
            kind: "blender.render".into(),
            execution: Execution::EngineAbsentUnproven { engine: "blender".into() },
            description: "x".into(),
            steps: vec![],
            aux_files: vec![],
            outputs: vec![],
            notes: vec![],
        };
        let err = plan.execute(None).unwrap_err();
        assert_eq!(err.kind, "missing_tool");
    }
}
