//! Workflow state machine + export plan + honest refusals
//! (merge round 13): Empty -> CanvasSet -> ScenesBuilt ->
//! LayersTimed -> Reviewed -> ExportPlanned -> Delivered.
//!
//! Rust-form workflow shape only — NOT a port of TupiTube's code
//! (GPL-2.0-or-later; GPL reference only, clean-room — see
//! `project.rs`). Export is a plan (data), never executed here;
//! delivery is verified only from a caller-supplied measured
//! duration (±150 ms), else `NotMeasured`.
//!
//! DEDUP at merge: the work dir's local `ReviewGate` is dropped for
//! the crate's shared `rust_form::ReviewGate` (bar 8, max 3 rounds)
//! with `AxisScore`; observable semantics preserved on top of it
//! (opencut precedent, round 12): a score of 0 is recorded as axis
//! 1 (shared axes are 1..=10; still below bar 8), a failed round
//! below the cap is `Input`, the 3rd failed round cancels the
//! workflow (`DriverError::Cancelled`, a unit variant — the
//! cancelled message is not preserved). The work dir's local
//! `ExportPreset` enum is dropped; plans carry the crate's single
//! `tools::export::Preset` via `lookup_preset` (reels 90 s /
//! shorts 180 s / tiktok 600 s, all 1080x1920); an unknown preset
//! name is refused `Unsupported` by `lookup_preset`.

use super::project::TupiProject;
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;
use std::collections::BTreeSet;

// ---------------------------------------------------------------- workflow

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    CanvasSet,
    ScenesBuilt,
    LayersTimed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Mp4,
    Ogg,
    Mpeg,
    Avi,
    Mov,
    Swf,
    ImageSequence,
    SpriteSheet,
    Youtube,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneClip {
    pub scene_name: String,
    pub start_frame: u32,
    pub frames: u32,
}

/// Export plan as data — never executed here. One scene = one
/// Timeline v0.2 clip; scenes concatenate; audio at -14 LUFS.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub fps: u32,
    pub duration_frames: u32,
    pub duration_ms: u64,
    pub audio_lufs: f64,
    pub scene_clips: Vec<SceneClip>,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone)]
pub struct Workflow {
    pub project: TupiProject,
    pub state: State,
    pub gate: ReviewGate,
    pub plan: Option<ExportPlan>,
}

impl Workflow {
    pub fn new(project: TupiProject) -> Self {
        Self {
            project,
            state: State::Empty,
            gate: ReviewGate::default(),
            plan: None,
        }
    }

    fn expect(&self, want: State, action: &str) -> Result<()> {
        if self.state == State::Cancelled {
            return Err(DriverError::Cancelled);
        }
        if self.state != want {
            return Err(DriverError::Input(format!(
                "cannot {action} in state {:?}; expected {want:?}",
                self.state
            )));
        }
        Ok(())
    }

    pub fn set_canvas(&mut self) -> Result<()> {
        self.expect(State::Empty, "set canvas")?;
        self.project.canvas.validate()?;
        self.state = State::CanvasSet;
        Ok(())
    }

    pub fn build_scenes(&mut self) -> Result<()> {
        self.expect(State::CanvasSet, "build scenes")?;
        if self.project.scenes.is_empty() {
            return Err(DriverError::Input(
                "project needs at least one scene".to_string(),
            ));
        }
        // Full validation happens at LayersTimed; scene identity here.
        let mut names = BTreeSet::new();
        for s in &self.project.scenes {
            if s.name.trim().is_empty() || !names.insert(s.name.as_str()) {
                return Err(DriverError::Input(format!(
                    "scene names must be non-empty and unique: {:?}",
                    s.name
                )));
            }
        }
        self.state = State::ScenesBuilt;
        Ok(())
    }

    pub fn mark_timed(&mut self) -> Result<()> {
        self.expect(State::ScenesBuilt, "mark layers timed")?;
        self.project.validate()?;
        self.state = State::LayersTimed;
        Ok(())
    }

    pub fn review(&mut self, score: u8) -> Result<()> {
        self.expect(State::LayersTimed, "review")?;
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} outside 0..=10"
            )));
        }
        // Shared gate axes are 1..=10: 0 records as 1 (still below
        // bar 8, pass/fail unchanged — opencut precedent).
        let passed = self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])?;
        if passed {
            self.state = State::Reviewed;
            Ok(())
        } else if self.gate.rounds_used >= self.gate.max_rounds {
            self.state = State::Cancelled;
            Err(DriverError::Cancelled)
        } else {
            Err(DriverError::Input(format!(
                "review failed {score}/10 (bar {}/10), round {} of {}",
                self.gate.bar, self.gate.rounds_used, self.gate.max_rounds
            )))
        }
    }

    pub fn plan_export(&mut self, preset: Preset, format: ExportFormat) -> Result<&ExportPlan> {
        self.expect(State::Reviewed, "plan export")?;
        if format != ExportFormat::Mp4 {
            return Err(DriverError::Unsupported(format!(
                "export format {format:?} is not rendered by Ali Studio (SWF/OGG/MPEG/AVI/MOV/image-array/sprite-sheet/YouTube publish refused); plan MP4 via reels/shorts/tiktok presets"
            )));
        }
        let duration_ms = self.project.duration_ms();
        if duration_ms > (preset.duration_cap_s * 1000.0) as u64 {
            return Err(DriverError::Input(format!(
                "duration {duration_ms} ms exceeds {} cap {} s",
                preset.name, preset.duration_cap_s
            )));
        }
        let mut start = 0u32;
        let scene_clips = self
            .project
            .scenes
            .iter()
            .map(|s| {
                let clip = SceneClip {
                    scene_name: s.name.clone(),
                    start_frame: start,
                    frames: s.frames,
                };
                start += s.frames;
                clip
            })
            .collect();
        self.plan = Some(ExportPlan {
            preset,
            fps: self.project.canvas.fps,
            duration_frames: self.project.total_frames(),
            duration_ms,
            audio_lufs: -14.0,
            scene_clips,
            ffmpeg_command: format!(
                "ffmpeg -framerate {} -i frames/%06d.png -vf scale={}:{} -c:v libx264 -pix_fmt yuv420p -r {} out.mp4",
                self.project.canvas.fps, preset.width, preset.height, self.project.canvas.fps
            ),
        });
        self.state = State::ExportPlanned;
        Ok(self.plan.as_ref().expect("plan just set"))
    }

    /// Delivered only from a caller-supplied measured duration (±150 ms).
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<()> {
        self.expect(State::ExportPlanned, "deliver")?;
        let planned = self
            .plan
            .as_ref()
            .expect("plan exists in ExportPlanned")
            .duration_ms;
        match measured_ms {
            None => Err(DriverError::NotMeasured(
                "delivery needs a caller-supplied measured duration (ffprobe); unmeasured is never faked".to_string(),
            )),
            Some(m) if m.abs_diff(planned) <= 150 => {
                self.state = State::Delivered;
                Ok(())
            }
            Some(m) => Err(DriverError::Input(format!(
                "measured duration {m} ms differs from planned {planned} ms by more than 150 ms"
            ))),
        }
    }
}

// ---------------------------------------------------------------- refusals

pub fn render() -> Result<()> {
    Err(DriverError::Unsupported(
        "rendering a TupiTube project is refused: no drawing/render engine; use the Lane A export plan with caller-supplied frames".to_string(),
    ))
}
pub fn draw() -> Result<()> {
    Err(DriverError::Unsupported(
        "drawing/rasterisation/vector editing refused: drawings enter as caller-supplied images"
            .to_string(),
    ))
}
pub fn import_project_file(path: &str) -> Result<()> {
    Err(DriverError::Unsupported(format!(
        "TupiTube project-file import/export refused ({path:?}): no .tup parser (GPL reference only)"
    )))
}
pub fn bones_or_particles_or_morph() -> Result<()> {
    Err(DriverError::Unsupported(
        "bones/rigging, particles, morphing and sound synthesis are refused (not in this shape)"
            .to_string(),
    ))
}
pub fn publish_youtube() -> Result<()> {
    Err(DriverError::Unsupported(
        "YouTube/social publish refused: export a plan, publish manually".to_string(),
    ))
}
pub fn render_onion_skin() -> Result<()> {
    Err(DriverError::Unsupported(
        "onion skin is authoring-only data and never renders".to_string(),
    ))
}
pub fn transcribe() -> Result<()> {
    Err(DriverError::Unsupported(
        "transcribe refused: no speech model weights".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::project::*;
    use super::*;
    use crate::tools::export::lookup_preset;

    fn hold(start: u32, id: &str, exposure: u32) -> Cell {
        Cell::Hold {
            start_frame: start,
            drawing_id: id.into(),
            exposure,
        }
    }

    fn demo_project() -> TupiProject {
        let pos = Tween::new(
            TweenProperty::Position,
            Value::Vec2 { x: 0.0, y: 0.0 },
            Value::Vec2 { x: 100.0, y: 50.0 },
            0,
            23,
        )
        .unwrap();
        let mut hero = Layer::new(
            LayerKind::Frames,
            "hero",
            vec![Cell::Tween {
                drawing_id: Some("hero-a".into()),
                tween: pos,
            }],
        );
        hero.onion_skin = Some(OnionSkin::new(1, 1, 0.5).unwrap());
        let mut scene = Scene::new(
            "intro",
            vec![
                Layer::new(LayerKind::StaticBackground, "bg", vec![hold(0, "bg", 24)]),
                Layer::new(
                    LayerKind::DynamicBackground,
                    "clouds",
                    vec![hold(0, "cloud-a", 12), hold(12, "cloud-b", 12)],
                ),
                hero,
            ],
            24,
        );
        scene.camera = Camera {
            pan: Some(
                Tween::new(
                    TweenProperty::Position,
                    Value::Vec2 { x: 0.0, y: 0.0 },
                    Value::Vec2 { x: 24.0, y: 0.0 },
                    0,
                    23,
                )
                .unwrap(),
            ),
            zoom: Some(
                Tween::new(
                    TweenProperty::Scale,
                    Value::Scalar(1.0),
                    Value::Scalar(2.0),
                    0,
                    23,
                )
                .unwrap(),
            ),
        };
        TupiProject {
            canvas: Canvas::new(1920, 1080, 24, Rgba::WHITE).unwrap(),
            scenes: vec![scene],
            drawings: vec![
                DrawingAsset::new("bg", "bg.png").unwrap(),
                DrawingAsset::new("cloud-a", "cloud-a.png").unwrap(),
                DrawingAsset::new("cloud-b", "cloud-b.png").unwrap(),
                DrawingAsset::new("hero-a", "hero-a.svg").unwrap(),
            ],
            library: Library {
                props: vec![LibraryProp::new("voice", PropKind::Audio, "voice.wav").unwrap()],
            },
            audio: Some(AudioTrack {
                prop_id: "voice".into(),
                start_ms: 0,
                duration_ms: 1000,
                lip_sync: vec![
                    LipSyncCue {
                        frame: 0,
                        mouth_id: "closed".into(),
                    },
                    LipSyncCue {
                        frame: 12,
                        mouth_id: "open".into(),
                    },
                ],
            }),
        }
    }

    #[test]
    fn workflow_happy_path() {
        let mut w = Workflow::new(demo_project());
        w.set_canvas().unwrap();
        w.build_scenes().unwrap();
        w.mark_timed().unwrap();
        assert_eq!(w.review(6).unwrap_err().mcp_kind(), "input");
        w.review(9).unwrap();
        let plan = w
            .plan_export(lookup_preset("reels").unwrap(), ExportFormat::Mp4)
            .unwrap()
            .clone();
        assert_eq!(
            (
                plan.preset.name,
                plan.preset.width,
                plan.preset.height,
                plan.duration_ms
            ),
            ("reels", 1080, 1920, 1000)
        );
        assert_eq!(plan.scene_clips.len(), 1);
        assert_eq!(w.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        w.deliver(Some(1050)).unwrap();
        assert_eq!(w.state, State::Delivered);
    }

    #[test]
    fn review_gate_cancels_after_three_failures() {
        let mut w = Workflow::new(demo_project());
        w.set_canvas().unwrap();
        w.build_scenes().unwrap();
        w.mark_timed().unwrap();
        assert!(w.review(5).is_err());
        assert!(w.review(6).is_err());
        assert_eq!(w.review(7).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(w.state, State::Cancelled);
        assert_eq!(w.review(10).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn workflow_order_and_export_refusals() {
        let mut w = Workflow::new(demo_project());
        assert!(w.review(9).is_err());
        w.set_canvas().unwrap();
        w.build_scenes().unwrap();
        w.mark_timed().unwrap();
        w.review(8).unwrap();
        assert_eq!(
            w.plan_export(lookup_preset("reels").unwrap(), ExportFormat::Swf)
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            w.plan_export(lookup_preset("reels").unwrap(), ExportFormat::Youtube)
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
        // Still Reviewed after refusals; MP4 plan then works.
        assert!(w
            .plan_export(lookup_preset("shorts").unwrap(), ExportFormat::Mp4)
            .is_ok());
    }

    #[test]
    fn export_cap_and_delivery_tolerance() {
        let mut p = demo_project();
        p.canvas.fps = 1;
        p.scenes[0].frames = 24;
        // 24 frames at 1fps = 24s, still under reels cap; shrink via fps trick:
        p.scenes[0].frames = 24;
        let mut w = Workflow::new(p);
        w.set_canvas().unwrap();
        w.build_scenes().unwrap();
        // Static bg exposure 24 == frames, camera end 23 < 24: valid.
        w.mark_timed().unwrap();
        w.review(10).unwrap();
        let plan = w
            .plan_export(lookup_preset("reels").unwrap(), ExportFormat::Mp4)
            .unwrap()
            .clone();
        assert_eq!(plan.duration_ms, 24_000);
        assert!(w.deliver(Some(20_000)).is_err());
        w.deliver(Some(24_100)).unwrap();
    }

    #[test]
    fn refusals_are_unsupported() {
        for r in [
            render(),
            draw(),
            import_project_file("x.tup"),
            bones_or_particles_or_morph(),
            publish_youtube(),
            render_onion_skin(),
            transcribe(),
        ] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
