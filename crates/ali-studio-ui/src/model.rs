//! UI-side view types only. Timeline/Project/Clip/Track are the CORE
//! crate's real types (`ali_studio::{Project, Timeline, Track, ..}`) —
//! no mirrored duplicates (frontend-integration round).

use ali_studio::{
    Clip, Project, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind, Transition,
};
use std::path::PathBuf;

pub fn clip_at(project: &Project, frame: i64) -> Option<&Clip> {
    let track = project
        .timeline
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::Video)?;
    let mut pos = 0i64;
    for item in &track.items {
        let d = item.duration_frames();
        if let TimelineItem::Clip(c) = item {
            if frame >= pos && frame < pos + d {
                return Some(c);
            }
        }
        pos += d;
    }
    None
}

#[derive(Debug, Clone)]
pub struct MediaItem {
    pub name: String,
    /// Real file path (media round; demo items keep placeholder).
    pub path: String,
    pub kind: &'static str,
    pub duration_s: f64,
    pub detail: String,
    pub proxy_path: Option<String>,
    pub thumbnail_path: Option<String>,
}

impl MediaItem {
    pub fn missing(&self) -> bool {
        !std::path::Path::new(&self.path).exists()
    }
    /// Core item for add_to_timeline / proxy resolution.
    pub fn to_core(&self) -> ali_studio::media::MediaItem {
        ali_studio::media::MediaItem {
            path: self.path.clone(),
            name: self.name.clone(),
            kind: self.kind.to_string(),
            duration_ms: (self.duration_s * 1000.0) as u64,
            width: None,
            height: None,
            fps: None,
            video_codec: None,
            audio_codec: None,
            channels: None,
            has_audio: self.kind != "image",
            thumbnail_path: self.thumbnail_path.clone(),
            proxy_path: self.proxy_path.clone(),
        }
    }
    pub fn from_core(m: &ali_studio::media::MediaItem) -> Self {
        Self {
            name: m.name.clone(),
            path: m.path.clone(),
            kind: match m.kind.as_str() {
                "audio" => "audio",
                "image" => "image",
                _ => "video",
            },
            duration_s: m.duration_ms as f64 / 1000.0,
            detail: m.detail(),
            proxy_path: m.proxy_path.clone(),
            thumbnail_path: m.thumbnail_path.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageState {
    Done,
    Running,
    Queued,
    Refused,
}

#[derive(Debug, Clone)]
pub struct PipelineStage {
    pub id: &'static str,
    pub label_fa: &'static str,
    pub label_en: &'static str,
    pub state: StageState,
    pub decision: String,
    pub progress: f32,
}

fn clip(name: &str, source: &str, start: i64, dur: i64, fps: i32) -> TimelineItem {
    TimelineItem::Clip(Clip {
        name: name.into(),
        source: PathBuf::from(source),
        source_range: TimeRange {
            start: RationalTime { value: start, rate: fps },
            duration: RationalTime { value: dur, rate: fps },
        },
        available_range: None,
        speed: 1.0,
        enabled: true,
        effects: Vec::new(),
        metadata: serde_json::Map::new(),
        ..Default::default()
    })
}

fn adjustment_clip(fps: i32) -> TimelineItem {
    let mut item = clip("warm-look", "", 0, 270, fps);
    if let TimelineItem::Clip(c) = &mut item {
        c.metadata.insert(
            "real_effects".into(),
            serde_json::json!([{"kind": "eq", "brightness": 0.05, "saturation": 1.15}]),
        );
    }
    item
}

/// Demo project on the real core Timeline v0.2 shapes, so the editor
/// opens on something inspectable. Media files are placeholders —
/// buttons act on the caller-entered source path, never these names.
pub fn demo_project() -> (Project, Vec<MediaItem>, Vec<PipelineStage>) {
    let fps = 30;
    let project = Project {
        name: "پروژهٔ نمونه — Demo Reel".into(),
        timeline: Timeline {
            fps,
            tracks: vec![
                Track {
                    kind: TrackKind::Video,
                    name: "V1 · تصویر".into(),
                    items: vec![
                        clip("opening", "media/opening.mp4", 0, 150, fps),
                        TimelineItem::Transition(Transition {
                            kind: "cross_dissolve".into(),
                            in_offset: RationalTime { value: 15, rate: fps },
                            out_offset: RationalTime { value: 15, rate: fps },
                        }),
                        clip("talking-head", "media/talking.mp4", 300, 270, fps),
                        TimelineItem::Gap {
                            duration: RationalTime { value: 30, rate: fps },
                        },
                        clip("b-roll", "media/broll.mp4", 60, 180, fps),
                        clip("outro", "media/outro.mp4", 0, 120, fps),
                    ],
                    ..Default::default()
                },
                Track {
                    kind: TrackKind::Audio,
                    name: "A1 · صدا".into(),
                    items: vec![
                        clip("voice", "media/voice.wav", 0, 450, fps),
                        TimelineItem::Gap {
                            duration: RationalTime { value: 30, rate: fps },
                        },
                        clip("music-bed", "media/music.wav", 0, 270, fps),
                    ],
                    ..Default::default()
                },
                Track {
                    kind: TrackKind::Audio,
                    name: "A2 · زیرنویس".into(),
                    items: vec![clip("captions.fa.srt", "media/captions.fa.srt", 0, 720, fps)],
                    ..Default::default()
                },
                Track {
                    kind: TrackKind::Adjustment,
                    name: "ADJ · تنظیم".into(),
                    items: vec![
                        TimelineItem::Gap { duration: RationalTime { value: 150, rate: fps } },
                        adjustment_clip(fps),
                    ],
                    ..Default::default()
                },
            ],
            markers: Vec::new(),
        },
        ..Default::default()
    };
    let mut project = project;
    // Timeline-Pro demo data: mask on b-roll, nested sequence for
    // the outro (placeholder media; badges/inspection only).
    if let TimelineItem::Clip(c) = &mut project.timeline.tracks[0].items[4] {
        c.mask = Some(ali_studio::ClipMask {
            shape: ali_studio::MaskShape::Ellipse,
            x: 0.2, y: 0.15, w: 0.6, h: 0.7, feather: 0.05, invert: false,
        });
    }
    if let TimelineItem::Clip(c) = &mut project.timeline.tracks[0].items[5] {
        c.sequence_ref = Some("outro-seq".into());
    }
    // Mixer/keyframe demo data: opening clip brightness keys,
    // voice volume keys, A1 mixer offset (labelled demo values).
    if let TimelineItem::Clip(c) = &mut project.timeline.tracks[0].items[0] {
        c.metadata.insert(
            "real_effects".into(),
            serde_json::json!([{"kind": "brightness_keyframes", "keyframes": [
                {"at_ms": 0, "value": -0.25},
                {"at_ms": 2500, "value": 0.15},
                {"at_ms": 5000, "value": 0.0},
            ]}]),
        );
    }
    if let TimelineItem::Clip(c) = &mut project.timeline.tracks[1].items[0] {
        c.metadata.insert(
            "real_effects".into(),
            serde_json::json!([{"kind": "volume_keyframes", "keyframes": [
                {"at_ms": 0, "value": -12.0},
                {"at_ms": 3000, "value": 0.0},
            ]}]),
        );
    }
    project.timeline.tracks[1].volume_db = -6.0;
    project.timeline.tracks[1].pan = -0.3;
    project.sequences.insert(
        "outro-seq".into(),
        Timeline {
            fps,
            tracks: vec![Track {
                kind: TrackKind::Video,
                name: "V1".into(),
                items: vec![clip("outro-inner", "media/outro.mp4", 0, 120, fps)],
                ..Default::default()
            }],
            markers: Vec::new(),
        },
    );
    let media = vec![
        MediaItem { name: "opening.mp4".into(), path: "media/opening.mp4".into(), proxy_path: None, thumbnail_path: None, kind: "video", duration_s: 12.0, detail: "1920×1080 · 30fps".into() },
        MediaItem { name: "talking.mp4".into(), path: "media/talking.mp4".into(), proxy_path: None, thumbnail_path: None, kind: "video", duration_s: 48.5, detail: "1920×1080 · 30fps".into() },
        MediaItem { name: "broll.mp4".into(), path: "media/broll.mp4".into(), proxy_path: None, thumbnail_path: None, kind: "video", duration_s: 21.0, detail: "3840×2160 · 30fps".into() },
        MediaItem { name: "outro.mp4".into(), path: "media/outro.mp4".into(), proxy_path: None, thumbnail_path: None, kind: "video", duration_s: 6.0, detail: "1920×1080 · 30fps".into() },
        MediaItem { name: "voice.wav".into(), path: "media/voice.wav".into(), proxy_path: None, thumbnail_path: None, kind: "audio", duration_s: 45.0, detail: "48 kHz · stereo".into() },
        MediaItem { name: "music.wav".into(), path: "media/music.wav".into(), proxy_path: None, thumbnail_path: None, kind: "audio", duration_s: 90.0, detail: "44.1 kHz · stereo".into() },
        MediaItem { name: "captions.fa.srt".into(), path: "media/captions.fa.srt".into(), proxy_path: None, thumbnail_path: None, kind: "caption", duration_s: 24.0, detail: "فارسی · SRT".into() },
    ];
    // Stage ids match core pipeline StageId names so worker events
    // light the right card.
    let stages = vec![
        PipelineStage { id: "probe", label_fa: "بررسی رسانه", label_en: "Probe", state: StageState::Queued, decision: "ffprobe اندازه می‌گیرد".into(), progress: 0.0 },
        PipelineStage { id: "scene-detect", label_fa: "تشخیص صحنه", label_en: "Scene detect", state: StageState::Queued, decision: "PySceneDetect".into(), progress: 0.0 },
        PipelineStage { id: "silence-trim", label_fa: "حذف سکوت", label_en: "Silence trim", state: StageState::Queued, decision: "Silero VAD keep-list".into(), progress: 0.0 },
        PipelineStage { id: "caption-overlay-motion", label_fa: "زیرنویس", label_en: "Caption", state: StageState::Queued, decision: "SRT آماده؛ transcribe بدون وزن = MissingTool".into(), progress: 0.0 },
        PipelineStage { id: "loudness", label_fa: "بلندی صدا", label_en: "Loudness", state: StageState::Queued, decision: "هدف ‎-14 LUFS / ‎-1 dBTP".into(), progress: 0.0 },
        PipelineStage { id: "export", label_fa: "خروجی", label_en: "Export", state: StageState::Queued, decision: "preset: reels 1080×1920".into(), progress: 0.0 },
        PipelineStage { id: "verify", label_fa: "راستی‌آزمایی", label_en: "Verify", state: StageState::Queued, decision: "ffprobe + decode".into(), progress: 0.0 },
    ];
    (project, media, stages)
}

/// Snapshot undo/redo for timeline edits (polish round). The app
/// pushes the pre-edit project only after an edit succeeds, so a
/// refused split/trim/delete never pollutes the stack.
#[derive(Debug, Default)]
pub struct UndoStack {
    undo: Vec<Project>,
    redo: Vec<Project>,
}

impl UndoStack {
    pub const CAP: usize = 50;
    pub fn push_before(&mut self, before: Project) {
        self.undo.push(before);
        if self.undo.len() > Self::CAP {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
    pub fn undo(&mut self, current: Project) -> Option<Project> {
        let prev = self.undo.pop()?;
        self.redo.push(current);
        Some(prev)
    }
    pub fn redo(&mut self, current: Project) -> Option<Project> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demo_timeline_math_on_core_types() {
        let (p, _, stages) = demo_project();
        assert_eq!(p.timeline.duration_frames(), 750);
        assert_eq!(clip_at(&p, 0).unwrap().name, "opening");
        assert_eq!(clip_at(&p, 200).unwrap().name, "talking-head");
        assert!(clip_at(&p, 430).is_none());
        assert_eq!(stages.len(), 7);
        // Core Project serialises (open/save path is real).
        assert!(p.to_json().unwrap().contains("Demo Reel"));
    }

    #[test]
    fn undo_redo_snapshot_stack() {
        let (p, _, _) = demo_project();
        let mut stack = UndoStack::default();
        assert!(!stack.can_undo());
        let mut edited = p.clone();
        ali_studio::timeline_edit::delete_clip(&mut edited, 0, 0).unwrap();
        stack.push_before(p.clone());
        assert!(stack.can_undo());
        let back = stack.undo(edited.clone()).unwrap();
        assert_eq!(back.timeline.duration_frames(), 750);
        assert!(stack.can_redo());
        let fwd = stack.redo(back).unwrap();
        assert_eq!(fwd.timeline.duration_frames(), edited.timeline.duration_frames());
        // A fresh edit clears redo.
        stack.push_before(p);
        assert!(!stack.can_redo());
    }
}
