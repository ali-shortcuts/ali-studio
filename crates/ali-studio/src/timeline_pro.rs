//! Timeline-Pro round (2026-12-15): nested sequences, adjustment
//! layers, clip masks, track lock/mute/solo/hide.
//!
//! Model additions live on the core types (serde-default, older
//! project files load unchanged):
//! - `Project.sequences`: named timelines; a clip with
//!   `sequence_ref` renders that timeline recursively (depth cap
//!   [`MAX_SEQUENCE_DEPTH`], cycles refused by name).
//! - `TrackKind::Adjustment`: clips carry `real_effects` in
//!   metadata (same JSON as execute_real specs); the effects are
//!   applied to the composite below during the clip's time range.
//! - `Clip.mask`: rectangle/ellipse, normalised geometry, feather,
//!   invert. Base-track masks black out outside the shape; PiP
//!   masks cut alpha over the base. Rendered with ffmpeg `geq`
//!   expressions (exact per-pixel factor, slower than a shader —
//!   labelled, not hidden).
//! - Track `locked` (edit protection), `muted` (audio), `solo`,
//!   `hidden` (video/adjustment). Clip `enabled` already existed
//!   and is honoured everywhere in render.

use crate::rust_form::real_render::{effect_chains_dims, volume_keyframe_filter, RealEffect};
use crate::{Project, Timeline, TimelineItem, Track, TrackKind, VideoError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

pub const MAX_SEQUENCE_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskShape {
    Rectangle,
    Ellipse,
}

/// Clip mask in normalised frame coordinates (0..=1).
/// `feather` is a fraction of frame width (0 = hard edge).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClipMask {
    pub shape: MaskShape,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub feather: f64,
    #[serde(default)]
    pub invert: bool,
}

impl ClipMask {
    pub fn validate(&self, clip_name: &str) -> Result<(), VideoError> {
        for (field, v, lo, hi) in [
            ("x", self.x, 0.0, 1.0),
            ("y", self.y, 0.0, 1.0),
            ("w", self.w, 0.01, 1.0),
            ("h", self.h, 0.01, 1.0),
            ("feather", self.feather, 0.0, 0.5),
        ] {
            if !v.is_finite() || v < lo || v > hi {
                return Err(VideoError::InvalidInput(format!(
                    "clip {clip_name:?} mask {field}={v} out of range {lo}..={hi}"
                )));
            }
        }
        if self.x + self.w > 1.001 || self.y + self.h > 1.001 {
            return Err(VideoError::InvalidInput(format!(
                "clip {clip_name:?} mask extends past the frame (x+w={}, y+h={})",
                self.x + self.w,
                self.y + self.h
            )));
        }
        Ok(())
    }

    /// ffmpeg geq factor expression: 1 inside the shape, 0 outside,
    /// smooth across the feather band. Uses geq vars X, Y, W, H.
    /// Commas escaped for filtergraph embedding.
    pub fn factor_expr(&self) -> String {
        // Signed distance (normalised, approx): positive inside.
        let d = match self.shape {
            MaskShape::Rectangle => format!(
                "min(min(X/W-{x:.6}\\,{x1:.6}-X/W)\\,min(Y/H-{y:.6}\\,{y1:.6}-Y/H))",
                x = self.x,
                x1 = self.x + self.w,
                y = self.y,
                y1 = self.y + self.h
            ),
            MaskShape::Ellipse => format!(
                "(1-sqrt(pow((X/W-{cx:.6})/{rx:.6}\\,2)+pow((Y/H-{cy:.6})/{ry:.6}\\,2)))*{rmin:.6}",
                cx = self.x + self.w / 2.0,
                cy = self.y + self.h / 2.0,
                rx = (self.w / 2.0).max(0.001),
                ry = (self.h / 2.0).max(0.001),
                rmin = (self.w.min(self.h) / 2.0).max(0.001)
            ),
        };
        let f = if self.feather > 0.0001 {
            format!(
                "clip(0.5+({d})/{:.6}\\,0\\,1)",
                2.0 * self.feather
            )
        } else {
            format!("if(gt({d}\\,0)\\,1\\,0)")
        };
        if self.invert {
            format!("(1-({f}))")
        } else {
            f
        }
    }
}

/// One adjustment-layer clip to apply over the composite.
#[derive(Debug, Clone)]
pub struct AdjustmentItem {
    pub name: String,
    pub start_s: f64,
    pub duration_s: f64,
    pub effects: Vec<RealEffect>,
}

/// Build the adjustment plan from all visible adjustment tracks,
/// in track order (later tracks apply later). Disabled clips and
/// gaps advance position only. Transitions refuse.
pub fn adjustment_plan(timeline: &Timeline) -> Result<Vec<AdjustmentItem>, VideoError> {
    let mut out = Vec::new();
    for track in &timeline.tracks {
        if track.kind != TrackKind::Adjustment || track.hidden {
            continue;
        }
        let mut pos_frames: i64 = 0;
        for item in &track.items {
            match item {
                TimelineItem::Clip(c) => {
                    if c.enabled {
                        if c.sequence_ref.is_some() {
                            return Err(VideoError::Unsupported(format!(
                                "adjustment clip {:?} cannot be a nested sequence",
                                c.name
                            )));
                        }
                        let effects = clip_real_effects(c)?;
                        if effects.is_empty() {
                            return Err(VideoError::InvalidInput(format!(
                                "adjustment clip {:?} has no real_effects in metadata",
                                c.name
                            )));
                        }
                        out.push(AdjustmentItem {
                            name: c.name.clone(),
                            start_s: pos_frames as f64 / timeline.fps as f64,
                            duration_s: c.effective_seconds(),
                            effects,
                        });
                    }
                    pos_frames += c.duration_frames();
                }
                TimelineItem::Gap { duration } => pos_frames += duration.value,
                TimelineItem::Transition(t) => {
                    return Err(VideoError::Unsupported(format!(
                        "adjustment track transition {:?} is not supported",
                        t.kind
                    )))
                }
            }
        }
    }
    Ok(out)
}

/// Parse `metadata["real_effects"]` (execute_real effect JSON).
pub fn clip_real_effects(c: &crate::Clip) -> Result<Vec<RealEffect>, VideoError> {
    match c.metadata.get("real_effects") {
        None => Ok(Vec::new()),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
            VideoError::InvalidInput(format!(
                "clip {:?} metadata real_effects is not a valid effect list: {e}",
                c.name
            ))
        }),
    }
}

/// One base-clip volume effect to apply to the base audio during
/// [start_s, start_s+duration_s). Filters are ready ffmpeg
/// `volume` filters with absolute-time expressions + enable window.
#[derive(Debug, Clone)]
pub struct ClipVolumeItem {
    pub name: String,
    pub filters: Vec<String>,
}

/// Build ready `volume` filters for volume/volume_keyframes
/// effects, offset to `start_s` and gated to the clip window.
/// Other kinds refuse by name. Shared by base-clip and audio-clip
/// effect handling (audio clips pass start_s=0, no gate needed
/// because the item stream is trimmed to the clip).
pub fn volume_effect_filters(
    clip_name: &str,
    effects: &[RealEffect],
    start_s: f64,
    duration_s: f64,
    gate: bool,
) -> Result<Vec<String>, VideoError> {
    let mut out = Vec::new();
    let planned_ms = (duration_s * 1000.0).round() as u64;
    for e in effects {
        let f = match e.kind.as_str() {
            "volume" => {
                let g = e.gain_db.ok_or_else(|| {
                    VideoError::InvalidInput(format!(
                        "clip {clip_name:?} effect volume: gain_db is required"
                    ))
                })?;
                if !g.is_finite() || !(-60.0..=24.0).contains(&g) {
                    return Err(VideoError::InvalidInput(format!(
                        "clip {clip_name:?} effect volume: gain_db={g} out of range -60..=24"
                    )));
                }
                format!("volume={g:.2}dB")
            }
            "volume_keyframes" => {
                // Reuse effect_chains validation for range/shape.
                let chains = effect_chains_dims(
                    std::slice::from_ref(e),
                    planned_ms,
                    None,
                )
                .map_err(|err| err.to_video_error())?;
                let _ = chains;
                volume_keyframe_filter(
                    &e.keyframes,
                    (start_s * 1000.0).round() as u64,
                )
            }
            other => {
                return Err(VideoError::Unsupported(format!(
                    "clip {clip_name:?}: effect {other:?} is not a volume effect"
                )))
            }
        };
        out.push(if gate {
            format!(
                "{f}:enable='between(t,{start_s:.6},{:.6})'",
                start_s + duration_s
            )
        } else {
            f
        });
    }
    Ok(out)
}

/// Split base-track clip `real_effects` into video passes
/// (AdjustmentItem machinery, applied before PiP/adjustment) and
/// volume passes for the base audio. Keyframe at_ms are relative
/// to the clip start. Audio-only kinds other than volume refuse
/// by name; chromakey plate / dimension-changing kinds refuse in
/// the adjustment pass as before.
pub fn clip_effects_plan(
    timeline: &Timeline,
    base: &Track,
) -> Result<(Vec<AdjustmentItem>, Vec<ClipVolumeItem>), VideoError> {
    let mut video = Vec::new();
    let mut volume = Vec::new();
    let mut pos_frames: i64 = 0;
    let mut overlap_s = 0.0f64;
    for item in &base.items {
        match item {
            TimelineItem::Clip(c) => {
                if c.enabled {
                    let effects = clip_real_effects(c)?;
                    if !effects.is_empty() {
                        let start_s = (pos_frames as f64 / timeline.fps as f64
                            - overlap_s)
                            .max(0.0);
                        let duration_s = c.effective_seconds();
                        let (mut vfx, mut afx) = (Vec::new(), Vec::new());
                        for e in effects {
                            match e.kind.as_str() {
                                "volume" | "volume_keyframes" => afx.push(e),
                                "eq_bands" | "compressor" | "reverb" | "denoise"
                                | "fade_in" | "fade_out" => {
                                    return Err(VideoError::Unsupported(format!(
                                        "clip {:?}: effect {:?} does not render on a timeline clip (volume/volume_keyframes and video keyframe effects do)",
                                        c.name, e.kind
                                    )))
                                }
                                _ => vfx.push(e),
                            }
                        }
                        if !vfx.is_empty() {
                            video.push(AdjustmentItem {
                                name: c.name.clone(),
                                start_s,
                                duration_s,
                                effects: vfx,
                            });
                        }
                        if !afx.is_empty() {
                            volume.push(ClipVolumeItem {
                                name: c.name.clone(),
                                filters: volume_effect_filters(
                                    &c.name, &afx, start_s, duration_s, true,
                                )?,
                            });
                        }
                    }
                }
                pos_frames += c.duration_frames();
            }
            TimelineItem::Gap { duration } => pos_frames += duration.value,
            TimelineItem::Transition(t) => {
                overlap_s += t.in_offset.seconds() + t.out_offset.seconds();
            }
        }
    }
    Ok((video, volume))
}

/// Effective video tracks for render: hidden excluded; if any
/// video track is solo, only solo (and not hidden) tracks show.
pub fn effective_video_tracks(timeline: &Timeline) -> Vec<&Track> {
    let any_solo = timeline
        .tracks
        .iter()
        .any(|t| t.kind == TrackKind::Video && t.solo && !t.items.is_empty());
    timeline
        .tracks
        .iter()
        .filter(|t| {
            t.kind == TrackKind::Video
                && !t.items.is_empty()
                && !t.hidden
                && (!any_solo || t.solo)
        })
        .collect()
}

/// Effective audio tracks: muted excluded; solo restricts.
pub fn effective_audio_tracks(timeline: &Timeline) -> Vec<&Track> {
    let any_solo = timeline
        .tracks
        .iter()
        .any(|t| t.kind == TrackKind::Audio && t.solo && !t.items.is_empty());
    timeline
        .tracks
        .iter()
        .filter(|t| {
            t.kind == TrackKind::Audio
                && !t.items.is_empty()
                && !t.muted
                && (!any_solo || t.solo)
        })
        .collect()
}

/// All sequence names referenced by a timeline (enabled or not —
/// a disabled cycle is still a broken project, but render only
/// resolves enabled clips; graph check uses enabled only).
pub fn sequence_refs(timeline: &Timeline) -> Vec<String> {
    let mut refs = Vec::new();
    for track in &timeline.tracks {
        for item in &track.items {
            if let TimelineItem::Clip(c) = item {
                if c.enabled {
                    if let Some(r) = &c.sequence_ref {
                        if !refs.contains(r) {
                            refs.push(r.clone());
                        }
                    }
                }
            }
        }
    }
    refs
}

/// Validate the sequence graph reachable from the main timeline:
/// every ref exists, no cycles, depth within cap. Pure — no media.
pub fn check_sequence_graph(project: &Project) -> Result<(), VideoError> {
    fn walk(
        project: &Project,
        timeline: &Timeline,
        stack: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), VideoError> {
        for r in sequence_refs(timeline) {
            if stack.contains(&r) {
                return Err(VideoError::Unsupported(format!(
                    "nested sequence cycle: {} -> {r}",
                    stack.join(" -> ")
                )));
            }
            if stack.len() >= MAX_SEQUENCE_DEPTH {
                return Err(VideoError::Unsupported(format!(
                    "nested sequence depth exceeds {MAX_SEQUENCE_DEPTH} at {r:?}"
                )));
            }
            let seq = project.sequences.get(&r).ok_or_else(|| {
                VideoError::InvalidInput(format!(
                    "sequence clip references unknown sequence {r:?} (project has: {})",
                    project
                        .sequences
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?;
            if seen.insert(r.clone()) {
                stack.push(r);
                walk(project, seq, stack, seen)?;
                stack.pop();
            }
        }
        Ok(())
    }
    walk(project, &project.timeline, &mut Vec::new(), &mut BTreeSet::new())
}

/// Apply one adjustment item over `base` -> `output` (sync).
/// Split/trim/concat so effects touch only [start, start+dur).
/// Audio stream-copied. Audio effects / chromakey plate refuse.
pub fn apply_adjustment_sync(
    base: &PathBuf,
    item: &AdjustmentItem,
    output: &PathBuf,
    total_s: f64,
) -> Result<Vec<String>, VideoError> {
    let rep = crate::probe_sync(base)?;
    let dims = match (rep.width, rep.height) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => None,
    };
    let planned_ms = (item.duration_s * 1000.0).round() as u64;
    let chains = effect_chains_dims(&item.effects, planned_ms, dims)
        .map_err(|e| e.to_video_error())?;
    if !chains.audio_pre.is_empty() || !chains.audio_post.is_empty() {
        return Err(VideoError::Unsupported(format!(
            "adjustment clip {:?}: audio effects do not belong on an adjustment layer",
            item.name
        )));
    }
    if chains.background_path.is_some() {
        return Err(VideoError::Unsupported(format!(
            "adjustment clip {:?}: chromakey background plate is not an adjustment effect",
            item.name
        )));
    }
    if chains.changes_dims {
        return Err(VideoError::Unsupported(format!(
            "adjustment clip {:?}: dimension-changing effects (crop/zoom) cannot run on an adjustment layer",
            item.name
        )));
    }
    let chain: Vec<String> = chains
        .video_pre
        .iter()
        .chain(chains.video_post.iter())
        .cloned()
        .collect();
    if chain.is_empty() {
        return Err(VideoError::InvalidInput(format!(
            "adjustment clip {:?} produced no video filter chain",
            item.name
        )));
    }
    let t0 = item.start_s.clamp(0.0, total_s);
    let t1 = (item.start_s + item.duration_s).clamp(t0, total_s);
    if t1 - t0 < 0.001 {
        return Err(VideoError::InvalidInput(format!(
            "adjustment clip {:?} range {:.3}..{:.3}s is outside the render ({total_s:.3}s)",
            item.name, item.start_s, item.start_s + item.duration_s
        )));
    }
    let fx = chain.join(",");
    // Segments: [0,t0) plain, [t0,t1) effected, [t1,total) plain.
    let mut parts: Vec<(f64, f64, bool)> = Vec::new();
    if t0 > 0.001 {
        parts.push((0.0, t0, false));
    }
    parts.push((t0, t1, true));
    if total_s - t1 > 0.001 {
        parts.push((t1, total_s, false));
    }
    let graph = if parts.len() == 1 {
        format!("[0:v]{fx}[vout]")
    } else {
        let splits = (0..parts.len())
            .map(|i| format!("[s{i}]"))
            .collect::<String>();
        let mut g = format!("[0:v]split={}{splits};", parts.len());
        for (i, (a, b, effected)) in parts.iter().enumerate() {
            g.push_str(&format!(
                "[s{i}]trim=start={a:.6}:end={b:.6},setpts=PTS-STARTPTS{}[p{i}];",
                if *effected {
                    format!(",{fx}")
                } else {
                    String::new()
                }
            ));
        }
        let labels = (0..parts.len())
            .map(|i| format!("[p{i}]"))
            .collect::<String>();
        g.push_str(&format!("{labels}concat=n={}:v=1:a=0[vout]", parts.len()));
        g
    };
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-i".into(),
        base.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "[vout]".into(),
    ];
    if rep.audio_codec.is_some() {
        args.extend(["-map".into(), "0:a".into(), "-c:a".into(), "copy".into()]);
    }
    args.extend([
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-t".into(),
        format!("{total_s:.3}"),
        output.to_string_lossy().into_owned(),
    ]);
    let (code, _o, err) = crate::run_capture("ffmpeg", &args)?;
    if code != 0 {
        return Err(VideoError::RenderFailed(format!(
            "ffmpeg adjustment {:?} exit {code}: {err}",
            item.name
        )));
    }
    Ok(chains.applied)
}

/// One base-track mask application over a time range.
#[derive(Debug, Clone)]
pub struct BaseMaskItem {
    pub name: String,
    pub start_s: f64,
    pub duration_s: f64,
    pub mask: ClipMask,
}

/// Black out outside the mask shape during [start, start+dur).
/// geq on yuv420p: lum/chroma blended toward black (16/128/128)
/// by the mask factor; outside the time range frames pass through.
pub fn apply_base_mask_sync(
    base: &PathBuf,
    item: &BaseMaskItem,
    output: &PathBuf,
    total_s: f64,
) -> Result<(), VideoError> {
    item.mask.validate(&item.name)?;
    let rep = crate::probe_sync(base)?;
    let f = item.mask.factor_expr();
    let t0 = item.start_s;
    let t1 = item.start_s + item.duration_s;
    // geq time var is T (seconds). Factor applies only in range.
    let gate = format!("if(between(T\\,{t0:.6}\\,{t1:.6})\\,{f}\\,1)");
    let graph = format!(
        "[0:v]format=yuv420p,geq=lum='16+({gate})*(lum(X\\,Y)-16)':cb='128+({gate})*(cb(X\\,Y)-128)':cr='128+({gate})*(cr(X\\,Y)-128)'[vout]"
    );
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-i".into(),
        base.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "[vout]".into(),
    ];
    if rep.audio_codec.is_some() {
        args.extend(["-map".into(), "0:a".into(), "-c:a".into(), "copy".into()]);
    }
    args.extend([
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-t".into(),
        format!("{total_s:.3}"),
        output.to_string_lossy().into_owned(),
    ]);
    let (code, _o, err) = crate::run_capture("ffmpeg", &args)?;
    if code != 0 {
        return Err(VideoError::RenderFailed(format!(
            "ffmpeg mask {:?} exit {code}: {err}",
            item.name
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, RationalTime, TimeRange, Track};

    fn clip(name: &str, seq: Option<&str>) -> TimelineItem {
        TimelineItem::Clip(Clip {
            name: name.into(),
            source: PathBuf::from("x.mp4"),
            source_range: TimeRange {
                start: RationalTime { value: 0, rate: 30 },
                duration: RationalTime { value: 30, rate: 30 },
            },
            available_range: None,
            speed: 1.0,
            enabled: true,
            effects: Vec::new(),
            metadata: serde_json::Map::new(),
            mask: None,
            sequence_ref: seq.map(|s| s.to_string()),
        group: None,
        })
    }
    fn track(kind: TrackKind, items: Vec<TimelineItem>) -> Track {
        Track {
            kind,
            name: String::new(),
            items,
            locked: false,
            muted: false,
            solo: false,
            hidden: false,
            volume_db: 0.0,
            pan: 0.0,
        }
    }
    fn project(main: Vec<Track>, seqs: Vec<(&str, Vec<Track>)>) -> Project {
        Project {
            name: "p".into(),
            timeline: Timeline { fps: 30, tracks: main, markers: Vec::new() },
            sequences: seqs
                .into_iter()
                .map(|(n, t)| {
                    (n.to_string(), Timeline { fps: 30, tracks: t, markers: Vec::new() })
                })
                .collect(),
        }
    }

    #[test]
    fn sequence_graph_ok_cycle_unknown() {
        let ok = project(
            vec![track(TrackKind::Video, vec![clip("a", Some("intro"))])],
            vec![("intro", vec![track(TrackKind::Video, vec![clip("b", None)])])],
        );
        assert!(check_sequence_graph(&ok).is_ok());
        let cyc = project(
            vec![track(TrackKind::Video, vec![clip("a", Some("x"))])],
            vec![
                ("x", vec![track(TrackKind::Video, vec![clip("b", Some("y"))])]),
                ("y", vec![track(TrackKind::Video, vec![clip("c", Some("x"))])]),
            ],
        );
        let e = check_sequence_graph(&cyc).unwrap_err().to_string();
        assert!(e.contains("cycle"), "{e}");
        let unknown = project(
            vec![track(TrackKind::Video, vec![clip("a", Some("nope"))])],
            vec![],
        );
        assert!(check_sequence_graph(&unknown)
            .unwrap_err()
            .to_string()
            .contains("unknown sequence"));
    }

    #[test]
    fn mask_validate_and_expr() {
        let m = ClipMask {
            shape: MaskShape::Ellipse,
            x: 0.25,
            y: 0.25,
            w: 0.5,
            h: 0.5,
            feather: 0.05,
            invert: true,
        };
        m.validate("c").unwrap();
        let e = m.factor_expr();
        assert!(e.starts_with("(1-("), "{e}");
        assert!(e.contains("sqrt"), "{e}");
        let bad = ClipMask { x: 0.9, w: 0.5, ..m };
        assert!(bad.validate("c").is_err());
    }

    #[test]
    fn effective_tracks_solo_mute_hide() {
        let mut v1 = track(TrackKind::Video, vec![clip("a", None)]);
        let mut v2 = track(TrackKind::Video, vec![clip("b", None)]);
        let mut a1 = track(TrackKind::Audio, vec![clip("c", None)]);
        let a2 = track(TrackKind::Audio, vec![clip("d", None)]);
        v2.solo = true;
        a1.muted = true;
        let tl = Timeline {
            fps: 30,
            tracks: vec![v1.clone(), v2, a1, a2],
            markers: Vec::new(),
        };
        assert_eq!(effective_video_tracks(&tl).len(), 1);
        assert_eq!(effective_audio_tracks(&tl).len(), 1);
        v1.hidden = true;
        let tl2 = Timeline { fps: 30, tracks: vec![v1], markers: Vec::new() };
        assert!(effective_video_tracks(&tl2).is_empty());
    }

    #[test]
    fn adjustment_plan_positions_and_refusals() {
        let mut c = match clip("adj", None) {
            TimelineItem::Clip(c) => c,
            _ => unreachable!(),
        };
        c.metadata.insert(
            "real_effects".into(),
            serde_json::json!([{"kind":"eq","brightness":0.2}]),
        );
        let tl = Timeline {
            fps: 30,
            tracks: vec![track(
                TrackKind::Adjustment,
                vec![
                    TimelineItem::Gap { duration: RationalTime { value: 30, rate: 30 } },
                    TimelineItem::Clip(c),
                ],
            )],
            markers: Vec::new(),
        };
        let plan = adjustment_plan(&tl).unwrap();
        assert_eq!(plan.len(), 1);
        assert!((plan[0].start_s - 1.0).abs() < 1e-9);
        // No effects -> input refusal.
        let tl2 = Timeline {
            fps: 30,
            tracks: vec![track(TrackKind::Adjustment, vec![clip("adj", None)])],
            markers: Vec::new(),
        };
        assert!(adjustment_plan(&tl2).is_err());
    }
}
