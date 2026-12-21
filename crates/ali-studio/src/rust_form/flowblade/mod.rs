//! Flowblade wrapper (Agent AC, round 10).
//!
//! Rust-form workflow shape only — NOT a port of jliljebl/flowblade's
//! code (GPL-3.0). Built from the Flowblade workflow shape (insert
//! editing, compositors, filters, Range Log, batch rendering)
//! re-expressed in original Rust; no repo text was copied and no repo
//! code was run, installed, or built here. Flowblade is GPL-3.0, so
//! its code, docs, and presets are never vendored into Ali Studio —
//! this module is a from-scratch re-expression of the command shape.
//!
//! The shape: insert editing is the core (clips sit tight; `Insert`
//! shifts later clips right, `Overwrite` removes what is under the
//! range, `Append` goes to the track end, `Lift` refuses an occupied
//! range; `cut_at` splits one clip into two; ripple delete closes
//! the gap), a 21-track limit, parenting, audio sync, a
//! frame-accurate rule that is rational not float (a boundary is
//! on-frame iff `ms * fps % 1000 == 0`), compositors (Mix / Zoom /
//! Move / Rotate, 19 blend modes, keyframed params as pure functions
//! of time), pattern wipes, fades, a filter catalog as data (9 image
//! + 6 audio categories), a Range Log, a batch queue, media
//! re-linking, a review gate (bar 8/10, max 3 rounds), and a render
//! plan (ffmpeg argv as data, never executed) — all as plans, never
//! a render. A single video track renders via the crate's concat
//! path at merge time; the plan records the invocation shape.
//!
//! DEDUP at merge: the work dir's own `FlowError` (the 7 MCP kinds
//! 1:1, with free `input` / `unsupported` constructors) and its
//! `Result` alias were dropped for the crate's single
//! `driver_common::DriverError` and `rust_form::Result`
//! (`Cancelled` is a unit variant in both, motion-design
//! precedent; `FlowError::report()` is `DriverError::report()`).
//! The work dir's review gate is inline state on the project
//! (`review_rounds` counter, 3rd failure -> `Cancelled`) — kept
//! as-is, since the shared `rust_form::ReviewGate` records
//! multi-axis rounds and Flowblade's gate is a single score.
//! `Ms` / `Clip` / `PlacedClip` / `Track` / `Timeline` /
//! `PlaceMethod` / `Compositor` / `CompositorKind` / `BlendMode` /
//! `Keyframe` / `KeyframedParam` / `Wipe` / `FilterSpec` /
//! `AppliedFilter` / `RangeLogEntry` / `BatchItem` / `RenderPlan`
//! stay module-local: they are Flowblade's own command-model
//! shapes (the crate's shared `TimeRangeMs` is a range, not
//! Flowblade's `Ms` timestamp).
//!
//! Honest refusals, never faked: MLT render itself (no MLT here)
//! — including real compositor / wipe / filter application (the
//! catalog is data only), GPU encoding (VAAPI/NVENC — no GPU in
//! this VM), generators, G'Mic tool, USB Shuttle control,
//! multi-track render beyond Ali Studio's 1 video + 1 audio track
//! (Flowblade allows 21 tracks; the plan refuses, it does not
//! silently drop tracks), speed != 1.0 (not modelled at all),
//! delivery verified only from measured durations (±150 ms
//! tolerance, unmeasured -> `NotMeasured`).

pub mod compositor;
pub mod filters;
pub mod project;
pub mod timeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use compositor::{BlendMode, Compositor, Keyframe, KeyframedParam, Wipe};
use filters::{AppliedFilter, FilterSpec};
use project::{BatchItem, FlowbladeProject, RangeLogEntry, Stage};
use timeline::{Clip, PlaceMethod, PlacedClip};

pub use project::RenderPlan;

/// One Flowblade run: import -> place -> edit -> range log ->
/// compositors / wipes / filters -> batch queue -> review ->
/// render plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FlowbladeRequest {
    pub name: String,
    /// Timeline frame rate.
    pub fps: u32,
    /// Media clips ({id, path, duration_ms}).
    #[serde(default)]
    pub media: Vec<ClipInput>,
    /// Tracks to add ({name, is_video}).
    #[serde(default)]
    pub tracks: Vec<TrackInput>,
    /// Clips to place ({track, clip_id, method, start_ms}).
    #[serde(default)]
    pub places: Vec<PlaceInput>,
    /// Range Log entries ({clip_id, in_ms, out_ms, label}).
    #[serde(default)]
    pub range_log: Vec<RangeLogInput>,
    /// Compositors ({source_track, target_track, start_ms, end_ms,
    /// blend, scale_keyframes [[ms, value]]}).
    #[serde(default)]
    pub compositors: Vec<CompositorInput>,
    /// Pattern wipes ({id, duration_ms}).
    #[serde(default)]
    pub wipes: Vec<WipeInput>,
    /// Filters ({family "image"|"audio", name, category, start_ms,
    /// end_ms}).
    #[serde(default)]
    pub filters: Vec<FilterInput>,
    /// Batch items ({name, start_ms, end_ms, output}).
    #[serde(default)]
    pub batch: Vec<BatchInput>,
    /// Review scores 0..=10; a pass needs >= 8 and ends the loop.
    #[serde(default)]
    pub review_scores: Vec<u32>,
    /// Render plan ({output, width, height}).
    pub render: RenderInput,
    /// Caller-measured render duration in ms for delivery.
    #[serde(default)]
    pub measured_ms: Option<u64>,

    /// Round 3 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` (animation stills) or
    /// `real_clips` (timeline ranges, with `real_transitions`)
    /// or a single `source_path` rendered whole.
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub real_frames: Vec<crate::rust_form::real_render::RealFrame>,
    #[serde(default)]
    pub real_clips: Vec<crate::rust_form::real_render::RealClip>,
    #[serde(default)]
    pub real_transitions: Vec<crate::rust_form::real_render::RealTransition>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub real_width: Option<u32>,
    #[serde(default)]
    pub real_height: Option<u32>,
    #[serde(default)]
    pub real_vertical: bool,
    #[serde(default)]
    pub real_effects: Vec<crate::rust_form::real_render::RealEffect>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClipInput {
    pub id: String,
    pub path: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TrackInput {
    pub name: String,
    pub is_video: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlaceInput {
    pub track: usize,
    pub clip_id: String,
    /// insert | overwrite | append | lift.
    pub method: String,
    #[serde(default)]
    pub start_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RangeLogInput {
    pub clip_id: String,
    pub in_ms: u64,
    pub out_ms: u64,
    pub label: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CompositorInput {
    pub source_track: String,
    pub target_track: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// normal | add | subtract | multiply | screen | overlay |
    /// hard_light | soft_light | darken | lighten | difference |
    /// exclusion | color_dodge | color_burn | linear_dodge |
    /// linear_burn | vivid_light | pin_light | luminosity.
    #[serde(default)]
    pub blend: String,
    /// Scale keyframes [[ms, value]] (empty = hold 1.0).
    #[serde(default)]
    pub scale_keyframes: Vec<(u64, f64)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WipeInput {
    pub id: u32,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FilterInput {
    /// image | audio.
    pub family: String,
    pub name: String,
    pub category: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BatchInput {
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub output: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenderInput {
    pub output: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FlowbladeResult {
    pub stage: String,
    pub duration_ms: u64,
    pub tracks: usize,
    pub range_log: usize,
    pub batch_items: usize,
    #[serde(default)]
    pub render_refused: Option<String>,
    pub render_argv: Vec<String>,
    pub delivered: bool,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_place_method(method: &str) -> Result<PlaceMethod> {
    match method {
        "insert" => Ok(PlaceMethod::Insert),
        "overwrite" => Ok(PlaceMethod::Overwrite),
        "append" => Ok(PlaceMethod::Append),
        "lift" => Ok(PlaceMethod::Lift),
        other => Err(DriverError::Input(format!(
            "unknown flowblade place method {other:?} (want insert|overwrite|append|lift)"
        ))),
    }
}

fn parse_blend_mode(mode: &str) -> Result<BlendMode> {
    match mode {
        "" | "normal" => Ok(BlendMode::Normal),
        "add" => Ok(BlendMode::Add),
        "subtract" => Ok(BlendMode::Subtract),
        "multiply" => Ok(BlendMode::Multiply),
        "screen" => Ok(BlendMode::Screen),
        "overlay" => Ok(BlendMode::Overlay),
        "hard_light" => Ok(BlendMode::HardLight),
        "soft_light" => Ok(BlendMode::SoftLight),
        "darken" => Ok(BlendMode::Darken),
        "lighten" => Ok(BlendMode::Lighten),
        "difference" => Ok(BlendMode::Difference),
        "exclusion" => Ok(BlendMode::Exclusion),
        "color_dodge" => Ok(BlendMode::ColorDodge),
        "color_burn" => Ok(BlendMode::ColorBurn),
        "linear_dodge" => Ok(BlendMode::LinearDodge),
        "linear_burn" => Ok(BlendMode::LinearBurn),
        "vivid_light" => Ok(BlendMode::VividLight),
        "pin_light" => Ok(BlendMode::PinLight),
        "luminosity" => Ok(BlendMode::Luminosity),
        other => Err(DriverError::Input(format!(
            "unknown flowblade blend mode {other:?}"
        ))),
    }
}

pub fn run_flowblade(mut req: FlowbladeRequest) -> Result<FlowbladeResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "flowblade", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "flowblade needs at least one review score (bar 8/10)".to_string(),
        ));
    }
    let mut project = FlowbladeProject::new(&req.name, req.fps);
    let clips: Vec<Clip> = req
        .media
        .iter()
        .map(|c| Clip::new(&c.id, &c.path, c.duration_ms))
        .collect();
    project.import_media(clips.clone())?;
    for t in req.tracks {
        project.timeline.add_track(t.name, t.is_video)?;
    }
    for p in req.places {
        let clip = clips
            .iter()
            .find(|c| c.name == p.clip_id)
            .ok_or_else(|| {
                DriverError::Input(format!("no flowblade media {:?}", p.clip_id))
            })?
            .clone();
        let placed = PlacedClip::new(clip, p.start_ms);
        project
            .timeline
            .tracks
            .get_mut(p.track)
            .ok_or_else(|| DriverError::Input(format!("no flowblade track {}", p.track)))?
            .place(placed, parse_place_method(&p.method)?)?;
    }
    project.edit()?;
    for r in req.range_log {
        let clip = clips
            .iter()
            .find(|c| c.name == r.clip_id)
            .ok_or_else(|| {
                DriverError::Input(format!("no flowblade media {:?}", r.clip_id))
            })?;
        project
            .range_log
            .push(RangeLogEntry::new(clip, r.in_ms, r.out_ms, r.label)?);
    }
    for c in req.compositors {
        let mut comp = Compositor::mix(&c.source_track, &c.target_track, c.start_ms, c.end_ms)?;
        comp.blend = parse_blend_mode(&c.blend)?;
        if !c.scale_keyframes.is_empty() {
            comp.scale = KeyframedParam::new(
                c.scale_keyframes
                    .iter()
                    .map(|(ms, v)| Keyframe::new(*ms, *v))
                    .collect(),
            )?;
        }
        project.add_compositor(comp)?;
    }
    for w in req.wipes {
        project.wipes.push(Wipe::builtin(w.id, w.duration_ms)?);
    }
    for f in req.filters {
        let spec = match f.family.as_str() {
            "image" => FilterSpec::image(&f.name, &f.category),
            "audio" => FilterSpec::audio(&f.name, &f.category),
            other => {
                return Err(DriverError::Input(format!(
                    "unknown flowblade filter family {other:?} (want image|audio)"
                )))
            }
        };
        project
            .filters
            .push(AppliedFilter::new(spec, f.start_ms, f.end_ms)?);
    }
    for b in req.batch {
        project.queue_batch(BatchItem::new(&b.name, b.start_ms, b.end_ms, &b.output)?)?;
    }
    for score in req.review_scores {
        if project.review(score)? {
            break;
        }
    }
    // Render plan refuses while compositors or wipes are attached
    // (they need MLT). Record the refusal, drop them, and plan
    // again — the same flow the work dir's demo follows.
    let mut render_refused = None;
    let plan = match project.render_plan(&req.render.output, req.render.width, req.render.height) {
        Ok(plan) => plan,
        Err(e) => {
            render_refused = Some(e.report());
            project.compositors.clear();
            project.wipes.clear();
            project.render_plan(&req.render.output, req.render.width, req.render.height)?
        }
    };
    project.deliver(&plan, req.measured_ms)?;
    Ok(FlowbladeResult {
        stage: format!("{:?}", project.stage),
        duration_ms: project.timeline.duration_ms(),
        tracks: project.timeline.tracks.len(),
        range_log: project.range_log.len(),
        batch_items: project.batch_queue.len(),
        render_refused,
        render_argv: plan.ffmpeg_argv,
        delivered: project.stage == Stage::Delivered,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> FlowbladeRequest {
        FlowbladeRequest {
            name: "flowblade-demo".to_string(),
            fps: 25,
            media: vec![
                ClipInput {
                    id: "a".to_string(),
                    path: "/media/a.mp4".to_string(),
                    duration_ms: 4000,
                },
                ClipInput {
                    id: "b".to_string(),
                    path: "/media/b.mp4".to_string(),
                    duration_ms: 3000,
                },
            ],
            tracks: vec![TrackInput {
                name: "V1".to_string(),
                is_video: true,
            }],
            places: vec![
                PlaceInput {
                    track: 0,
                    clip_id: "a".to_string(),
                    method: "append".to_string(),
                    start_ms: 0,
                },
                PlaceInput {
                    track: 0,
                    clip_id: "b".to_string(),
                    method: "append".to_string(),
                    start_ms: 0,
                },
            ],
            range_log: vec![RangeLogInput {
                clip_id: "a".to_string(),
                in_ms: 1000,
                out_ms: 3000,
                label: "best take".to_string(),
            }],
            compositors: vec![CompositorInput {
                source_track: "V1".to_string(),
                target_track: "V1".to_string(),
                start_ms: 0,
                end_ms: 4000,
                blend: "add".to_string(),
                scale_keyframes: vec![(0, 1.0), (4000, 1.5)],
            }],
            wipes: vec![WipeInput {
                id: 3,
                duration_ms: 500,
            }],
            filters: vec![FilterInput {
                family: "image".to_string(),
                name: "brightness".to_string(),
                category: "color correction".to_string(),
                start_ms: 0,
                end_ms: 4000,
            }],
            batch: vec![BatchInput {
                name: "part1".to_string(),
                start_ms: 0,
                end_ms: 2000,
                output: "/tmp/part1.mp4".to_string(),
            }],
            review_scores: vec![7, 9],
            render: RenderInput {
                output: "/tmp/out.mp4".to_string(),
                width: 1280,
                height: 720,
            },
            measured_ms: Some(7000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn flowblade_full_flow_delivers_with_refusal_recorded() {
        let r = run_flowblade(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.duration_ms, 7000);
        assert!(r.render_refused.is_some());
        assert!(r.render_argv.contains(&"ffmpeg".to_string()));
        assert!(r.delivered);
    }

    #[test]
    fn flowblade_clean_timeline_plans_without_refusal() {
        let mut req = sample_request();
        req.compositors = vec![];
        req.wipes = vec![];
        let r = run_flowblade(req).unwrap();
        assert_eq!(r.render_refused, None);
        assert_eq!(r.stage, "Delivered");
    }
}
