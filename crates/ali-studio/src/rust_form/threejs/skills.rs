//! The 13 skills as data, with their Lane A fit.
//!
//! Skill names, descriptions, and coverage are summarised from the repo's
//! README table and each skill's front matter (high-level summaries only;
//! no skill text is copied here). The fit rating is this module's judgement
//! about rendering the skill's subject on Lane A:
//!
//! * [`LaneFit::Full`] — the whole subject is seekable as written.
//! * [`LaneFit::Partial`] — part of it renders; the rest is refused with a
//!   reason (usually: needs a live user, the network, or WebGPU).
//! * [`LaneFit::Refused`] — the subject cannot be a Lane A render at all.

/// How a skill's subject fits Lane A.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneFit {
    Full,
    Partial,
    Refused,
}

/// One skill from the pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: &'static str,
    pub covers: &'static str,
    pub fit: LaneFit,
    /// Why the fit is what it is (empty for Full).
    pub fit_reason: &'static str,
}

/// All 13 skills, in the order the README lists them.
pub const SKILLS: &[Skill] = &[
    Skill {
        name: "threejs-fundamentals",
        covers: "Scene, cameras, renderer setup, animation loop, object hierarchy, transforms",
        fit: LaneFit::Partial,
        fit_reason: "scene/camera/renderer setup renders; the animation loop is wall-clock and must become seek(t)",
    },
    Skill {
        name: "threejs-geometry",
        covers: "Built-in shapes, BufferGeometry, merging, instancing, BatchedMesh, points, lines",
        fit: LaneFit::Full,
        fit_reason: "",
    },
    Skill {
        name: "threejs-materials",
        covers: "Material types, PBR, blending, stencil, recompiles, node materials",
        fit: LaneFit::Partial,
        fit_reason: "classic materials render; TSL node materials need WebGPU and are refused",
    },
    Skill {
        name: "threejs-lighting",
        covers: "Light types and physical units, shadows, HDR environments, light probes",
        fit: LaneFit::Partial,
        fit_reason: "lights and shadows render; HDR environment files must be vendored locally",
    },
    Skill {
        name: "threejs-textures",
        covers: "Loading, color spaces, UV channels, texture types, render targets, memory",
        fit: LaneFit::Partial,
        fit_reason: "local textures render; remote texture URLs are refused",
    },
    Skill {
        name: "threejs-animation",
        covers: "Keyframes, the animation mixer, skeletal and morph animation, blending",
        fit: LaneFit::Partial,
        fit_reason: "mixer.setTime(t) seeks; mixer.update(delta) playback is refused",
    },
    Skill {
        name: "threejs-loaders",
        covers: "glTF with Draco, meshopt and KTX2, other formats, HDR, progress, disposal",
        fit: LaneFit::Partial,
        fit_reason: "local glTF/Draco/meshopt/KTX2 loads render; remote model URLs are refused",
    },
    Skill {
        name: "threejs-shaders",
        covers: "ShaderMaterial and RawShaderMaterial, shader chunks, TSL and node materials",
        fit: LaneFit::Partial,
        fit_reason: "ShaderMaterial with uniform time = t renders; TSL/WebGPU shaders are refused",
    },
    Skill {
        name: "threejs-postprocessing",
        covers: "EffectComposer, built-in renderer effects, the WebGPU RenderPipeline",
        fit: LaneFit::Partial,
        fit_reason: "EffectComposer renders per frame; the WebGPU RenderPipeline is refused",
    },
    Skill {
        name: "threejs-interaction",
        covers: "Raycasting, camera controls, transform gizmos, drag and box selection",
        fit: LaneFit::Refused,
        fit_reason: "raycasting, controls, and gizmos need a live user; a render has no pointer",
    },
    Skill {
        name: "threejs-performance",
        covers: "Measuring frame cost, draw calls, GPU memory, fill rate, compile stalls",
        fit: LaneFit::Full,
        fit_reason: "",
    },
    Skill {
        name: "threejs-react-three-fiber",
        covers: "React Three Fiber 9 and a verified set of drei helpers, on WebGL or WebGPU",
        fit: LaneFit::Refused,
        fit_reason: "React Three Fiber needs a React runtime; Lane A renders a plain three.js scene",
    },
    Skill {
        name: "threejs-asset-pipeline",
        covers: "gltf-transform: Draco, meshopt, KTX2, WebP, and the matching loader setup",
        fit: LaneFit::Partial,
        fit_reason: "local gltf-transform CLI work is fine; CDN-served assets are refused",
    },
];

/// Look a skill up by name (`threejs-geometry`, with or without the prefix).
pub fn route_skill(name: &str) -> Option<&'static Skill> {
    let short = name.strip_prefix("threejs-").unwrap_or(name);
    SKILLS.iter().find(|s| {
        s.name == name || s.name.strip_prefix("threejs-").unwrap_or("") == short
    })
}

/// Skills whose subject renders fully on Lane A.
pub fn full_fit_skills() -> Vec<&'static Skill> {
    SKILLS.iter().filter(|s| s.fit == LaneFit::Full).collect()
}

/// Skills whose subject cannot render on Lane A at all.
pub fn refused_skills() -> Vec<&'static Skill> {
    SKILLS.iter().filter(|s| s.fit == LaneFit::Refused).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thirteen_skills() {
        assert_eq!(SKILLS.len(), 13);
        let names: Vec<_> = SKILLS.iter().map(|s| s.name).collect();
        assert!(names.contains(&"threejs-fundamentals"));
        assert!(names.contains(&"threejs-react-three-fiber"));
        assert!(names.contains(&"threejs-asset-pipeline"));
    }

    #[test]
    fn fit_counts() {
        assert_eq!(full_fit_skills().len(), 2); // geometry, performance
        assert_eq!(refused_skills().len(), 2); // interaction, react-three-fiber
        assert_eq!(
            SKILLS.iter().filter(|s| s.fit == LaneFit::Partial).count(),
            9
        );
    }

    #[test]
    fn routing_by_full_or_short_name() {
        assert_eq!(route_skill("threejs-geometry").unwrap().fit, LaneFit::Full);
        assert_eq!(route_skill("geometry").unwrap().fit, LaneFit::Full);
        assert_eq!(
            route_skill("threejs-interaction").unwrap().fit,
            LaneFit::Refused
        );
        assert!(route_skill("threejs-nope").is_none());
    }

    #[test]
    fn refused_skills_carry_reasons() {
        for s in refused_skills() {
            assert!(!s.fit_reason.is_empty(), "{}", s.name);
        }
        for s in full_fit_skills() {
            assert!(s.fit_reason.is_empty(), "{}", s.name);
        }
    }
}
