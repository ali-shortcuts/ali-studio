//! Shotcut wrapper (Agent AB, round 9).
//!
//! Rust-form workflow shape only — NOT a port of mltframework/shotcut's
//! code (GPL-3.0). Built from the Shotcut workflow shape (edit verbs,
//! filter catalog, keyframes, EDL) re-expressed in original Rust; no repo
//! text was copied and no repo code was run, installed, or built here.
//! Shotcut is GPL-3.0, so its code, docs, and presets are never vendored
//! into Ali Studio — this module is a from-scratch re-expression of the
//! command shape.
//!
//! The shape: a playlist of media, a timeline of video/audio tracks,
//! typed edit verbs (split / trim / ripple / merge / move), a filter
//! catalog with routing rules, time-based keyframes (a pure function of
//! frame), one cross-dissolve transition kind, a review gate (bar 8/10,
//! max 3 rounds), an export plan (exact ffmpeg command as data), and a
//! CMX 3600 EDL writer — all as plans, never a render.
//!
//! DEDUP at merge: the work dir's own `ShotcutErrorKind` / `ShotcutError`
//! block and its `Result` alias were dropped for the crate's single
//! `driver_common::DriverError` and `rust_form::Result`. The work dir's
//! local `ReviewGate` was dropped for the crate's shared
//! `rust_form::ReviewGate` (the same bar-8 / 3-round semantics; the
//! project keeps a `gate` field synced to its public `review_rounds`
//! field). `Clip` / `TimelineClip` / `TrackKind` / `Filter` / `VideoFilter`
//! / `AudioFilter` / `Transition` / `TransitionKind` / `Keyframe` /
//! `Easing` / `KeyframeTrack` / `ExportPreset` gained serde derives so
//! the CLI/MCP request can carry them.
//!
//! Honest refusals, never faked: time remapping and speed != 1.0 are
//! `Unsupported` (and the keyframe rule refuses `t < 0` and `t >
//! end_ms`); MLT render and GPU effects are `Unsupported`; wipes and
//! multicam are `Unsupported` (cross-dissolve only); filters that route
//! to an Ali Studio operation are recorded, everything else is refused
//! `Unsupported` by `route_filter`; delivery needs a caller-measured
//! export duration within 150 ms, else `NotMeasured`.

pub mod shotcut;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use shotcut::{
    Clip, ExportPreset, Filter, KeyframeTrack, Project, TimelineClip, TrackKind, Transition,
};

/// One Shotcut run: import -> timeline ops -> filters -> transitions
/// -> finish -> review -> render plan -> export -> EDL -> verify ->
/// deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ShotcutRequest {
    pub name: String,
    /// Timeline frame rate (1..=120).
    pub fps: u32,
    /// Media playlist (imported in order).
    #[serde(default)]
    pub playlist: Vec<Clip>,
    /// Tracks to add ({kind: "video"|"audio", name}).
    #[serde(default)]
    pub tracks: Vec<TrackInput>,
    /// Clips to append ({track index, clip}).
    #[serde(default)]
    pub appends: Vec<AppendInput>,
    /// Filters to apply ({track, clip_index, filter}).
    #[serde(default)]
    pub filters: Vec<FilterInput>,
    /// Transitions to add (cross_dissolve only).
    #[serde(default)]
    pub transitions: Vec<Transition>,
    /// Keyframe track to validate and evaluate.
    #[serde(default)]
    pub keyframes: Vec<shotcut::Keyframe>,
    /// Optional frame to query the keyframe track at (ms).
    #[serde(default)]
    pub keyframe_query_ms: Option<u64>,
    /// Review scores 0..=10; a pass needs >= 8 and ends the loop.
    #[serde(default)]
    pub review_scores: Vec<u8>,
    /// Export preset name: Reels | Shorts | TikTok | H264Hd | HevcHd |
    /// Av1Hd | ProRes422.
    pub export_preset: String,
    /// Output path for the export plan.
    pub export_output: String,
    /// Caller-measured durations for verify ({key, ms}).
    #[serde(default)]
    pub measured: Vec<(String, u64)>,
    /// Optional key to verify against (e.g. "export").
    #[serde(default)]
    pub verify_key: Option<String>,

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
pub struct AppendInput {
    pub track: usize,
    pub clip: TimelineClip,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FilterInput {
    pub track: usize,
    pub clip_index: usize,
    pub filter: Filter,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ShotcutResult {
    pub stage: String,
    pub clips: usize,
    pub duration_ms: u64,
    pub export_command: String,
    pub edl: String,
    /// Keyframe track value at `keyframe_query_ms`, when queried.
    #[serde(default)]
    pub keyframe_value: Option<f64>,
    pub review_passed: bool,
    pub delivered: bool,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_preset(name: &str) -> Result<ExportPreset> {
    match name {
        "Reels" => Ok(ExportPreset::Reels),
        "Shorts" => Ok(ExportPreset::Shorts),
        "TikTok" => Ok(ExportPreset::TikTok),
        "H264Hd" => Ok(ExportPreset::H264Hd),
        "HevcHd" => Ok(ExportPreset::HevcHd),
        "Av1Hd" => Ok(ExportPreset::Av1Hd),
        "ProRes422" => Ok(ExportPreset::ProRes422),
        other => Err(DriverError::Input(format!(
            "unknown shotcut export preset {other:?} (want Reels|Shorts|TikTok|H264Hd|HevcHd|Av1Hd|ProRes422)"
        ))),
    }
}

pub fn run_shotcut(mut req: ShotcutRequest) -> Result<ShotcutResult> {
    // execute_real: render appended timeline clips from caller files
    // (source_in..+length), vertical for reel presets; the measured
    // duration is taken from the rendered file for verify/deliver.
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let clips: Vec<RealClip> = req.appends.iter().map(|a| RealClip {
            source: a.clip.source.clone(), start_ms: a.clip.source_in_ms,
            end_ms: a.clip.source_in_ms + a.clip.length_ms }).collect();
        let vertical = matches!(req.export_preset.as_str(), "Reels" | "Shorts" | "TikTok");
        // Cross-dissolve transitions render via xfade (round 3);
        // wipe kinds stay refused by the plan validation below.
        let mut transitions = vec![RealTransition {
            kind: "cut".to_string(), duration_ms: 0 };
            clips.len().saturating_sub(1)];
        for tr in &req.transitions {
            if tr.left_clip < transitions.len()
                && tr.kind == shotcut::TransitionKind::CrossDissolve {
                transitions[tr.left_clip] = RealTransition {
                    kind: "cross_dissolve".to_string(),
                    duration_ms: tr.duration_ms };
            }
        }
        let out = output_file(&req.output_path, &req.work_dir, "shotcut.mp4")?;
        let rendered = render_clips(&clips, &[],
            &RenderOpts { vertical, transitions, ..Default::default() },
            &out, "shotcut")?;
        let key = req.verify_key.clone().unwrap_or_else(|| "export".to_string());
        req.measured.retain(|(k, _)| k != &key);
        req.measured.push((key.clone(), rendered.duration_ms));
        req.verify_key = Some(key);
        Some(rendered)
    } else { None };
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "shotcut needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = Project::new(req.name, req.fps)?;
    for clip in req.playlist {
        project.import_media(clip)?;
    }
    for t in req.tracks {
        let kind = match t.kind.as_str() {
            "video" => TrackKind::Video,
            "audio" => TrackKind::Audio,
            other => {
                return Err(DriverError::Input(format!(
                    "unknown shotcut track kind {other:?} (want video|audio)"
                )))
            }
        };
        project
            .timeline
            .add_track(shotcut::Track::new(kind, t.name));
    }
    for a in req.appends {
        project.timeline.append(a.track, a.clip)?;
    }
    for f in req.filters {
        project.add_filter(f.track, f.clip_index, f.filter)?;
    }
    for tr in req.transitions {
        project.add_transition(tr)?;
    }
    let mut keyframe_value = None;
    if !req.keyframes.is_empty() || req.keyframe_query_ms.is_some() {
        let mut track = KeyframeTrack::new();
        for kf in req.keyframes {
            track.add(kf);
        }
        keyframe_value = match req.keyframe_query_ms {
            Some(ms) => Some(track.value_at(ms)?),
            None => None,
        };
    }
    project.finish_edit()?;
    let mut review_passed = false;
    for score in req.review_scores {
        if project.review(score)? {
            review_passed = true;
            break;
        }
    }
    let export = project.export(parse_preset(&req.export_preset)?, req.export_output.clone())?;
    let export_command = export.command_line();
    let edl = project.export_edl()?;
    for (key, ms) in req.measured {
        project.record_measurement(key, ms);
    }
    if let Some(key) = &req.verify_key {
        let plan = project.render_plan()?;
        project.verify(key, plan.duration_ms)?;
        project.deliver(key)?;
    } else {
        return Err(DriverError::NotMeasured(
            "shotcut delivery needs a verify key with a caller-measured export duration".to_string(),
        ));
    }
    let delivered = project.stage == shotcut::ProjectStage::Delivered;
    Ok(ShotcutResult {
        stage: format!("{:?}", project.stage),
        clips: project
            .timeline
            .tracks
            .iter()
            .map(|t| t.clips.len())
            .sum(),
        duration_ms: project.timeline.duration_ms(),
        export_command,
        edl,
        keyframe_value,
        review_passed,
        delivered,
        real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use shotcut::{AudioFilter, Easing, Keyframe, TransitionKind, VideoFilter};

    fn sample_request() -> ShotcutRequest {
        ShotcutRequest {
            name: "launch".to_string(),
            fps: 30,
            playlist: vec![
                Clip::new("intro", "intro.mp4", 10_000),
                Clip::new("main", "main.mp4", 20_000),
            ],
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
            appends: vec![
                AppendInput {
                    track: 0,
                    clip: TimelineClip::new("intro", "intro.mp4", 0, 10_000),
                },
                AppendInput {
                    track: 0,
                    clip: TimelineClip::new("main", "main.mp4", 10_000, 20_000),
                },
            ],
            filters: vec![
                FilterInput {
                    track: 0,
                    clip_index: 0,
                    filter: Filter::Video(VideoFilter::Brightness),
                },
                FilterInput {
                    track: 1,
                    clip_index: 0,
                    filter: Filter::Audio(AudioFilter::Gain),
                },
            ],
            transitions: vec![Transition {
                kind: TransitionKind::CrossDissolve,
                duration_ms: 500,
                left_clip: 0,
            }],
            keyframes: vec![
                Keyframe {
                    at_ms: 0,
                    value: 0.0,
                    easing: Easing::Linear,
                },
                Keyframe {
                    at_ms: 10_000,
                    value: 1.0,
                    easing: Easing::Smoothstep,
                },
            ],
            keyframe_query_ms: Some(5_000),
            review_scores: vec![9],
            export_preset: "Shorts".to_string(),
            export_output: "launch.mp4".to_string(),
            // Render plan duration is 30_000 - 500 (cross-dissolve overlap).
            measured: vec![("export".to_string(), 29_500)],
            verify_key: Some("export".to_string()), execute_real: false,
            source_path: None, output_path: None, work_dir: None,
        }
    }

    #[test]
    fn shotcut_delivers_sample() {
        let r = run_shotcut(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.clips, 2);
        assert_eq!(r.duration_ms, 30_000);
        assert!(r.export_command.contains("launch.mp4"));
        assert!(r.edl.contains("TITLE: ALI STUDIO SHOTCUT SHAPE"));
        assert!(r.keyframe_value.is_some());
        assert!(r.review_passed && r.delivered);
    }

    #[test]
    fn shotcut_wipe_transition_refused() {
        let mut req = sample_request();
        req.transitions = vec![Transition {
            kind: TransitionKind::WipeBar,
            duration_ms: 500,
            left_clip: 0,
        }];
        assert_eq!(
            run_shotcut(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn shotcut_unknown_preset_refused() {
        let mut req = sample_request();
        req.export_preset = "ProRes999".to_string();
        assert_eq!(run_shotcut(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn shotcut_unmeasured_delivery_refused() {
        let mut req = sample_request();
        req.measured.clear();
        assert_eq!(
            run_shotcut(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }
}
