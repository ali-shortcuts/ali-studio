//! Session: Studio Mode, scene switching, transitions, hotkeys, replay buffer.
//!
//! OBS runs a live session: one scene is Program (on air), Studio Mode
//! keeps a second scene as Preview, transitions move Preview to Program,
//! hotkeys trigger actions, Multiview shows up to 8 scenes, the replay
//! buffer keeps the last N seconds. This module is the state machine for
//! that session over caller-supplied scenes. Going live or recording a
//! live-capture scene is refused — see `output.rs`.


use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::scene::SceneCollection;

/// Transition used when switching scenes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransitionKind {
    Cut,
    Fade,
    Swipe,
    Slide,
    /// A stinger video file played over the switch.
    Stinger { path: String },
    /// Luma-wipe using a luma image.
    LumaWipe { path: String },
}

impl TransitionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransitionKind::Cut => "cut",
            TransitionKind::Fade => "fade",
            TransitionKind::Swipe => "swipe",
            TransitionKind::Slide => "slide",
            TransitionKind::Stinger { .. } => "stinger",
            TransitionKind::LumaWipe { .. } => "luma_wipe",
        }
    }

    /// Duration in ms. Cut is instant (0). Stinger/luma-wipe durations
    /// come from the file and are not measurable here.
    pub fn duration_ms(&self, configured_ms: u32) -> Result<u32> {
        match self {
            TransitionKind::Cut => Ok(0),
            TransitionKind::Stinger { .. } | TransitionKind::LumaWipe { .. } => Err(
                DriverError::Unsupported(("stinger/luma-wipe duration comes from the transition file, not measurable here").into()),
            ),
            _ => {
                if configured_ms == 0 || configured_ms > 10_000 {
                    return Err(DriverError::Input(("transition duration must be 1..=10000 ms").into()));
                }
                Ok(configured_ms)
            }
        }
    }
}

/// Session state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    Idle,
    /// Configured, nothing on air.
    Configured,
    /// Studio Mode: preview armed, program not yet live.
    Previewing,
    /// A scene is on air (program). Recording/streaming plans only.
    Live,
    Stopped,
}

/// One hotkey binding: a key combination triggers an action, as data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkey {
    pub keys: String,
    pub action: String,
}

/// The live-session state machine over a `SceneCollection`.
pub struct ObsSession {
    pub collection: SceneCollection,
    pub state: SessionState,
    /// Scene currently on air (Program). `None` until live.
    pub program: Option<String>,
    /// Scene in Preview (Studio Mode). `None` outside Studio Mode.
    pub preview: Option<String>,
    pub studio_mode: bool,
    pub transition: TransitionKind,
    pub transition_ms: u32,
    pub hotkeys: Vec<Hotkey>,
    /// Replay buffer length in seconds (0 = disabled).
    pub replay_buffer_s: u32,
    /// Ordered log of applied actions (scene switches, preview changes).
    pub log: Vec<String>,
}

impl ObsSession {
    pub fn new(collection: SceneCollection) -> Result<Self> {
        if collection.scenes.is_empty() {
            return Err(DriverError::Input(("session needs at least one scene").into()));
        }
        Ok(Self {
            collection,
            state: SessionState::Idle,
            program: None,
            preview: None,
            studio_mode: false,
            transition: TransitionKind::Fade,
            transition_ms: 300,
            hotkeys: Vec::new(),
            replay_buffer_s: 0,
            log: Vec::new(),
        })
    }

    pub fn configure(&mut self) -> Result<()> {
        if self.state != SessionState::Idle {
            return Err(DriverError::Input(("session is already configured").into()));
        }
        self.state = SessionState::Configured;
        Ok(())
    }

    /// Enable Studio Mode: the first scene becomes the preview.
    pub fn enable_studio_mode(&mut self) -> Result<()> {
        if self.state != SessionState::Configured {
            return Err(DriverError::Input(("studio mode needs a configured session").into()));
        }
        self.studio_mode = true;
        self.preview = self.collection.scenes.first().map(|s| s.name.clone());
        self.state = SessionState::Previewing;
        self.log.push("studio_mode:on".into());
        Ok(())
    }

    /// Set the preview scene (Studio Mode only).
    pub fn set_preview(&mut self, scene: &str) -> Result<()> {
        if !self.studio_mode {
            return Err(DriverError::Input(("preview needs Studio Mode enabled").into()));
        }
        self.collection.scene(scene)?;
        self.preview = Some(scene.to_string());
        self.log.push(format!("preview:{scene}"));
        Ok(())
    }

    /// Push the preview to program (Studio Mode), or switch directly.
    /// Going live with a live-capture scene is refused: the scene can be
    /// previewed as data, but no capture exists to put on air.
    pub fn transition_to_program(&mut self) -> Result<()> {
        let target = if self.studio_mode {
            self.preview.clone().ok_or_else(|| DriverError::Input(("no preview scene set").into()))?
        } else {
            self.collection
                .scenes
                .first()
                .map(|s| s.name.clone())
                .ok_or_else(|| DriverError::Input(("no scenes").into()))?
        };
        let scene = self.collection.scene(&target)?;
        if scene.needs_live_capture() {
            return Err(DriverError::Unsupported((format!(
                "scene '{target}' needs live capture to go on air; no capture hardware here"
            )).into()));
        }
        self.transition.duration_ms(self.transition_ms)?;
        self.program = Some(target.clone());
        self.state = SessionState::Live;
        self.log.push(format!(
            "program:{target} via {}",
            self.transition.as_str()
        ));
        Ok(())
    }

    /// Direct cut to a scene without Studio Mode.
    pub fn switch_scene(&mut self, scene: &str) -> Result<()> {
        if self.state != SessionState::Live && self.state != SessionState::Configured {
            return Err(DriverError::Input(("switch_scene needs a configured or live session").into()));
        }
        let target = self.collection.scene(scene)?;
        if target.needs_live_capture() {
            return Err(DriverError::Unsupported((format!(
                "scene '{scene}' needs live capture to go on air"
            )).into()));
        }
        self.transition.duration_ms(self.transition_ms)?;
        self.program = Some(scene.to_string());
        self.state = SessionState::Live;
        self.log.push(format!("program:{scene} via {}", self.transition.as_str()));
        Ok(())
    }

    /// Stop the session. A live session with a recording plan stops the
    /// recording; nothing is streamed (see `StreamPlan::go_live`).
    pub fn stop(&mut self) -> Result<()> {
        if self.state == SessionState::Idle {
            return Err(DriverError::Input(("session was never started").into()));
        }
        self.state = SessionState::Stopped;
        self.log.push("stop".into());
        Ok(())
    }

    pub fn set_transition(&mut self, kind: TransitionKind, ms: u32) -> Result<()> {
        kind.duration_ms(ms)?;
        self.transition = kind;
        self.transition_ms = ms;
        Ok(())
    }

    pub fn add_hotkey(&mut self, keys: impl Into<String>, action: impl Into<String>) -> Result<()> {
        let keys = keys.into();
        let action = action.into();
        if keys.trim().is_empty() || action.trim().is_empty() {
            return Err(DriverError::Input(("hotkey keys and action must not be empty").into()));
        }
        if self.hotkeys.iter().any(|h| h.keys == keys) {
            return Err(DriverError::Input((format!("hotkey '{keys}' is already bound")).into()));
        }
        self.hotkeys.push(Hotkey { keys, action });
        Ok(())
    }

    /// Enable the replay buffer (keeps the last N seconds). Saving the
    /// buffer is a recording plan; the buffer itself needs live capture.
    pub fn enable_replay_buffer(&mut self, seconds: u32) -> Result<()> {
        if seconds == 0 || seconds > 3600 {
            return Err(DriverError::Input(("replay buffer must be 1..=3600 s").into()));
        }
        self.replay_buffer_s = seconds;
        Ok(())
    }

    /// Save the replay buffer. Refused: the buffer only exists while a
    /// live capture is running, which never happens here.
    pub fn save_replay_buffer(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported((
            "replay buffer needs a running live capture; no capture is running here").into()))
    }

    /// Multiview: up to 8 scenes at a glance, as data.
    pub fn multiview(&self) -> Vec<String> {
        self.collection
            .scenes
            .iter()
            .take(8)
            .map(|s| s.name.clone())
            .collect()
    }

    /// Virtual camera output. Refused: no virtual-camera device here.
    pub fn start_virtual_camera(&self) -> Result<()> {
        Err(DriverError::Unsupported((
            "virtual camera needs an OS virtual-camera device; none is present here").into()))
    }

    /// Confirm the preview and go live. Without Studio Mode this is a
    /// direct switch; with Studio Mode the preview must be set first.
    pub fn confirm_and_go_live(&mut self) -> Result<()> {
        if self.studio_mode && self.preview.is_none() {
            return Err(DriverError::Cancelled);
        }
        self.transition_to_program()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::obs::scene::{Scene, Source, SourceKind, Transform};

    fn file_collection() -> SceneCollection {
        let mut col = SceneCollection::new("Stream", 1920, 1080).unwrap();
        let mut intro = Scene::new("Intro").unwrap();
        intro
            .add_source(
                Source::new("bg", SourceKind::Image, Transform::full_frame(1920.0, 1080.0).unwrap())
                    .unwrap()
                    .with_input("bg.png"),
            )
            .unwrap();
        col.add_scene(intro).unwrap();
        let mut main = Scene::new("Main").unwrap();
        main.add_source(
            Source::new("slide", SourceKind::Image, Transform::full_frame(1920.0, 1080.0).unwrap())
                .unwrap()
                .with_input("slide.png"),
        )
        .unwrap();
        col.add_scene(main).unwrap();
        col
    }

    #[test]
    fn studio_mode_preview_then_program() {
        let mut s = ObsSession::new(file_collection()).unwrap();
        s.configure().unwrap();
        s.enable_studio_mode().unwrap();
        assert_eq!(s.preview.as_deref(), Some("Intro"));
        s.set_preview("Main").unwrap();
        s.transition_to_program().unwrap();
        assert_eq!(s.state, SessionState::Live);
        assert_eq!(s.program.as_deref(), Some("Main"));
        assert!(s.log.iter().any(|l| l == "program:Main via fade"));
    }

    #[test]
    fn live_capture_scene_refuses_to_go_on_air() {
        let mut col = SceneCollection::new("Stream", 1920, 1080).unwrap();
        let mut game = Scene::new("Game").unwrap();
        game.add_source(
            Source::new(
                "game",
                SourceKind::GameCapture,
                Transform::full_frame(1920.0, 1080.0).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        col.add_scene(game).unwrap();
        let mut s = ObsSession::new(col).unwrap();
        s.configure().unwrap();
        let err = s.switch_scene("Game").unwrap_err();
        assert!(matches!(err, crate::rust_form::obs::DriverError::Unsupported(_)));
    }

    #[test]
    fn cut_transition_is_instant_stinger_needs_file_duration() {
        assert_eq!(TransitionKind::Cut.duration_ms(300).unwrap(), 0);
        assert_eq!(TransitionKind::Fade.duration_ms(300).unwrap(), 300);
        assert!(TransitionKind::Fade.duration_ms(0).is_err());
        assert!(TransitionKind::Stinger {
            path: "sting.mp4".into()
        }
        .duration_ms(300)
        .is_err());
    }

    #[test]
    fn hotkeys_dedupe_and_replay_buffer() {
        let mut s = ObsSession::new(file_collection()).unwrap();
        s.add_hotkey("Ctrl+R", "start_recording").unwrap();
        assert!(s.add_hotkey("Ctrl+R", "stop_recording").is_err());
        s.enable_replay_buffer(30).unwrap();
        assert!(s.enable_replay_buffer(0).is_err());
        assert!(s.save_replay_buffer("replay.mp4").is_err());
        assert!(s.start_virtual_camera().is_err());
    }

    #[test]
    fn multiview_caps_at_eight() {
        let mut col = SceneCollection::new("Big", 1920, 1080).unwrap();
        for i in 0..10 {
            col.add_scene(Scene::new(format!("S{i}")).unwrap()).unwrap();
        }
        let s = ObsSession::new(col).unwrap();
        assert_eq!(s.multiview().len(), 8);
    }

    #[test]
    fn stop_requires_started_session() {
        let mut s = ObsSession::new(file_collection()).unwrap();
        assert!(s.stop().is_err());
        s.configure().unwrap();
        s.stop().unwrap();
        assert_eq!(s.state, SessionState::Stopped);
    }
}
