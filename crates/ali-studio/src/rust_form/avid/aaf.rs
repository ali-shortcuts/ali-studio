//! AAF export plan: validation as pure data. No AAF file is written or
//! read; the validated plan is the deliverable a finishing tool would
//! consume (Resolve for colour, Pro Tools for audio).

use super::bins::MasterClip;
use super::trim::{on_frame_boundary, ClipKind, Sequence, TrackKind, TransitionKind};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    DnxHr,
    ProRes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AafExportPlan {
    pub sequence: String,
    /// Must be true: without the AAF Edit Protocol the old 2 GB OMF
    /// limit silently breaks large exports.
    pub edit_protocol: bool,
    pub include_all_tracks: bool,
    pub handles_ms: u64,
    pub transcode: Option<Codec>,
    pub render_audio_effects: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AafClipRef {
    pub source: String,
    pub file_name: String,
    pub tape_name: Option<String>,
    pub track_kind: TrackKind,
    pub track_index: usize,
    /// Source window extended by handles (validated to have media).
    pub src_in_ms: u64,
    pub src_out_ms: u64,
    pub seq_start_ms: u64,
    pub seq_end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRef {
    pub file_name: String,
    pub tape_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedAafPlan {
    pub sequence: String,
    pub fps: u32,
    pub handles_ms: u64,
    pub render_audio_effects: bool,
    pub clips: Vec<AafClipRef>,
    /// Referenced media, deduplicated. Media is never embedded.
    pub referenced_media: Vec<MediaRef>,
    pub included_video_tracks: usize,
    pub included_audio_tracks: usize,
    pub excluded_tracks: usize,
    /// Set when a local render would have to flatten multi-track media
    /// to 1 video + 1 audio track; flattening is explicit, never silent.
    pub flatten_note: Option<String>,
    pub duration_ms: u64,
}

pub fn validate_aaf_plan(
    plan: &AafExportPlan,
    sequence: &Sequence,
    masters: &[MasterClip],
) -> Result<ValidatedAafPlan> {
    if !plan.edit_protocol {
        return Err(DriverError::Input(
            "AAF Edit Protocol must be enabled; without it the 2 GB OMF limit breaks large exports"
                .into(),
        ));
    }
    if plan.sequence != sequence.name {
        return Err(DriverError::Input(format!(
            "AAF plan names sequence '{}' but sequence is '{}'",
            plan.sequence, sequence.name
        )));
    }
    if !on_frame_boundary(plan.handles_ms, sequence.fps) {
        return Err(DriverError::Input(format!(
            "handles {} ms is not a whole number of frames at {} fps",
            plan.handles_ms, sequence.fps
        )));
    }
    match plan.transcode {
        Some(Codec::DnxHr) => {
            return Err(DriverError::Unsupported(
                "real DNxHR encode is unsupported; Ali Studio renders H.264 only".into(),
            ))
        }
        Some(Codec::ProRes) => {
            return Err(DriverError::Unsupported(
                "real ProRes encode is unsupported; Ali Studio renders H.264 only".into(),
            ))
        }
        _ => {}
    }
    sequence.validate()?;

    // Collect every unsupported item into one error (OTIO-export pattern).
    let mut unsupported: Vec<String> = Vec::new();
    for (kind, tracks) in [
        (TrackKind::Video, &sequence.video_tracks),
        (TrackKind::Audio, &sequence.audio_tracks),
    ] {
        for (ti, track) in tracks.iter().enumerate() {
            for c in &track.clips {
                match c.kind {
                    ClipKind::Multicam => unsupported.push(format!(
                        "{kind:?} track {ti} clip '{}': multicam (commit multicam first)",
                        c.source
                    )),
                    ClipKind::NestedSequence => unsupported.push(format!(
                        "{kind:?} track {ti} clip '{}': nested sequence",
                        c.source
                    )),
                    ClipKind::Normal => {}
                }
                if let Some(t) = c.transition_to_next {
                    if t != TransitionKind::CrossDissolve {
                        unsupported.push(format!(
                            "{kind:?} track {ti} clip '{}': {t:?} transition (only cross-dissolve)",
                            c.source
                        ));
                    }
                }
            }
        }
    }
    if !unsupported.is_empty() {
        return Err(DriverError::Unsupported(format!(
            "AAF plan refused, unsupported items: {}",
            unsupported.join("; ")
        )));
    }

    let mut clips = Vec::new();
    let mut referenced: Vec<MediaRef> = Vec::new();
    let mut handle_errors: Vec<String> = Vec::new();
    let (mut inc_v, mut inc_a, mut excluded) = (0usize, 0usize, 0usize);

    for (kind, tracks) in [
        (TrackKind::Video, &sequence.video_tracks),
        (TrackKind::Audio, &sequence.audio_tracks),
    ] {
        for (ti, track) in tracks.iter().enumerate() {
            if !plan.include_all_tracks && !track.enabled {
                excluded += 1;
                continue;
            }
            match kind {
                TrackKind::Video => inc_v += 1,
                TrackKind::Audio => inc_a += 1,
            }
            for c in &track.clips {
                let master = masters.iter().find(|m| m.id == c.source).ok_or_else(|| {
                    DriverError::Input(format!(
                        "clip '{}' on {kind:?} track {ti} references unknown master clip",
                        c.source
                    ))
                })?;
                // Handles extend only where the source actually has media.
                if c.src_in_ms < plan.handles_ms {
                    handle_errors.push(format!(
                        "clip '{}' src_in {} ms has less than {} ms of handle media before it",
                        c.source, c.src_in_ms, plan.handles_ms
                    ));
                    continue;
                }
                if c.src_out_ms + plan.handles_ms > master.duration_ms {
                    handle_errors.push(format!(
                        "clip '{}' src_out {} ms + {} ms handles exceeds source duration {} ms",
                        c.source, c.src_out_ms, plan.handles_ms, master.duration_ms
                    ));
                    continue;
                }
                clips.push(AafClipRef {
                    source: c.source.clone(),
                    file_name: master.file_name.clone(),
                    tape_name: master.tape_name.clone(),
                    track_kind: kind,
                    track_index: ti,
                    src_in_ms: c.src_in_ms - plan.handles_ms,
                    src_out_ms: c.src_out_ms + plan.handles_ms,
                    seq_start_ms: c.seq_start_ms,
                    seq_end_ms: c.seq_end_ms,
                });
                let media = MediaRef {
                    file_name: master.file_name.clone(),
                    tape_name: master.tape_name.clone(),
                };
                if !referenced.contains(&media) {
                    referenced.push(media);
                }
            }
        }
    }
    if !handle_errors.is_empty() {
        return Err(DriverError::Input(format!(
            "AAF handles exceed available media: {}",
            handle_errors.join("; ")
        )));
    }
    if clips.is_empty() {
        return Err(DriverError::Input("AAF plan includes no clips".into()));
    }

    let flatten_note = if sequence.video_tracks.len() > 1 || sequence.audio_tracks.len() > 1 {
        Some(format!(
            "local render flattens {} video + {} audio tracks to top video track + one mixed audio track (explicit, never silent)",
            sequence.video_tracks.len(),
            sequence.audio_tracks.len()
        ))
    } else {
        None
    };

    Ok(ValidatedAafPlan {
        sequence: sequence.name.clone(),
        fps: sequence.fps,
        handles_ms: plan.handles_ms,
        render_audio_effects: plan.render_audio_effects,
        clips,
        referenced_media: referenced,
        included_video_tracks: inc_v,
        included_audio_tracks: inc_a,
        excluded_tracks: excluded,
        flatten_note,
        duration_ms: sequence.duration_ms(),
    })
}

/// Explicit flattening for a local render: top enabled video track plus
/// every enabled audio track to mix. Refused unless `explicit` is true
/// when the sequence is multi-track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlattenPlan {
    pub video_track: usize,
    pub audio_tracks_to_mix: Vec<usize>,
    pub note: String,
}

pub fn flatten_for_render(sequence: &Sequence, explicit: bool) -> Result<FlattenPlan> {
    sequence.validate()?;
    let multi = sequence.video_tracks.len() > 1 || sequence.audio_tracks.len() > 1;
    if multi && !explicit {
        return Err(DriverError::Input(
            "multi-track sequence must be flattened explicitly to 1 video + 1 audio track, never silently".into(),
        ));
    }
    let video_track = sequence
        .video_tracks
        .iter()
        .rposition(|t| t.enabled)
        .ok_or_else(|| DriverError::Input("sequence has no enabled video track".into()))?;
    let audio: Vec<usize> = sequence
        .audio_tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.enabled)
        .map(|(i, _)| i)
        .collect();
    Ok(FlattenPlan {
        video_track,
        audio_tracks_to_mix: audio.clone(),
        note: format!(
            "render uses video track {video_track} + mix of {} audio track(s) at -14 LUFS",
            audio.len()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::super::trim::{SeqClip, Track};
    use super::*;

    fn masters() -> Vec<MasterClip> {
        vec![
            MasterClip::new("a", "A", "a.mov", 10_000)
                .unwrap()
                .with_tape("T1"),
            MasterClip::new("b", "B", "b.mov", 10_000).unwrap(),
        ]
    }
    fn sequence() -> Sequence {
        let mut s = Sequence::new("Seq1", 25).unwrap();
        s.video_tracks.push(Track::new(vec![
            SeqClip::new("a", 1_000, 3_000, 0).unwrap(),
            SeqClip::new("b", 2_000, 4_000, 2_000).unwrap(),
        ]));
        s.audio_tracks.push(Track::new(
            vec![SeqClip::new("a", 1_000, 3_000, 0).unwrap()],
        ));
        s
    }
    fn plan() -> AafExportPlan {
        AafExportPlan {
            sequence: "Seq1".into(),
            edit_protocol: true,
            include_all_tracks: true,
            handles_ms: 400,
            transcode: None,
            render_audio_effects: true,
        }
    }

    #[test]
    fn valid_plan_extends_handles_and_dedupes_media() {
        let v = validate_aaf_plan(&plan(), &sequence(), &masters()).unwrap();
        assert_eq!(v.clips.len(), 3);
        assert_eq!(v.clips[0].src_in_ms, 600);
        assert_eq!(v.clips[0].src_out_ms, 3_400);
        assert_eq!(v.referenced_media.len(), 2);
        assert_eq!(v.duration_ms, 4_000);
        assert!(v.flatten_note.is_none());
    }
    #[test]
    fn edit_protocol_off_is_input() {
        let mut p = plan();
        p.edit_protocol = false;
        assert_eq!(
            validate_aaf_plan(&p, &sequence(), &masters())
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }
    #[test]
    fn handles_past_media_is_input_listing_clips() {
        let mut p = plan();
        p.handles_ms = 2_000;
        let e = validate_aaf_plan(&p, &sequence(), &masters()).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        assert!(e.message().contains("'a'"));
    }
    #[test]
    fn multicam_and_wipe_listed_in_one_unsupported() {
        let mut s = sequence();
        s.video_tracks[0].clips[0].kind = ClipKind::Multicam;
        s.video_tracks[0].clips[0].transition_to_next = Some(TransitionKind::Wipe);
        let e = validate_aaf_plan(&plan(), &s, &masters()).unwrap_err();
        assert_eq!(e.mcp_kind(), "unsupported");
        assert!(e.message().contains("multicam") && e.message().contains("Wipe"));
    }
    #[test]
    fn dnxhr_transcode_unsupported() {
        let mut p = plan();
        p.transcode = Some(Codec::DnxHr);
        assert_eq!(
            validate_aaf_plan(&p, &sequence(), &masters())
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }
    #[test]
    fn disabled_track_excluded_unless_include_all() {
        let mut s = sequence();
        s.audio_tracks[0].enabled = false;
        let mut p = plan();
        p.include_all_tracks = false;
        let v = validate_aaf_plan(&p, &s, &masters()).unwrap();
        assert_eq!(v.excluded_tracks, 1);
        assert_eq!(v.clips.len(), 2);
        let v2 = validate_aaf_plan(&plan(), &s, &masters()).unwrap();
        assert_eq!(v2.clips.len(), 3);
    }
    #[test]
    fn unknown_master_and_wrong_sequence_are_input() {
        let mut p = plan();
        p.sequence = "Other".into();
        assert!(validate_aaf_plan(&p, &sequence(), &masters()).is_err());
        assert!(validate_aaf_plan(&plan(), &sequence(), &masters()[1..]).is_err());
    }
    #[test]
    fn flatten_requires_explicit_when_multitrack() {
        let mut s = sequence();
        s.video_tracks.push(Track::new(
            vec![SeqClip::new("b", 1_000, 3_000, 0).unwrap()],
        ));
        assert!(flatten_for_render(&s, false).is_err());
        let f = flatten_for_render(&s, true).unwrap();
        assert_eq!(f.video_track, 1);
        let v = validate_aaf_plan(&plan(), &s, &masters()).unwrap();
        assert!(v.flatten_note.is_some());
    }
}
