//! Real `StageRunner` over `VideoEngine` (frontend-integration round).
//!
//! The smart pipeline's plan (`core::route`) is unchanged; this runner
//! is what actually executes the stages that are real engine work
//! today, on real media, stage by stage:
//!
//! - Ingest: source file must exist (never copied, path recorded).
//! - Probe: `VideoEngine::inspect` (ffprobe) — measured duration /
//!   size / fps recorded; routing inputs are NOT silently trusted.
//! - SceneDetect: `VideoEngine::scene_detect` (PySceneDetect driver);
//!   failure policy in the plan is Skip, so a missing driver is
//!   recorded as a skip by `PipelineRun`, not hidden.
//! - SilenceTrim: `VideoEngine::silence_trim` (Silero VAD ONNX +
//!   auto-editor); the trimmed file becomes the working media and the
//!   expected duration is updated from the measured output.
//! - Transcript: caller-supplied SRT is validated (cue count); with
//!   no transcript and no weights the stage is `Capability::Refused`
//!   in the plan and refuses `MissingTool` here — dialogue is never
//!   invented and nothing is downloaded. A claim that weights are
//!   available still refuses: no whisper-cli/model path is configured
//!   in this runner, and pretending otherwise would be fake.
//! - EditPlan: plan-only, labelled as such in the stage note; the
//!   edit-plan JSON is written, media is unchanged. The rust-form
//!   shapes do not become renderers by being in a pipeline.
//! - CaptionOverlayMotion: `caption` burns the caller SRT (real),
//!   `overlay` draws caller text (real; no text supplied = labelled
//!   no-op, media unchanged), Lane A tools (vawe-render /
//!   hyperframes) stay plan-only here because the pipeline request
//!   carries no scene spec — labelled, never faked.
//! - Loudness: `VideoEngine::loudness` two-pass EBU R128 to
//!   -14 LUFS / -1 dBTP (real).
//! - Export: `VideoEngine::export` native presets (reels/shorts/
//!   tiktok/youtube/square/portrait/gif/mp3/wav)
//!   (real); over-cap input refuses, never silently truncates.
//! - Verify: `VideoEngine::verify` (ffprobe duration + full decode).
//! - Deliver: final file re-probed; receipt compares measured vs the
//!   expected duration tracked through the real stages (±150 ms).
//!
//! `StageRunner::run` is synchronous (the pipeline executor is a
//! deterministic state machine), while `VideoEngine` is async. Each
//! engine call runs on a short-lived thread with its own current-
//! thread tokio runtime, so this runner is safe to call from the
//! CLI's `spawn_blocking`, from the GUI worker thread, and from
//! tests — never nested inside another runtime's `block_on`.

use crate::driver_common::DriverError;
use crate::rust_form::pipeline::core::{
    Capability, PipelinePlan, StageId, StageOutput, StagePlan, StageRunner,
};
use crate::rust_form::Result;
use crate::tools::{caption, export, loudness, overlay};
use crate::{CancelFlag, FfmpegEngine, MediaInput, VideoEngine, VideoError};
use std::sync::atomic::Ordering;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

/// Where the real runner reads/writes. All paths are caller-chosen;
/// nothing is written next to the source unless the caller says so.
#[derive(Debug, Clone)]
pub struct EngineRunnerConfig {
    /// Scratch directory for stage artifacts (created if missing).
    pub work_dir: PathBuf,
    /// Final export path; default `<work_dir>/out/<preset>.<ext>`.
    pub output_path: Option<PathBuf>,
    /// Caller-supplied SRT for transcript/caption stages.
    pub srt_path: Option<PathBuf>,
    /// Caller-supplied overlay text (overlay stage only).
    pub overlay_text: Option<String>,
    /// Cooperative cancel: checked before every stage.
    pub cancel: Option<CancelFlag>,
}

impl Default for EngineRunnerConfig {
    fn default() -> Self {
        Self {
            work_dir: PathBuf::from("ali-studio-pipeline-work"),
            output_path: None,
            srt_path: None,
            overlay_text: None,
            cancel: None,
        }
    }
}

/// Progress callback: one human-readable line per stage event, for
/// the GUI log / CLI. The structured `ProgressEvent`s still come from
/// `PipelineRun`; this is the live feed while a stage executes.
pub type StageLogCallback = Arc<dyn Fn(String) + Send + Sync>;

pub struct EngineRunner {
    pub config: EngineRunnerConfig,
    /// Working media as stages transform it (source -> trimmed ->
    /// captioned -> loud -> exported).
    current: Option<PathBuf>,
    /// Expected final duration, updated from each real stage's
    /// measured output (silence-trim legitimately shortens it).
    expected_ms: Option<u64>,
    final_output: Option<PathBuf>,
    on_log: Option<StageLogCallback>,
    pub log: Vec<String>,
}

impl EngineRunner {
    pub fn new(config: EngineRunnerConfig) -> Self {
        Self {
            config,
                    current: None,
            expected_ms: None,
            final_output: None,
            on_log: None,
            log: Vec::new(),
        }
    }

    pub fn with_log_callback(mut self, cb: StageLogCallback) -> Self {
        self.on_log = Some(cb);
        self
    }

    fn note(&mut self, line: String) {
        if let Some(cb) = &self.on_log {
            cb(line.clone());
        }
        self.log.push(line);
    }

    fn current(&self, stage: StageId) -> Result<PathBuf> {
        self.current.clone().ok_or_else(|| {
            DriverError::Input(format!(
                "stage {} ran before ingest/probe set the working media",
                stage.name()
            ))
        })
    }

    fn out(&self, name: &str) -> PathBuf {
        self.config.work_dir.join(name)
    }
}

/// VideoError -> DriverError, preserving the MCP kind where one exists.
pub fn video_to_driver(e: VideoError) -> DriverError {
    match e {
        VideoError::MissingTool(m) => DriverError::MissingTool(m),
        VideoError::Unsupported(m) => DriverError::Unsupported(m),
        VideoError::Timeout(m) => DriverError::Timeout(m),
        VideoError::NotMeasured(m) => DriverError::NotMeasured(m),
        VideoError::Cancelled => DriverError::Cancelled,
        VideoError::InputNotFound(p) => {
            DriverError::Input(format!("input not found: {}", p.display()))
        }
        VideoError::InvalidInput(m) => DriverError::Input(m),
        other => DriverError::FfmpegError(other.to_string()),
    }
}

/// Run one async engine call to completion on its own thread/runtime.
fn block<T, F>(fut: F) -> Result<T>
where
    T: Send + 'static,
    F: Future<Output = std::result::Result<T, VideoError>> + Send + 'static,
{
    let handle = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| DriverError::FfmpegError(format!("tokio runtime: {e}")))?;
        rt.block_on(fut).map_err(video_to_driver)
    });
    match handle.join() {
        Ok(r) => r,
        Err(_) => Err(DriverError::FfmpegError(
            "engine worker thread panicked".to_string(),
        )),
    }
}

fn ms(seconds: f64) -> u64 {
    (seconds * 1000.0).round().max(0.0) as u64
}

impl StageRunner for EngineRunner {
    fn run(&mut self, plan: &PipelinePlan, stage: &StagePlan) -> Result<StageOutput> {
        if let Some(f) = &self.config.cancel {
            if f.load(Ordering::SeqCst) { return Err(DriverError::Cancelled); }
        }
        if stage.capability == Capability::Refused {
            // Same refusal contract as PlanRunner: missing_tool, with
            // the routing reason. Transcription without a transcript
            // or weights lands here.
            return Err(DriverError::MissingTool(format!(
                "stage {} refused: {}",
                stage.stage.name(),
                stage.reason
            )));
        }
        self.note(format!(
            "▶ {} via {} ({})",
            stage.stage.name(),
            if stage.tool.is_empty() { "orchestrator" } else { stage.tool },
            stage.capability.name()
        ));
        let output = self.run_stage(plan, stage)?;
        self.note(format!("✔ {} — {}", stage.stage.name(), output.note));
        Ok(output)
    }
}

impl EngineRunner {
    fn run_stage(&mut self, plan: &PipelinePlan, stage: &StagePlan) -> Result<StageOutput> {
        let engine = FfmpegEngine;
        match stage.stage {
            StageId::Ingest => {
                let src = PathBuf::from(&plan.inputs.source_path);
                if !src.is_file() {
                    return Err(DriverError::Input(format!(
                        "source not found: {}",
                        src.display()
                    )));
                }
                std::fs::create_dir_all(&self.config.work_dir).map_err(|e| {
                    DriverError::Input(format!(
                        "cannot create work dir {}: {e}",
                        self.config.work_dir.display()
                    ))
                })?;
                self.current = Some(src.clone());
                self.expected_ms = Some(plan.inputs.duration_ms);
                Ok(StageOutput {
                    artifact: src.to_string_lossy().into_owned(),
                    measured_duration_ms: None,
                    expected_duration_ms: None,
                    note: format!("registered source {}", src.display()),
                })
            }
            StageId::Probe => {
                let src = self.current(stage.stage)?;
                let report = block(async move {
                    engine.inspect(&MediaInput { path: src }).await
                })?;
                let measured = ms(report.duration_s);
                self.expected_ms = Some(measured);
                Ok(StageOutput {
                    artifact: self.out("probe.json").to_string_lossy().into_owned(),
                    measured_duration_ms: Some(measured),
                    expected_duration_ms: None,
                    note: format!(
                        "ffprobe: {:.3}s {}x{} fps={} v={} a={} (caller claimed {} ms)",
                        report.duration_s,
                        report.width.unwrap_or(0),
                        report.height.unwrap_or(0),
                        report
                            .fps
                            .map(|f| format!("{f:.2}"))
                            .unwrap_or_else(|| "?".into()),
                        report.video_codec.as_deref().unwrap_or("none"),
                        report.audio_codec.as_deref().unwrap_or("none"),
                        plan.inputs.duration_ms
                    ),
                })
            }
            StageId::SceneDetect => {
                let src = self.current(stage.stage)?;
                let list = block(async move { engine.scene_detect(&src).await })?;
                let path = self.out("scenes.json");
                std::fs::write(&path, list.to_json()).map_err(|e| {
                    DriverError::Input(format!("cannot write {}: {e}", path.display()))
                })?;
                Ok(StageOutput {
                    artifact: path.to_string_lossy().into_owned(),
                    measured_duration_ms: None,
                    expected_duration_ms: None,
                    note: format!(
                        "PySceneDetect: {} scene(s), verified={}",
                        list.scenes.len(),
                        list.is_verified()
                    ),
                })
            }
            StageId::SilenceTrim => {
                let src = self.current(stage.stage)?;
                let out = self.out("trimmed.mp4");
                let out2 = out.clone();
                let r = block(async move { engine.silence_trim(&src, &out2).await })?;
                self.current = Some(out.clone());
                self.expected_ms = Some(ms(r.output_duration_s));
                Ok(StageOutput {
                    artifact: out.to_string_lossy().into_owned(),
                    measured_duration_ms: Some(ms(r.output_duration_s)),
                    expected_duration_ms: None,
                    note: format!(
                        "silence-trim {:.3}s -> {:.3}s guard={} verified={}",
                        r.input_duration_s, r.output_duration_s, r.guard, r.verified
                    ),
                })
            }
            StageId::Transcript => {
                if plan.inputs.has_transcript {
                    match &self.config.srt_path {
                        Some(srt) => {
                            let dur_s = self.expected_ms.unwrap_or(plan.inputs.duration_ms) as f64
                                / 1000.0;
                            let cues = caption::validate_srt(srt, dur_s)?;
                            Ok(StageOutput {
                                artifact: srt.to_string_lossy().into_owned(),
                                measured_duration_ms: None,
                                expected_duration_ms: None,
                                note: format!(
                                    "caller SRT validated: {} cue(s), verbatim; word timing stays rough (plan-only alignment)",
                                    cues.len()
                                ),
                            })
                        }
                        None => Ok(StageOutput {
                            artifact: "transcript.srt".into(),
                            measured_duration_ms: None,
                            expected_duration_ms: None,
                            note: format!(
                                "caller claims transcript ({} words) but supplied no SRT file; caption stage will refuse without one (plan-only)",
                                plan.inputs.transcript_words
                            ),
                        }),
                    }
                } else {
                    // Weights claimed but no whisper-cli/model configured
                    // in this runner: refuse honestly, download nothing.
                    Err(DriverError::MissingTool(
                        "transcription: no caller transcript and no whisper-cli/model configured in the pipeline runner (weights are never downloaded implicitly); supply an SRT or run transcribe-cpp explicitly".into(),
                    ))
                }
            }
            StageId::EditPlan => {
                let path = self.out("edit-plan.json");
                let body = serde_json::json!({
                    "goal": plan.goal.name(),
                    "tool": stage.tool,
                    "capability": "plan-only",
                    "target_duration_ms": plan.target_duration_ms,
                    "note": "rust-form shape: plan/state machine, not a port; media unchanged by this stage",
                });
                std::fs::write(&path, body.to_string()).map_err(|e| {
                    DriverError::Input(format!("cannot write {}: {e}", path.display()))
                })?;
                Ok(StageOutput {
                    artifact: path.to_string_lossy().into_owned(),
                    measured_duration_ms: None,
                    expected_duration_ms: None,
                    note: format!(
                        "{} shape plan-only (labelled): edit plan written, media unchanged",
                        stage.tool
                    ),
                })
            }
            StageId::CaptionOverlayMotion => {
                let src = self.current(stage.stage)?;
                match stage.tool {
                    "caption" => {
                        let srt = self.config.srt_path.clone().ok_or_else(|| {
                            DriverError::Input(
                                "caption stage needs a caller-supplied SRT (srt_path); captions are never invented".into(),
                            )
                        })?;
                        let out = self.out("captioned.mp4");
                        let req = caption::CaptionRequest {
                            input: src,
                            srt,
                            output: out.clone(),
                            mode: "burn".into(),
                            transcribe: false,
                            timeout_secs: 600,
                            ffmpeg_skill_dir: crate::ffmpeg_skill_dir(),
                        };
                        let r = block(async move { engine.caption(req).await })?;
                        self.current = Some(out.clone());
                        self.expected_ms = Some(ms(r.output_duration_s));
                        Ok(StageOutput {
                            artifact: out.to_string_lossy().into_owned(),
                            measured_duration_ms: Some(ms(r.output_duration_s)),
                            expected_duration_ms: None,
                            note: format!(
                                "caption burn (real): {} cue(s), {:.3}s, verified={}",
                                r.cues, r.output_duration_s, r.verified
                            ),
                        })
                    }
                    "overlay" => match &self.config.overlay_text {
                        Some(text) if !text.trim().is_empty() => {
                            let out = self.out("overlay.mp4");
                            let req = overlay::OverlayRequest {
                                input: src,
                                text: text.clone(),
                                output: out.clone(),
                                position: "bottom".into(),
                                margin: 24,
                                font_file: None,
                                font_family: None,
                                font_size: 42,
                                font_color: "white".into(),
                                opacity: 1.0,
                                start_s: None,
                                end_s: None,
                                fade_s: 0.0,
                                timeout_secs: 600,
                            };
                            let r = block(async move { engine.overlay(req).await })?;
                            self.current = Some(out.clone());
                            self.expected_ms = Some(ms(r.output_duration_s));
                            Ok(StageOutput {
                                artifact: out.to_string_lossy().into_owned(),
                                measured_duration_ms: Some(ms(r.output_duration_s)),
                                expected_duration_ms: None,
                                note: format!(
                                    "overlay text (real): {:.3}s verified={}",
                                    r.output_duration_s, r.verified
                                ),
                            })
                        }
                        _ => Ok(StageOutput {
                            artifact: src.to_string_lossy().into_owned(),
                            measured_duration_ms: None,
                            expected_duration_ms: None,
                            note: "overlay skipped: no overlay_text supplied (labelled no-op, media unchanged)".into(),
                        }),
                    },
                    other => Ok(StageOutput {
                        artifact: src.to_string_lossy().into_owned(),
                        measured_duration_ms: None,
                        expected_duration_ms: None,
                        note: format!(
                            "{other} is plan-only in the pipeline runner (no scene spec in request); media unchanged, labelled not faked"
                        ),
                    }),
                }
            }
            StageId::ReviewGate => Err(DriverError::Unsupported(
                "review gate is orchestrator-internal; PipelineRun pauses for scores".into(),
            )),
            StageId::Loudness => {
                let src = self.current(stage.stage)?;
                let out = self.out("loud.mp4");
                let req = loudness::LoudnessRequest {
                    input: src,
                    output: Some(out.clone()),
                    target_lufs: -14.0,
                    true_peak_db: -1.0,
                    lra: 11.0,
                    measure_only: false,
                    timeout_secs: 600,
                    ffmpeg_skill_dir: crate::ffmpeg_skill_dir(),
                };
                let r = block(async move { engine.loudness(req).await })?;
                self.current = Some(out.clone());
                self.expected_ms = Some(ms(r.duration_s));
                Ok(StageOutput {
                    artifact: out.to_string_lossy().into_owned(),
                    measured_duration_ms: Some(ms(r.duration_s)),
                    expected_duration_ms: None,
                    note: format!(
                        "loudness (real): measured {:.2} LUFS -> target -14 LUFS/-1 dBTP, {:.3}s verified={}",
                        r.measured.integrated_lufs, r.duration_s, r.verified
                    ),
                })
            }
            StageId::Export => {
                let src = self.current(stage.stage)?;
                let out = self.config.output_path.clone().unwrap_or_else(|| {
                    self.config
                        .work_dir
                        .join("out")
                        .join(format!("{}.{}", plan.preset.name, plan.preset.extension))
                });
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        DriverError::Input(format!(
                            "cannot create {}: {e}",
                            parent.display()
                        ))
                    })?;
                }
                let req = export::ExportRequest {
                    input: src,
                    output: out.clone(),
                    preset: plan.preset.name.to_string(),
                    fit: "crop".into(),
                    allow_long: false,
                    // Pipeline work-dir artifact, regenerated per run.
                    overwrite: true,
                    timeout_secs: 900,
                    ffmpeg_skill_dir: crate::ffmpeg_skill_dir(),
                };
                let r = block(async move { engine.export(req).await })?;
                self.current = Some(out.clone());
                self.final_output = Some(out.clone());
                self.expected_ms = Some(ms(r.output_duration_s));
                Ok(StageOutput {
                    artifact: out.to_string_lossy().into_owned(),
                    measured_duration_ms: Some(ms(r.output_duration_s)),
                    expected_duration_ms: None,
                    note: format!(
                        "export {} (real): {}x{} {:.3}s capped={} verified={}",
                        r.preset.name, r.width, r.height, r.output_duration_s, r.capped,
                        r.verified
                    ),
                })
            }
            StageId::Verify => {
                let out = self
                    .final_output
                    .clone()
                    .unwrap_or_else(|| self.current.clone().unwrap_or_default());
                let expected_s = self.expected_ms.map(|m| m as f64 / 1000.0);
                let out2 = out.clone();
                let r = block(async move {
                    engine.verify(&out2, expected_s, 0.15).await
                })?;
                if !r.decodes_cleanly || !r.duration_ok {
                    return Err(DriverError::NotMeasured(format!(
                        "verify failed for {}: duration {:.3}s expected {:?} duration_ok={} decodes_cleanly={}",
                        out.display(),
                        r.duration_s,
                        r.expected_s,
                        r.duration_ok,
                        r.decodes_cleanly
                    )));
                }
                Ok(StageOutput {
                    artifact: out.to_string_lossy().into_owned(),
                    measured_duration_ms: Some(ms(r.duration_s)),
                    expected_duration_ms: None,
                    note: format!(
                        "verify (real): {:.3}s, duration_ok=true, decodes_cleanly=true",
                        r.duration_s
                    ),
                })
            }
            StageId::Deliver => {
                let out = self.final_output.clone().ok_or_else(|| {
                    DriverError::NotMeasured(
                        "deliver reached with no exported file; delivery is never faked".into(),
                    )
                })?;
                let out2 = out.clone();
                let report = block(async move {
                    engine.inspect(&MediaInput { path: out2 }).await
                })?;
                Ok(StageOutput {
                    artifact: out.to_string_lossy().into_owned(),
                    measured_duration_ms: Some(ms(report.duration_s)),
                    expected_duration_ms: self.expected_ms,
                    note: format!(
                        "delivered {} ({:.3}s {}x{})",
                        out.display(),
                        report.duration_s,
                        report.width.unwrap_or(0),
                        report.height.unwrap_or(0)
                    ),
                })
            }
        }
    }
}
