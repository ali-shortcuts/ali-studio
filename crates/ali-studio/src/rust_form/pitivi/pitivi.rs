//! GES-style timeline: layers, clips, linked audio/video, magnetic
//! snapping, ripple/roll trim, split, cut/paste, transitions and audio
//! curves. All operations are pure millisecond arithmetic over
//! caller-supplied data; nothing renders media here.

use crate::driver_common::DriverError;
use crate::rust_form::Result;


/// What kind of media a clip holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Video,
    Audio,
    /// A solid-colour clip (Pitivi 2020.09 added solid colour clips).
    SolidColour,
    /// A still image.
    Image,
}

/// One clip on a layer. `start_ms`/`duration_ms` are timeline positions;
/// `in_ms` is the offset into the source media.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: String,
    pub kind: ClipKind,
    pub source: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    pub in_ms: u64,
    /// Id of the clip this one is linked to (audio <-> video pair), if any.
    pub linked_to: Option<String>,
    /// Volume multiplier for audio clips (1.0 = unchanged).
    pub volume: f32,
    /// Opacity for video clips (1.0 = opaque).
    pub opacity: f32,
}

impl Clip {
    pub fn new(id: &str, kind: ClipKind, source: &str, start_ms: u64, duration_ms: u64) -> Self {
        Self {
            id: id.to_string(),
            kind,
            source: source.to_string(),
            start_ms,
            duration_ms,
            in_ms: 0,
            linked_to: None,
            volume: 1.0,
            opacity: 1.0,
        }
    }
    pub fn end_ms(&self) -> u64 {
        self.start_ms + self.duration_ms
    }
    /// Link this clip to another (audio <-> video pair, treated as one).
    pub fn link_to(&mut self, other_id: &str) {
        self.linked_to = Some(other_id.to_string());
    }
}

/// A transition between two clips on the same layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    /// Crossfade / cross-dissolve — the only kind Ali Studio renders.
    CrossDissolve,
    /// An SMPTE wipe (Pitivi supports SMPTE transitions).
    SmpteWipe,
    /// Any other named transition.
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub kind: TransitionKind,
    /// Duration of the overlap in ms.
    pub duration_ms: u64,
    /// Id of the clip the transition leads out of.
    pub from_clip: String,
    /// Id of the clip the transition leads into.
    pub to_clip: String,
}

/// A title clip (Pitivi titler): text over the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct TitleClip {
    pub id: String,
    pub text: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    /// Font family name, caller-supplied.
    pub font: String,
    /// Font size in points.
    pub font_size_pt: u32,
    /// Text border on/off (Pitivi 2022.06: border/shadow are controllable).
    pub border: bool,
    /// Drop shadow on/off.
    pub shadow: bool,
}

impl TitleClip {
    pub fn new(id: &str, text: &str, start_ms: u64, duration_ms: u64) -> Self {
        Self {
            id: id.to_string(),
            text: text.to_string(),
            start_ms,
            duration_ms,
            font: "Sans".to_string(),
            font_size_pt: 48,
            border: false,
            shadow: false,
        }
    }
    pub fn end_ms(&self) -> u64 {
        self.start_ms + self.duration_ms
    }
}

/// Volume automation over a clip: Pitivi draws audio mixing as curves
/// (line segments) over the waveform. Points are (ms, volume 0.0..=1.0).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioCurve {
    pub clip_id: String,
    /// (time_ms, volume) points, sorted by time.
    pub points: Vec<(u64, f32)>,
}

impl AudioCurve {
    pub fn new(clip_id: &str, points: Vec<(u64, f32)>) -> Result<Self> {
        if points.is_empty() {
            return Err(DriverError::Input(("audio curve needs at least one point").into()));
        }
        for w in points.windows(2) {
            if w[1].0 <= w[0].0 {
                return Err(DriverError::Input(("audio curve points must be strictly increasing in time").into()));
            }
        }
        for (_, v) in &points {
            if !(0.0..=1.0).contains(v) {
                return Err(DriverError::Input(("audio curve volume must be in 0.0..=1.0").into()));
            }
        }
        Ok(Self { clip_id: clip_id.to_string(), points })
    }

    /// Volume at a time, linearly interpolated; pure function of time.
    pub fn value_at(&self, ms: u64) -> f32 {
        if ms <= self.points[0].0 {
            return self.points[0].1;
        }
        for w in self.points.windows(2) {
            if ms <= w[1].0 {
                let (t0, v0) = w[0];
                let (t1, v1) = w[1];
                let f = (ms - t0) as f32 / (t1 - t0) as f32;
                return v0 + (v1 - v0) * f;
            }
        }
        self.points.last().unwrap().1
    }

    /// Fade in over `fade_ms` from silence, then hold at 1.0.
    pub fn fade_in(clip_id: &str, fade_ms: u64) -> Result<Self> {
        Self::new(clip_id, vec![(0, 0.0), (fade_ms, 1.0)])
    }

    /// Hold at 1.0, then fade out over `fade_ms` ending at `end_ms`.
    pub fn fade_out(clip_id: &str, end_ms: u64, fade_ms: u64) -> Result<Self> {
        if fade_ms > end_ms {
            return Err(DriverError::Input(("fade-out longer than the clip").into()));
        }
        Self::new(clip_id, vec![(0, 1.0), (end_ms - fade_ms, 1.0), (end_ms, 0.0)])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    Video,
    Audio,
}

/// One GES layer: a stack of clips of one kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: String,
    pub kind: LayerKind,
    pub clips: Vec<Clip>,
    pub muted: bool,
    pub hidden: bool,
}

impl Layer {
    pub fn new(id: &str, kind: LayerKind) -> Self {
        Self { id: id.to_string(), kind, clips: Vec::new(), muted: false, hidden: false }
    }

    /// Total occupied length of the layer in ms.
    pub fn length_ms(&self) -> u64 {
        self.clips.iter().map(|c| c.end_ms()).max().unwrap_or(0)
    }
}

/// The timeline: ordered layers of clips, transitions, titles, markers.
/// Mirrors Pitivi's GES timeline shape (layers hold clips; the timeline
/// itself is framerate-independent and centred on the playhead).
#[derive(Debug, Clone, Default)]
pub struct PitiviTimeline {
    pub layers: Vec<Layer>,
    pub transitions: Vec<Transition>,
    pub titles: Vec<TitleClip>,
    /// Timeline markers in ms (Pitivi 2020.09).
    pub markers: Vec<u64>,
    /// Frames per second of the project; used for frame-boundary checks.
    pub fps: f64,
}

impl PitiviTimeline {
    pub fn new(fps: f64) -> Result<Self> {
        if !(fps > 0.0) {
            return Err(DriverError::Input(("fps must be positive").into()));
        }
        Ok(Self { layers: Vec::new(), transitions: Vec::new(), titles: Vec::new(), markers: Vec::new(), fps })
    }

    /// Length of one frame in ms (rounded down, at least 1).
    pub fn frame_ms(&self) -> u64 {
        ((1000.0 / self.fps) as u64).max(1)
    }

    pub fn add_layer(&mut self, layer: Layer) {
        self.layers.push(layer);
    }

    pub fn layer_mut(&mut self, id: &str) -> Result<&mut Layer> {
        self.layers
            .iter_mut()
            .find(|l| l.id == id)
            .ok_or_else(|| DriverError::Input((format!("no layer '{id}'")).into()))
    }

    /// Add a clip to a layer. Clips on one layer must not overlap.
    pub fn add_clip(&mut self, layer_id: &str, clip: Clip) -> Result<()> {
        if clip.duration_ms == 0 {
            return Err(DriverError::Input(("clip duration must be > 0").into()));
        }
        let layer = self.layer_mut(layer_id)?;
        let kind_ok = match (layer.kind, clip.kind) {
            (LayerKind::Video, ClipKind::Video)
            | (LayerKind::Video, ClipKind::SolidColour)
            | (LayerKind::Video, ClipKind::Image)
            | (LayerKind::Audio, ClipKind::Audio) => true,
            _ => false,
        };
        if !kind_ok {
            return Err(DriverError::Input((format!(
                "clip kind {:?} does not belong on {:?} layer '{layer_id}'",
                clip.kind, layer.kind
            )).into()));
        }
        for other in &layer.clips {
            if clip.start_ms < other.end_ms() && other.start_ms < clip.end_ms() {
                return Err(DriverError::Input((format!(
                    "clip '{}' overlaps clip '{}' on layer '{layer_id}'",
                    clip.id, other.id
                )).into()));
            }
        }
        layer.clips.push(clip);
        layer.clips.sort_by_key(|c| c.start_ms);
        Ok(())
    }

    /// Magnetic snap: move a clip start to the nearest clip edge or
    /// marker within `threshold_ms`, if one exists.
    pub fn snap_to_edge(&self, ms: u64, threshold_ms: u64) -> u64 {
        let mut candidates: Vec<u64> = vec![0];
        candidates.extend(self.markers.iter().copied());
        for layer in &self.layers {
            for clip in &layer.clips {
                candidates.push(clip.start_ms);
                candidates.push(clip.end_ms());
            }
        }
        let mut best = ms;
        let mut best_dist = threshold_ms + 1;
        for c in candidates {
            let dist = ms.abs_diff(c);
            if dist <= threshold_ms && dist < best_dist {
                best = c;
                best_dist = dist;
            }
        }
        best
    }

    /// Split a clip at `at_ms` (timeline position) into two clips.
    /// The cut must fall strictly inside the clip and on a frame boundary.
    pub fn split_clip(&mut self, layer_id: &str, clip_id: &str, at_ms: u64) -> Result<(Clip, Clip)> {
        // Exact frame-boundary check: at_ms is on a frame boundary iff
        // at_ms * fps is a whole number of frames per second (1000 ms).
        // (1000/30 truncates to 33 ms, which would wrongly reject 2000 ms.)
        let frames = at_ms as f64 * self.fps / 1000.0;
        if (frames - frames.round()).abs() > 1e-6 {
            return Err(DriverError::Input((format!(
                "split at {at_ms} ms is not on a frame boundary ({} fps)",
                self.fps
            )).into()));
        }
        let layer = self.layer_mut(layer_id)?;
        let idx = layer
            .clips
            .iter()
            .position(|c| c.id == clip_id)
            .ok_or_else(|| DriverError::Input((format!("no clip '{clip_id}' on layer '{layer_id}'")).into()))?;
        let clip = layer.clips[idx].clone();
        if at_ms <= clip.start_ms || at_ms >= clip.end_ms() {
            return Err(DriverError::Input(("split point must fall strictly inside the clip").into()));
        }
        let left_len = at_ms - clip.start_ms;
        let right_len = clip.end_ms() - at_ms;
        let mut left = clip.clone();
        left.id = format!("{}-a", clip.id);
        left.duration_ms = left_len;
        let mut right = clip.clone();
        right.id = format!("{}-b", clip.id);
        right.start_ms = at_ms;
        right.duration_ms = right_len;
        right.in_ms = clip.in_ms + left_len;
        // A split breaks the link: each half keeps the link only if the
        // partner is split the same way by the caller.
        left.linked_to = None;
        right.linked_to = None;
        layer.clips.remove(idx);
        layer.clips.push(left.clone());
        layer.clips.push(right.clone());
        layer.clips.sort_by_key(|c| c.start_ms);
        Ok((left, right))
    }

    /// Ripple trim: shorten a clip's end and shift every later clip on
    /// the layer earlier by the removed amount (ripple editing).
    pub fn ripple_trim_end(&mut self, layer_id: &str, clip_id: &str, new_duration_ms: u64) -> Result<u64> {
        let layer = self.layer_mut(layer_id)?;
        let idx = layer
            .clips
            .iter()
            .position(|c| c.id == clip_id)
            .ok_or_else(|| DriverError::Input((format!("no clip '{clip_id}' on layer '{layer_id}'")).into()))?;
        let old_end = layer.clips[idx].end_ms();
        if new_duration_ms == 0 || new_duration_ms >= layer.clips[idx].duration_ms {
            return Err(DriverError::Input(("ripple trim must shorten the clip").into()));
        }
        let removed = layer.clips[idx].duration_ms - new_duration_ms;
        layer.clips[idx].duration_ms = new_duration_ms;
        let new_end = layer.clips[idx].end_ms();
        for clip in layer.clips.iter_mut() {
            if clip.start_ms >= old_end {
                clip.start_ms -= removed;
            }
        }
        let _ = new_end;
        Ok(removed)
    }

    /// Roll trim: move the boundary between two adjacent clips; the first
    /// clip grows/shrinks and the second shrinks/grows by the same amount.
    pub fn roll_trim(&mut self, layer_id: &str, first_id: &str, delta_ms: i64) -> Result<()> {
        let layer = self.layer_mut(layer_id)?;
        let idx = layer
            .clips
            .iter()
            .position(|c| c.id == first_id)
            .ok_or_else(|| DriverError::Input((format!("no clip '{first_id}' on layer '{layer_id}'")).into()))?;
        if idx + 1 >= layer.clips.len() {
            return Err(DriverError::Input(("roll trim needs a following clip").into()));
        }
        let boundary = layer.clips[idx].end_ms();
        if layer.clips[idx + 1].start_ms != boundary {
            return Err(DriverError::Input(("roll trim needs two adjacent clips").into()));
        }
        let new_first = layer.clips[idx].duration_ms as i64 + delta_ms;
        let new_second = layer.clips[idx + 1].duration_ms as i64 - delta_ms;
        if new_first <= 0 || new_second <= 0 {
            return Err(DriverError::Input(("roll trim would empty a clip").into()));
        }
        layer.clips[idx].duration_ms = new_first as u64;
        layer.clips[idx + 1].start_ms = (boundary as i64 + delta_ms) as u64;
        layer.clips[idx + 1].duration_ms = new_second as u64;
        layer.clips[idx + 1].in_ms = (layer.clips[idx + 1].in_ms as i64 + delta_ms) as u64;
        Ok(())
    }

    /// Cut selected clips out of the timeline and return them (paste is
    /// the caller's job: `add_clip` at the new position).
    pub fn cut_clips(&mut self, layer_id: &str, clip_ids: &[&str]) -> Result<Vec<Clip>> {
        let layer = self.layer_mut(layer_id)?;
        let mut cut = Vec::new();
        layer.clips.retain(|c| {
            if clip_ids.contains(&c.id.as_str()) {
                cut.push(c.clone());
                false
            } else {
                true
            }
        });
        if cut.len() != clip_ids.len() {
            return Err(DriverError::Input(("cut_clips: one or more clip ids not found").into()));
        }
        Ok(cut)
    }

    /// Add a transition between two adjacent clips on a layer.
    pub fn add_transition(&mut self, layer_id: &str, transition: Transition) -> Result<()> {
        let layer = self.layer_mut(layer_id)?;
        let from = layer
            .clips
            .iter()
            .find(|c| c.id == transition.from_clip)
            .ok_or_else(|| DriverError::Input((format!("no clip '{}'", transition.from_clip)).into()))?;
        let to = layer
            .clips
            .iter()
            .find(|c| c.id == transition.to_clip)
            .ok_or_else(|| DriverError::Input((format!("no clip '{}'", transition.to_clip)).into()))?;
        if from.end_ms() != to.start_ms {
            return Err(DriverError::Input(("transition needs two adjacent clips").into()));
        }
        if transition.duration_ms == 0 || transition.duration_ms > from.duration_ms.min(to.duration_ms) {
            return Err(DriverError::Input(("transition duration must fit inside both clips").into()));
        }
        self.transitions.push(transition);
        Ok(())
    }

    /// Add a title clip. Titles live on their own overlay track.
    pub fn add_title(&mut self, title: TitleClip) -> Result<()> {
        if title.duration_ms == 0 {
            return Err(DriverError::Input(("title duration must be > 0").into()));
        }
        if title.text.trim().is_empty() {
            return Err(DriverError::Input(("title text must not be empty").into()));
        }
        self.titles.push(title);
        Ok(())
    }

    pub fn add_marker(&mut self, ms: u64) {
        if !self.markers.contains(&ms) {
            self.markers.push(ms);
            self.markers.sort_unstable();
        }
    }

    /// Total timeline length in ms (longest layer / title / marker).
    pub fn length_ms(&self) -> u64 {
        let mut len = 0u64;
        for layer in &self.layers {
            len = len.max(layer.length_ms());
        }
        for title in &self.titles {
            len = len.max(title.end_ms());
        }
        len
    }

    /// Render plan: the ordered list of video clips on the first video
    /// layer, with transitions attached. Only cross-dissolve transitions
    /// are renderable in Ali Studio; any other transition kind refuses.
    pub fn render_plan(&self) -> Result<Vec<RenderStep>> {
        let video = self
            .layers
            .iter()
            .find(|l| l.kind == LayerKind::Video)
            .ok_or_else(|| DriverError::Input(("timeline has no video layer").into()))?;
        for t in &self.transitions {
            if t.kind != TransitionKind::CrossDissolve {
                return Err(DriverError::Unsupported((format!(
                    "transition kind {:?} is not renderable in Ali Studio (only cross_dissolve)",
                    t.kind
                )).into()));
            }
        }
        let mut steps = Vec::new();
        for clip in &video.clips {
            let transition = self
                .transitions
                .iter()
                .find(|t| t.from_clip == clip.id)
                .map(|t| t.duration_ms);
            steps.push(RenderStep {
                clip_id: clip.id.clone(),
                source: clip.source.clone(),
                start_ms: clip.start_ms,
                duration_ms: clip.duration_ms,
                in_ms: clip.in_ms,
                cross_dissolve_after_ms: transition,
            });
        }
        Ok(steps)
    }
}

/// One step of a render plan: a clip plus the dissolve after it, if any.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderStep {
    pub clip_id: String,
    pub source: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    pub in_ms: u64,
    pub cross_dissolve_after_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timeline() -> PitiviTimeline {
        let mut tl = PitiviTimeline::new(30.0).unwrap();
        tl.add_layer(Layer::new("v1", LayerKind::Video));
        tl.add_layer(Layer::new("a1", LayerKind::Audio));
        tl
    }

    #[test]
    fn add_clip_and_length() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        assert_eq!(tl.length_ms(), 6000);
    }

    #[test]
    fn overlap_refused() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        let err = tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 3000, 2000)).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn wrong_layer_kind_refused() {
        let mut tl = timeline();
        let err = tl
            .add_clip("a1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 1000))
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn split_on_frame_boundary() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 6000)).unwrap();
        let (left, right) = tl.split_clip("v1", "c1", 2000).unwrap();
        assert_eq!(left.duration_ms, 2000);
        assert_eq!(right.start_ms, 2000);
        assert_eq!(right.duration_ms, 4000);
        assert_eq!(right.in_ms, 2000);
        assert_eq!(tl.layers[0].clips.len(), 2);
    }

    #[test]
    fn split_off_frame_refused() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 6000)).unwrap();
        // 30 fps -> frame = 33 ms; 2001 is not a frame boundary.
        let err = tl.split_clip("v1", "c1", 2001).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn split_outside_clip_refused() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 6000)).unwrap();
        assert!(tl.split_clip("v1", "c1", 6000).is_err());
        assert!(tl.split_clip("v1", "c1", 0).is_err());
    }

    #[test]
    fn ripple_trim_shifts_later_clips() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        let removed = tl.ripple_trim_end("v1", "c1", 3000).unwrap();
        assert_eq!(removed, 1000);
        assert_eq!(tl.layers[0].clips[1].start_ms, 3000);
        assert_eq!(tl.length_ms(), 5000);
    }

    #[test]
    fn roll_trim_moves_boundary() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        tl.roll_trim("v1", "c1", 500).unwrap();
        assert_eq!(tl.layers[0].clips[0].duration_ms, 4500);
        assert_eq!(tl.layers[0].clips[1].start_ms, 4500);
        assert_eq!(tl.layers[0].clips[1].duration_ms, 1500);
        assert_eq!(tl.layers[0].clips[1].in_ms, 500);
    }

    #[test]
    fn roll_trim_emptying_refused() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        assert!(tl.roll_trim("v1", "c1", 2000).is_err());
    }

    #[test]
    fn snap_to_edge() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_marker(6000);
        assert_eq!(tl.snap_to_edge(3990, 50), 4000);
        assert_eq!(tl.snap_to_edge(6010, 50), 6000);
        assert_eq!(tl.snap_to_edge(5000, 50), 5000);
    }

    #[test]
    fn cut_clips_returns_them() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        let cut = tl.cut_clips("v1", &["c1"]).unwrap();
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].id, "c1");
        assert_eq!(tl.layers[0].clips.len(), 1);
    }

    #[test]
    fn linked_clips() {
        let mut v = Clip::new("v1", ClipKind::Video, "a.mp4", 0, 4000);
        let mut a = Clip::new("a1", ClipKind::Audio, "a.mp4", 0, 4000);
        v.link_to("a1");
        a.link_to("v1");
        assert_eq!(v.linked_to.as_deref(), Some("a1"));
        assert_eq!(a.linked_to.as_deref(), Some("v1"));
    }

    #[test]
    fn transition_cross_dissolve_plan() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        tl.add_transition(
            "v1",
            Transition { kind: TransitionKind::CrossDissolve, duration_ms: 500, from_clip: "c1".into(), to_clip: "c2".into() },
        )
        .unwrap();
        let plan = tl.render_plan().unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].cross_dissolve_after_ms, Some(500));
        assert_eq!(plan[1].cross_dissolve_after_ms, None);
    }

    #[test]
    fn smpte_transition_refuses_render_plan() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        tl.add_transition(
            "v1",
            Transition { kind: TransitionKind::SmpteWipe, duration_ms: 500, from_clip: "c1".into(), to_clip: "c2".into() },
        )
        .unwrap();
        let err = tl.render_plan().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn transition_too_long_refused() {
        let mut tl = timeline();
        tl.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        tl.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        let err = tl
            .add_transition(
                "v1",
                Transition { kind: TransitionKind::CrossDissolve, duration_ms: 3000, from_clip: "c1".into(), to_clip: "c2".into() },
            )
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn audio_curve_interpolation() {
        let curve = AudioCurve::new("a1", vec![(0, 0.0), (1000, 1.0), (2000, 0.5)]).unwrap();
        assert_eq!(curve.value_at(0), 0.0);
        assert_eq!(curve.value_at(500), 0.5);
        assert_eq!(curve.value_at(1000), 1.0);
        assert_eq!(curve.value_at(1500), 0.75);
        assert_eq!(curve.value_at(3000), 0.5);
    }

    #[test]
    fn audio_curve_bad_points_refused() {
        assert!(AudioCurve::new("a1", vec![]).is_err());
        assert!(AudioCurve::new("a1", vec![(1000, 0.5), (500, 0.5)]).is_err());
        assert!(AudioCurve::new("a1", vec![(0, 1.5)]).is_err());
    }

    #[test]
    fn fade_in_out_curves() {
        let fin = AudioCurve::fade_in("a1", 500).unwrap();
        assert_eq!(fin.value_at(250), 0.5);
        let fout = AudioCurve::fade_out("a1", 4000, 500).unwrap();
        assert_eq!(fout.value_at(3500), 1.0);
        assert_eq!(fout.value_at(3750), 0.5);
        assert_eq!(fout.value_at(4000), 0.0);
        assert!(AudioCurve::fade_out("a1", 400, 500).is_err());
    }

    #[test]
    fn title_validation() {
        let mut tl = timeline();
        assert!(tl.add_title(TitleClip::new("t1", "  ", 0, 2000)).is_err());
        assert!(tl.add_title(TitleClip::new("t1", "Hello", 0, 0)).is_err());
        tl.add_title(TitleClip::new("t1", "Hello", 1000, 2000)).unwrap();
        assert_eq!(tl.titles.len(), 1);
        assert_eq!(tl.length_ms(), 3000);
    }

    #[test]
    fn render_plan_needs_video_layer() {
        let tl = PitiviTimeline::new(30.0).unwrap();
        assert!(tl.render_plan().is_err());
    }

    #[test]
    fn bad_fps_refused() {
        assert!(PitiviTimeline::new(0.0).is_err());
    }
}
