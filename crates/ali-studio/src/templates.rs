//! Template library (templates/perf round, 2026-12-14).
//!
//! Six built-in project templates (reels hook, talking head,
//! product promo, explainer, podcast clip, travel montage). A
//! template is a bundle: an `.aliproject`-shaped starting point
//! (timeline skeleton with placeholder clips + markers, pipeline
//! goal/preset, media-bin placeholders) plus shape-spec bundles
//! (the exact JSON the shape browser / CLI would run) and a
//! decorate spec (titles/subtitles). Instantiating a template
//! never invents media: placeholder clip sources are labelled
//! `media/<slot>.mp4` and must be replaced / relinked by the
//! owner; nothing renders until real caller media is supplied.
//!
//! User templates: `save_user_template` writes
//! `<slug>.alitemplate.json` (format `ali-studio-template` v1,
//! embedding the full AliProject) into a caller directory;
//! `list_templates(dir)` merges built-ins with user files found
//! there. Wrong format / future version refuses `input`.

use crate::driver_common::DriverError;
use crate::project_file::{AliProject, MediaEntry};
use crate::rust_form::Result;
use crate::{Clip, Marker, Project, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const TEMPLATE_FORMAT: &str = "ali-studio-template";
pub const TEMPLATE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub goal: String,
    pub preset: String,
    /// e.g. "1080x1920 (9:16)"
    pub frame: String,
    pub duration_hint_s: u64,
    /// "builtin" | user file path
    pub origin: String,
    pub slots: Vec<String>,
    pub shape_specs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateBundle {
    pub format: String,
    pub version: u32,
    pub info: TemplateInfo,
    pub project: AliProject,
}

struct Builtin {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    category: &'static str,
    goal: &'static str,
    preset: &'static str,
    frame: &'static str,
    duration_hint_s: u64,
    /// (slot, clip name, seconds)
    slots: &'static [(&'static str, &'static str, u64)],
    markers: &'static [(u64, &'static str)],
    loudness: &'static str,
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "reels-hook", name: "Reels Hook",
        description: "3-second hook, payoff, CTA — vertical short with karaoke captions",
        category: "short-form", goal: "shorts", preset: "reels",
        frame: "1080x1920 (9:16)", duration_hint_s: 30,
        slots: &[("hook", "Hook (first 3s)", 3), ("main", "Main payoff", 20),
                 ("cta", "Call to action", 5)],
        markers: &[(0, "Hook"), (3, "Payoff"), (23, "CTA")],
        loudness: "streaming",
    },
    Builtin {
        id: "talking-head", name: "Talking Head",
        description: "Best-take cuts, silence trim, lower-third, captions, vertical export",
        category: "short-form", goal: "talking-head", preset: "reels",
        frame: "1080x1920 (9:16)", duration_hint_s: 60,
        slots: &[("take", "Talking take", 55), ("broll", "B-roll cutaway", 5)],
        markers: &[(0, "Intro"), (5, "Main point")],
        loudness: "streaming",
    },
    Builtin {
        id: "product-promo", name: "Product Promo",
        description: "Hero shot, feature beats, logo outro — square + vertical friendly",
        category: "promo", goal: "promo", preset: "square",
        frame: "1080x1080 (1:1)", duration_hint_s: 30,
        slots: &[("hero", "Hero shot", 8), ("features", "Feature beats", 15),
                 ("logo", "Logo outro", 4)],
        markers: &[(0, "Hero"), (8, "Features"), (23, "Logo")],
        loudness: "streaming",
    },
    Builtin {
        id: "explainer", name: "Explainer",
        description: "Title card, chapters with lower-thirds, summary — YouTube 16:9",
        category: "long-form", goal: "explainer", preset: "youtube",
        frame: "1920x1080 (16:9)", duration_hint_s: 300,
        slots: &[("intro", "Intro / title", 10), ("chapter1", "Chapter 1", 120),
                 ("chapter2", "Chapter 2", 120), ("summary", "Summary", 30)],
        markers: &[(0, "Intro"), (10, "Chapter 1"), (130, "Chapter 2"),
                    (250, "Summary")],
        loudness: "streaming",
    },
    Builtin {
        id: "podcast-clip", name: "Podcast Clip",
        description: "Vertical clip from a long recording, waveform-friendly, podcast loudness",
        category: "short-form", goal: "shorts", preset: "reels",
        frame: "1080x1920 (9:16)", duration_hint_s: 60,
        slots: &[("clip", "Podcast moment", 55), ("sting", "Outro sting", 3)],
        markers: &[(0, "Hook line"), (10, "Story")],
        loudness: "podcast",
    },
    Builtin {
        id: "travel-montage", name: "Travel Montage",
        description: "Beat-cut scenes, music ducked under ambience, portrait export",
        category: "montage", goal: "long-edit", preset: "portrait",
        frame: "1080x1350 (4:5)", duration_hint_s: 90,
        slots: &[("scene1", "Opening scene", 20), ("scene2", "Journey", 40),
                 ("scene3", "Sunset finale", 20)],
        markers: &[(0, "Opening"), (20, "Journey"), (60, "Finale")],
        loudness: "streaming",
    },
];

fn shape_specs_for(b: &Builtin) -> BTreeMap<String, serde_json::Value> {
    let mut m = BTreeMap::new();
    let vertical = b.preset == "reels" || b.preset == "portrait";
    m.insert("shorts".into(), serde_json::json!({
        "execute_real": false, "real_vertical": vertical,
        "karaoke_words": [], "_template": b.id,
        "_note": "supply source_path + transcript, then execute_real=true"
    }));
    m.insert("decorate".into(), serde_json::json!({
        "titles": [{"kind": "lower_third", "text": b.name,
                    "start_ms": 500, "duration_ms": 3000}],
        "subtitle_style": "karaoke", "_template": b.id
    }));
    m.insert(format!("pipeline-{}", b.goal), serde_json::json!({
        "execute_real": false, "_template": b.id, "goal": b.goal,
        "preset": b.preset, "loudness_preset": b.loudness
    }));
    m
}

fn builtin_info(b: &Builtin) -> TemplateInfo {
    TemplateInfo {
        id: b.id.into(), name: b.name.into(),
        description: b.description.into(), category: b.category.into(),
        goal: b.goal.into(), preset: b.preset.into(),
        frame: b.frame.into(), duration_hint_s: b.duration_hint_s,
        origin: "builtin".into(),
        slots: b.slots.iter().map(|(s, _, _)| s.to_string()).collect(),
        shape_specs: shape_specs_for(b).keys().cloned().collect(),
    }
}

pub fn builtin_templates() -> Vec<TemplateInfo> {
    BUILTINS.iter().map(builtin_info).collect()
}

fn instantiate_builtin(b: &Builtin, name: &str, source: Option<&str>) -> AliProject {
    let fps = 30;
    let mut items = Vec::new();
    let mut media = Vec::new();
    for (i, (slot, clip_name, secs)) in b.slots.iter().enumerate() {
        let src = if i == 0 {
            source.map(|s| s.to_string())
                .unwrap_or_else(|| format!("media/{slot}.mp4"))
        } else {
            format!("media/{slot}.mp4")
        };
        let mut metadata = serde_json::Map::new();
        metadata.insert("template_slot".into(), serde_json::json!(slot));
        metadata.insert("placeholder".into(),
            serde_json::json!(source.is_none() || i > 0));
        items.push(TimelineItem::Clip(Clip {
            name: clip_name.to_string(),
            source: PathBuf::from(&src),
            source_range: TimeRange {
                start: RationalTime { value: 0, rate: fps },
                duration: RationalTime { value: (*secs as i64) * fps as i64, rate: fps },
            },
            available_range: None,
            speed: 1.0,
            enabled: true,
            effects: Vec::new(),
            metadata,
         ..Default::default() }));
        media.push(MediaEntry {
            path: src, kind: "video".into(),
            duration_ms: Some(secs * 1000),
            detail: format!("template slot {slot} — replace with real media"),
            ..Default::default()
        });
    }
    let markers = b.markers.iter().map(|(s, label)| Marker {
        time: RationalTime { value: (*s as i64) * fps as i64, rate: fps },
        comment: label.to_string(),
    }).collect();
    let project = Project {
        name: name.to_string(),
        timeline: Timeline {
            fps,
            tracks: vec![
                Track { kind: TrackKind::Video, name: "V1".into(), items , ..Default::default() },
                Track { kind: TrackKind::Audio, name: "A1".into(), items: Vec::new() , ..Default::default() },
            ],
            markers,
        },
        ..Default::default()
    };
    let mut ap = AliProject::new(project);
    ap.media = media;
    ap.pipeline.goal = b.goal.into();
    ap.pipeline.preset = b.preset.into();
    if let Some(s) = source {
        ap.pipeline.source_path = s.to_string();
    }
    ap.pipeline.stage_notes.insert("template".into(),
        format!("{} ({}) — placeholder slots must be replaced with real media",
            b.name, b.id));
    ap.shape_specs = shape_specs_for(b);
    ap.ui.export_preset = b.preset.into();
    ap
}

/// Built-ins plus user templates (`*.alitemplate.json`) in `dir`
/// (missing dir = built-ins only; unreadable user files are
/// skipped with their name kept out — never a hard failure for
/// listing, loading one by path still refuses honestly).
pub fn list_templates(dir: Option<&Path>) -> Vec<TemplateInfo> {
    let mut out = builtin_templates();
    if let Some(dir) = dir {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut paths: Vec<PathBuf> = entries.flatten()
                .map(|e| e.path())
                .filter(|p| p.to_string_lossy().ends_with(".alitemplate.json"))
                .collect();
            paths.sort();
            for p in paths {
                if let Ok(bundle) = load_bundle(&p) {
                    let mut info = bundle.info;
                    info.origin = p.to_string_lossy().into_owned();
                    out.push(info);
                }
            }
        }
    }
    out
}

pub fn load_bundle(path: &Path) -> Result<TemplateBundle> {
    let text = crate::driver_common::read_text_capped(
        path,
        crate::driver_common::CAP_PROJECT,
        "template",
    )?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        DriverError::Input(format!("invalid template {}: {e}", path.display()))
    })?;
    if v.get("format").and_then(|f| f.as_str()) != Some(TEMPLATE_FORMAT) {
        return Err(DriverError::Input(format!(
            "not an Ali Studio template: {} (format must be {TEMPLATE_FORMAT:?})",
            path.display())));
    }
    let bundle: TemplateBundle = serde_json::from_value(v).map_err(|e| {
        DriverError::Input(format!("invalid template {}: {e}", path.display()))
    })?;
    if bundle.version == 0 || bundle.version > TEMPLATE_VERSION {
        return Err(DriverError::Input(format!(
            "template version {} not readable by this build (1..={TEMPLATE_VERSION})",
            bundle.version)));
    }
    bundle.project.validate().map_err(|e| DriverError::Input(e.to_string()))?;
    Ok(bundle)
}

/// Instantiate by built-in id or user template file path.
pub fn instantiate(id_or_path: &str, name: Option<&str>,
                   source: Option<&str>) -> Result<AliProject> {
    if let Some(b) = BUILTINS.iter().find(|b| b.id == id_or_path) {
        return Ok(instantiate_builtin(
            b, name.unwrap_or(b.name), source));
    }
    let path = Path::new(id_or_path);
    if path.is_file() {
        let bundle = load_bundle(path)?;
        let mut ap = bundle.project;
        if let Some(n) = name {
            ap.name = n.to_string();
            ap.project.name = n.to_string();
        }
        if let Some(s) = source {
            ap.pipeline.source_path = s.to_string();
        }
        return Ok(ap);
    }
    Err(DriverError::Input(format!(
        "unknown template {id_or_path:?} — built-ins: {}; or pass a .alitemplate.json path",
        BUILTINS.iter().map(|b| b.id).collect::<Vec<_>>().join(", "))))
}

pub fn slugify(name: &str) -> String {
    let slug: String = name.trim().to_ascii_lowercase().chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "template".into() } else { slug }
}

/// Save the current project as a user template in `dir`.
/// Returns the written path. Never overwrites silently: an
/// existing file with the same slug refuses `input`.
pub fn save_user_template(project: &AliProject, dir: &Path,
                          name: &str, description: &str) -> Result<PathBuf> {
    if name.trim().is_empty() {
        return Err(DriverError::Input("template name must not be empty".into()));
    }
    std::fs::create_dir_all(dir).map_err(|e| {
        DriverError::Input(format!("template dir {}: {e}", dir.display()))
    })?;
    let path = dir.join(format!("{}.alitemplate.json", slugify(name)));
    if path.exists() {
        return Err(DriverError::Input(format!(
            "template file {} already exists — rename the template or delete the file first",
            path.display())));
    }
    // A template is a project with machine-specific paths
    // stripped: pipeline source/output/srt/work_dir cleared and
    // media entries kept as labelled placeholders (kind/duration/
    // detail preserved, path replaced) so it travels between
    // machines without pointing at the author's files.
    let mut project = project.clone();
    project.pipeline.source_path.clear();
    project.pipeline.output_path.clear();
    project.pipeline.srt_path.clear();
    project.pipeline.work_dir.clear();
    for (i, m) in project.media.iter_mut().enumerate() {
        m.path = format!("media/slot-{}.mp4", i + 1);
        m.proxy_path = None;
        m.thumbnail_path = None;
        if !m.detail.contains("replace") {
            m.detail = format!("{} — replace with real media", m.detail);
        }
    }
    project.ui.playhead_frame = 0;
    let bundle = TemplateBundle {
        format: TEMPLATE_FORMAT.into(),
        version: TEMPLATE_VERSION,
        info: TemplateInfo {
            id: slugify(name),
            name: name.to_string(),
            description: description.to_string(),
            category: "user".into(),
            goal: project.pipeline.goal.clone(),
            preset: project.pipeline.preset.clone(),
            frame: String::new(),
            duration_hint_s: 0,
            origin: path.to_string_lossy().into_owned(),
            slots: Vec::new(),
            shape_specs: project.shape_specs.keys().cloned().collect(),
        },
        project,
    };
    let text = serde_json::to_string_pretty(&bundle)
        .map_err(|e| DriverError::Input(format!("template serialise: {e}")))?;
    let tmp = PathBuf::from(format!("{}.tmp-{}",
        path.to_string_lossy(), std::process::id()));
    std::fs::write(&tmp, text)
        .map_err(|e| DriverError::Input(format!("template write: {e}")))?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        DriverError::Input(format!("template rename: {e}"))
    })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_builtins_instantiate_with_placeholders_labelled() {
        let infos = builtin_templates();
        assert_eq!(infos.len(), 6);
        for info in &infos {
            let ap = instantiate(&info.id, None, None).unwrap();
            ap.validate().unwrap();
            assert_eq!(ap.pipeline.goal, info.goal);
            assert_eq!(ap.pipeline.preset, info.preset);
            assert!(!ap.shape_specs.is_empty());
            assert!(ap.media.iter().all(|m| m.detail.contains("replace")));
        }
        let ap = instantiate("reels-hook", Some("My Reel"),
            Some("real.mp4")).unwrap();
        assert_eq!(ap.name, "My Reel");
        assert_eq!(ap.pipeline.source_path, "real.mp4");
        assert!(instantiate("sparkle", None, None).is_err());
    }

    #[test]
    fn user_template_round_trip_and_no_silent_overwrite() {
        let dir = std::env::temp_dir()
            .join(format!("ali-templates-{}", std::process::id()));
        let ap = instantiate("talking-head", Some("Mine"), None).unwrap();
        let path = save_user_template(&ap, &dir, "My Head!", "desc").unwrap();
        assert!(path.to_string_lossy().ends_with("my-head.alitemplate.json"));
        assert!(save_user_template(&ap, &dir, "My Head!", "desc").is_err());
        let listed = list_templates(Some(&dir));
        assert_eq!(listed.len(), 7);
        let back = instantiate(&path.to_string_lossy(), Some("Copy"), None).unwrap();
        assert_eq!(back.name, "Copy");
        assert_eq!(back.pipeline.goal, "talking-head");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
