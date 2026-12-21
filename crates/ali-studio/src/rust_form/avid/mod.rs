//! Avid Media Composer wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape, NOT a port: Avid Media Composer is
//! proprietary, closed-source, subscription software — no Avid code,
//! binary, asset, preset or documentation text was copied, installed
//! or executed. This is an original re-expression of the workflow
//! shape only: bins (master clips/subclips/metadata) -> link ->
//! multi-track sequence -> trim (ripple/roll/slip/slide, pure ms
//! arithmetic) -> review gate (shared `ReviewGate`, bar 8/10, max 3
//! rounds) -> AAF export *plan* (validated data, no AAF file written
//! or read) -> deliver from a caller-supplied measured duration.
//!
//! Honest refusals (`Unsupported`, never faked): rendering inside
//! Media Composer, DNxHR/ProRes encode (H.264 only), multicam, nested
//! sequences, non-cross-dissolve transitions, TimeWarp, Symphony
//! grading, PhraseFind/ScriptSync AI, AAF import, `transcribe()`.
//! No export preset is involved, so `tools::export::lookup_preset`
//! is not used. Multi-track flattening for a local render is explicit
//! only (`flatten_for_render`), never silent.

pub mod aaf;
pub mod bins;
pub mod project;
pub mod trim;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use aaf::{AafExportPlan, Codec};
use bins::{Bin, BinItem, MasterClip, Subclip};
use project::{AvidProject, ProjectStage};
use trim::{SeqClip, Sequence, Track, TrackKind, TrimOp};

pub use aaf::{
    flatten_for_render as avid_flatten_for_render, validate_aaf_plan as avid_validate_aaf_plan,
    AafClipRef as AvidAafClipRef, AafExportPlan as AvidAafExportPlan, Codec as AvidCodec,
    FlattenPlan as AvidFlattenPlan, MediaRef as AvidMediaRef,
    ValidatedAafPlan as AvidValidatedAafPlan,
};
pub use bins::{
    Bin as AvidBin, BinItem as AvidBinItem, ClipId as AvidClipId, MasterClip as AvidMasterClip,
    Subclip as AvidSubclip, TitlePlan as AvidTitlePlan,
};
pub use project::{
    import_aaf as avid_import_aaf, multicam_edit as avid_multicam_edit,
    phrase_find as avid_phrase_find, render_in_media_composer as avid_render_in_media_composer,
    symphony_grade as avid_symphony_grade, timewarp as avid_timewarp,
    transcribe as avid_transcribe, AvidProject as AvidProjectState,
    DeliveryReceipt as AvidDeliveryReceipt, ProjectStage as AvidProjectStage,
};
pub use trim::{
    apply_trim as avid_apply_trim, on_frame_boundary as avid_on_frame_boundary,
    ClipKind as AvidClipKind, SeqClip as AvidSeqClip, Sequence as AvidSequence, Track as AvidTrack,
    TrackKind as AvidTrackKind, TransitionKind as AvidTransitionKind, TrimOp as AvidTrimOp,
};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds (shared `ReviewGate` default).
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_true() -> bool {
    true
}

/// One master clip in the bin, as written in the CLI spec.
/// `metadata` entries are `[column, value]` pairs.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AvidMasterSpec {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub duration_ms: u64,
    #[serde(default)]
    pub tape_name: Option<String>,
    #[serde(default)]
    pub metadata: Vec<(String, String)>,
}

/// One subclip in the bin, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AvidSubclipSpec {
    pub name: String,
    pub source: String,
    pub in_ms: u64,
    pub out_ms: u64,
}

/// One sequence clip, as written in the CLI spec. `kind` is
/// `normal` | `multicam` | `nested_sequence` (the latter two are
/// refused `unsupported` at AAF planning); `transition_to_next` is
/// `cross_dissolve` | `wipe` | `push` (only cross-dissolve passes).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AvidSeqClipSpec {
    pub source: String,
    pub src_in_ms: u64,
    pub src_out_ms: u64,
    pub seq_start_ms: u64,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub transition_to_next: Option<String>,
}

/// One sequence track, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AvidTrackSpec {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub clips: Vec<AvidSeqClipSpec>,
}

/// One trim edit, as written in the CLI spec. `op` is
/// `ripple` | `roll` | `slip` | `slide`; `track_kind` is
/// `video` | `audio`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AvidTrimSpec {
    pub track_kind: String,
    pub track_index: usize,
    pub clip_index: usize,
    pub op: String,
    pub delta_ms: i64,
}

/// The AAF export plan request. `transcode` is `h264` | `dnxhr` |
/// `prores`; DNxHR/ProRes are refused `unsupported` (H.264 only).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AvidAafSpec {
    pub edit_protocol: bool,
    #[serde(default)]
    pub include_all_tracks: bool,
    pub handles_ms: u64,
    #[serde(default)]
    pub transcode: Option<String>,
    #[serde(default)]
    pub render_audio_effects: bool,
}

/// One Avid project run: bin -> link -> sequence -> trim -> review
/// -> AAF plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AvidRequest {
    pub bin_name: String,
    pub masters: Vec<AvidMasterSpec>,
    #[serde(default)]
    pub subclips: Vec<AvidSubclipSpec>,
    /// Optional case-insensitive bin search; hit count is reported.
    #[serde(default)]
    pub search_query: Option<String>,
    pub sequence_name: String,
    pub fps: u32,
    pub video_tracks: Vec<AvidTrackSpec>,
    #[serde(default)]
    pub audio_tracks: Vec<AvidTrackSpec>,
    #[serde(default)]
    pub trim: Option<AvidTrimSpec>,
    /// Review scores 0..=10, one per round (pass needs >= 8;
    /// 3 failed rounds cancel).
    pub review_scores: Vec<u8>,
    pub aaf: AvidAafSpec,
    /// Caller-measured duration in ms (absent: not_measured).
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
pub struct AvidResult {
    pub state: String,
    pub linked_masters: usize,
    pub bin_search_hits: usize,
    pub review_rounds: u8,
    pub duration_ms: u64,
    pub aaf_clips: usize,
    /// Referenced (never embedded) media, `"file_name|tape_name"`.
    pub referenced_media: Vec<String>,
    pub handles_ms: u64,
    pub flatten_note: Option<String>,
    pub expected_ms: u64,
    pub measured_ms: u64,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_track_kind(kind: &str) -> Result<TrackKind> {
    match kind {
        "video" | "Video" => Ok(TrackKind::Video),
        "audio" | "Audio" => Ok(TrackKind::Audio),
        other => Err(DriverError::Input(format!(
            "unknown track kind {other:?} (video | audio)"
        ))),
    }
}

fn parse_trim_op(op: &str) -> Result<TrimOp> {
    match op {
        "ripple" | "Ripple" => Ok(TrimOp::Ripple),
        "roll" | "Roll" => Ok(TrimOp::Roll),
        "slip" | "Slip" => Ok(TrimOp::Slip),
        "slide" | "Slide" => Ok(TrimOp::Slide),
        other => Err(DriverError::Input(format!(
            "unknown trim op {other:?} (ripple | roll | slip | slide)"
        ))),
    }
}

fn parse_codec(codec: &str) -> Result<Codec> {
    match codec {
        "h264" | "H264" | "H.264" => Ok(Codec::H264),
        "dnxhr" | "DnxHr" | "DNxHR" => Ok(Codec::DnxHr),
        "prores" | "ProRes" => Ok(Codec::ProRes),
        other => Err(DriverError::Input(format!(
            "unknown transcode codec {other:?} (h264 | dnxhr | prores)"
        ))),
    }
}

fn build_track(spec: &AvidTrackSpec) -> Result<Track> {
    let mut clips = Vec::new();
    for c in &spec.clips {
        let mut clip = SeqClip::new(&c.source, c.src_in_ms, c.src_out_ms, c.seq_start_ms)?;
        clip.kind = match c.kind.as_deref() {
            None | Some("normal") | Some("Normal") => trim::ClipKind::Normal,
            Some("multicam") | Some("Multicam") => trim::ClipKind::Multicam,
            Some("nested_sequence") | Some("NestedSequence") => trim::ClipKind::NestedSequence,
            Some(other) => {
                return Err(DriverError::Input(format!(
                    "unknown clip kind {other:?} (normal | multicam | nested_sequence)"
                )))
            }
        };
        clip.transition_to_next = match c.transition_to_next.as_deref() {
            None => None,
            Some("cross_dissolve") | Some("CrossDissolve") => {
                Some(trim::TransitionKind::CrossDissolve)
            }
            Some("wipe") | Some("Wipe") => Some(trim::TransitionKind::Wipe),
            Some("push") | Some("Push") => Some(trim::TransitionKind::Push),
            Some(other) => {
                return Err(DriverError::Input(format!(
                    "unknown transition {other:?} (cross_dissolve | wipe | push)"
                )))
            }
        };
        clips.push(clip);
    }
    Ok(Track {
        clips,
        enabled: spec.enabled,
    })
}

pub fn run_avid(mut req: AvidRequest) -> Result<AvidResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "avid", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    let mut bin = Bin::new(&req.bin_name)?;
    for spec in &req.masters {
        let mut master = MasterClip::new(&spec.id, &spec.name, &spec.file_name, spec.duration_ms)?;
        if let Some(tape) = &spec.tape_name {
            master = master.with_tape(tape);
        }
        for (column, value) in &spec.metadata {
            master = master.with_metadata(column, value);
        }
        bin.add(BinItem::MasterClip(master))?;
    }
    for spec in &req.subclips {
        bin.add(BinItem::Subclip(Subclip::new(
            &spec.name,
            &spec.source,
            spec.in_ms,
            spec.out_ms,
        )?))?;
    }
    let bin_search_hits = req
        .search_query
        .as_deref()
        .map(|q| bin.search(q).len())
        .unwrap_or(0);

    let mut project = AvidProject::new();
    project.add_bin(bin)?;
    let linked_masters = project.link_media()?;

    let mut sequence = Sequence::new(&req.sequence_name, req.fps)?;
    for spec in &req.video_tracks {
        sequence.video_tracks.push(build_track(spec)?);
    }
    for spec in &req.audio_tracks {
        sequence.audio_tracks.push(build_track(spec)?);
    }
    project.set_sequence(sequence)?;

    if let Some(trim) = &req.trim {
        project.apply_trim(
            parse_track_kind(&trim.track_kind)?,
            trim.track_index,
            trim.clip_index,
            parse_trim_op(&trim.op)?,
            trim.delta_ms,
        )?;
    }

    for score in &req.review_scores {
        project.review(*score)?;
        if project.stage() == ProjectStage::Reviewed {
            break;
        }
    }

    let plan = AafExportPlan {
        sequence: req.sequence_name.clone(),
        edit_protocol: req.aaf.edit_protocol,
        include_all_tracks: req.aaf.include_all_tracks,
        handles_ms: req.aaf.handles_ms,
        transcode: req.aaf.transcode.as_deref().map(parse_codec).transpose()?,
        render_audio_effects: req.aaf.render_audio_effects,
    };
    let validated = project.plan_aaf(&plan)?.clone();
    let receipt = project.deliver(req.measured_ms)?;
    Ok(AvidResult {
        state: format!("{:?}", project.stage()),
        linked_masters,
        bin_search_hits,
        review_rounds: project.review_rounds(),
        duration_ms: validated.duration_ms,
        aaf_clips: validated.clips.len(),
        referenced_media: validated
            .referenced_media
            .iter()
            .map(|m| format!("{}|{}", m.file_name, m.tape_name.as_deref().unwrap_or("")))
            .collect(),
        handles_ms: validated.handles_ms,
        flatten_note: validated.flatten_note,
        expected_ms: receipt.expected_ms,
        measured_ms: receipt.measured_ms,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: bin search hit, 2 masters
    /// linked, roll +400 ms, review 6 then 9, AAF plan, delivered.
    fn demo_request() -> AvidRequest {
        AvidRequest {
            bin_name: "Interviews".to_string(),
            masters: vec![
                AvidMasterSpec {
                    id: "a".to_string(),
                    name: "Ali interview".to_string(),
                    file_name: "ali.mov".to_string(),
                    duration_ms: 10_000,
                    tape_name: Some("TAPE01".to_string()),
                    metadata: vec![("scene".to_string(), "opening".to_string())],
                },
                AvidMasterSpec {
                    id: "b".to_string(),
                    name: "B-roll".to_string(),
                    file_name: "broll.mov".to_string(),
                    duration_ms: 10_000,
                    tape_name: None,
                    metadata: Vec::new(),
                },
            ],
            subclips: vec![AvidSubclipSpec {
                name: "Ali intro".to_string(),
                source: "a".to_string(),
                in_ms: 1_000,
                out_ms: 3_000,
            }],
            search_query: Some("opening".to_string()),
            sequence_name: "Seq1".to_string(),
            fps: 25,
            video_tracks: vec![AvidTrackSpec {
                enabled: true,
                clips: vec![
                    AvidSeqClipSpec {
                        source: "a".to_string(),
                        src_in_ms: 1_000,
                        src_out_ms: 3_000,
                        seq_start_ms: 0,
                        kind: None,
                        transition_to_next: None,
                    },
                    AvidSeqClipSpec {
                        source: "b".to_string(),
                        src_in_ms: 2_000,
                        src_out_ms: 4_000,
                        seq_start_ms: 2_000,
                        kind: None,
                        transition_to_next: None,
                    },
                ],
            }],
            audio_tracks: vec![AvidTrackSpec {
                enabled: true,
                clips: vec![AvidSeqClipSpec {
                    source: "a".to_string(),
                    src_in_ms: 1_000,
                    src_out_ms: 3_000,
                    seq_start_ms: 0,
                    kind: None,
                    transition_to_next: None,
                }],
            }],
            trim: Some(AvidTrimSpec {
                track_kind: "video".to_string(),
                track_index: 0,
                clip_index: 0,
                op: "roll".to_string(),
                delta_ms: 400,
            }),
            review_scores: vec![6, 9],
            aaf: AvidAafSpec {
                edit_protocol: true,
                include_all_tracks: true,
                handles_ms: 400,
                transcode: None,
                render_audio_effects: true,
            },
            measured_ms: Some(4_040),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn avid_demo_delivers() {
        let r = run_avid(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.linked_masters, 2);
        assert_eq!(r.bin_search_hits, 1);
        assert_eq!(r.review_rounds, 2);
        assert_eq!(r.duration_ms, 4_000);
        assert_eq!(r.aaf_clips, 3);
        assert_eq!(r.referenced_media, vec!["ali.mov|TAPE01", "broll.mov|"]);
        assert_eq!(r.handles_ms, 400);
        assert!(r.flatten_note.is_none());
        assert_eq!((r.expected_ms, r.measured_ms), (4_000, 4_040));
    }

    #[test]
    fn avid_dnxhr_transcode_is_unsupported() {
        let mut req = demo_request();
        req.aaf.transcode = Some("dnxhr".to_string());
        assert_eq!(run_avid(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn avid_edit_protocol_off_is_input() {
        let mut req = demo_request();
        req.aaf.edit_protocol = false;
        assert_eq!(run_avid(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn avid_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_avid(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn avid_three_failed_reviews_cancel() {
        let mut req = demo_request();
        req.review_scores = vec![5, 6, 7];
        assert_eq!(run_avid(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn avid_unknown_trim_op_is_input() {
        let mut req = demo_request();
        req.trim.as_mut().unwrap().op = "warp".to_string();
        assert_eq!(run_avid(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn avid_multicam_clip_is_unsupported() {
        let mut req = demo_request();
        req.video_tracks[0].clips[0].kind = Some("multicam".to_string());
        assert_eq!(run_avid(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn avid_refusals_stay_unsupported() {
        assert_eq!(project::transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(project::import_aaf().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            project::render_in_media_composer().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
