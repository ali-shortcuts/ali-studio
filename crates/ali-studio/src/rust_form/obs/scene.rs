//! Scenes and sources — the core OBS composition model.
//!
//! A Scene is a saved arrangement of layered Sources. Sources are global:
//! no two scenes or sources in one collection may share a name.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Kind of a source. Only the kinds Ali Studio can represent as data are
/// planned; live-capture kinds are recorded as data but their *capture*
/// is refused elsewhere (see `session.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// Screen / display capture (live capture — plan only).
    DisplayCapture,
    /// One application window (live capture — plan only).
    WindowCapture,
    /// GPU game capture (live capture — plan only).
    GameCapture,
    /// Webcam / capture card via DirectShow/V4L2 (live capture — plan only).
    VideoCaptureDevice,
    /// Still image file (Ali Studio can use it: overlay / Lane A).
    Image,
    /// Media file (video/audio) played from disk.
    MediaSource,
    /// Web page rendered in a browser (Lane A can render it).
    BrowserSource,
    /// Text / GDI+ text rendered by OBS.
    Text,
    /// Solid colour rectangle.
    ColorSource,
    /// Microphone / line-in (live capture — plan only).
    AudioInputCapture,
    /// Desktop audio (live capture — plan only).
    AudioOutputCapture,
    /// A nested scene used as a source.
    SceneRef(String),
}

impl SourceKind {
    /// True when the kind needs live capture hardware / a live process.
    pub fn needs_live_capture(&self) -> bool {
        matches!(
            self,
            SourceKind::DisplayCapture
                | SourceKind::WindowCapture
                | SourceKind::GameCapture
                | SourceKind::VideoCaptureDevice
                | SourceKind::AudioInputCapture
                | SourceKind::AudioOutputCapture
        )
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            SourceKind::DisplayCapture => "display_capture",
            SourceKind::WindowCapture => "window_capture",
            SourceKind::GameCapture => "game_capture",
            SourceKind::VideoCaptureDevice => "video_capture_device",
            SourceKind::Image => "image",
            SourceKind::MediaSource => "media_source",
            SourceKind::BrowserSource => "browser_source",
            SourceKind::Text => "text",
            SourceKind::ColorSource => "color_source",
            SourceKind::AudioInputCapture => "audio_input_capture",
            SourceKind::AudioOutputCapture => "audio_output_capture",
            SourceKind::SceneRef(_) => "scene",
        }
    }
}

/// Position / size / rotation / opacity of a source inside a scene.
/// Pure data; values are validated (0..=1 opacity, non-negative size).
#[derive(Debug, Clone, PartialEq)]
pub struct Transform {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Rotation in degrees, -180..=180.
    pub rotation_deg: f64,
    /// 0.0 (invisible) ..= 1.0 (opaque).
    pub opacity: f64,
}

impl Transform {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Result<Self> {
        if width < 0.0 || height < 0.0 {
            return Err(DriverError::Input(("transform width/height must be >= 0").into()));
        }
        Ok(Self {
            x,
            y,
            width,
            height,
            rotation_deg: 0.0,
            opacity: 1.0,
        })
    }

    pub fn full_frame(canvas_w: f64, canvas_h: f64) -> Result<Self> {
        Self::new(0.0, 0.0, canvas_w, canvas_h)
    }

    pub fn with_opacity(mut self, opacity: f64) -> Result<Self> {
        if !(0.0..=1.0).contains(&opacity) {
            return Err(DriverError::Input(("opacity must be 0.0..=1.0").into()));
        }
        self.opacity = opacity;
        Ok(self)
    }

    pub fn with_rotation(mut self, deg: f64) -> Result<Self> {
        if !(-180.0..=180.0).contains(&deg) {
            return Err(DriverError::Input(("rotation must be -180..=180 degrees").into()));
        }
        self.rotation_deg = deg;
        Ok(self)
    }
}

/// One source inside a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub name: String,
    pub kind: SourceKind,
    /// Optional file / URL / device the source reads from. `None` for
    /// colour sources and scene refs without a target.
    pub input: Option<String>,
    pub transform: Transform,
    pub visible: bool,
    pub locked: bool,
    /// Mixer volume in dB, -60.0 (silent) ..= 0.0. Only meaningful for
    /// audio-carrying sources.
    pub volume_db: f64,
}

impl Source {
    pub fn new(name: impl Into<String>, kind: SourceKind, transform: Transform) -> Result<Self> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DriverError::Input(("source name must not be empty").into()));
        }
        Ok(Self {
            name,
            kind,
            input: None,
            transform,
            visible: true,
            locked: false,
            volume_db: 0.0,
        })
    }

    pub fn with_input(mut self, input: impl Into<String>) -> Self {
        self.input = Some(input.into());
        self
    }

    pub fn hide(mut self) -> Self {
        self.visible = false;
        self
    }

    pub fn lock(mut self) -> Self {
        self.locked = true;
        self
    }

    pub fn with_volume_db(mut self, db: f64) -> Result<Self> {
        if !(-60.0..=0.0).contains(&db) {
            return Err(DriverError::Input(("volume_db must be -60.0..=0.0").into()));
        }
        self.volume_db = db;
        Ok(self)
    }
}

/// A scene: a named, ordered layer stack of sources (first = bottom).
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub name: String,
    pub sources: Vec<Source>,
}

impl Scene {
    pub fn new(name: impl Into<String>) -> Result<Self> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DriverError::Input(("scene name must not be empty").into()));
        }
        Ok(Self {
            name,
            sources: Vec::new(),
        })
    }

    /// Add a source on top. Duplicate source names inside one scene are refused.
    pub fn add_source(&mut self, source: Source) -> Result<()> {
        if self.sources.iter().any(|s| s.name == source.name) {
            return Err(DriverError::Input((format!(
                "source '{}' already exists in scene '{}'",
                source.name, self.name
            )).into()));
        }
        self.sources.push(source);
        Ok(())
    }

    /// Remove a source by name. Locked sources refuse removal.
    pub fn remove_source(&mut self, name: &str) -> Result<Source> {
        let pos = self
            .sources
            .iter()
            .position(|s| s.name == name)
            .ok_or_else(|| DriverError::Input((format!("source '{name}' not in scene '{}'", self.name)).into()))?;
        if self.sources[pos].locked {
            return Err(DriverError::Input((format!("source '{name}' is locked")).into()));
        }
        Ok(self.sources.remove(pos))
    }

    /// Move a source one layer up (towards the top). Returns false at the top.
    pub fn move_up(&mut self, name: &str) -> Result<bool> {
        let pos = self
            .sources
            .iter()
            .position(|s| s.name == name)
            .ok_or_else(|| DriverError::Input((format!("source '{name}' not in scene '{}'", self.name)).into()))?;
        if pos + 1 >= self.sources.len() {
            return Ok(false);
        }
        self.sources.swap(pos, pos + 1);
        Ok(true)
    }

    /// Visible sources only, bottom to top.
    pub fn visible_sources(&self) -> Vec<&Source> {
        self.sources.iter().filter(|s| s.visible).collect()
    }

    /// True when any source in the scene needs live capture.
    pub fn needs_live_capture(&self) -> bool {
        self.sources.iter().any(|s| s.kind.needs_live_capture())
    }
}

/// A scene collection: the whole production (scenes + canvas size).
/// Scene and source names are global — no duplicates anywhere.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneCollection {
    pub name: String,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub scenes: Vec<Scene>,
}

impl SceneCollection {
    pub fn new(name: impl Into<String>, canvas_width: u32, canvas_height: u32) -> Result<Self> {
        if canvas_width == 0 || canvas_height == 0 {
            return Err(DriverError::Input(("canvas dimensions must be > 0").into()));
        }
        Ok(Self {
            name: name.into(),
            canvas_width,
            canvas_height,
            scenes: Vec::new(),
        })
    }

    pub fn add_scene(&mut self, scene: Scene) -> Result<()> {
        if self.scenes.iter().any(|s| s.name == scene.name) {
            return Err(DriverError::Input((format!("scene '{}' already exists", scene.name)).into()));
        }
        for src in &scene.sources {
            if self
                .scenes
                .iter()
                .flat_map(|s| s.sources.iter())
                .any(|s| s.name == src.name)
            {
                return Err(DriverError::Input((format!(
                    "source name '{}' is already used in this collection",
                    src.name
                )).into()));
            }
        }
        self.scenes.push(scene);
        Ok(())
    }

    pub fn scene(&self, name: &str) -> Result<&Scene> {
        self.scenes
            .iter()
            .find(|s| s.name == name)
            .ok_or_else(|| DriverError::Input((format!("scene '{name}' not found")).into()))
    }

    pub fn scene_mut(&mut self, name: &str) -> Result<&mut Scene> {
        self.scenes
            .iter_mut()
            .find(|s| s.name == name)
            .ok_or_else(|| DriverError::Input((format!("scene '{name}' not found")).into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tf() -> Transform {
        Transform::full_frame(1920.0, 1080.0).unwrap()
    }

    #[test]
    fn scene_adds_and_dedupes_sources() {
        let mut scene = Scene::new("Gameplay").unwrap();
        scene
            .add_source(Source::new("game", SourceKind::GameCapture, tf()).unwrap())
            .unwrap();
        let dup = scene.add_source(Source::new("game", SourceKind::Image, tf()).unwrap());
        assert!(dup.is_err());
        assert_eq!(scene.sources.len(), 1);
    }

    #[test]
    fn locked_source_refuses_removal() {
        let mut scene = Scene::new("Intro").unwrap();
        scene
            .add_source(
                Source::new("logo", SourceKind::Image, tf())
                    .unwrap()
                    .lock(),
            )
            .unwrap();
        assert!(scene.remove_source("logo").is_err());
    }

    #[test]
    fn move_up_reorders_layers() {
        let mut scene = Scene::new("Talk").unwrap();
        scene
            .add_source(Source::new("cam", SourceKind::VideoCaptureDevice, tf()).unwrap())
            .unwrap();
        scene
            .add_source(Source::new("overlay", SourceKind::Image, tf()).unwrap())
            .unwrap();
        assert!(scene.move_up("cam").unwrap());
        assert_eq!(scene.sources[1].name, "cam");
        assert!(!scene.move_up("cam").unwrap());
    }

    #[test]
    fn collection_rejects_duplicate_scene_and_source_names() {
        let mut col = SceneCollection::new("Stream", 1920, 1080).unwrap();
        let mut s1 = Scene::new("A").unwrap();
        s1.add_source(Source::new("cam", SourceKind::VideoCaptureDevice, tf()).unwrap())
            .unwrap();
        col.add_scene(s1).unwrap();
        assert!(col.add_scene(Scene::new("A").unwrap()).is_err());
        let mut s2 = Scene::new("B").unwrap();
        s2.add_source(Source::new("cam", SourceKind::Image, tf()).unwrap())
            .unwrap();
        assert!(col.add_scene(s2).is_err());
    }

    #[test]
    fn transform_validation() {
        assert!(Transform::new(0.0, 0.0, -1.0, 10.0).is_err());
        assert!(tf().with_opacity(1.5).is_err());
        assert!(tf().with_rotation(200.0).is_err());
        assert!(Source::new("x", SourceKind::Text, tf())
            .unwrap()
            .with_volume_db(3.0)
            .is_err());
    }

    #[test]
    fn live_capture_detection() {
        let mut scene = Scene::new("Game").unwrap();
        scene
            .add_source(Source::new("game", SourceKind::GameCapture, tf()).unwrap())
            .unwrap();
        assert!(scene.needs_live_capture());
        let mut still = Scene::new("Still").unwrap();
        still
            .add_source(Source::new("bg", SourceKind::Image, tf()).unwrap())
            .unwrap();
        assert!(!still.needs_live_capture());
    }
}
