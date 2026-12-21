//! The OpenShot project: import → edit → review → export → deliver.
//!
//! The state machine follows the editor's own flow: media goes
//! into the project, clips are arranged on the timeline, effects
//! and titles are added, the result is reviewed, then exported.
//! Every transition is checked; an export before a passed review
//! is refused, and delivery is verified only against a
//! caller-supplied measured duration (±150 ms, the same tolerance
//! the crate's multi-clip verify uses).

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

use super::effects::Effect;

use super::timeline::{Timeline, TrackKind};

/// Project lifecycle stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Empty,
    MediaImported,
    Edited,
    Reviewed,
    Exported,
    Delivered,
}

/// Title kinds. 2D text, SVG titles, and scrolling credits are
/// data; 3D animated titles need Blender and are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleKind {
    Text,
    Svg,
    ScrollingCredits,
    Animated3d,
}

/// One title on the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Title {
    pub kind: TitleKind,
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// One subtitle line, supplied by the caller (from an SRT file, or
/// from WhisperX once it exists). Ali Studio never invents one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleLine {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// One EDL/XML interchange event, as data. The file itself is not
/// written here: Ali Studio has no EDL/XML writer yet (the same gap
/// the OpenTake Rust form flagged), so `interchange_plan` returns
/// the events and the merge checklist names the writer as the fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdlEvent {
    pub edit_number: u32,
    pub reel: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// An export plan: preset, size, duration, and the exact ffmpeg
/// command as data. The command is a plan for the engine — this
/// module never runs ffmpeg.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: crate::tools::export::Preset,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
    pub ffmpeg_cmd: String,
}

/// The OpenShot project state machine.
#[derive(Debug)]
pub struct OpenShotProject {
    pub name: String,
    pub timeline: Timeline,
    pub stage: Stage,
    pub effects: Vec<Effect>,
    pub titles: Vec<Title>,
    pub subtitles: Vec<SubtitleLine>,
    pub gate: ReviewGate,
    pub export: Option<ExportPlan>,
}

impl OpenShotProject {
    pub fn new(name: impl Into<String>, fps: u32) -> Result<Self> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DriverError::Input(("project name must not be empty".to_string()).into()));
        }
        Ok(Self {
            name,
            timeline: Timeline::new(fps)?,
            stage: Stage::Empty,
            effects: Vec::new(),
            titles: Vec::new(),
            subtitles: Vec::new(),
            gate: ReviewGate::new(8, 3).expect("bar 8, max 3 are valid"),
            export: None,
        })
    }

    /// Import media: append a clip to the first video track
    /// (created if needed), at the end of the timeline. Only from
    /// the Empty stage; further media goes through the timeline
    /// directly once the project exists.
    pub fn import_media(&mut self, source: impl Into<String>, duration_ms: u64) -> Result<u32> {
        if self.stage != Stage::Empty {
            return Err(DriverError::Input((format!(
                "import_media runs once from the Empty stage (now {:?}); add later clips through the timeline",
                self.stage
            )).into()));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input(("media duration must be > 0".to_string()).into()));
        }
        let track = match self
            .timeline
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Video)
        {
            Some(t) => t.id,
            None => self.timeline.add_track(TrackKind::Video, 1),
        };
        let start = self.timeline.duration_ms();
        let end = self.timeline.snap_to_frame(start + duration_ms);
        let id = self.timeline.add_clip(track, source, start, end, 0, 1.0, 0.0, 1.0)?;
        self.stage = Stage::MediaImported;
        Ok(id)
    }

    /// Mark the project edited (after timeline/effect/title work).
    /// Allowed from MediaImported or Edited.
    pub fn mark_edited(&mut self) -> Result<()> {
        match self.stage {
            Stage::MediaImported | Stage::Edited => {
                self.stage = Stage::Edited;
                Ok(())
            }
            other => Err(DriverError::Input((format!(
                "cannot mark edited from stage {other:?}; import media first"
            )).into())),
        }
    }

    /// Add an effect to the project. The effect must produce a
    /// filter string (chroma key / wave are refused there).
    pub fn add_effect(&mut self, effect: Effect) -> Result<()> {
        effect.filter_string()?;
        self.effects.push(effect);
        Ok(())
    }

    /// Add a title. 3D animated titles are refused: they need
    /// Blender, which is not installed and not part of Ali Studio.
    /// Scrolling credits are recorded as a Lane A scene plan (the
    /// credit roll is a seekable `f(frame)` scroll).
    pub fn add_title(&mut self, kind: TitleKind, text: impl Into<String>, start_ms: u64, end_ms: u64) -> Result<()> {
        if kind == TitleKind::Animated3d {
            return Err(DriverError::Unsupported((
                "3D animated titles are unsupported: they need Blender, which is not installed and not part of Ali Studio"
                    .to_string()).into()));
        }
        if end_ms <= start_ms {
            return Err(DriverError::Input((format!(
                "title end ({end_ms}) must be after start ({start_ms})"
            )).into()));
        }
        if !self.timeline.is_frame_aligned(start_ms) || !self.timeline.is_frame_aligned(end_ms) {
            return Err(DriverError::Input((format!(
                "title edges {start_ms}..{end_ms} ms are not frame-aligned at {} fps",
                self.timeline.fps
            )).into()));
        }
        self.titles.push(Title {
            kind,
            text: text.into(),
            start_ms,
            end_ms,
        });
        Ok(())
    }

    /// Add a subtitle line from caller-supplied text. Lines may not
    /// overlap; an empty line is refused.
    pub fn add_subtitle(&mut self, start_ms: u64, end_ms: u64, text: impl Into<String>) -> Result<()> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(DriverError::Input(("subtitle text must not be empty".to_string()).into()));
        }
        if end_ms <= start_ms {
            return Err(DriverError::Input((format!(
                "subtitle end ({end_ms}) must be after start ({start_ms})"
            )).into()));
        }
        if self
            .subtitles
            .iter()
            .any(|s| start_ms < s.end_ms && s.start_ms < end_ms)
        {
            return Err(DriverError::Input((format!(
                "subtitle {start_ms}..{end_ms} ms overlaps another subtitle"
            )).into()));
        }
        self.subtitles.push(SubtitleLine {
            start_ms,
            end_ms,
            text,
        });
        self.subtitles.sort_by_key(|s| s.start_ms);
        Ok(())
    }

    /// Render the subtitles as SRT text (the format Ali Studio's
    /// `tools/caption.rs` validates). Times are formatted
    /// `HH:MM:SS,mmm`.
    pub fn render_srt(&self) -> String {
        let mut out = String::new();
        for (i, line) in self.subtitles.iter().enumerate() {
            out.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                i + 1,
                srt_time(line.start_ms),
                srt_time(line.end_ms),
                line.text
            ));
        }
        out
    }

    /// Record one review round. Allowed from Edited (or
    /// MediaImported, when nothing was edited). A passing round
    /// moves the project to Reviewed.
    pub fn review(&mut self, scores: Vec<(String, u8)>) -> Result<bool> {
        match self.stage {
            Stage::MediaImported | Stage::Edited | Stage::Reviewed => {}
            other => {
                return Err(DriverError::Input((format!(
                    "cannot review from stage {other:?}; import media first"
                )).into()))
            }
        }
        let axes: Vec<AxisScore> = scores
            .iter()
            .map(|(axis, score)| AxisScore::new(axis.clone(), (*score).max(1)))
            .collect::<Result<Vec<_>>>()?;
        let passed = match self.gate.record_round(axes) {
            Ok(passed) => passed,
            // The shared gate refuses a 4th round as Unsupported; this
            // module's rule is that rounds exhausted cancels the project.
            Err(e) if e.mcp_kind() == "unsupported" => return Err(DriverError::Cancelled),
            Err(e) => return Err(e),
        };
        if passed {
            self.stage = Stage::Reviewed;
        }
        Ok(passed)
    }

    /// Build the export plan. Requires a passed review, a
    /// non-empty timeline, a duration inside the preset cap, and
    /// only renderable transitions (a wipe/iris/mask transition
    /// refuses the whole export with its kind named).
    pub fn export_plan(&mut self, preset: crate::tools::export::Preset, out_path: impl Into<String>) -> Result<&ExportPlan> {
        if self.stage != Stage::Reviewed || !self.gate.passed() {
            return Err(DriverError::Input((
                "export needs a passed review first".to_string()).into()));
        }
        let duration = self.timeline.duration_ms();
        if duration == 0 {
            return Err(DriverError::Input((
                "cannot export an empty timeline".to_string()).into()));
        }
        if duration > (preset.duration_cap_s * 1000.0) as u64 {
            return Err(DriverError::Input((format!(
                "timeline is {} ms, over the {} cap of {} ms",
                duration,
                preset.name,
                (preset.duration_cap_s * 1000.0) as u64
            )).into()));
        }
        for t in &self.timeline.transitions {
            if !t.renderable() {
                return Err(DriverError::Unsupported((format!(
                    "transition {:?} between clips {} and {} is plan-only; only CrossDissolve renders",
                    t.kind, t.from_clip_id, t.to_clip_id
                )).into()));
            }
        }
        for clip in &self.timeline.clips {
            if clip.rotation_deg % 90.0 != 0.0 {
                return Err(DriverError::Unsupported((format!(
                    "clip {} rotation {} deg is unsupported in the render plan; only multiples of 90 render",
                    clip.id, clip.rotation_deg
                )).into()));
            }
        }
        let (width, height) = (preset.width, preset.height);
        let filters: Vec<String> = self
            .effects
            .iter()
            .map(|e| e.filter_string())
            .collect::<Result<Vec<_>>>()?;
        let vf = if filters.is_empty() {
            format!("scale={width}:{height},format=yuv420p")
        } else {
            format!("{},scale={width}:{height},format=yuv420p", filters.join(","))
        };
        // One input per clip, trimmed to the clip's source range
        // (`-ss`/`-t` in seconds), in TIMELINE order — clips are
        // stored in insertion order, and a split half is inserted
        // after later clips, so sorting by start_ms is load-bearing
        // for the concat below. A clip that is a split half of a
        // source appears as its own input with its own offset —
        // the concat would otherwise replay the whole file.
        let mut ordered: Vec<_> = self.timeline.clips.iter().collect();
        ordered.sort_by_key(|c| c.start_ms);
        let inputs: Vec<String> = ordered
            .iter()
            .map(|c| {
                format!(
                    "-ss {:.3} -t {:.3} -i \"{}\"",
                    c.source_in_ms as f64 / 1000.0,
                    c.duration_ms() as f64 / 1000.0,
                    c.source
                )
            })
            .collect();
        let n = ordered.len();
        let filter_complex = if n == 1 {
            format!("[0:v]{vf}[v]")
        } else {
            let joined: String = (0..n).map(|i| format!("[{i}:v]")).collect();
            format!("{joined}concat=n={n}:v=1:a=0[c];[c]{vf}[v]")
        };
        // A CrossDissolve transition is rendered by the engine's
        // xfade path (Agent Y), not by this concat string: the plan
        // names it so the merge agent wires it instead of dropping
        // it silently.
        let transition_note = self
            .timeline
            .transitions
            .iter()
            .map(|t| {
                format!(
                    " # cross-dissolve clip {}->{} {} ms (engine xfade path)",
                    t.from_clip_id, t.to_clip_id, t.duration_ms
                )
            })
            .collect::<Vec<_>>()
            .join("");
        let ffmpeg_cmd = format!(
            "ffmpeg {} -filter_complex \"{filter_complex}\" -map \"[v]\" -c:v libx264 -pix_fmt yuv420p -r {} -c:a aac -b:a 192k \"{}\"{}",
            inputs.join(" "),
            self.timeline.fps,
            out_path.into(),
            transition_note
        );
        self.export = Some(ExportPlan {
            preset,
            width,
            height,
            fps: self.timeline.fps,
            duration_ms: duration,
            ffmpeg_cmd,
        });
        self.stage = Stage::Exported;
        Ok(self.export.as_ref().unwrap())
    }

    /// The EDL/XML interchange plan: one event per clip, in
    /// timeline order. The file itself is not written (no EDL/XML
    /// writer exists in Ali Studio yet); the events are the plan.
    pub fn interchange_plan(&self) -> Vec<EdlEvent> {
        let mut clips: Vec<_> = self.timeline.clips.iter().collect();
        clips.sort_by_key(|c| c.start_ms);
        clips
            .iter()
            .enumerate()
            .map(|(i, c)| EdlEvent {
                edit_number: (i + 1) as u32,
                reel: format!("CLIP{:03}", c.id),
                start_ms: c.start_ms,
                end_ms: c.end_ms,
            })
            .collect()
    }

    /// An audio-mix plan as data: clip audio plus at most one
    /// music track at the given volume, mixed to the -14 LUFS
    /// target. Returns the amix filter string as data; no audio is
    /// processed here.
    pub fn audio_mix_plan(&self, music: Option<&str>, volume: f64) -> Result<String> {
        if !(0.0..=1.0).contains(&volume) || !volume.is_finite() {
            return Err(DriverError::Input((format!(
                "music volume {volume} must lie in 0..=1"
            )).into()));
        }
        match music {
            Some(path) => Ok(format!(
                "amix=inputs=2:normalize=0,volume={volume},loudnorm=I=-14:TP=-1.0:LRA=11 [music: {path}]"
            )),
            None => Ok("clip audio only; loudnorm=I=-14:TP=-1.0:LRA=11".to_string()),
        }
    }

    /// Deliver: verify the exported file's measured duration
    /// against the plan (±150 ms). No measurement → NotMeasured,
    /// never a guessed pass.
    pub fn deliver(&mut self, measured_duration_ms: Option<u64>) -> Result<()> {
        if self.stage != Stage::Exported {
            return Err(DriverError::Input((format!(
                "cannot deliver from stage {:?}; export first",
                self.stage
            )).into()));
        }
        let planned = self
            .export
            .as_ref()
            .ok_or_else(|| DriverError::Input(("no export plan exists".to_string()).into()))?
            .duration_ms;
        let measured = measured_duration_ms.ok_or_else(|| {
            DriverError::NotMeasured((
                "no measured duration supplied; delivery cannot be verified".to_string()).into())
        })?;
        let diff = measured.abs_diff(planned);
        if diff > 150 {
            return Err(DriverError::Input((format!(
                "measured duration {measured} ms differs from planned {planned} ms by {diff} ms (tolerance 150 ms)"
            )).into()));
        }
        self.stage = Stage::Delivered;
        Ok(())
    }

    /// Transcribe: always refused. There is no Whisper/WhisperX
    /// engine or weights here, and no model is downloaded.
    pub fn transcribe() -> Result<()> {
        Err(DriverError::Unsupported((
            "transcribe is unsupported: no speech model is installed and none is downloaded"
                .to_string()).into()))
    }

    /// Hardware encode (VA-API / NVDEC / ...): refused, no GPU
    /// and no driver here.
    pub fn hardware_encode() -> Result<()> {
        Err(DriverError::Unsupported((
            "hardware encoding is unsupported: no GPU encoder is available in this environment"
                .to_string()).into()))
    }
}

fn srt_time(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::openshot::effects::EffectKind;
    use crate::rust_form::openshot::timeline::TransitionKind;
    use crate::tools::export::lookup_preset;

    fn reviewed_project() -> OpenShotProject {
        let mut p = OpenShotProject::new("demo", 30).unwrap();
        p.import_media("a.mp4", 4000).unwrap();
        p.mark_edited().unwrap();
        p.review(vec![
            ("story".to_string(), 9),
            ("pacing".to_string(), 8),
        ])
        .unwrap();
        p
    }

    #[test]
    fn import_appends_and_moves_stage() {
        let mut p = OpenShotProject::new("demo", 30).unwrap();
        assert_eq!(p.stage, Stage::Empty);
        let id = p.import_media("a.mp4", 4000).unwrap();
        assert_eq!(id, 1);
        assert_eq!(p.stage, Stage::MediaImported);
        assert_eq!(p.timeline.duration_ms(), 4000);
        // A second import_media is refused; later clips go through
        // the timeline directly.
        assert!(p.import_media("b.mp4", 2000).is_err());
    }

    #[test]
    fn review_needs_axes_and_passes_at_the_bar() {
        let mut p = OpenShotProject::new("demo", 30).unwrap();
        p.import_media("a.mp4", 4000).unwrap();
        assert!(p.review(vec![]).is_err());
        assert!(!p
            .review(vec![("story".to_string(), 7), ("pacing".to_string(), 9)])
            .unwrap());
        assert_eq!(p.stage, Stage::MediaImported);
        assert!(p
            .review(vec![("story".to_string(), 8), ("pacing".to_string(), 8)])
            .unwrap());
        assert_eq!(p.stage, Stage::Reviewed);
    }

    #[test]
    fn review_rounds_are_capped_at_three() {
        let mut p = OpenShotProject::new("demo", 30).unwrap();
        p.import_media("a.mp4", 4000).unwrap();
        for _ in 0..3 {
            p.review(vec![("story".to_string(), 5)]).unwrap();
        }
        assert_eq!(
            p.review(vec![("story".to_string(), 9)])
                .unwrap_err()
                .mcp_kind(),
            "cancelled"
        );
    }

    #[test]
    fn export_needs_a_passed_review() {
        let mut p = OpenShotProject::new("demo", 30).unwrap();
        p.import_media("a.mp4", 4000).unwrap();
        assert!(p.export_plan(lookup_preset("reels").unwrap(), "out.mp4").is_err());
    }

    #[test]
    fn export_plan_carries_preset_caps_and_filters() {
        let mut p = reviewed_project();
        p.add_effect(Effect::new(EffectKind::Greyscale)).unwrap();
        let plan = p.export_plan(lookup_preset("reels").unwrap(), "out.mp4").unwrap().clone();
        assert_eq!(plan.width, 1080);
        assert_eq!(plan.height, 1920);
        assert_eq!(plan.duration_ms, 4000);
        assert!(plan.ffmpeg_cmd.contains("format=gray"));
        assert!(plan.ffmpeg_cmd.contains("-i \"a.mp4\""));
        assert_eq!(p.stage, Stage::Exported);
    }

    #[test]
    fn export_over_the_preset_cap_is_refused() {
        let mut p = OpenShotProject::new("long", 30).unwrap();
        p.import_media("a.mp4", 100_000).unwrap();
        p.mark_edited().unwrap();
        p.review(vec![("story".to_string(), 9)]).unwrap();
        assert!(p.export_plan(lookup_preset("reels").unwrap(), "out.mp4").is_err());
        assert!(p.export_plan(lookup_preset("shorts").unwrap(), "out.mp4").is_ok());
    }

    #[test]
    fn non_renderable_transition_refuses_export() {
        let mut p = reviewed_project();
        let track = p.timeline.tracks[0].id;
        p.timeline
            .add_clip(track, "b.mp4", 4000, 8000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        p.timeline
            .add_transition(TransitionKind::Wipe, 1, 2, 500)
            .unwrap();
        assert_eq!(
            p.export_plan(lookup_preset("reels").unwrap(), "out.mp4")
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn non_ninety_degree_rotation_refuses_export() {
        let mut p = reviewed_project();
        let track = p.timeline.tracks[0].id;
        p.timeline
            .add_clip(track, "b.mp4", 4000, 8000, 0, 1.0, 45.0, 1.0)
            .unwrap();
        assert_eq!(
            p.export_plan(lookup_preset("reels").unwrap(), "out.mp4")
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn titles_3d_is_refused_scrolling_credits_are_kept() {
        let mut p = reviewed_project();
        assert_eq!(
            p.add_title(TitleKind::Animated3d, "BOOM", 0, 2000)
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        assert!(p
            .add_title(TitleKind::ScrollingCredits, "Alice\nBob", 0, 2000)
            .is_ok());
        assert_eq!(p.titles.len(), 1);
    }

    #[test]
    fn subtitles_render_as_srt() {
        let mut p = reviewed_project();
        p.add_subtitle(0, 1500, "Hello").unwrap();
        p.add_subtitle(2000, 3500, "World").unwrap();
        assert_eq!(
            p.render_srt(),
            "1\n00:00:00,000 --> 00:00:01,500\nHello\n\n2\n00:00:02,000 --> 00:00:03,500\nWorld\n\n"
        );
        assert!(p.add_subtitle(1000, 2500, "overlap").is_err());
    }

    #[test]
    fn deliver_verifies_only_from_measured_durations() {
        let mut p = reviewed_project();
        p.export_plan(lookup_preset("reels").unwrap(), "out.mp4").unwrap();
        assert_eq!(
            p.deliver(None).unwrap_err().mcp_kind(),
            "not_measured"
        );
        assert!(p.deliver(Some(5000)).is_err());
        p.deliver(Some(4050)).unwrap();
        assert_eq!(p.stage, Stage::Delivered);
    }

    #[test]
    fn interchange_plan_lists_clips_in_order() {
        let mut p = reviewed_project();
        let track = p.timeline.tracks[0].id;
        p.timeline
            .add_clip(track, "b.mp4", 4000, 8000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        let events = p.interchange_plan();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].edit_number, 1);
        assert_eq!(events[1].reel, "CLIP002");
        assert_eq!(events[1].start_ms, 4000);
    }

    #[test]
    fn audio_mix_plan_validates_volume() {
        let p = reviewed_project();
        assert!(p.audio_mix_plan(Some("music.mp3"), 0.5).unwrap().contains("amix"));
        assert!(p.audio_mix_plan(Some("music.mp3"), 1.5).is_err());
        assert!(p.audio_mix_plan(None, 0.5).unwrap().contains("clip audio only"));
    }

    #[test]
    fn export_inputs_follow_timeline_order_not_insertion_order() {
        // A split half is inserted after later clips; the concat
        // inputs must still follow the timeline, or the export
        // would play the clips out of order.
        let mut p = reviewed_project();
        let track = p.timeline.tracks[0].id;
        p.timeline
            .add_clip(track, "b.mp4", 4000, 8000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        p.timeline.split_clip(1, 2000).unwrap();
        let cmd = p
            .export_plan(lookup_preset("reels").unwrap(), "out.mp4")
            .unwrap()
            .ffmpeg_cmd
            .clone();
        let first_intro = cmd.find("-ss 0.000 -t 2.000 -i \"a.mp4\"").unwrap();
        let second_intro = cmd.find("-ss 2.000 -t 2.000 -i \"a.mp4\"").unwrap();
        let main = cmd.find("-ss 0.000 -t 4.000 -i \"b.mp4\"").unwrap();
        assert!(first_intro < second_intro);
        assert!(second_intro < main);
    }

    #[test]
    fn transcribe_and_hardware_encode_are_refused() {
        assert_eq!(
            OpenShotProject::transcribe().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            OpenShotProject::hardware_encode().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
