//! Enve wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of Enve's code. Enve
//! is GPL-3.0 (reference only): no Enve code, text, asset, shader,
//! or file format was copied, vendored, linked, translated, or
//! executed. Not a port, clone, or importer. Label it "Rust-form
//! workflow shape", never a port; keep this GPL-3.0 reference note
//! in the module header.
//!
//! Shape modelled here:
//! - project (fps 1..=120, frame-boundary rule `ms × fps % 1000 ==
//!   0`) -> multiple scenes, each an ordered layer stack (vector /
//!   raster / text / image / audio / video / group; transform and
//!   opacity keyframe tracks evaluated as a pure function of frame,
//!   blend mode and ordered effects as plan data, group children
//!   with depth cap 8 and cycle refusal, audio/video timing-only
//!   with a caller-supplied media reference)
//!   -> review gate (bar 8/10, max 3 rounds, 3rd failure →
//!   `Cancelled`) -> export plan (reels 90 s / shorts 180 s /
//!   tiktok 600 s caps via `lookup_preset`, 1080×1920, −14 LUFS,
//!   one clip per scene + concat ffmpeg command as data, never
//!   executed) -> deliver (caller-measured duration only, ±150 ms;
//!   unmeasured → `NotMeasured`).
//! - custom shader effects are *declarations only* (a name plus
//!   typed animatable property tracks). There is deliberately no
//!   field anywhere in this module — including the CLI spec — that
//!   could hold GLSL source, and GLSL execution is refused
//!   `Unsupported` (`execute_shader: true` in the spec, or
//!   `EffectPlan::execute`): Lane A never runs untrusted shaders.
//!
//! Honest refusals (`Unsupported`, never faked): render, Enve
//! project-file import/export, shader/effect execution (GLSL
//! included), blending compositing (blend is recorded, never
//! composited), transcribe (no weights), speed ≠ 1.0.
//!
//! DEDUP at merge: the work dir's local `EnveError` / `ErrorKind` /
//! `Result` are dropped; the crate's single
//! `driver_common::DriverError` is used via `crate::rust_form::Result`
//! (`Cancelled` is a unit variant, so cancelled messages are not
//! preserved). The inline review counter is dropped for the shared
//! `rust_form::ReviewGate` / `AxisScore`, and the local
//! `ExportPreset` for `tools::export::lookup_preset` (see
//! `workflow.rs`). `Ease` / `KeyframeTrack` stay module-local
//! (frame-indexed per-key easing — a different shape from gsap /
//! motion / animejs; see `keyframes.rs`).

pub mod keyframes;
pub mod project;
pub mod workflow;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use keyframes::{Ease, Keyframe, KeyframeTrack};
use project::{
    BlendMode, EffectKind, EffectPlan, EffectProperty, EnveProject, EnveScene, Layer, LayerKind,
};
use workflow::{State, Workflow};

pub use keyframes::{
    Ease as EnveEase, Keyframe as EnveKeyframe, KeyframeTrack as EnveKeyframeTrack,
};
pub use project::{
    BlendMode as EnveBlendMode, EffectKind as EnveEffectKind, EffectPlan as EnveEffectPlan,
    EffectProperty as EnveEffectProperty, EnveProject as EnveProjectShape,
    EnveScene as EnveSceneShape, Layer as EnveLayer, LayerKind as EnveLayerKind,
    LayerState as EnveLayerState, Transform as EnveTransform,
};
pub use workflow::{ExportPlan as EnveExportPlan, State as EnveState, Workflow as EnveWorkflow};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

/// One keyframe, as written in the CLI spec. `ease` is `hold` |
/// `linear` | `ease_in` | `ease_out` | `ease_in_out` (default
/// `linear`); it applies on the segment starting at this key.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveKeySpec {
    pub frame: u64,
    pub value: f64,
    #[serde(default = "default_ease")]
    pub ease: String,
}

fn default_ease() -> String {
    "linear".to_string()
}

/// One declared effect property, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveEffectPropertySpec {
    pub name: String,
    pub keys: Vec<EnveKeySpec>,
}

/// One effect, as written in the CLI spec. `kind` is `vector` |
/// `raster` (known builtin names only) or `shader` /
/// `shader_declaration` (a declaration: name + typed properties).
/// There is deliberately no field that could hold GLSL source —
/// `deny_unknown_fields` makes a spec carrying one (e.g. `"glsl"`)
/// fail to parse instead of being silently stored.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnveEffectSpec {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub properties: Vec<EnveEffectPropertySpec>,
}

/// One layer, as written in the CLI spec. `kind` is `vector` |
/// `raster` | `text` | `image` | `audio` | `video` | `group`;
/// `blend` defaults to `normal`. Empty key lists mean the identity
/// transform / opacity 1.0. Only `group` layers may have
/// `children`; `audio`/`video` layers are timing-only and need
/// `media`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveLayerSpec {
    pub name: String,
    pub kind: String,
    #[serde(default = "default_blend")]
    pub blend: String,
    #[serde(default)]
    pub media: Option<String>,
    #[serde(default)]
    pub x_keys: Vec<EnveKeySpec>,
    #[serde(default)]
    pub y_keys: Vec<EnveKeySpec>,
    #[serde(default)]
    pub rotation_keys: Vec<EnveKeySpec>,
    #[serde(default)]
    pub scale_keys: Vec<EnveKeySpec>,
    #[serde(default)]
    pub opacity_keys: Vec<EnveKeySpec>,
    #[serde(default)]
    pub effects: Vec<EnveEffectSpec>,
    #[serde(default)]
    pub children: Vec<EnveLayerSpec>,
}

fn default_blend() -> String {
    "normal".to_string()
}

/// One scene, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveSceneSpec {
    pub name: String,
    pub duration_ms: u64,
    pub layers: Vec<EnveLayerSpec>,
}

/// One Enve project run: scenes -> layers -> keyframes -> review ->
/// export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveRequest {
    pub name: String,
    /// 1..=120; every scene duration must sit on a frame boundary
    /// (`ms × fps % 1000 == 0`).
    pub fps: u32,
    pub scenes: Vec<EnveSceneSpec>,
    /// Scene/frame whose flattened layer states are reported.
    #[serde(default)]
    pub sample_scene: usize,
    #[serde(default)]
    pub sample_frame: u64,
    /// Ask to execute a declared shader effect. GLSL execution is
    /// always refused `Unsupported`; the declaration itself is data.
    #[serde(default)]
    pub execute_shader: bool,
    /// Review scores 0..=10, one per round (pass needs >= 8, max 3
    /// rounds; the 3rd failure cancels).
    pub review_scores: Vec<u8>,
    /// Export preset: reels | shorts | tiktok.
    pub preset: String,
    /// Caller-measured export duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_ms: Option<u64>,

    /// Round 3 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` (animation stills) or
    /// `real_clips` (timeline ranges, with `real_transitions`)
    /// or a single `source_path` rendered whole.
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub real_frames: Vec<crate::rust_form::real_render::RealFrame>,
    #[serde(default)]
    pub real_clips: Vec<crate::rust_form::real_render::RealClip>,
    #[serde(default)]
    pub real_transitions: Vec<crate::rust_form::real_render::RealTransition>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub real_width: Option<u32>,
    #[serde(default)]
    pub real_height: Option<u32>,
    #[serde(default)]
    pub real_vertical: bool,
    #[serde(default)]
    pub real_effects: Vec<crate::rust_form::real_render::RealEffect>,
}

/// One flattened layer state at the sampled frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveLayerStateReport {
    pub name: String,
    pub kind: String,
    pub depth: usize,
    pub x: f64,
    pub y: f64,
    pub rotation_deg: f64,
    pub scale: f64,
    pub opacity: f64,
    pub blend: String,
    pub timing_only: bool,
    pub effects: Vec<String>,
}

/// One shader-declaration property value at the sampled frame, as
/// reported. Data only — the shader is never executed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveShaderPropertyReport {
    pub layer: String,
    pub effect: String,
    pub property: String,
    pub value: f64,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveExport {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: f64,
    pub duration_ms: u64,
    pub scene_names: Vec<String>,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EnveResult {
    pub name: String,
    pub state: String,
    pub fps: u32,
    pub scenes: usize,
    pub total_duration_ms: u64,
    pub sample_scene: usize,
    pub sample_frame: u64,
    pub sample: Vec<EnveLayerStateReport>,
    pub shader_properties: Vec<EnveShaderPropertyReport>,
    pub review_rounds: u8,
    pub export: EnveExport,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn build_track(keys: &[EnveKeySpec]) -> Result<Option<KeyframeTrack>> {
    if keys.is_empty() {
        return Ok(None);
    }
    let mut built = Vec::with_capacity(keys.len());
    for k in keys {
        built.push(Keyframe::new(k.frame, k.value, Ease::parse(&k.ease)?));
    }
    Ok(Some(KeyframeTrack::new(built)?))
}

fn build_effect(spec: &EnveEffectSpec) -> Result<EffectPlan> {
    let mut properties = Vec::with_capacity(spec.properties.len());
    for p in &spec.properties {
        let track = build_track(&p.keys)?.ok_or_else(|| {
            DriverError::Input(format!(
                "effect property '{}' needs at least one key",
                p.name
            ))
        })?;
        properties.push(EffectProperty {
            name: p.name.clone(),
            track,
        });
    }
    match spec.kind.as_str() {
        "shader" | "shader_declaration" | "ShaderDeclaration" => {
            EffectPlan::shader_declaration(&spec.name, properties)
        }
        "vector" | "Vector" => EffectPlan::builtin(&spec.name, EffectKind::Vector, properties),
        "raster" | "Raster" => EffectPlan::builtin(&spec.name, EffectKind::Raster, properties),
        other => Err(DriverError::Input(format!(
            "unknown effect kind {other:?} (vector | raster | shader)"
        ))),
    }
}

fn build_layer(spec: &EnveLayerSpec) -> Result<Layer> {
    let mut layer = Layer::new(&spec.name, LayerKind::parse(&spec.kind)?)?;
    layer.blend = BlendMode::parse(&spec.blend)?;
    layer.media = spec.media.clone();
    if let Some(t) = build_track(&spec.x_keys)? {
        layer.transform.x = t;
    }
    if let Some(t) = build_track(&spec.y_keys)? {
        layer.transform.y = t;
    }
    if let Some(t) = build_track(&spec.rotation_keys)? {
        layer.transform.rotation_deg = t;
    }
    if let Some(t) = build_track(&spec.scale_keys)? {
        layer.transform.scale = t;
    }
    if let Some(t) = build_track(&spec.opacity_keys)? {
        layer.opacity = t;
    }
    for fx in &spec.effects {
        layer.effects.push(build_effect(fx)?);
    }
    for child in &spec.children {
        layer.children.push(build_layer(child)?);
    }
    Ok(layer)
}

fn collect_shader_properties(layer: &Layer, frame: u64, out: &mut Vec<EnveShaderPropertyReport>) {
    for fx in &layer.effects {
        if fx.kind == EffectKind::ShaderDeclaration {
            for (property, value) in fx.property_values_at(frame) {
                out.push(EnveShaderPropertyReport {
                    layer: layer.name.clone(),
                    effect: fx.name.clone(),
                    property,
                    value,
                });
            }
        }
    }
    for child in &layer.children {
        collect_shader_properties(child, frame, out);
    }
}

pub fn run_enve(mut req: EnveRequest) -> Result<EnveResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "enve", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    if req.name.trim().is_empty() {
        return Err(DriverError::Input(
            "project name must not be empty".to_string(),
        ));
    }
    let mut scenes = Vec::with_capacity(req.scenes.len());
    for spec in &req.scenes {
        let mut layers = Vec::with_capacity(spec.layers.len());
        for layer in &spec.layers {
            layers.push(build_layer(layer)?);
        }
        scenes.push(EnveScene::new(&spec.name, spec.duration_ms, layers)?);
    }
    let project = EnveProject::new(req.fps, scenes)?;

    // GLSL execution is refused before any workflow step: a shader
    // declaration is data, never code to run.
    if req.execute_shader {
        for scene in &project.scenes {
            for layer in &scene.layers {
                if let Some(fx) = layer.first_shader_declaration() {
                    return Err(fx.execute().unwrap_err());
                }
            }
        }
        return Err(DriverError::Unsupported(
            "GLSL execution is refused (Lane A never runs untrusted shaders); \
             no shader declaration was present to execute"
                .to_string(),
        ));
    }

    // Sample before the project moves into the workflow.
    let sample_states = project.frame_state(req.sample_scene, req.sample_frame)?;
    let sample: Vec<EnveLayerStateReport> = sample_states
        .iter()
        .map(|s| EnveLayerStateReport {
            name: s.name.clone(),
            kind: s.kind.as_str().to_string(),
            depth: s.depth,
            x: s.x,
            y: s.y,
            rotation_deg: s.rotation_deg,
            scale: s.scale,
            opacity: s.opacity,
            blend: s.blend.as_str().to_string(),
            timing_only: s.timing_only,
            effects: s.effect_names.clone(),
        })
        .collect();
    let mut shader_properties = Vec::new();
    for layer in &project.scenes[req.sample_scene].layers {
        collect_shader_properties(layer, req.sample_frame, &mut shader_properties);
    }
    let scene_count = project.scenes.len();
    let total_duration_ms = project.total_duration_ms();

    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "review_scores needs at least one score".to_string(),
        ));
    }
    let mut wf = Workflow::new();
    wf.add_scenes(project)?;
    wf.build_layers()?;
    wf.keyframe()?;
    let mut passed = false;
    for score in &req.review_scores {
        if wf.review(*score)? {
            passed = true;
            break;
        }
    }
    if !passed {
        return Err(DriverError::Input(format!(
            "review did not reach bar {REVIEW_BAR}/10 in {} round(s); revise and review again",
            wf.review_rounds
        )));
    }
    let preset = lookup_preset(&req.preset)?;
    let plan = wf.plan_export(preset)?;
    wf.deliver(req.measured_ms)?;
    debug_assert_eq!(wf.state(), State::Delivered);
    Ok(EnveResult {
        name: req.name,
        state: format!("{:?}", wf.state()),
        fps: req.fps,
        scenes: scene_count,
        total_duration_ms,
        sample_scene: req.sample_scene,
        sample_frame: req.sample_frame,
        sample,
        shader_properties,
        review_rounds: wf.review_rounds,
        export: EnveExport {
            preset: plan.preset.name.to_string(),
            width: plan.width,
            height: plan.height,
            loudness_lufs: plan.loudness_lufs,
            duration_ms: plan.total_duration_ms,
            scene_names: plan.scene_names,
            ffmpeg_command: plan.ffmpeg_command,
        },
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn key(frame: u64, value: f64, ease: &str) -> EnveKeySpec {
        EnveKeySpec {
            frame,
            value,
            ease: ease.to_string(),
        }
    }

    fn layer(name: &str, kind: &str) -> EnveLayerSpec {
        EnveLayerSpec {
            name: name.to_string(),
            kind: kind.to_string(),
            blend: "normal".to_string(),
            media: None,
            x_keys: vec![],
            y_keys: vec![],
            rotation_keys: vec![],
            scale_keys: vec![],
            opacity_keys: vec![],
            effects: vec![],
            children: vec![],
        }
    }

    /// The work dir's demo, as a CLI spec: hero x 0 → 75 (frame 12,
    /// EaseOut) → 100, opacity 0 → 1, a shader declaration whose
    /// `radius` is 5.0 at frame 12, review 6/10 then 9/10, export
    /// plan 2 scenes / 1500 ms, measured delivery.
    fn demo_request() -> EnveRequest {
        let mut hero = layer("hero", "vector");
        hero.x_keys = vec![key(0, 0.0, "ease_out"), key(24, 100.0, "hold")];
        hero.opacity_keys = vec![key(0, 0.0, "linear"), key(12, 1.0, "hold")];
        hero.effects = vec![EnveEffectSpec {
            name: "my-glow".to_string(),
            kind: "shader".to_string(),
            properties: vec![EnveEffectPropertySpec {
                name: "radius".to_string(),
                keys: vec![key(0, 2.0, "linear"), key(24, 8.0, "hold")],
            }],
        }];
        let mut group = layer("group", "group");
        group.children = vec![layer("caption", "text")];
        let mut voice = layer("voice", "audio");
        voice.media = Some("voice.wav".to_string());
        EnveRequest {
            name: "enve-demo".to_string(),
            fps: 24,
            scenes: vec![
                EnveSceneSpec {
                    name: "intro".to_string(),
                    duration_ms: 1000,
                    layers: vec![hero, group],
                },
                EnveSceneSpec {
                    name: "outro".to_string(),
                    duration_ms: 500,
                    layers: vec![voice],
                },
            ],
            sample_scene: 0,
            sample_frame: 12,
            execute_shader: false,
            review_scores: vec![6, 9],
            preset: "reels".to_string(),
            measured_ms: Some(1500),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn enve_demo_delivers() {
        let r = run_enve(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.scenes, 2);
        assert_eq!(r.total_duration_ms, 1500);
        assert_eq!(r.sample.len(), 3);
        assert_eq!(r.sample[0].name, "hero");
        assert_eq!(r.sample[0].x, 75.0);
        assert_eq!(r.sample[0].opacity, 1.0);
        assert_eq!(r.sample[0].effects, vec!["my-glow".to_string()]);
        assert_eq!(r.sample[2].name, "caption");
        assert_eq!(r.sample[2].depth, 1);
        assert_eq!(r.shader_properties.len(), 1);
        assert_eq!(r.shader_properties[0].property, "radius");
        assert_eq!(r.shader_properties[0].value, 5.0);
        assert_eq!(r.review_rounds, 2);
        assert_eq!(r.export.preset, "reels");
        assert_eq!((r.export.width, r.export.height), (1080, 1920));
        assert_eq!(r.export.duration_ms, 1500);
        assert!(r.export.ffmpeg_command.contains("concat=n=2"));
        assert!(r.export.ffmpeg_command.contains("loudnorm=I=-14"));
    }

    #[test]
    fn enve_glsl_execution_is_refused() {
        let mut req = demo_request();
        req.execute_shader = true;
        let err = run_enve(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert!(err.message().contains("GLSL execution is refused"));
    }

    #[test]
    fn enve_shader_source_in_spec_is_rejected() {
        // No field may hold GLSL source: a spec carrying one fails
        // to parse rather than being stored.
        let spec: std::result::Result<EnveEffectSpec, _> =
            serde_json::from_str(r#"{"name":"my-glow","kind":"shader","glsl":"void main() {}"}"#);
        assert!(spec.is_err());
    }

    #[test]
    fn enve_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![6];
        assert_eq!(run_enve(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn enve_review_third_failure_cancels() {
        let mut req = demo_request();
        req.review_scores = vec![5, 6, 7];
        assert_eq!(run_enve(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn enve_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_enve(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn enve_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "4k".to_string();
        assert_eq!(run_enve(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn enve_unknown_layer_kind_and_effect_are_input() {
        let mut req = demo_request();
        req.scenes[0].layers[0].kind = "hologram".to_string();
        assert_eq!(run_enve(req).unwrap_err().mcp_kind(), "input");

        let mut req = demo_request();
        req.scenes[0].layers[0].effects[0].kind = "raster".to_string();
        req.scenes[0].layers[0].effects[0].name = "teleport".to_string();
        assert_eq!(run_enve(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn enve_render_and_transcribe_stay_refused() {
        let wf = Workflow::new();
        assert_eq!(wf.render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(wf.transcribe().unwrap_err().mcp_kind(), "unsupported");
    }
}
