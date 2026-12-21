//! `.aliproject` project save/load (polish round, 2026-12-14).
//!
//! One JSON document holding everything the editor needs to reopen
//! a session exactly: the core `Project` (timeline v0.2), the media
//! bin, the smart-pipeline state (goal/preset/paths/stage notes),
//! saved shape specs (name -> spec JSON), and UI state (playhead,
//! export preset, selected shape). Format is versioned
//! (`format: "ali-studio-project"`, `version: 1`); unknown format
//! or a newer version refuses `input` — never a silent partial
//! load. Saves are atomic (temp file + rename in the same dir).

use crate::{Project, VideoError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PROJECT_FORMAT: &str = "ali-studio-project";
pub const PROJECT_VERSION: u32 = 1;
pub const PROJECT_EXTENSION: &str = "aliproject";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaEntry {
    pub path: String,
    /// "video" | "audio" | "caption" | "image" | other caller label.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub detail: String,
    /// 540p editing proxy (media round), if generated.
    #[serde(default)]
    pub proxy_path: Option<String>,
    /// Thumbnail PNG written at import (media round).
    #[serde(default)]
    pub thumbnail_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PipelineState {
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub source_path: String,
    #[serde(default)]
    pub srt_path: String,
    #[serde(default)]
    pub output_path: String,
    #[serde(default)]
    pub work_dir: String,
    /// Stage id -> last decision/note shown in the inspector.
    #[serde(default)]
    pub stage_notes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiState {
    #[serde(default)]
    pub playhead_frame: i64,
    #[serde(default)]
    pub export_preset: String,
    #[serde(default)]
    pub selected_shape: Option<String>,
    #[serde(default)]
    pub selected_clip: Option<(usize, usize)>,
    /// Timeline-UX multi-selection (selected_clip stays primary).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_clips: Vec<(usize, usize)>,
    /// i18n/theme snapshot (2026-12-15): project-carried look.
    /// Absent in older .aliproject files -> global settings win.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AliProject {
    pub format: String,
    pub version: u32,
    pub name: String,
    pub project: Project,
    #[serde(default)]
    pub media: Vec<MediaEntry>,
    #[serde(default)]
    pub pipeline: PipelineState,
    /// Shape name -> spec JSON exactly as run from the browser/CLI.
    #[serde(default)]
    pub shape_specs: BTreeMap<String, serde_json::Value>,
    /// Timecoded review comments (plugin/MCP round). Absent in
    /// older .aliproject files -> empty.
    #[serde(default)]
    pub comments: Vec<crate::review::ReviewComment>,
    /// Node graph (multi-round B). Absent in older .aliproject
    /// files -> empty; empty graph is omitted on save so older
    /// builds see identical files. Caps checked on load; full
    /// graph validity is checked on plan/execute so a broken
    /// graph still opens for fixing.
    #[serde(default, skip_serializing_if = "crate::node_graph::NodeGraph::is_empty")]
    pub node_graph: crate::node_graph::NodeGraph,
    #[serde(default)]
    pub ui: UiState,
}

impl AliProject {
    pub fn new(project: Project) -> Self {
        Self {
            format: PROJECT_FORMAT.to_string(),
            version: PROJECT_VERSION,
            name: project.name.clone(),
            project,
            media: Vec::new(),
            pipeline: PipelineState::default(),
            shape_specs: BTreeMap::new(),
            comments: Vec::new(),
            node_graph: crate::node_graph::NodeGraph::default(),
            ui: UiState::default(),
        }
    }

    pub fn validate(&self) -> Result<(), VideoError> {
        if self.format != PROJECT_FORMAT {
            return Err(VideoError::InvalidInput(format!(
                "not an Ali Studio project: format {:?} (expected {PROJECT_FORMAT:?})",
                self.format
            )));
        }
        if self.version == 0 || self.version > PROJECT_VERSION {
            return Err(VideoError::InvalidInput(format!(
                "project version {} is not readable by this build (supported: 1..={PROJECT_VERSION}); upgrade Ali Studio, the file was not partially loaded",
                self.version
            )));
        }
        if self.project.timeline.fps <= 0 {
            return Err(VideoError::InvalidInput(format!(
                "project timeline fps {} must be > 0",
                self.project.timeline.fps
            )));
        }
        // Parser caps: a crafted project must not force unbounded
        // allocation/render work (500-clip stress uses far less).
        let clips = self.project.timeline.clip_count();
        if self.project.timeline.tracks.len() > 256
            || clips > 100_000
            || self.media.len() > 100_000
            || self.comments.len() > 100_000
            || self.shape_specs.len() > 10_000
            || self.project.sequences.len() > 1_000
            || self.node_graph.nodes.len() > crate::node_graph::MAX_NODES
            || self.node_graph.wires.len() > crate::node_graph::MAX_WIRES
        {
            return Err(VideoError::InvalidInput(format!(
                "project over parser caps (tracks {}, clips {clips}, media {}, comments {}, specs {}, sequences {})",
                self.project.timeline.tracks.len(),
                self.media.len(),
                self.comments.len(),
                self.shape_specs.len(),
                self.project.sequences.len()
            )));
        }
        for track in &self.project.timeline.tracks {
            for item in &track.items {
                if let crate::TimelineItem::Clip(c) = item {
                    for t in [c.source_range.start, c.source_range.duration] {
                        if !(1..=1000).contains(&t.rate) || t.value.abs() > 1_000_000_000_000 {
                            return Err(VideoError::InvalidInput(format!(
                                "clip {:?} has invalid time value={} rate={} (rate 1..=1000)",
                                c.name, t.value, t.rate
                            )));
                        }
                    }
                    if !c.speed.is_finite() || c.speed <= 0.0 {
                        return Err(VideoError::InvalidInput(format!(
                            "clip {:?} speed {} invalid",
                            c.name, c.speed
                        )));
                    }
                }
            }
        }
        for (name, spec) in &self.shape_specs {
            if !spec.is_object() {
                return Err(VideoError::InvalidInput(format!(
                    "shape spec {name:?} must be a JSON object"
                )));
            }
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, VideoError> {
        self.validate()?;
        serde_json::to_string_pretty(self)
            .map_err(|e| VideoError::InvalidInput(format!("cannot serialise project: {e}")))
    }

    pub fn from_json(text: &str) -> Result<Self, VideoError> {
        // Peek at format/version first so a wrong file gets a named
        // refusal instead of a raw serde error.
        let v: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| VideoError::InvalidInput(format!("invalid project JSON: {e}")))?;
        let format = v.get("format").and_then(|f| f.as_str()).unwrap_or("");
        if format != PROJECT_FORMAT {
            return Err(VideoError::InvalidInput(format!(
                "not an Ali Studio project: format {format:?} (expected {PROJECT_FORMAT:?}); a bare timeline project.json loads via Project::load_json / project-save"
            )));
        }
        let p: AliProject = serde_json::from_value(v)
            .map_err(|e| VideoError::InvalidInput(format!("invalid .aliproject: {e}")))?;
        p.validate()?;
        Ok(p)
    }

    /// Atomic save: write `<path>.tmp-<pid>` then rename over.
    pub fn save(&self, path: &Path) -> Result<(), VideoError> {
        let text = self.to_json()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let tmp = PathBuf::from(format!(
            "{}.tmp-{}",
            path.to_string_lossy(),
            std::process::id()
        ));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            VideoError::Io(e)
        })?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, VideoError> {
        let text = crate::driver_common::read_text_capped(
            path,
            crate::driver_common::CAP_PROJECT,
            "project",
        )
        .map_err(|e| VideoError::InvalidInput(e.message()))?;
        Self::from_json(&text)
            .map_err(|e| VideoError::InvalidInput(format!("{}: {e}", path.display())))
    }

    /// One-line summary for CLI/GUI logs.
    pub fn summary(&self) -> String {
        format!(
            "{} (v{}): {} track(s), {} clip(s), {} media, {} shape spec(s), {} comment(s) ({} open), preset={}, playhead={}f",
            self.name,
            self.version,
            self.project.timeline.tracks.len(),
            self.project.timeline.clip_count(),
            self.media.len(),
            self.shape_specs.len(),
            self.comments.len(),
            crate::review::open_count(self),
            if self.pipeline.preset.is_empty() { "-" } else { &self.pipeline.preset },
            self.ui.playhead_frame
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind};

    fn demo() -> AliProject {
        let fps = 30;
        let clip = Clip {
            name: "opening".into(),
            source: PathBuf::from("media/opening.mp4"),
            source_range: TimeRange {
                start: RationalTime { value: 0, rate: fps },
                duration: RationalTime { value: 150, rate: fps },
            },
            available_range: None,
            speed: 1.0,
            enabled: true,
            effects: vec!["eq".into()],
            metadata: serde_json::Map::new(),
         ..Default::default() };
        let project = Project {
            name: "Demo".into(),
            timeline: Timeline {
                fps,
                tracks: vec![Track {
                    kind: TrackKind::Video,
                    name: "V1".into(),
                    items: vec![TimelineItem::Clip(clip)],
                 ..Default::default() }],
                markers: Vec::new(),
            },
            ..Default::default()
        };
        let mut p = AliProject::new(project);
        p.media.push(MediaEntry {
            path: "media/opening.mp4".into(),
            kind: "video".into(),
            duration_ms: Some(5000),
            detail: "1920x1080".into(),
            ..Default::default()
        });
        p.pipeline.goal = "talking-head".into();
        p.pipeline.preset = "youtube".into();
        p.pipeline.source_path = "media/opening.mp4".into();
        p.shape_specs.insert(
            "baocut".into(),
            serde_json::json!({"execute_real": true, "real_effects": []}),
        );
        p.ui.playhead_frame = 90;
        p.ui.export_preset = "youtube".into();
        p
    }

    #[test]
    fn round_trip_json_and_file() {
        let p = demo();
        let text = p.to_json().unwrap();
        let back = AliProject::from_json(&text).unwrap();
        assert_eq!(back.name, "Demo");
        assert_eq!(back.project.timeline.clip_count(), 1);
        assert_eq!(back.media.len(), 1);
        assert_eq!(back.pipeline.preset, "youtube");
        assert_eq!(back.shape_specs["baocut"]["execute_real"], true);
        assert_eq!(back.ui.playhead_frame, 90);

        let dir = std::env::temp_dir().join(format!("ali-proj-{}", std::process::id()));
        let path = dir.join("demo.aliproject");
        p.save(&path).unwrap();
        let loaded = AliProject::load(&path).unwrap();
        assert_eq!(loaded.summary(), p.summary());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_format_and_future_version_refuse() {
        let e = AliProject::from_json("{\"name\":\"x\",\"timeline\":{}}").unwrap_err();
        assert!(e.to_string().contains("not an Ali Studio project"), "{e}");
        let mut p = demo();
        p.version = PROJECT_VERSION + 1;
        let text = serde_json::to_string(&p).unwrap();
        let e = AliProject::from_json(&text).unwrap_err();
        assert!(e.to_string().contains("not readable"), "{e}");
    }
}
