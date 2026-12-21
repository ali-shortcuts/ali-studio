//! A three.js r186 scene as data, in the shape the skills teach.
//!
//! Only the seekable subset is expressible: geometry, materials, lights,
//! cameras, keyframe tracks sampled at absolute time `t`, and procedural
//! motion as pure functions of `t`. Anything that needs a live user, a
//! wall clock, a React runtime, or the WebGPU/TSL stack is not a field here
//! at all — it is refused in [`super::seek`] and [`super::skills`].

use crate::driver_common::DriverError;
use crate::rust_form::{Result, ReviewGate};

/// A 3-component vector (position, rotation in radians, scale).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
    pub fn zero() -> Self {
        Self::new(0.0, 0.0, 0.0)
    }
}

/// Built-in geometries from the threejs-geometry skill. All are static,
/// seekable shapes; BufferGeometry contents are caller-supplied vertex data.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GeometryKind {
    Box,
    Sphere,
    Cylinder,
    Cone,
    Torus,
    TorusKnot,
    Plane,
    Circle,
    Ring,
    Capsule,
    Icosahedron,
    Dodecahedron,
    Octahedron,
    Tetrahedron,
    /// Caller-supplied BufferGeometry (positions only, no external file).
    Buffer,
}

/// Material types from the threejs-materials skill. Node materials (TSL) are
/// deliberately absent: they need WebGPU, which Lane A refuses.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MaterialKind {
    Basic,
    Standard,
    Physical,
    Phong,
    Lambert,
    Toon,
    Normal,
}

/// Light types from the threejs-lighting skill, with physical units.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Light {
    pub kind: LightKind,
    pub color_hex: u32,
    pub intensity: f64,
    pub position: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LightKind {
    Hemisphere,
    Directional,
    Point,
    Spot,
    Ambient,
    RectArea,
}

/// Camera from the threejs-fundamentals skill.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Camera {
    pub kind: CameraKind,
    pub position: Vec3,
    pub look_at: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CameraKind {
    Perspective { fov_deg: f64 },
    Orthographic { frustum: f64 },
}

/// How a keyframe track interpolates between samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Interpolation {
    Linear,
    Smoothstep,
    Discrete,
}

/// One animated scalar property, sampled at absolute time `t`.
///
/// This is the seekable form of the threejs-animation skill's
/// `AnimationClip`/`KeyframeTrack`: instead of `mixer.update(delta)` the
/// caller asks for `value_at(t_ms)` and the scene is rebuilt from it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct KeyframeTrack {
    pub property: String,
    pub times_ms: Vec<u64>,
    pub values: Vec<f64>,
    pub interpolation: Interpolation,
}

impl KeyframeTrack {
    pub fn validate(&self) -> Result<()> {
        if self.times_ms.len() < 2 || self.values.len() != self.times_ms.len() {
            return Err(DriverError::Input(
                "keyframe track needs >= 2 samples with matching values".to_string(),
            ));
        }
        if !self.times_ms.windows(2).all(|w| w[0] < w[1]) {
            return Err(DriverError::Input("keyframe times must be increasing".to_string()));
        }
        if self.property.is_empty() {
            return Err(DriverError::Input("keyframe property must not be empty".to_string()));
        }
        Ok(())
    }

    /// Sample the track at absolute time `t_ms`. Before the first keyframe
    /// the first value holds; after the last, the last value holds.
    pub fn value_at(&self, t_ms: u64) -> f64 {
        let n = self.times_ms.len();
        if t_ms <= self.times_ms[0] {
            return self.values[0];
        }
        if t_ms >= self.times_ms[n - 1] {
            return self.values[n - 1];
        }
        let i = self
            .times_ms
            .windows(2)
            .position(|w| t_ms >= w[0] && t_ms < w[1])
            .unwrap_or(0);
        let (t0, t1) = (self.times_ms[i], self.times_ms[i + 1]);
        let (v0, v1) = (self.values[i], self.values[i + 1]);
        let p = (t_ms - t0) as f64 / (t1 - t0) as f64;
        match self.interpolation {
            Interpolation::Linear => v0 + (v1 - v0) * p,
            Interpolation::Smoothstep => {
                let s = p * p * (3.0 - 2.0 * p);
                v0 + (v1 - v0) * s
            }
            Interpolation::Discrete => v0,
        }
    }
}

/// Procedural motion as a pure function of absolute time `t`.
///
/// These are the seekable replacements for the skills' wall-clock loops
/// (`cube.rotation.y += timer.getDelta()` becomes `RotateY { rate }` evaluated
/// at `t`). No randomness is allowed unless seeded — see [`super::seek`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ProceduralMotion {
    /// rotation.y = rate_rad_per_s * t
    RotateY { rate_rad_per_s: f64 },
    /// rotation.x = rate_rad_per_s * t
    RotateX { rate_rad_per_s: f64 },
    /// Circular orbit in the XZ plane: one revolution per `period_ms`.
    Orbit { radius: f64, period_ms: u64, height: f64 },
    /// position.y = amplitude * sin(2*pi*t / period_ms)
    Bob { amplitude: f64, period_ms: u64 },
    /// position.x = amplitude * sin(2*pi*t / period_ms + phase)
    Sway { amplitude: f64, period_ms: u64, phase_rad: f64 },
}

impl ProceduralMotion {
    /// Evaluate the motion at absolute time `t_ms`, returning the
    /// (rotation, position) delta it contributes.
    pub fn value_at(&self, t_ms: u64) -> (Vec3, Vec3) {
        let t = t_ms as f64 / 1000.0;
        match *self {
            ProceduralMotion::RotateY { rate_rad_per_s } => {
                (Vec3::new(0.0, rate_rad_per_s * t, 0.0), Vec3::zero())
            }
            ProceduralMotion::RotateX { rate_rad_per_s } => {
                (Vec3::new(rate_rad_per_s * t, 0.0, 0.0), Vec3::zero())
            }
            ProceduralMotion::Orbit { radius, period_ms, height } => {
                let a = (t_ms as f64 / period_ms as f64) * std::f64::consts::TAU;
                (
                    Vec3::zero(),
                    Vec3::new(a.cos() * radius, height, a.sin() * radius),
                )
            }
            ProceduralMotion::Bob { amplitude, period_ms } => {
                let y = amplitude
                    * ((t_ms as f64 / period_ms as f64) * std::f64::consts::TAU).sin();
                (Vec3::zero(), Vec3::new(0.0, y, 0.0))
            }
            ProceduralMotion::Sway { amplitude, period_ms, phase_rad } => {
                let x = amplitude
                    * ((t_ms as f64 / period_ms as f64) * std::f64::consts::TAU
                        + phase_rad)
                        .sin();
                (Vec3::zero(), Vec3::new(x, 0.0, 0.0))
            }
        }
    }
}

/// One mesh in the scene.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mesh {
    pub name: String,
    pub geometry: GeometryKind,
    pub material: MaterialKind,
    pub color_hex: u32,
    pub position: Vec3,
    pub rotation: Vec3,
    pub scale: Vec3,
    pub motions: Vec<ProceduralMotion>,
    pub tracks: Vec<KeyframeTrack>,
}

/// A vendored local asset (texture, glTF model, HDR environment). The file
/// must already exist next to the scene; remote URLs are refused at
/// validation time — Lane A renders with no network.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalAsset {
    /// Bare file name only, e.g. `model.glb`. No `/`, no `..`, no URL.
    pub file_name: String,
    pub kind: AssetKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AssetKind {
    Texture,
    GltfModel,
    HdrEnvironment,
    Font,
}

/// A complete three.js r186 scene, expressed as data.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreeScene {
    pub name: String,
    pub duration_ms: u64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub camera: Camera,
    pub lights: Vec<Light>,
    pub meshes: Vec<Mesh>,
    pub assets: Vec<LocalAsset>,
    /// `three@0.186.1`, vendored locally. The only version this module knows.
    pub three_version: &'static str,
}

impl ThreeScene {
    pub fn new(name: impl Into<String>, duration_ms: u64, fps: u32) -> Self {
        Self {
            name: name.into(),
            duration_ms,
            fps,
            width: 640,
            height: 360,
            camera: Camera {
                kind: CameraKind::Perspective { fov_deg: 50.0 },
                position: Vec3::new(0.0, 2.0, 8.0),
                look_at: Vec3::zero(),
            },
            lights: Vec::new(),
            meshes: Vec::new(),
            assets: Vec::new(),
            three_version: "0.186.1",
        }
    }

    /// Number of frames a Lane A render captures.
    pub fn frame_count(&self) -> u64 {
        self.duration_ms * self.fps as u64 / 1000
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() {
            return Err(DriverError::Input("scene name must not be empty".to_string()));
        }
        if self.duration_ms == 0 {
            return Err(DriverError::Input("scene duration must be > 0".to_string()));
        }
        if ![24, 25, 30, 60].contains(&self.fps) {
            return Err(DriverError::Input("fps must be 24, 25, 30, or 60".to_string()));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input("scene size must be > 0".to_string()));
        }
        if self.meshes.is_empty() {
            return Err(DriverError::Input("scene needs at least one mesh".to_string()));
        }
        for asset in &self.assets {
            validate_asset_name(&asset.file_name)?;
        }
        for mesh in &self.meshes {
            if mesh.name.is_empty() {
                return Err(DriverError::Input("mesh name must not be empty".to_string()));
            }
            for track in &mesh.tracks {
                track.validate()?;
            }
            for motion in &mesh.motions {
                if let ProceduralMotion::Orbit { period_ms, .. }
                | ProceduralMotion::Bob { period_ms, .. }
                | ProceduralMotion::Sway { period_ms, .. } = motion
                {
                    if *period_ms == 0 {
                        return Err(DriverError::Input(
                            "motion period must be > 0".to_string(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Lane A asset rule: bare file name only. A remote URL, an absolute path,
/// or a `..` escape means the render would need the network or files outside
/// the vendored scene directory, so it is refused.
pub fn validate_asset_name(file_name: &str) -> Result<()> {
    if file_name.is_empty() {
        return Err(DriverError::Input("asset file name must not be empty".to_string()));
    }
    if file_name.contains("://")
        || file_name.starts_with('/')
        || file_name.contains("..")
        || file_name.contains('/')
        || file_name.contains('\\')
    {
        return Err(DriverError::Input(format!(
            "asset '{file_name}' must be a bare vendored file name (no URL, path, or ..)"
        )));
    }
    Ok(())
}

/// The review gate for a three.js job, from the skills' own "review bar"
/// pattern used across Ali Studio Rust forms.
pub fn default_review_gate() -> ReviewGate {
    ReviewGate::new(8, 3).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> KeyframeTrack {
        KeyframeTrack {
            property: "rotation.y".to_string(),
            times_ms: vec![0, 1000, 2000],
            values: vec![0.0, 1.0, 0.0],
            interpolation: Interpolation::Linear,
        }
    }

    #[test]
    fn linear_track_samples_midpoints() {
        let t = track();
        assert_eq!(t.value_at(0), 0.0);
        assert_eq!(t.value_at(500), 0.5);
        assert_eq!(t.value_at(1000), 1.0);
        assert_eq!(t.value_at(1500), 0.5);
        assert_eq!(t.value_at(2000), 0.0);
        assert_eq!(t.value_at(5000), 0.0); // holds last value
    }

    #[test]
    fn smoothstep_eases() {
        let mut t = track();
        t.interpolation = Interpolation::Smoothstep;
        assert!((t.value_at(250) - 0.15625).abs() < 1e-9);
        assert_eq!(t.value_at(500), 0.5);
    }

    #[test]
    fn discrete_holds_previous() {
        let mut t = track();
        t.interpolation = Interpolation::Discrete;
        assert_eq!(t.value_at(999), 0.0);
        assert_eq!(t.value_at(1000), 1.0);
    }

    #[test]
    fn track_validation_rejects_bad_shapes() {
        let mut t = track();
        t.times_ms = vec![1000, 0];
        t.values = vec![0.0, 1.0];
        assert_eq!(t.validate().unwrap_err().mcp_kind(), "input");
        let mut t2 = track();
        t2.values = vec![0.0];
        assert_eq!(t2.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn orbit_is_a_pure_function_of_time() {
        let m = ProceduralMotion::Orbit { radius: 2.5, period_ms: 4000, height: 0.3 };
        let (_, p0) = m.value_at(0);
        let (_, p1) = m.value_at(1000);
        let (_, p4) = m.value_at(4000);
        assert!((p0.x - 2.5).abs() < 1e-9 && p0.z.abs() < 1e-9);
        assert!((p1.x).abs() < 1e-9 && (p1.z - 2.5).abs() < 1e-9);
        assert!((p4.x - p0.x).abs() < 1e-9 && (p4.z - p0.z).abs() < 1e-9);
    }

    #[test]
    fn rotate_y_scales_with_time() {
        let m = ProceduralMotion::RotateY { rate_rad_per_s: 1.0 };
        let (r, _) = m.value_at(2000);
        assert!((r.y - 2.0).abs() < 1e-9);
    }

    #[test]
    fn asset_names_refuse_urls_and_escapes() {
        assert!(validate_asset_name("model.glb").is_ok());
        assert!(validate_asset_name("https://cdn.example/x.glb").is_err());
        assert!(validate_asset_name("../secret.glb").is_err());
        assert!(validate_asset_name("/abs/path.glb").is_err());
        assert!(validate_asset_name("sub/dir.glb").is_err());
    }

    #[test]
    fn scene_frame_count_and_validation() {
        let mut s = ThreeScene::new("demo", 2000, 30);
        assert_eq!(s.frame_count(), 60);
        assert!(s.validate().is_err()); // no mesh yet
        s.meshes.push(Mesh {
            name: "cube".to_string(),
            geometry: GeometryKind::Box,
            material: MaterialKind::Standard,
            color_hex: 0x4488ff,
            position: Vec3::zero(),
            rotation: Vec3::zero(),
            scale: Vec3::new(1.0, 1.0, 1.0),
            motions: vec![ProceduralMotion::RotateY { rate_rad_per_s: 1.0 }],
            tracks: vec![],
        });
        assert!(s.validate().is_ok());
        s.fps = 29;
        assert!(s.validate().is_err());
    }
}
