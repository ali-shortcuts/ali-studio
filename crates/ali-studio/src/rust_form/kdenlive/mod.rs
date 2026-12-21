//! Kdenlive wrapper (Agent AB, round 9).
//!
//! Rust-form workflow shape only — NOT a port of KDE/kdenlive's code
//! (GPL-3.0). Built from the Kdenlive workflow shape (bin, proxies,
//! multitrack timeline, 3-point edit, keyframes, effects, subtitles)
//! re-expressed in original Rust; no repo text was copied and no repo
//! code was run, installed, or built here. Kdenlive is GPL-3.0, so its
//! code, docs, and presets are never vendored into Ali Studio — this
//! module is a from-scratch re-expression of the command shape.
//!
//! The shape: a media bin, a proxy plan, a multitrack timeline in
//! Timeline v0.2 shape, 3-point edits (source in/out -> timeline in),
//! an effect chain (video / audio / color / transform) with keyframes
//! (pure functions of frame), transitions (cross-dissolve default),
//! SRT subtitles from caller-supplied transcripts, a review gate
//! (bar 8/10, max 3 rounds), a render plan (exact ffmpeg command as
//! data), and a delivery receipt recorded from caller-measured values
//! only — all as plans, never a render.
//!
//! DEDUP at merge: the work dir's own `KdenliveError` / `KdenliveErrorKind`
//! and its `Result` alias were dropped for the crate's single
//! `driver_common::DriverError` and `rust_form::Result`. The work dir's
//! local `ReviewGate` was dropped for the crate's shared
//! `rust_form::ReviewGate` (same bar-8 / 3-round semantics; the project
//! keeps a `gate` field, and an already-passed project stays passed,
//! while a call after 3 failed rounds is `Cancelled`). The frame helpers
//! `frame_ms` / `snap_to_frame` moved here from the work dir's lib.rs
//! (the Kdenlive timeline uses them) and were dropped from the work
//! dir's lib.rs. `ClipKind` / `Clip` / `ThreePointEdit` / `TrackKind` /
//! `ProxyPlan` / `TransitionKind` / `Transition` gained serde derives so
//! the CLI/MCP request can carry them.
//!
//! Honest refusals, never faked: an edit with `source_end <= source_start`
//! is `Input` (a 1 ms floor, never silently fixed); audio that is
//! silent at the frame is `Input` on `split`; speed != 1.0 is
//! `Unsupported`; MLT render, wipes, multicam, GPU / AI features and
//! effects whose kind is unknown are `Unsupported`; subtitles are built
//! from the caller's transcript only — transcribe stays `Unsupported`
//! (no weights); delivery needs a caller-measured render duration
//! within 150 ms, else `NotMeasured`.

pub mod effects;
pub mod project;
pub mod render;
pub mod subtitles;
pub mod timeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use timeline::ProxyPlan;

/// Frame duration in ms for a frame rate, or an error when `fps` is 0.
/// (Work-dir formula: `1000 / fps` — 33 ms at 30 fps.)
pub fn frame_ms(fps: u32) -> Result<u32> {
    if fps == 0 {
        return Err(DriverError::Input("frame rate must be > 0".to_string()));
    }
    Ok(1000 / fps)
}

/// Snap a millisecond value down to the previous frame boundary.
pub fn snap_to_frame(ms: u32, fps: u32) -> Result<u32> {
    let fms = frame_ms(fps)?;
    Ok(ms / fms * fms)
}

pub use effects::{Effect, EffectKind, Keyframe, KeyframeTrack, Transition, TransitionKind};
pub use project::{KdenliveProject, ProjectStage};
pub use render::{ExportPreset, RenderJob, RenderPlan};
pub use subtitles::{SubtitleLine, SubtitleTrack};
pub use timeline::{Clip, ClipKind, Sequence, ThreePointEdit, Timeline, Track, TrackKind};

/// One Kdenlive run: bin -> proxies -> timeline -> effects ->
/// transitions -> subtitles -> review -> render plan -> verify ->
/// deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KdenliveRequest {
    pub name: String,
    /// Timeline frame rate (1..=120).
    pub fps: u32,
    /// Media bin file paths (imported in order).
    #[serde(default)]
    pub bin: Vec<String>,
    /// Proxy plans to apply.
    #[serde(default)]
    pub proxies: Vec<ProxyPlan>,
    /// Tracks to add ({kind: "video"|"audio", name}).
    #[serde(default)]
    pub tracks: Vec<TrackInput>,
    /// 3-point edits to apply ({track index, edit}).
    #[serde(default)]
    pub edits: Vec<EditInput>,
    /// Clips to place on the first track.
    #[serde(default)]
    pub clips: Vec<Clip>,
    /// Effects to add ({id, kind, params}).
    #[serde(default)]
    pub effects: Vec<EffectInput>,
    /// Transitions to add ({kind, start_ms, duration_ms}).
    #[serde(default)]
    pub transitions: Vec<TransitionInput>,
    /// Subtitle lines from a caller-supplied transcript.
    #[serde(default)]
    pub subtitles: Vec<SubtitleInput>,
    /// Review scores 0..=10; a pass needs >= 8 and ends the loop.
    #[serde(default)]
    pub review_scores: Vec<u32>,
    /// Export preset: reels | shorts | tiktok | custom.
    pub export_preset: String,
    /// Caller-measured render duration in ms for delivery.
    #[serde(default)]
    pub measured_ms: Option<u32>,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TrackInput {
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EditInput {
    pub track: usize,
    pub edit: ThreePointEdit,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EffectInput {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub params: Vec<ParamInput>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParamInput {
    pub name: String,
    pub keyframes: Vec<(u32, f64)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TransitionInput {
    pub kind: String,
    pub start_ms: u32,
    pub duration_ms: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SubtitleInput {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
    /// True when the timing was actually measured.
    pub timing_measured: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KdenliveResult {
    pub stage: String,
    pub duration_ms: u32,
    pub tracks: usize,
    pub effects: usize,
    pub subtitle_lines: usize,
    pub render_command: String,
    pub verified: bool,
    pub receipt: String,
    pub srt: String,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_effect_kind(kind: &str) -> Result<EffectKind> {
    match kind {
        "video" => Ok(EffectKind::Video),
        "audio" => Ok(EffectKind::Audio),
        "color" => Ok(EffectKind::Color),
        "transform" => Ok(EffectKind::Transform),
        other => Err(DriverError::Input(format!(
            "unknown kdenlive effect kind {other:?} (want video|audio|color|transform)"
        ))),
    }
}

fn parse_transition_kind(kind: &str) -> Result<TransitionKind> {
    match kind {
        "cross_dissolve" => Ok(TransitionKind::CrossDissolve),
        "wipe" => Ok(TransitionKind::Wipe),
        "slide" => Ok(TransitionKind::Slide),
        "luma_wipe" => Ok(TransitionKind::LumaWipe),
        "composite" => Ok(TransitionKind::Composite),
        other => Err(DriverError::Input(format!(
            "unknown kdenlive transition kind {other:?} (want cross_dissolve|wipe|slide|luma_wipe|composite)"
        ))),
    }
}

fn parse_preset(name: &str) -> Result<ExportPreset> {
    match name {
        "reels" => Ok(ExportPreset::Reels),
        "shorts" => Ok(ExportPreset::Shorts),
        "tiktok" => Ok(ExportPreset::TikTok),
        "custom" => Ok(ExportPreset::Custom),
        other => Err(DriverError::Input(format!(
            "unknown kdenlive export preset {other:?} (want reels|shorts|tiktok|custom)"
        ))),
    }
}

pub fn run_kdenlive(mut req: KdenliveRequest) -> Result<KdenliveResult> {
    // execute_real: render edit+clip source ranges, burn subtitles,
    // vertical for reel presets; measured from rendered file.
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let mut clips: Vec<RealClip> = req.edits.iter().map(|e| RealClip {
            source: e.edit.source.clone(), start_ms: e.edit.source_in_ms as u64,
            end_ms: e.edit.source_out_ms as u64 }).collect();
        clips.extend(req.clips.iter().map(|c| RealClip {
            source: c.source.clone(), start_ms: c.source_in_ms as u64,
            end_ms: c.source_out_ms as u64 }));
        let cues: Vec<CaptionCue> = req.subtitles.iter().map(|s| CaptionCue {
            start_ms: s.start_ms as u64, end_ms: s.end_ms as u64,
            text: s.text.clone() }).collect();
        let vertical = matches!(req.export_preset.as_str(), "reels" | "shorts" | "tiktok");
        let out = output_file(&req.output_path, &req.work_dir, "kdenlive.mp4")?;
        let rendered = render_clips(&clips, &cues,
            &RenderOpts { vertical, ..Default::default() }, &out, "kdenlive")?;
        req.measured_ms = Some(rendered.duration_ms as u32);
        Some(rendered)
    } else { None };
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "kdenlive needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = KdenliveProject::new(&req.name, req.fps)?;
    for path in req.bin {
        project.import(&path)?;
    }
    for proxy in req.proxies {
        project.plan_proxy(proxy)?;
    }
    for t in req.tracks {
        let kind = match t.kind.as_str() {
            "video" => TrackKind::Video,
            "audio" => TrackKind::Audio,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown kdenlive track kind {other:?} (want video|audio)"
                )))
            }
        };
        project.timeline.add_track(kind, &t.name);
    }
    for e in req.edits {
        project.timeline.apply_three_point(e.track, &e.edit)?;
    }
    for clip in req.clips {
        project.place_clip(clip)?;
    }
    for e in req.effects {
        let mut effect = Effect::new(&e.id, parse_effect_kind(&e.kind)?)?;
        for p in e.params {
            let track = effect.param(&p.name);
            for (ms, value) in p.keyframes {
                track.add(ms, value)?;
            }
        }
        project.add_effect(effect)?;
    }
    for t in req.transitions {
        let transition =
            Transition::new(parse_transition_kind(&t.kind)?, t.start_ms, t.duration_ms)?;
        project.add_transition(transition)?;
    }
    let mut subtitle_track = SubtitleTrack::new();
    let has_subtitles = !req.subtitles.is_empty();
    for s in req.subtitles {
        let line = SubtitleLine::new(s.start_ms, s.end_ms, &s.text, s.timing_measured)?;
        subtitle_track.add(line)?;
    }
    if has_subtitles {
        project.add_subtitles(subtitle_track)?;
    }
    let mut review_passed = false;
    for score in req.review_scores {
        if project.review(score)? {
            review_passed = true;
            break;
        }
    }
    let _ = review_passed;
    let plan = project.render_plan(parse_preset(&req.export_preset)?)?;
    let verified = project.verify(req.measured_ms)?;
    let receipt = project.receipt()?;
    let srt = project.subtitles.to_srt();
    Ok(KdenliveResult {
        stage: format!("{:?}", project.stage),
        duration_ms: project.timeline.duration_ms(),
        tracks: project.timeline.tracks.len(),
        effects: project.effects.len(),
        subtitle_lines: project.subtitles.lines.len(),
        render_command: plan.job.command(),
        verified,
        receipt,
        srt,
        real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use timeline::ClipKind;

    fn sample_request() -> KdenliveRequest {
        KdenliveRequest {
            name: "launch".to_string(),
            fps: 30,
            bin: vec!["intro.mp4".to_string(), "main.mp4".to_string()],
            proxies: vec![ProxyPlan::new("intro.mp4", (640, 360), (1920, 1080)).unwrap()],
            tracks: vec![
                TrackInput {
                    kind: "video".to_string(),
                    name: "V1".to_string(),
                },
                TrackInput {
                    kind: "audio".to_string(),
                    name: "A1".to_string(),
                },
            ],
            edits: vec![EditInput {
                track: 0,
                edit: ThreePointEdit {
                    source: "intro.mp4".to_string(),
                    kind: ClipKind::Video,
                    source_in_ms: 0,
                    source_out_ms: 10_000,
                    timeline_at_ms: 0,
                    insert: false,
                },
            }],
            clips: vec![Clip::new("main.mp4", ClipKind::Video, 10_000, 20_000, 10_000).unwrap()],
            effects: vec![EffectInput {
                id: "transform".to_string(),
                kind: "transform".to_string(),
                params: vec![ParamInput {
                    name: "opacity".to_string(),
                    keyframes: vec![(0, 0.0), (1_000, 1.0)],
                }],
            }],
            transitions: vec![TransitionInput {
                kind: "cross_dissolve".to_string(),
                start_ms: 10_000,
                duration_ms: 500,
            }],
            subtitles: vec![SubtitleInput {
                start_ms: 0,
                end_ms: 2_000,
                text: "Hello".to_string(),
                timing_measured: true,
            }],
            review_scores: vec![9],
            export_preset: "shorts".to_string(),
            measured_ms: Some(20_000), execute_real: false, source_path: None,
            output_path: None, work_dir: None,
        }
    }

    #[test]
    fn kdenlive_delivers_sample() {
        let r = run_kdenlive(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.duration_ms, 20_000);
        assert_eq!(r.tracks, 2);
        assert_eq!(r.effects, 1);
        assert_eq!(r.subtitle_lines, 1);
        assert!(r.render_command.contains("-vf"));
        assert!(r.verified);
        assert!(r.receipt.contains("verified"));
        assert!(r.srt.contains("Hello"));
    }

    #[test]
    fn kdenlive_bad_edit_refused() {
        let mut req = sample_request();
        req.edits = vec![EditInput {
            track: 0,
            edit: ThreePointEdit {
                source: "intro.mp4".to_string(),
                kind: ClipKind::Video,
                source_in_ms: 10_000,
                source_out_ms: 10_000,
                timeline_at_ms: 0,
                insert: false,
            },
        }];
        assert_eq!(run_kdenlive(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn kdenlive_unmeasured_delivery_refused() {
        let mut req = sample_request();
        req.measured_ms = None;
        assert_eq!(
            run_kdenlive(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }
}
