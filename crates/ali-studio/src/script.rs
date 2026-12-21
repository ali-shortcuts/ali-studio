//! Multi-round C: sandboxed scripting (Rhai, pure Rust).
//!
//! Engine choice: prep lane C proved both mlua (vendored Lua =
//! C code) and rhai 1.27 build on rustc 1.85.1. Ali Studio's
//! standing rule is everything native Rust, so rhai (pure Rust,
//! MIT OR Apache-2.0, MSRV 1.66) is the engine; no C enters
//! the tree and the Windows gnullvm cross-build stays pure.
//!
//! Sandbox: a fresh `rhai::Engine` registers ONLY the host API
//! below. Rhai has no file/process/network access unless the
//! host registers it — none is registered. Limits: source cap
//! 256 KiB, operation cap, wall-clock cap (on_progress),
//! string/array/map/call-depth caps, log cap, host-mutation
//! cap. Transactional: the script runs on a CLONE of the
//! project (and queue); any error discards the clone. Dry-run
//! is the default on CLI/MCP; applying writes only to a
//! caller-named output path different from the input.
//!
//! Host API (flat functions, documented in docs/SCRIPTING.md):
//!   log(msg), warn(msg)
//!   project_info() -> #{name, fps, tracks, clips, duration_frames}
//!   clips() -> [#{track, item, kind, name, source, start_frame,
//!                 duration_frames, speed, enabled}]
//!   media() -> [#{index, path, kind, duration_ms}]
//!   rename_clip(track, item, name)
//!   trim_clip(track, item, head_frames, tail_frames)
//!   move_clip(from_track, item, to_track, target_frame [, "overwrite"])
//!   split_clip(track, item, at_frames) -> new item index
//!   delete_clip(track, item)
//!   set_clip_enabled(track, item, bool)
//!   set_clip_speed(track, item, speed)   // 0.1..=10
//!   add_marker(frame, comment)
//!   set_media_path(index, path)          // relabel only, no file IO
//!   batch_add(id, kind, spec_map)        // needs a queue
//!   frames(seconds), seconds(frames), pad(n, width)
//!
//! Indices are (track, item); move/delete/split shift later
//! indices — collect first or iterate in reverse.

use crate::batch::{BatchJob, BatchQueue};
use crate::driver_common::DriverError;
use crate::project_file::AliProject;
use crate::{TimelineItem, TrackKind};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const MAX_SCRIPT_BYTES: usize = 256 * 1024;
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
pub const MAX_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_MAX_OPERATIONS: u64 = 2_000_000;
pub const MAX_HOST_OPS: usize = 10_000;
pub const MAX_LOG_LINES: usize = 1_000;

fn inp(msg: impl Into<String>) -> DriverError {
    DriverError::Input(msg.into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRequest {
    /// Inline script source (wins over script_file).
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub script_file: String,
    /// Input .aliproject (empty = empty project).
    #[serde(default)]
    pub project_path: String,
    /// Where the mutated project goes when applying.
    /// Must differ from project_path.
    #[serde(default)]
    pub out_project_path: String,
    /// Batch queue JSON; batch_add needs it. Saved in place
    /// only when applying (queue files are working state).
    #[serde(default)]
    pub queue_path: String,
    /// Default true: run on a clone, report ops, write nothing.
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default)]
    pub timeout_ms: u64,
    #[serde(default)]
    pub max_operations: u64,
}

fn default_true() -> bool {
    true
}

impl Default for ScriptRequest {
    fn default() -> Self {
        ScriptRequest {
            source: String::new(),
            script_file: String::new(),
            project_path: String::new(),
            out_project_path: String::new(),
            queue_path: String::new(),
            dry_run: true,
            timeout_ms: 0,
            max_operations: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScriptResult {
    pub dry_run: bool,
    pub applied: bool,
    pub log: Vec<String>,
    pub ops: Vec<String>,
    pub return_value: serde_json::Value,
    pub elapsed_ms: u64,
    pub out_project_path: String,
    pub notes: Vec<String>,
}

/// Outcome of running a script on an in-memory project (GUI).
pub struct ScriptOutcome {
    pub log: Vec<String>,
    pub ops: Vec<String>,
    pub return_value: serde_json::Value,
    pub project: AliProject,
    pub queue: Option<BatchQueue>,
    pub elapsed_ms: u64,
}

struct HostState {
    project: AliProject,
    queue: Option<BatchQueue>,
    log: Vec<String>,
    ops: Vec<String>,
}

impl HostState {
    fn push_log(&mut self, line: String) {
        if self.log.len() < MAX_LOG_LINES {
            self.log.push(line);
        } else if self.log.len() == MAX_LOG_LINES {
            self.log.push(format!("[log truncated at {MAX_LOG_LINES} lines]"));
        }
    }
    fn record_op(&mut self, op: String) -> Result<(), Box<rhai::EvalAltResult>> {
        if self.ops.len() >= MAX_HOST_OPS {
            return Err(format!("host mutation cap {MAX_HOST_OPS} exceeded").into());
        }
        self.ops.push(op);
        Ok(())
    }
}

fn kind_str(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "video",
        TrackKind::Audio => "audio",
        TrackKind::Adjustment => "adjustment",
    }
}

fn clip_mut<'a>(
    state: &'a mut HostState,
    track: i64,
    item: i64,
) -> Result<&'a mut crate::Clip, Box<rhai::EvalAltResult>> {
    let (t, i) = (track.max(0) as usize, item.max(0) as usize);
    if track < 0 || item < 0 {
        return Err(format!("negative clip index ({track}, {item})").into());
    }
    let tr = state
        .project
        .project
        .timeline
        .tracks
        .get_mut(t)
        .ok_or_else(|| -> Box<rhai::EvalAltResult> {
            format!("no track {t}").into()
        })?;
    if tr.locked {
        return Err(format!("track {t} is locked").into());
    }
    match tr.items.get_mut(i) {
        Some(TimelineItem::Clip(c)) => Ok(c),
        Some(_) => Err(format!("item ({t}, {i}) is not a clip").into()),
        None => Err(format!("no item ({t}, {i})").into()),
    }
}

/// Run `source` against a clone of `project` (+ optional queue).
/// On error the clone is discarded by the caller.
pub fn run_script_source(
    source: &str,
    name: &str,
    project: &AliProject,
    queue: Option<&BatchQueue>,
    timeout_ms: u64,
    max_operations: u64,
) -> Result<ScriptOutcome, DriverError> {
    if source.len() > MAX_SCRIPT_BYTES {
        return Err(inp(format!(
            "script {name}: {} bytes exceeds cap {MAX_SCRIPT_BYTES}",
            source.len()
        )));
    }
    let timeout = if timeout_ms == 0 {
        DEFAULT_TIMEOUT_MS
    } else {
        timeout_ms.min(MAX_TIMEOUT_MS)
    };
    let max_ops = if max_operations == 0 {
        DEFAULT_MAX_OPERATIONS
    } else {
        max_operations
    };
    let state = Arc::new(Mutex::new(HostState {
        project: project.clone(),
        queue: queue.cloned(),
        log: Vec::new(),
        ops: Vec::new(),
    }));
    let mut engine = rhai::Engine::new();
    engine.set_max_operations(max_ops);
    engine.set_max_string_size(64 * 1024);
    engine.set_max_array_size(10_000);
    engine.set_max_map_size(10_000);
    engine.set_max_call_levels(64);
    engine.set_max_expr_depths(64, 64);
    let started = Instant::now();
    engine.on_progress(move |_| {
        if started.elapsed().as_millis() as u64 > timeout {
            Some(rhai::Dynamic::from(format!(
                "script timeout {timeout} ms exceeded"
            )))
        } else {
            None
        }
    });

    macro_rules! host {
        ($name:literal, $body:expr) => {{
            let st = state.clone();
            engine.register_fn($name, move |a: &str| {
                let mut s = st.lock().unwrap();
                ($body)(&mut s, a)
            });
        }};
    }
    host!("log", |s: &mut HostState, a: &str| s.push_log(a.to_string()));
    host!("warn", |s: &mut HostState, a: &str| {
        s.push_log(format!("WARN {a}"))
    });

    {
        let st = state.clone();
        engine.register_fn("project_info", move || -> rhai::Map {
            let s = st.lock().unwrap();
            let p = &s.project.project;
            let clips: usize = p
                .timeline
                .tracks
                .iter()
                .map(|t| t.items.iter().filter(|i| matches!(i, TimelineItem::Clip(_))).count())
                .sum();
            let duration = p
                .timeline
                .tracks
                .iter()
                .map(|t| t.items.iter().map(|i| i.duration_frames()).sum::<i64>())
                .max()
                .unwrap_or(0);
            let mut m = rhai::Map::new();
            m.insert("name".into(), rhai::Dynamic::from(p.name.clone()));
            m.insert("fps".into(), rhai::Dynamic::from(p.timeline.fps as i64));
            m.insert("tracks".into(), rhai::Dynamic::from(p.timeline.tracks.len() as i64));
            m.insert("clips".into(), rhai::Dynamic::from(clips as i64));
            m.insert("duration_frames".into(), rhai::Dynamic::from(duration));
            m
        });
    }
    {
        let st = state.clone();
        engine.register_fn("clips", move || -> rhai::Array {
            let s = st.lock().unwrap();
            let mut out = rhai::Array::new();
            for (t, track) in s.project.project.timeline.tracks.iter().enumerate() {
                let mut pos: i64 = 0;
                for (i, item) in track.items.iter().enumerate() {
                    let dur = item.duration_frames();
                    if let TimelineItem::Clip(c) = item {
                        let mut m = rhai::Map::new();
                        m.insert("track".into(), rhai::Dynamic::from(t as i64));
                        m.insert("item".into(), rhai::Dynamic::from(i as i64));
                        m.insert("kind".into(), rhai::Dynamic::from(kind_str(track.kind)));
                        m.insert("name".into(), rhai::Dynamic::from(c.name.clone()));
                        m.insert(
                            "source".into(),
                            rhai::Dynamic::from(c.source.to_string_lossy().into_owned()),
                        );
                        m.insert("start_frame".into(), rhai::Dynamic::from(pos));
                        m.insert("duration_frames".into(), rhai::Dynamic::from(dur));
                        m.insert("speed".into(), rhai::Dynamic::from(c.speed));
                        m.insert("enabled".into(), rhai::Dynamic::from(c.enabled));
                        out.push(rhai::Dynamic::from(m));
                    }
                    pos += dur;
                }
            }
            out
        });
    }
    {
        let st = state.clone();
        engine.register_fn("media", move || -> rhai::Array {
            let s = st.lock().unwrap();
            s.project
                .media
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let mut map = rhai::Map::new();
                    map.insert("index".into(), rhai::Dynamic::from(i as i64));
                    map.insert("path".into(), rhai::Dynamic::from(m.path.clone()));
                    map.insert("kind".into(), rhai::Dynamic::from(m.kind.clone()));
                    map.insert(
                        "duration_ms".into(),
                        rhai::Dynamic::from(m.duration_ms.map(|d| d as i64).unwrap_or(-1)),
                    );
                    rhai::Dynamic::from(map)
                })
                .collect()
        });
    }
    {
        let st = state.clone();
        engine.register_fn(
            "rename_clip",
            move |track: i64, item: i64, name: &str| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                let name = name.trim();
                if name.is_empty() || name.chars().count() > 200 {
                    return Err("rename_clip: name must be 1..=200 chars".into());
                }
                let clip = clip_mut(&mut s, track, item)?;
                let old = std::mem::replace(&mut clip.name, name.to_string());
                s.record_op(format!("rename_clip({track},{item}): {old:?} -> {name:?}"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "trim_clip",
            move |track: i64, item: i64, head: i64, tail: i64| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                crate::timeline_edit::trim_clip(
                    &mut s.project.project,
                    track.max(0) as usize,
                    item.max(0) as usize,
                    head,
                    tail,
                )
                .map_err(|e| -> Box<rhai::EvalAltResult> {
                    format!("trim_clip({track},{item},{head},{tail}): {e}").into()
                })?;
                s.record_op(format!("trim_clip({track},{item}, head {head}, tail {tail})"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "move_clip",
            move |from: i64, item: i64, to: i64, frame: i64| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                crate::timeline_edit::move_clip(
                    &mut s.project.project,
                    from.max(0) as usize,
                    item.max(0) as usize,
                    to.max(0) as usize,
                    frame,
                    crate::timeline_edit::MoveMode::Insert,
                )
                .map_err(|e| -> Box<rhai::EvalAltResult> {
                    format!("move_clip({from},{item}->{to}@{frame}): {e}").into()
                })?;
                s.record_op(format!("move_clip({from},{item} -> track {to} frame {frame})"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "split_clip",
            move |track: i64, item: i64, at: i64| -> Result<i64, Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                let new_item = crate::timeline_edit::split_clip(
                    &mut s.project.project,
                    track.max(0) as usize,
                    item.max(0) as usize,
                    at,
                )
                .map_err(|e| -> Box<rhai::EvalAltResult> {
                    format!("split_clip({track},{item}@{at}): {e}").into()
                })?;
                s.record_op(format!("split_clip({track},{item}@{at}) -> item {new_item}"))?;
                Ok(new_item as i64)
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "delete_clip",
            move |track: i64, item: i64| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                crate::timeline_edit::delete_clip(
                    &mut s.project.project,
                    track.max(0) as usize,
                    item.max(0) as usize,
                )
                .map_err(|e| -> Box<rhai::EvalAltResult> {
                    format!("delete_clip({track},{item}): {e}").into()
                })?;
                s.record_op(format!("delete_clip({track},{item})"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "set_clip_enabled",
            move |track: i64, item: i64, enabled: bool| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                clip_mut(&mut s, track, item)?.enabled = enabled;
                s.record_op(format!("set_clip_enabled({track},{item},{enabled})"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "set_clip_speed",
            move |track: i64, item: i64, speed: f64| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                if !(0.1..=10.0).contains(&speed) {
                    return Err(format!("set_clip_speed: {speed} outside 0.1..=10").into());
                }
                clip_mut(&mut s, track, item)?.speed = speed;
                s.record_op(format!("set_clip_speed({track},{item},{speed})"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "add_marker",
            move |frame: i64, comment: &str| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                crate::media::add_marker(&mut s.project.project, frame, comment).map_err(
                    |e| -> Box<rhai::EvalAltResult> {
                        format!("add_marker({frame}): {e}").into()
                    },
                )?;
                s.record_op(format!("add_marker({frame}, {comment:?})"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "set_media_path",
            move |index: i64, path: &str| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                if path.trim().is_empty() {
                    return Err("set_media_path: empty path".into());
                }
                let entry = s
                    .project
                    .media
                    .get_mut(index.max(0) as usize)
                    .ok_or_else(|| -> Box<rhai::EvalAltResult> {
                        format!("set_media_path: no media {index}").into()
                    })?;
                let old = std::mem::replace(&mut entry.path, path.to_string());
                s.record_op(format!("set_media_path({index}): {old:?} -> {path:?} (relabel only)"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn(
            "batch_add",
            move |id: &str, kind: &str, spec: rhai::Map| -> Result<(), Box<rhai::EvalAltResult>> {
                let mut s = st.lock().unwrap();
                let spec_json = serde_json::to_value(rhai::Dynamic::from(spec))
                    .map_err(|e| -> Box<rhai::EvalAltResult> {
                        format!("batch_add({id}): spec not JSON: {e}").into()
                    })?;
                let queue = s.queue.as_mut().ok_or_else(|| -> Box<rhai::EvalAltResult> {
                    "batch_add: no batch queue supplied by host".into()
                })?;
                queue
                    .add(BatchJob::new(id, kind, spec_json))
                    .map_err(|e| -> Box<rhai::EvalAltResult> {
                        format!("batch_add({id},{kind}): {e}").into()
                    })?;
                s.record_op(format!("batch_add({id:?}, {kind:?})"))
            },
        );
    }
    {
        let st = state.clone();
        engine.register_fn("frames", move |seconds: f64| -> i64 {
            let s = st.lock().unwrap();
            (seconds * s.project.project.timeline.fps as f64).round() as i64
        });
        let st = state.clone();
        engine.register_fn("seconds", move |frames: i64| -> f64 {
            let s = st.lock().unwrap();
            frames as f64 / s.project.project.timeline.fps.max(1) as f64
        });
    }
    engine.register_fn("pad", |n: i64, width: i64| -> String {
        format!("{:0width$}", n, width = width.clamp(1, 12) as usize)
    });

    let ast = engine
        .compile(source)
        .map_err(|e| inp(format!("script {name}: {e}")))?;
    let started = Instant::now();
    let value: rhai::Dynamic = engine
        .eval_ast(&ast)
        .map_err(|e| inp(format!("script {name}: {e}")))?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let return_value = serde_json::to_value(&value).unwrap_or(serde_json::Value::Null);
    if return_value.to_string().len() > 64 * 1024 {
        return Err(inp(format!(
            "script {name}: return value exceeds 64 KiB cap"
        )));
    }
    let mut s = state.lock().unwrap();
    Ok(ScriptOutcome {
        log: std::mem::take(&mut s.log),
        ops: std::mem::take(&mut s.ops),
        return_value,
        project: s.project.clone(),
        queue: s.queue.clone(),
        elapsed_ms,
    })
}

pub fn run_script(req: &ScriptRequest) -> Result<ScriptResult, DriverError> {
    let (source, name) = if !req.source.is_empty() {
        (req.source.clone(), "inline".to_string())
    } else if !req.script_file.is_empty() {
        let text = crate::driver_common::read_text_capped(
            Path::new(&req.script_file),
            MAX_SCRIPT_BYTES as u64,
            "script",
        )
        .map_err(|e| inp(e.to_string()))?;
        (text, req.script_file.clone())
    } else {
        return Err(inp("script: source or script_file required"));
    };
    let project = if req.project_path.trim().is_empty() {
        AliProject::new(crate::Project::default())
    } else {
        AliProject::load(Path::new(&req.project_path))
            .map_err(|e| inp(format!("script: project load: {e}")))?
    };
    let queue = if req.queue_path.trim().is_empty() {
        None
    } else {
        Some(
            BatchQueue::load_or_new(Path::new(&req.queue_path))
                .map_err(|e| inp(format!("script: queue load: {e}")))?,
        )
    };
    let outcome = run_script_source(
        &source,
        &name,
        &project,
        queue.as_ref(),
        req.timeout_ms,
        req.max_operations,
    )?;
    let mut result = ScriptResult {
        dry_run: req.dry_run,
        applied: false,
        log: outcome.log,
        ops: outcome.ops,
        return_value: outcome.return_value,
        elapsed_ms: outcome.elapsed_ms,
        out_project_path: String::new(),
        notes: vec![
            "sandboxed rhai (pure Rust): no file/process/network access; host API only".into(),
            "transactional: script ran on a clone; errors discard it".into(),
        ],
    };
    if req.dry_run {
        result.notes.push("dry-run: nothing written".into());
        return Ok(result);
    }
    if req.out_project_path.trim().is_empty() {
        return Err(inp(
            "script: apply needs out_project_path (input is never overwritten)",
        ));
    }
    if !req.project_path.is_empty()
        && Path::new(&req.out_project_path) == Path::new(&req.project_path)
    {
        return Err(inp(
            "script: out_project_path must differ from project_path",
        ));
    }
    outcome
        .project
        .save(Path::new(&req.out_project_path))
        .map_err(|e| inp(format!("script: project save: {e}")))?;
    result.out_project_path = req.out_project_path.clone();
    if let (Some(queue), false) = (&outcome.queue, req.queue_path.trim().is_empty()) {
        queue
            .save(Path::new(&req.queue_path))
            .map_err(|e| inp(format!("script: queue save: {e}")))?;
        result.notes.push(format!("batch queue saved: {}", req.queue_path));
    }
    result.applied = true;
    Ok(result)
}

/// Example scripts shipped in the GUI/docs (kept in one place).
pub const EXAMPLE_RENAME: &str = r#"// Batch rename: scene_01_<name>, scene_02_<name>, ...
let all = clips();
let n = 0;
for i in 0..all.len {
    let c = all[i];
    if c.kind == "video" {
        n += 1;
        rename_clip(c.track, c.item, "scene_" + pad(n, 2) + "_" + c.name);
    }
}
log("renamed " + n + " clip(s)");
n
"#;

pub const EXAMPLE_TIMELINE: &str = r#"// Timeline ops: trim heads, mark every clip start.
let all = clips();
for i in 0..all.len {
    let c = all[i];
    add_marker(c.start_frame, c.name);
}
log("markers: " + all.len);
project_info()
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, Project, Timeline, TimelineItem, Track, TrackKind};
    use std::path::PathBuf;

    fn project() -> AliProject {
        let clip = |name: &str| {
            let mut c = Clip::from_legacy_ms(
                PathBuf::from(format!("{name}.mp4")), 0, 3000, 30,
            )
            .unwrap();
            c.name = name.into();
            TimelineItem::Clip(c)
        };
        let mut ap = AliProject::new(Project {
            name: "demo".into(),
            timeline: Timeline {
                fps: 30,
                tracks: vec![Track {
                    kind: TrackKind::Video,
                    name: "V1".into(),
                    items: vec![clip("intro"), clip("main")],
                    locked: false,
                    muted: false,
                    solo: false,
                    hidden: false,
                    volume_db: 0.0,
                    pan: 0.0,
                }],
                markers: Vec::new(),
            },
            sequences: Default::default(),
        });
        ap.media.push(crate::project_file::MediaEntry {
            path: "intro.mp4".into(),
            kind: "video".into(),
            ..Default::default()
        });
        ap
    }

    #[test]
    fn batch_rename_and_timeline_ops() {
        let ap = project();
        let out = run_script_source(EXAMPLE_RENAME, "rename.rhai", &ap, None, 0, 0).unwrap();
        assert_eq!(out.return_value, serde_json::json!(2));
        assert_eq!(out.ops.len(), 2);
        let names: Vec<String> = out.project.project.timeline.tracks[0]
            .items
            .iter()
            .filter_map(|i| match i {
                TimelineItem::Clip(c) => Some(c.name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["scene_01_intro", "scene_02_main"]);
        // Input untouched (clone semantics).
        match &ap.project.timeline.tracks[0].items[0] {
            TimelineItem::Clip(c) => assert_eq!(c.name, "intro"),
            _ => unreachable!(),
        }
        let out2 = run_script_source(
            "trim_clip(0, 0, 15, 0); split_clip(0, 1, 45); set_clip_speed(0, 0, 2.0); add_marker(0, \"start\");",
            "ops.rhai", &ap, None, 0, 0,
        )
        .unwrap();
        assert_eq!(out2.ops.len(), 4);
        assert_eq!(out2.project.project.timeline.markers.len(), 1);
    }

    #[test]
    fn sandbox_and_limits_refuse() {
        let ap = project();
        // No file IO exists in the sandbox.
        let e = run_script_source("open_file(\"x\")", "io.rhai", &ap, None, 0, 0)
            .err()
            .unwrap();
        assert!(e.to_string().contains("open_file"), "{e}");
        // Infinite loop stopped by operation cap.
        let e = run_script_source("loop { }", "loop.rhai", &ap, None, 0, 50_000)
            .err()
            .unwrap();
        assert_eq!(e.mcp_kind(), "input");
        // Error carries line number.
        let e = run_script_source("let x = 1;\nthrow \"boom\";", "err.rhai", &ap, None, 0, 0)
            .err()
            .unwrap();
        assert!(e.to_string().contains("line 2"), "{e}");
        // Host refusal names the op.
        let e = run_script_source("rename_clip(9, 0, \"x\")", "bad.rhai", &ap, None, 0, 0)
            .err()
            .unwrap();
        assert!(e.to_string().contains("no track 9"), "{e}");
    }

    #[test]
    fn dry_run_writes_nothing_apply_writes_out_only() {
        let dir = std::env::temp_dir().join(format!("ali-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.aliproject");
        let output = dir.join("out.aliproject");
        project().save(&input).unwrap();
        let before = std::fs::read(&input).unwrap();
        let req = ScriptRequest {
            source: EXAMPLE_RENAME.into(),
            project_path: input.to_string_lossy().into_owned(),
            out_project_path: output.to_string_lossy().into_owned(),
            dry_run: true,
            ..Default::default()
        };
        let r = run_script(&req).unwrap();
        assert!(!r.applied && r.ops.len() == 2);
        assert!(!output.exists());
        let r = run_script(&ScriptRequest { dry_run: false, ..req.clone() }).unwrap();
        assert!(r.applied);
        assert_eq!(std::fs::read(&input).unwrap(), before, "input untouched");
        let loaded = AliProject::load(&output).unwrap();
        match &loaded.project.timeline.tracks[0].items[0] {
            TimelineItem::Clip(c) => assert_eq!(c.name, "scene_01_intro"),
            _ => unreachable!(),
        }
        // Apply onto input refused.
        let e = run_script(&ScriptRequest {
            dry_run: false,
            out_project_path: input.to_string_lossy().into_owned(),
            ..req
        })
        .err()
        .unwrap();
        assert!(e.to_string().contains("differ"), "{e}");
    }
}
