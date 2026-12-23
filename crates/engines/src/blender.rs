//! Blender job planning: native Rust generation + static validation
//! of the Python script, and a headless command plan
//! (`blender -b --factory-startup -P script.py`).
//!
//! Honest label: script generation/validation is native Rust;
//! rendering is Blender's (Eevee/Cycles). When no blender binary is
//! detected the plan is [`Execution::EngineAbsentUnproven`] — the
//! script is still produced and validated, but execution refuses
//! and nothing claims a render happened.
//!
//! Injection safety: user values (title text, colours, paths) are
//! embedded as one JSON document decoded by `json.loads` in the
//! script. User text is never interpolated into Python source, so a
//! title containing quotes, newlines or `import os` stays inert
//! string data.

use crate::detect::EngineInfo;
use crate::runner::CommandSpec;
use crate::{safe_path_arg, AuxFile, EResult, EngineError, Execution, JobPlan};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderEngine {
    /// Fast rasterizer (BLENDER_EEVEE_NEXT on Blender >= 4.2,
    /// BLENDER_EEVEE before; the script tries both).
    Eevee,
    /// Path tracer; slower, needs samples setting.
    Cycles,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlenderScene {
    /// A 3D extruded text title with camera + light — the classic
    /// intro/outro card.
    TextTitle3D {
        text: String,
        /// Hex colour, e.g. "ffffff".
        color_hex: String,
        extrude_depth: f64,
        bevel_depth: f64,
    },
    /// Simple built-in scene: ground plane, cube, sphere, camera,
    /// sun light. A starting point / smoke-test scene.
    SimpleScene {
        cube_color_hex: String,
        sphere_color_hex: String,
    },
    /// Render an existing user .blend file (no script generation;
    /// Blender opens the file directly).
    BlendFile { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlenderJob {
    pub scene: BlenderScene,
    pub output_dir: PathBuf,
    /// Output file prefix; Blender appends frame numbers for
    /// animation, or the exact name for a still (see script).
    pub output_prefix: String,
    pub width: u32,
    pub height: u32,
    pub frame_start: u32,
    pub frame_end: u32,
    pub fps: u32,
    pub engine: RenderEngine,
    /// Cycles samples (ignored for Eevee).
    pub cycles_samples: u32,
    pub transparent_background: bool,
}

impl Default for BlenderJob {
    fn default() -> Self {
        BlenderJob {
            scene: BlenderScene::TextTitle3D {
                text: "Title".into(),
                color_hex: "ffffff".into(),
                extrude_depth: 0.08,
                bevel_depth: 0.01,
            },
            output_dir: PathBuf::from("blender-out"),
            output_prefix: "frame_".into(),
            width: 1280,
            height: 720,
            frame_start: 1,
            frame_end: 1,
            fps: 30,
            engine: RenderEngine::Eevee,
            cycles_samples: 64,
            transparent_background: false,
        }
    }
}

fn check_hex(name: &str, hex: &str) -> EResult<()> {
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(EngineError::input(format!("{name} must be a 6-digit hex colour, got {hex:?}")));
    }
    Ok(())
}

impl BlenderJob {
    pub fn validate(&self) -> EResult<()> {
        if self.width == 0 || self.height == 0 || self.width > 7680 || self.height > 4320 {
            return Err(EngineError::input(format!("invalid resolution {}x{}", self.width, self.height)));
        }
        if self.frame_start == 0 || self.frame_end < self.frame_start {
            return Err(EngineError::input("frame range must satisfy 1 <= start <= end"));
        }
        if self.frame_end - self.frame_start > 100_000 {
            return Err(EngineError::input("frame range too large (max 100001 frames per job)"));
        }
        if self.fps == 0 || self.fps > 240 {
            return Err(EngineError::input("fps must be in 1..=240"));
        }
        if self.cycles_samples == 0 || self.cycles_samples > 100_000 {
            return Err(EngineError::input("cycles samples must be in 1..=100000"));
        }
        if self.output_prefix.trim().is_empty()
            || self.output_prefix.contains(['/', '\\', '\0'])
        {
            return Err(EngineError::input("output prefix must be a plain file-name prefix"));
        }
        match &self.scene {
            BlenderScene::TextTitle3D { text, color_hex, extrude_depth, bevel_depth } => {
                if text.trim().is_empty() || text.chars().count() > 500 {
                    return Err(EngineError::input("title text must be 1..=500 characters"));
                }
                check_hex("color_hex", color_hex)?;
                if !(0.0..=2.0).contains(extrude_depth) || !(0.0..=0.5).contains(bevel_depth) {
                    return Err(EngineError::input("extrude/bevel depth out of range"));
                }
            }
            BlenderScene::SimpleScene { cube_color_hex, sphere_color_hex } => {
                check_hex("cube_color_hex", cube_color_hex)?;
                check_hex("sphere_color_hex", sphere_color_hex)?;
            }
            BlenderScene::BlendFile { path } => {
                if !path.is_file() {
                    return Err(EngineError::input(format!(".blend file not found: {}", path.display())));
                }
                if path.extension().map(|e| e != "blend").unwrap_or(true) {
                    return Err(EngineError::input("blend file must end in .blend"));
                }
            }
        }
        Ok(())
    }
    pub fn is_animation(&self) -> bool {
        self.frame_end > self.frame_start
    }
}

/// The JSON config embedded into the generated script.
fn job_config_json(job: &BlenderJob) -> serde_json::Value {
    let scene = match &job.scene {
        BlenderScene::TextTitle3D { text, color_hex, extrude_depth, bevel_depth } => {
            serde_json::json!({
                "kind": "text_title_3d",
                "text": text,
                "color_hex": color_hex,
                "extrude_depth": extrude_depth,
                "bevel_depth": bevel_depth,
            })
        }
        BlenderScene::SimpleScene { cube_color_hex, sphere_color_hex } => {
            serde_json::json!({
                "kind": "simple_scene",
                "cube_color_hex": cube_color_hex,
                "sphere_color_hex": sphere_color_hex,
            })
        }
        BlenderScene::BlendFile { .. } => serde_json::json!({"kind": "blend_file"}),
    };
    serde_json::json!({
        "scene": scene,
        "output_dir": job.output_dir.to_string_lossy(),
        "output_prefix": job.output_prefix,
        "width": job.width,
        "height": job.height,
        "frame_start": job.frame_start,
        "frame_end": job.frame_end,
        "fps": job.fps,
        "engine": match job.engine { RenderEngine::Eevee => "eevee", RenderEngine::Cycles => "cycles" },
        "cycles_samples": job.cycles_samples,
        "transparent_background": job.transparent_background,
    })
}

/// Generate the Blender Python script for a scene job. Deterministic:
/// same job in, same script out. Returns `None` for BlendFile jobs
/// (no script needed; Blender renders the file directly).
pub fn generate_script(job: &BlenderJob) -> EResult<Option<String>> {
    job.validate()?;
    if matches!(job.scene, BlenderScene::BlendFile { .. }) {
        return Ok(None);
    }
    let config = serde_json::to_string(&job_config_json(job))
        .map_err(|e| EngineError::new("io", e.to_string()))?;
    // Embed the config as a JSON string literal. serde_json's string
    // escaping is valid Python string escaping for our alphabet
    // (quotes, backslashes, control chars as \uXXXX).
    let config_literal = serde_json::to_string(&config)
        .map_err(|e| EngineError::new("io", e.to_string()))?;
    let script = format!(
        r##"# Generated by unified-engines (native Rust) for headless Blender.
# Rendering is done by Blender itself; this script only builds the
# scene and starts the render. User values arrive via CONFIG (JSON),
# never as interpolated Python code.
import json
import math

import bpy

CONFIG = json.loads({config_literal})


def hex_to_rgba(value):
    value = value.lstrip("#")
    r = int(value[0:2], 16) / 255.0
    g = int(value[2:4], 16) / 255.0
    b = int(value[4:6], 16) / 255.0
    return (r, g, b, 1.0)


def make_material(name, color_hex):
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = hex_to_rgba(color_hex)
    return mat


def clear_scene():
    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete(use_global=False)
    for block in (bpy.data.meshes, bpy.data.curves, bpy.data.cameras, bpy.data.lights):
        for item in list(block):
            if item.users == 0:
                block.remove(item)


def add_camera_and_light():
    bpy.ops.object.camera_add(location=(0.0, -9.0, 1.2), rotation=(math.radians(84), 0.0, 0.0))
    bpy.context.scene.camera = bpy.context.active_object
    bpy.ops.object.light_add(type="SUN", location=(4.0, -4.0, 8.0))
    bpy.context.active_object.data.energy = 3.0
    bpy.ops.object.light_add(type="POINT", location=(-4.0, -5.0, 4.0))
    bpy.context.active_object.data.energy = 400.0


def build_text_title(cfg):
    bpy.ops.object.text_add(location=(0.0, 0.0, 0.0), rotation=(math.radians(90), 0.0, 0.0))
    obj = bpy.context.active_object
    obj.data.body = cfg["text"]
    obj.data.align_x = "CENTER"
    obj.data.align_y = "CENTER"
    obj.data.extrude = float(cfg["extrude_depth"])
    obj.data.bevel_depth = float(cfg["bevel_depth"])
    obj.data.materials.append(make_material("title-material", cfg["color_hex"]))


def build_simple_scene(cfg):
    bpy.ops.mesh.primitive_plane_add(size=20.0, location=(0.0, 0.0, 0.0))
    bpy.ops.mesh.primitive_cube_add(size=2.0, location=(-1.4, 0.0, 1.0))
    bpy.context.active_object.data.materials.append(
        make_material("cube-material", cfg["cube_color_hex"]))
    bpy.ops.mesh.primitive_uv_sphere_add(radius=1.0, location=(1.5, 0.0, 1.0))
    bpy.context.active_object.data.materials.append(
        make_material("sphere-material", cfg["sphere_color_hex"]))


def main():
    cfg = CONFIG
    clear_scene()
    scene_cfg = cfg["scene"]
    if scene_cfg["kind"] == "text_title_3d":
        build_text_title(scene_cfg)
    elif scene_cfg["kind"] == "simple_scene":
        build_simple_scene(scene_cfg)
    else:
        raise ValueError("unknown scene kind: " + str(scene_cfg["kind"]))
    add_camera_and_light()

    scene = bpy.context.scene
    if cfg["engine"] == "cycles":
        scene.render.engine = "CYCLES"
        scene.cycles.samples = int(cfg["cycles_samples"])
    else:
        # Blender >= 4.2 renamed Eevee; support both spellings.
        try:
            scene.render.engine = "BLENDER_EEVEE_NEXT"
        except TypeError:
            scene.render.engine = "BLENDER_EEVEE"
    scene.render.resolution_x = int(cfg["width"])
    scene.render.resolution_y = int(cfg["height"])
    scene.render.resolution_percentage = 100
    scene.render.fps = int(cfg["fps"])
    scene.frame_start = int(cfg["frame_start"])
    scene.frame_end = int(cfg["frame_end"])
    scene.render.film_transparent = bool(cfg["transparent_background"])
    scene.render.image_settings.file_format = "PNG"
    scene.render.filepath = cfg["output_dir"].rstrip("/") + "/" + cfg["output_prefix"]
    scene.world.use_nodes = True
    background = scene.world.node_tree.nodes["Background"]
    background.inputs[0].default_value = (0.02, 0.02, 0.03, 1.0)
    background.inputs[1].default_value = 1.0

    if int(cfg["frame_end"]) > int(cfg["frame_start"]):
        bpy.ops.render.render(animation=True)
    else:
        bpy.ops.render.render(write_still=True)


main()
"##
    );
    validate_script(&script)?;
    Ok(Some(script))
}

/// Static validation of a generated (or supplied) Blender script.
/// This is a safety net, not a Python parser: required markers must
/// be present and dangerous constructs must be absent. Our own
/// generator only emits the fixed template above plus JSON data.
pub fn validate_script(script: &str) -> EResult<()> {
    for required in ["import bpy", "CONFIG = json.loads(", "bpy.ops.render.render("] {
        if !script.contains(required) {
            return Err(EngineError::input(format!(
                "blender script is missing required marker: {required}"
            )));
        }
    }
    const BANNED: &[&str] = &[
        "os.system", "subprocess", "socket", "urllib", "requests",
        "eval(", "exec(", "__import__", "open(", "shutil", "pathlib",
        "bpy.ops.wm.open_mainfile", "bpy.ops.script",
    ];
    // The CONFIG line is JSON data: user text inside it (even the
    // literal words "os.system") is inert and must not trip the scan.
    let code_only: String = script
        .lines()
        .filter(|l| !l.starts_with("CONFIG = json.loads("))
        .collect::<Vec<_>>()
        .join("\n");
    for banned in BANNED {
        if code_only.contains(banned) {
            return Err(EngineError::input(format!(
                "blender script contains banned construct: {banned}"
            )));
        }
    }
    // Rough bracket balance outside strings is overkill; count all —
    // the template is balanced and JSON data cannot unbalance it
    // because brackets inside the JSON string literal are data the
    // generator produced from validated fields... except title text.
    // So only check the template region before CONFIG.
    let template_head = script.split("CONFIG = json.loads(").next().unwrap_or("");
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
        if template_head.matches(open).count() != template_head.matches(close).count() {
            return Err(EngineError::input("blender script template has unbalanced brackets"));
        }
    }
    Ok(())
}

/// Build the headless render plan. `script_path` is where the
/// generated script will be written (aux file) for scene jobs.
pub fn render_plan(blender: &EngineInfo, job: &BlenderJob, script_path: &Path) -> EResult<JobPlan> {
    job.validate()?;
    let program = blender.path.clone().unwrap_or_else(|| PathBuf::from("blender"));
    let execution = if blender.present {
        Execution::EngineDriven { engine: "blender".into() }
    } else {
        Execution::EngineAbsentUnproven { engine: "blender".into() }
    };
    let output_dir_arg = safe_path_arg(&job.output_dir)?;
    let mut args: Vec<String> = vec!["-b".into()];
    let mut aux_files = Vec::new();
    let mut notes = Vec::new();
    match &job.scene {
        BlenderScene::BlendFile { path } => {
            // User file: do not force factory startup; render its scene.
            args.push(safe_path_arg(path)?);
            args.extend([
                "-o".into(),
                format!("{}/{}", output_dir_arg.trim_end_matches('/'), job.output_prefix),
                "-F".into(), "PNG".into(),
                "-x".into(), "1".into(),
            ]);
            if job.is_animation() {
                args.extend([
                    "-s".into(), job.frame_start.to_string(),
                    "-e".into(), job.frame_end.to_string(),
                    "-a".into(),
                ]);
            } else {
                args.extend(["-f".into(), job.frame_start.to_string()]);
            }
            notes.push("renders the .blend file's own scene/settings except output path/format/frames".to_string());
        }
        _ => {
            let script = generate_script(job)?.expect("scene jobs generate a script");
            args.extend([
                "--factory-startup".into(),
                "-P".into(),
                safe_path_arg(script_path)?,
            ]);
            aux_files.push(AuxFile { path: script_path.to_path_buf(), content: script });
            notes.push("scene is built by the generated Python script (aux file, inspectable); rendering is Blender's".to_string());
        }
    }
    // Expected first output file (Blender appends ####.png for
    // animation; a still writes <prefix><frame>.png via filepath).
    let first_frame = job.output_dir.join(format!("{}{:04}.png", job.output_prefix, job.frame_start));
    if !blender.present {
        notes.push(
            "UNPROVEN on this machine: blender is not installed, so no render has run; the script above is generated and statically validated only"
                .to_string(),
        );
    }
    let spec = CommandSpec::new(program, args)
        // Renders can legitimately take a long time; still bounded.
        .with_timeout(Duration::from_secs(3600));
    Ok(JobPlan {
        kind: "blender.render".into(),
        execution,
        description: format!(
            "Blender headless render {}x{} frames {}..={} ({:?})",
            job.width, job.height, job.frame_start, job.frame_end, job.engine
        ),
        steps: vec![spec],
        aux_files,
        outputs: vec![first_frame],
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::EngineInfo;

    fn absent_blender() -> EngineInfo {
        EngineInfo {
            name: "blender".into(),
            present: false,
            path: None,
            source: None,
            version_line: None,
            version: None,
            build_licence: None,
            configuration: None,
            capabilities: vec![],
            notes: vec![],
        }
    }

    #[test]
    fn script_generation_is_deterministic_and_valid() {
        let job = BlenderJob::default();
        let a = generate_script(&job).unwrap().unwrap();
        let b = generate_script(&job).unwrap().unwrap();
        assert_eq!(a, b);
        assert!(a.contains("import bpy"));
        assert!(a.contains("BLENDER_EEVEE_NEXT"));
        validate_script(&a).unwrap();
    }

    #[test]
    fn hostile_title_text_stays_inert_json_data() {
        let mut job = BlenderJob::default();
        job.scene = BlenderScene::TextTitle3D {
            text: "x\"; import os; os.system('id') #\nsecond line".into(),
            color_hex: "ff0000".into(),
            extrude_depth: 0.1,
            bevel_depth: 0.0,
        };
        let script = generate_script(&job).unwrap().unwrap();
        // The payload exists only inside the JSON string literal on
        // the CONFIG line; no other line contains it as code.
        for line in script.lines() {
            if line.contains("os.system") {
                assert!(line.starts_with("CONFIG = json.loads("), "payload escaped JSON: {line}");
            }
        }
        // And the config round-trips back to the exact title.
        let literal = script
            .lines()
            .find(|l| l.starts_with("CONFIG = json.loads("))
            .unwrap()
            .trim_start_matches("CONFIG = json.loads(")
            .trim_end_matches(')');
        let config_json: String = serde_json::from_str(literal).unwrap();
        let config: serde_json::Value = serde_json::from_str(&config_json).unwrap();
        assert_eq!(
            config["scene"]["text"].as_str().unwrap(),
            "x\"; import os; os.system('id') #\nsecond line"
        );
    }

    #[test]
    fn validation_rejects_bad_jobs() {
        let mut job = BlenderJob::default();
        job.width = 0;
        assert!(job.validate().is_err());
        let mut job = BlenderJob::default();
        job.frame_end = 0;
        assert!(job.validate().is_err());
        let mut job = BlenderJob::default();
        job.scene = BlenderScene::TextTitle3D {
            text: "ok".into(), color_hex: "nothex".into(),
            extrude_depth: 0.1, bevel_depth: 0.0,
        };
        assert!(job.validate().is_err());
        let mut job = BlenderJob::default();
        job.output_prefix = "../escape".into();
        assert!(job.validate().is_err());
    }

    #[test]
    fn absent_blender_plan_is_unproven_and_refuses() {
        let job = BlenderJob::default();
        let plan = render_plan(&absent_blender(), &job, Path::new("work/title.py")).unwrap();
        assert!(matches!(plan.execution, Execution::EngineAbsentUnproven { .. }));
        assert_eq!(plan.aux_files.len(), 1);
        assert!(plan.notes.iter().any(|n| n.contains("UNPROVEN")));
        assert_eq!(plan.execute(None).unwrap_err().kind, "missing_tool");
        // The command shape is still exactly what would run.
        assert_eq!(plan.steps[0].args[0], "-b");
        assert!(plan.steps[0].args.contains(&"--factory-startup".to_string()));
    }

    #[test]
    fn script_validator_rejects_dangerous_scripts() {
        let good = generate_script(&BlenderJob::default()).unwrap().unwrap();
        assert!(validate_script(&format!("{good}\nimport subprocess\n")).is_err());
        assert!(validate_script("import bpy\n").is_err()); // missing markers
    }
}
