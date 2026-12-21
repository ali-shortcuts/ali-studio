//! MuseTalk wrapper (Agent AA, round 8).
//!
//! Rust-form workflow shape only — NOT a port of TMElyralab/MuseTalk's
//! code (MIT code, model v1.5 MIT; weights trained on HDTF + private
//! data — commercial use must be cleared with the HDTF owner first).
//! No MuseTalk code was copied, installed, run, or vendored here.
//! Nothing from the repo was executed; facts come from plain reads of
//! README.md, LICENSE, NOTICE, configs and download_weights.sh only.
//!
//! DEDUP at merge: the work dir's `MuseTalkError` was dropped for the
//! crate's single `driver_common::DriverError` (`Cancelled` carries no
//! message — `DriverError::Cancelled` is a unit variant, motion-design
//! precedent). The work dir's `ExportPreset` was dropped for the
//! crate's single `tools::export::Preset` (`lookup_preset`;
//! reels 90 s / shorts 180 s / tiktok 600 s, 1080x1920) — the
//! musetalk render/export plans now carry that preset.
//!
//! MuseTalk is a real-time high-fidelity lip-sync model: a talking-head
//! video (or image) + new audio in, the same face with its mouth
//! repainted to the new audio out. 25 fps, 256x256 face region,
//! single-step latent inpainting.
//!
//! Lane: proposed **Lane D — model-inference lane** (same lane
//! LatentSync was mapped to). All three gates are closed here: no
//! weights downloaded, no GPU in this VM, and lip-sync of a real
//! person needs explicit written consent. Model inference, training,
//! face detection/landmarks and the realtime pipeline are all refused
//! as `Unsupported`; sync is verified only from caller-supplied
//! measurements, never invented. The consent hard gate runs FIRST:
//! a real person without valid written consent refuses the whole job
//! as `Cancelled` before any other step.

pub mod consent;
pub mod job;
pub mod preprocess;
pub mod render;
pub mod sync;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use consent::{Consent, ConsentGate, SubjectKind};
use job::{MuseTalkJob, RenderMode};
use preprocess::{BboxShift, ModelVersion, PreprocessPlan};
use render::RenderPlan;
use sync::SyncMeasurement;

/// Frame rate MuseTalk was trained at and recommends (25 fps).
pub const TRAINING_FPS: u32 = 25;
/// Face-region size the model inpaints (256 x 256).
pub const FACE_REGION_PX: u32 = 256;
/// Audio sample rate the whisper-tiny encoder expects (16 kHz).
pub const AUDIO_SAMPLE_RATE_HZ: u32 = 16_000;
/// Ali Studio loudness target for delivered audio.
pub const LOUDNESS_LUFS: f32 = -14.0;

/// One MuseTalk run: consent gate -> preprocess plan -> render plan
/// (first-frame tuning) -> model pass (refused, recorded as a plan)
/// -> sync check on caller-supplied measurements -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MuseTalkRequest {
    /// "real" (a real, identifiable person — written consent mandatory)
    /// or "synthetic" (synthetic avatar / drawn character).
    pub subject: String,
    /// Written consent record for a real person. Absent for a real
    /// person: the job is refused `Cancelled` at the consent gate.
    #[serde(default)]
    pub consent: Option<Consent>,
    /// Model version: "v1" | "v1.5". Absent: v1.5 (recommended).
    #[serde(default)]
    pub version: Option<String>,
    /// Render mode: "normal" | "realtime". Absent: normal. Realtime is
    /// refused at plan time (needs a prepared avatar + GPU).
    #[serde(default)]
    pub mode: Option<String>,
    pub video_path: String,
    pub audio_path: String,
    /// Source video fps, as measured by the caller (ffprobe).
    pub source_fps: u32,
    /// Source audio sample rate in Hz, as measured by the caller.
    pub source_sample_rate_hz: u32,
    /// Mask shift controlling mouth openness (-20..=20).
    pub bbox_shift: i32,
    /// Discovered usable bbox_shift range for this video, if a default
    /// run found one (e.g. [-9, 9]).
    #[serde(default)]
    pub discovered_range: Option<(i32, i32)>,
    /// Clip duration in ms for the render plan.
    pub render_duration_ms: u64,
    /// Export preset: "reels" | "shorts" | "tiktok".
    pub preset: String,
    /// Caller-measured SyncNet confidence (>= 3.0 to pass).
    #[serde(default)]
    pub sync_confidence: Option<f32>,
    /// Caller-measured a/v offset in ms (+ = audio late, within ±40).
    #[serde(default)]
    pub sync_av_offset_ms: Option<i64>,
    /// Delivered loudness in LUFS (target -14).
    pub loudness_lufs: f32,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MuseTalkResult {
    pub state: String,
    pub subject: String,
    pub version: String,
    pub preset: String,
    pub duration_ms: u64,
    pub frames: u64,
    pub sync_verified: bool,
    pub loudness_lufs: f32,
    pub loudness_on_target: bool,
    /// ffmpeg conversion commands (fps / resample), as data only.
    pub ffmpeg_plan: Vec<String>,
}

pub fn run_musetalk(req: MuseTalkRequest) -> Result<MuseTalkResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "musetalk", req.execute_real,
        "lip-sync inference needs model weights + consent gate; inference refused")?;
    let subject = match req.subject.as_str() {
        "real" => SubjectKind::RealPerson,
        "synthetic" => SubjectKind::SyntheticAvatar,
        other => {
            return Err(DriverError::Input(format!(
                "unknown subject {other:?} (real | synthetic)"
            )))
        }
    };
    let version = match req.version.as_deref().unwrap_or("v1.5") {
        "v1" => ModelVersion::V1,
        "v1.5" => ModelVersion::V15,
        other => {
            return Err(DriverError::Input(format!(
                "unknown MuseTalk version {other:?} (v1 | v1.5)"
            )))
        }
    };
    let mode = match req.mode.as_deref().unwrap_or("normal") {
        "normal" => RenderMode::Normal,
        "realtime" => RenderMode::Realtime,
        other => {
            return Err(DriverError::Input(format!(
                "unknown render mode {other:?} (normal | realtime)"
            )))
        }
    };
    let gate = ConsentGate::new(subject, req.consent);
    let mut job = MuseTalkJob::new(subject, version, mode);
    job.consent(&gate)?;
    let shift = BboxShift::new(req.bbox_shift, req.discovered_range)?;
    let plan = PreprocessPlan::new(
        &req.video_path,
        &req.audio_path,
        req.source_fps,
        req.source_sample_rate_hz,
        version,
        shift,
    )?;
    let ffmpeg_plan = plan.ffmpeg_plan();
    job.preprocess(plan)?;
    let preset = lookup_preset(&req.preset)?;
    let mut render_plan = RenderPlan::new(req.render_duration_ms, preset)?;
    // MuseTalk's own first-frame tuning step: generate only the first
    // frame, tune bbox_shift, then run the full render.
    render_plan.mark_first_frame_checked();
    let frames = render_plan.frame_count();
    job.plan_render(render_plan)?;
    // The model pass itself is refused (no weights, no GPU); record the
    // refusal so the job can still be planned end to end for review.
    job.record_sync_refused()?;
    job.check_sync(SyncMeasurement {
        confidence: req.sync_confidence,
        av_offset_ms: req.sync_av_offset_ms,
    })?;
    let export = job.deliver(preset, req.loudness_lufs)?;
    Ok(MuseTalkResult {
        state: "Delivered".to_string(),
        subject: req.subject,
        version: match version {
            ModelVersion::V1 => "v1".to_string(),
            ModelVersion::V15 => "v1.5".to_string(),
        },
        preset: preset.name.to_string(),
        duration_ms: export.duration_ms,
        frames,
        sync_verified: export.sync_verified,
        loudness_lufs: export.loudness_lufs,
        loudness_on_target: export.loudness_on_target(),
        ffmpeg_plan,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> MuseTalkRequest {
        MuseTalkRequest {
            execute_real: false,
            subject: "real".to_string(),
            consent: Some(Consent::new("Ali", "dub script v3", "2026-12-02", true)),
            version: Some("v1.5".to_string()),
            mode: Some("normal".to_string()),
            video_path: "v.mp4".to_string(),
            audio_path: "a.wav".to_string(),
            source_fps: 30,
            source_sample_rate_hz: 48_000,
            bbox_shift: -7,
            discovered_range: Some((-9, 9)),
            render_duration_ms: 8000,
            preset: "reels".to_string(),
            sync_confidence: Some(5.2),
            sync_av_offset_ms: Some(-12),
            loudness_lufs: -14.0,
        }
    }

    #[test]
    fn musetalk_delivers_with_consent_and_verified_sync() {
        let r = run_musetalk(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.version, "v1.5");
        assert_eq!(r.preset, "reels");
        assert_eq!(r.frames, 200);
        assert!(r.sync_verified);
        assert!(r.loudness_on_target);
        // 30 fps -> 25 fps conversion + 48 kHz -> 16 kHz resample.
        assert_eq!(r.ffmpeg_plan.len(), 2);
    }

    #[test]
    fn musetalk_real_person_without_consent_is_cancelled() {
        let mut req = sample_request();
        req.consent = None;
        assert_eq!(
            run_musetalk(req).unwrap_err().mcp_kind(),
            "cancelled"
        );
    }

    #[test]
    fn musetalk_verbal_only_consent_is_cancelled() {
        let mut req = sample_request();
        req.consent = Some(Consent::new("Ali", "dub script v3", "2026-12-02", false));
        assert_eq!(
            run_musetalk(req).unwrap_err().mcp_kind(),
            "cancelled"
        );
    }

    #[test]
    fn musetalk_synthetic_avatar_needs_no_consent() {
        let mut req = sample_request();
        req.subject = "synthetic".to_string();
        req.consent = None;
        assert_eq!(run_musetalk(req).unwrap().state, "Delivered");
    }

    #[test]
    fn musetalk_realtime_mode_is_refused() {
        let mut req = sample_request();
        req.mode = Some("realtime".to_string());
        assert_eq!(
            run_musetalk(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn musetalk_unmeasured_sync_is_not_measured() {
        let mut req = sample_request();
        req.sync_confidence = None;
        req.sync_av_offset_ms = None;
        assert_eq!(
            run_musetalk(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn musetalk_model_pass_stays_unsupported() {
        // The job state machine refuses the inference step itself; the
        // wrapper records the refusal as a plan instead.
        let mut job = MuseTalkJob::new(
            SubjectKind::SyntheticAvatar,
            ModelVersion::V15,
            RenderMode::Normal,
        );
        job.consent(&ConsentGate::new(SubjectKind::SyntheticAvatar, None))
            .unwrap();
        job.preprocess(
            PreprocessPlan::new(
                "v.mp4",
                "a.wav",
                25,
                16_000,
                ModelVersion::V15,
                BboxShift::new(0, None).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        let mut rp = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        rp.mark_first_frame_checked();
        job.plan_render(rp).unwrap();
        assert_eq!(
            job.sync_lips().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
