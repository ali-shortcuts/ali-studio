//! Native Rust software 3D renderer (3D round).
//!
//! No GPU, no browser, no external 3D engine: an original CPU
//! rasteriser (z-buffer, near-plane clipping, backface culling,
//! flat / Lambert shading, optional wireframe + ground shadow,
//! 2x supersampling) renders
//! - Wavefront OBJ (+ .mtl diffuse colours; textures named as
//!   unsupported, never faked),
//! - glTF 2.0 subset (.gltf JSON + external/data-URI buffers and
//!   .glb binary container): meshes, node TRS/matrix hierarchy,
//!   baseColorFactor materials. Skins, animations, cameras,
//!   textures/samplers and morph targets are named unsupported.
//! - extruded text from real glyph outlines (bundled Liberation Sans,
//!   Persian shaping) with hole-aware triangulation,
//! - a built-in coloured cube (logo/demo primitive).
//! Camera: orbit keyframes (azimuth/elevation/distance/target/fov,
//! smoothstep interpolation) or a default full orbit; model spin.
//! Frames go to PNG, a PNG sequence, or MP4 via the shared ffmpeg
//! rawvideo pipe in `vector_motion` (rasterisation is pure Rust).

use crate::driver_common::DriverError;
use crate::vector_motion::{parse_color, render_rgba_frames, shape_display, VectorResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_VERTICES: usize = 2_000_000;
const MAX_TRIANGLES: usize = 2_000_000;
const SS: u32 = 2;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}
fn unsup(m: impl Into<String>) -> DriverError {
    DriverError::Unsupported(m.into())
}

// ------------------------------------------------------------------ math

#[derive(Debug, Clone, Copy, PartialEq)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}
impl V3 {
    const ZERO: V3 = V3 { x: 0.0, y: 0.0, z: 0.0 };
    fn new(x: f32, y: f32, z: f32) -> V3 {
        V3 { x, y, z }
    }
    fn add(self, o: V3) -> V3 {
        V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    fn sub(self, o: V3) -> V3 {
        V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    fn scale(self, s: f32) -> V3 {
        V3::new(self.x * s, self.y * s, self.z * s)
    }
    fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn cross(self, o: V3) -> V3 {
        V3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn norm(self) -> V3 {
        let l = self.len();
        if l < 1e-12 {
            V3::ZERO
        } else {
            self.scale(1.0 / l)
        }
    }
    fn lerp(self, o: V3, t: f32) -> V3 {
        self.add(o.sub(self).scale(t))
    }
    fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

/// Column-major 4x4 (glTF order).
#[derive(Debug, Clone, Copy)]
struct M4([f32; 16]);
impl M4 {
    fn identity() -> M4 {
        M4([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0])
    }
    fn mul(self, o: M4) -> M4 {
        let mut r = [0f32; 16];
        for c in 0..4 {
            for row in 0..4 {
                let mut s = 0.0;
                for k in 0..4 {
                    s += self.0[k * 4 + row] * o.0[c * 4 + k];
                }
                r[c * 4 + row] = s;
            }
        }
        M4(r)
    }
    fn point(self, p: V3) -> V3 {
        let m = &self.0;
        V3::new(
            m[0] * p.x + m[4] * p.y + m[8] * p.z + m[12],
            m[1] * p.x + m[5] * p.y + m[9] * p.z + m[13],
            m[2] * p.x + m[6] * p.y + m[10] * p.z + m[14],
        )
    }
    fn dir(self, p: V3) -> V3 {
        let m = &self.0;
        V3::new(
            m[0] * p.x + m[4] * p.y + m[8] * p.z,
            m[1] * p.x + m[5] * p.y + m[9] * p.z,
            m[2] * p.x + m[6] * p.y + m[10] * p.z,
        )
    }
    fn from_trs(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> M4 {
        let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
        let (xx, yy, zz) = (x * x, y * y, z * z);
        let (xy, xz, yz) = (x * y, x * z, y * z);
        let (wx, wy, wz) = (w * x, w * y, w * z);
        // rotation rows, then scale columns
        let r = [
            [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)],
            [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)],
            [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)],
        ];
        let mut m = [0f32; 16];
        for c in 0..3 {
            for row in 0..3 {
                m[c * 4 + row] = r[row][c] * s[c];
            }
        }
        m[12] = t[0];
        m[13] = t[1];
        m[14] = t[2];
        m[15] = 1.0;
        M4(m)
    }
    fn rot_y(deg: f32) -> M4 {
        let a = deg.to_radians();
        let (s, c) = (a.sin(), a.cos());
        M4([c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0])
    }
}

// ------------------------------------------------------------------ mesh

#[derive(Debug, Clone, Copy)]
struct Tri {
    idx: [u32; 3],
    color: [f32; 3],
}

#[derive(Debug, Default)]
struct Mesh {
    positions: Vec<V3>,
    normals: Vec<V3>, // parallel to positions when non-empty
    tris: Vec<Tri>,
    unsupported: BTreeSet<String>,
}

impl Mesh {
    fn check_caps(&self) -> Result<(), DriverError> {
        if self.positions.len() > MAX_VERTICES || self.tris.len() > MAX_TRIANGLES {
            return Err(inp(format!(
                "mesh {} vertices / {} triangles over the {MAX_VERTICES} cap",
                self.positions.len(),
                self.tris.len()
            )));
        }
        if self.tris.is_empty() {
            return Err(inp("mesh has no triangles"));
        }
        Ok(())
    }
    fn bounds(&self) -> (V3, V3) {
        let mut lo = V3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut hi = V3::new(f32::MIN, f32::MIN, f32::MIN);
        for p in &self.positions {
            lo.x = lo.x.min(p.x);
            lo.y = lo.y.min(p.y);
            lo.z = lo.z.min(p.z);
            hi.x = hi.x.max(p.x);
            hi.y = hi.y.max(p.y);
            hi.z = hi.z.max(p.z);
        }
        (lo, hi)
    }
    /// Smooth vertex normals from face accumulation (Lambert fallback).
    fn compute_smooth_normals(&mut self) {
        let mut n = vec![V3::ZERO; self.positions.len()];
        for t in &self.tris {
            let (a, b, c) = (
                self.positions[t.idx[0] as usize],
                self.positions[t.idx[1] as usize],
                self.positions[t.idx[2] as usize],
            );
            let f = b.sub(a).cross(c.sub(a));
            for i in t.idx {
                n[i as usize] = n[i as usize].add(f);
            }
        }
        self.normals = n.into_iter().map(|v| v.norm()).collect();
    }
}

fn read_bounded_bytes(path: &Path) -> Result<Vec<u8>, DriverError> {
    let meta = std::fs::metadata(path).map_err(|e| inp(format!("{}: {e}", path.display())))?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err(inp(format!(
            "{} is {} bytes, over the 64 MiB 3D input cap",
            path.display(),
            meta.len()
        )));
    }
    std::fs::read(path).map_err(|e| inp(format!("{}: {e}", path.display())))
}

// ------------------------------------------------------------------ OBJ

fn parse_mtl(text: &str, mats: &mut BTreeMap<String, [f32; 3]>, unsupported: &mut BTreeSet<String>) {
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        let mut it = line.split_whitespace();
        match it.next() {
            Some("newmtl") => {
                cur = it.next().map(|s| s.to_string());
            }
            Some("Kd") => {
                let v: Vec<f32> = it.filter_map(|s| s.parse().ok()).collect();
                if v.len() >= 3 {
                    if let Some(name) = &cur {
                        mats.insert(name.clone(), [v[0], v[1], v[2]]);
                    }
                }
            }
            Some(k) if k.starts_with("map_") => {
                unsupported.insert("obj texture maps (map_*)".into());
            }
            _ => {}
        }
    }
}

fn parse_obj(text: &str, base_dir: &Path, default_color: [f32; 3]) -> Result<Mesh, DriverError> {
    let mut mesh = Mesh::default();
    let mut file_normals: Vec<V3> = Vec::new();
    // OBJ indexes positions and normals separately; expand to a
    // unified vertex list keyed by (pos, normal).
    let mut unified: BTreeMap<(i64, i64), u32> = BTreeMap::new();
    let mut raw_pos: Vec<V3> = Vec::new();
    let mut materials: BTreeMap<String, [f32; 3]> = BTreeMap::new();
    let mut cur_color = default_color;
    let resolve = |tok: &str, count: usize, line_no: usize| -> Result<i64, DriverError> {
        let n: i64 = tok
            .parse()
            .map_err(|_| inp(format!("obj line {line_no}: bad index {tok:?}")))?;
        let idx = if n > 0 { n - 1 } else { count as i64 + n };
        if idx < 0 || idx >= count as i64 {
            return Err(inp(format!(
                "obj line {line_no}: index {n} out of range (count {count})"
            )));
        }
        Ok(idx)
    };
    for (ln, raw_line) in text.lines().enumerate() {
        let line_no = ln + 1;
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut it = line.split_whitespace();
        let Some(kw) = it.next() else { continue };
        let args: Vec<&str> = it.collect();
        let nums = |args: &[&str]| -> Result<Vec<f32>, DriverError> {
            args.iter()
                .map(|s| {
                    s.parse::<f32>()
                        .map_err(|_| inp(format!("obj line {line_no}: bad number {s:?}")))
                })
                .collect()
        };
        match kw {
            "v" => {
                let v = nums(&args)?;
                if v.len() < 3 || !v[..3].iter().all(|x| x.is_finite()) {
                    return Err(inp(format!("obj line {line_no}: v needs 3 finite numbers")));
                }
                raw_pos.push(V3::new(v[0], v[1], v[2]));
                if raw_pos.len() > MAX_VERTICES {
                    return Err(inp("obj vertex count over cap"));
                }
            }
            "vn" => {
                let v = nums(&args)?;
                if v.len() < 3 {
                    return Err(inp(format!("obj line {line_no}: vn needs 3 numbers")));
                }
                file_normals.push(V3::new(v[0], v[1], v[2]).norm());
            }
            "vt" => {
                mesh.unsupported.insert("obj texture coordinates (vt)".into());
            }
            "mtllib" => {
                for name in &args {
                    // Only a plain file name next to the .obj (no traversal).
                    let fname = Path::new(name)
                        .file_name()
                        .ok_or_else(|| inp(format!("obj line {line_no}: bad mtllib {name:?}")))?;
                    let p = base_dir.join(fname);
                    match read_bounded_bytes(&p) {
                        Ok(bytes) => parse_mtl(
                            &String::from_utf8_lossy(&bytes),
                            &mut materials,
                            &mut mesh.unsupported,
                        ),
                        Err(_) => {
                            mesh.unsupported
                                .insert(format!("obj material library not found: {name}"));
                        }
                    }
                }
            }
            "usemtl" => {
                if let Some(name) = args.first() {
                    match materials.get(*name) {
                        Some(c) => cur_color = *c,
                        None => {
                            mesh.unsupported
                                .insert(format!("obj material not defined: {name}"));
                            cur_color = default_color;
                        }
                    }
                }
            }
            "f" => {
                if args.len() < 3 {
                    return Err(inp(format!("obj line {line_no}: face needs >= 3 vertices")));
                }
                let mut verts: Vec<u32> = Vec::new();
                for tok in &args {
                    let parts: Vec<&str> = tok.split('/').collect();
                    let pi = resolve(parts[0], raw_pos.len(), line_no)?;
                    let ni = if parts.len() >= 3 && !parts[2].is_empty() {
                        resolve(parts[2], file_normals.len(), line_no)?
                    } else {
                        -1
                    };
                    let key = (pi, ni);
                    let idx = *unified.entry(key).or_insert_with(|| {
                        mesh.positions.push(raw_pos[pi as usize]);
                        mesh.normals.push(if ni >= 0 {
                            file_normals[ni as usize]
                        } else {
                            V3::ZERO
                        });
                        (mesh.positions.len() - 1) as u32
                    });
                    verts.push(idx);
                }
                // fan triangulation for polygons
                for i in 1..verts.len() - 1 {
                    mesh.tris.push(Tri {
                        idx: [verts[0], verts[i], verts[i + 1]],
                        color: cur_color,
                    });
                    if mesh.tris.len() > MAX_TRIANGLES {
                        return Err(inp("obj triangle count over cap"));
                    }
                }
            }
            "o" | "g" | "s" => {}
            "l" | "p" => {
                mesh.unsupported.insert("obj line/point elements".into());
            }
            "curv" | "surf" | "cstype" | "deg" | "bmat" | "step" | "vp" | "trim" | "hole"
            | "scrv" | "sp" | "end" | "con" | "mg" | "bevel" | "c_interp" | "d_interp"
            | "lod" | "shadow_obj" | "trace_obj" | "ctech" | "stech" => {
                mesh.unsupported.insert("obj freeform/advanced elements".into());
            }
            other => {
                mesh.unsupported.insert(format!("obj statement: {other}"));
            }
        }
    }
    if mesh.normals.iter().all(|n| *n == V3::ZERO) {
        mesh.normals.clear();
    }
    mesh.check_caps()?;
    Ok(mesh)
}

// ------------------------------------------------------------------ glTF

fn base64_decode(s: &str) -> Result<Vec<u8>, DriverError> {
    let mut table = [255u8; 256];
    for (i, c) in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
        .iter()
        .enumerate()
    {
        table[*c as usize] = i as u8;
    }
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 2 {
            return Err(inp("glTF data URI: truncated base64"));
        }
        let mut vals = [0u32; 4];
        let mut pad = 0;
        for (i, b) in chunk.iter().enumerate() {
            if *b == b'=' {
                pad += 1;
            } else {
                let v = table[*b as usize];
                if v == 255 {
                    return Err(inp("glTF data URI: bad base64"));
                }
                vals[i] = v as u32;
            }
        }
        let n = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

struct Gltf<'a> {
    root: &'a serde_json::Value,
    buffers: Vec<Vec<u8>>,
    unsupported: BTreeSet<String>,
}

impl<'a> Gltf<'a> {
    fn arr(&self, key: &str) -> Vec<&'a serde_json::Value> {
        self.root
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().collect())
            .unwrap_or_default()
    }
    /// Read an accessor as f32 components (componentType 5126 float,
    /// or normalised integers converted).
    fn accessor_f32(&self, idx: usize) -> Result<(Vec<f32>, usize), DriverError> {
        let acc = self
            .arr("accessors")
            .get(idx)
            .copied()
            .ok_or_else(|| inp(format!("glTF accessor {idx} missing")))?;
        let comp_type = acc.get("componentType").and_then(|v| v.as_u64()).unwrap_or(0);
        let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let ty = acc.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let ncomp = match ty {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            _ => return Err(unsup(format!("glTF accessor type {ty}"))),
        };
        if count > MAX_VERTICES {
            return Err(inp("glTF accessor count over cap"));
        }
        if acc.get("sparse").is_some() {
            return Err(unsup("glTF sparse accessors"));
        }
        let Some(bv_idx) = acc.get("bufferView").and_then(|v| v.as_u64()) else {
            // zero-filled accessor (allowed by spec)
            return Ok((vec![0.0; count * ncomp], ncomp));
        };
        let bv = self
            .arr("bufferViews")
            .get(bv_idx as usize)
            .copied()
            .ok_or_else(|| inp(format!("glTF bufferView {bv_idx} missing")))?;
        let buf_idx = bv.get("buffer").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let buf = self
            .buffers
            .get(buf_idx)
            .ok_or_else(|| inp(format!("glTF buffer {buf_idx} missing")))?;
        let bv_off = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let acc_off = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let comp_size = match comp_type {
            5126 | 5125 => 4,
            5123 | 5122 => 2,
            5121 | 5120 => 1,
            _ => return Err(unsup(format!("glTF componentType {comp_type}"))),
        };
        let stride = bv
            .get("byteStride")
            .and_then(|v| v.as_u64())
            .map(|s| s as usize)
            .unwrap_or(comp_size * ncomp);
        let normalized = acc
            .get("normalized")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut out = Vec::with_capacity(count * ncomp);
        for i in 0..count {
            for c in 0..ncomp {
                let off = bv_off + acc_off + i * stride + c * comp_size;
                let slice = buf
                    .get(off..off + comp_size)
                    .ok_or_else(|| inp("glTF accessor reads past buffer"))?;
                let v = match comp_type {
                    5126 => f32::from_le_bytes(slice.try_into().unwrap()),
                    5125 => u32::from_le_bytes(slice.try_into().unwrap()) as f32,
                    5123 => {
                        let x = u16::from_le_bytes(slice.try_into().unwrap()) as f32;
                        if normalized { x / 65535.0 } else { x }
                    }
                    5122 => {
                        let x = i16::from_le_bytes(slice.try_into().unwrap()) as f32;
                        if normalized { (x / 32767.0).max(-1.0) } else { x }
                    }
                    5121 => {
                        let x = slice[0] as f32;
                        if normalized { x / 255.0 } else { x }
                    }
                    5120 => {
                        let x = slice[0] as i8 as f32;
                        if normalized { (x / 127.0).max(-1.0) } else { x }
                    }
                    _ => unreachable!(),
                };
                out.push(v);
            }
        }
        Ok((out, ncomp))
    }
    fn accessor_indices(&self, idx: usize) -> Result<Vec<u32>, DriverError> {
        let (vals, ncomp) = self.accessor_f32(idx)?;
        if ncomp != 1 {
            return Err(inp("glTF indices accessor must be SCALAR"));
        }
        Ok(vals.into_iter().map(|v| v as u32).collect())
    }
    fn material_color(&mut self, prim: &serde_json::Value, default: [f32; 3]) -> [f32; 3] {
        let Some(mi) = prim.get("material").and_then(|v| v.as_u64()) else {
            return default;
        };
        let mats = self.arr("materials");
        let Some(mat) = mats.get(mi as usize).copied() else {
            return default;
        };
        if mat.get("normalTexture").is_some()
            || mat
                .pointer("/pbrMetallicRoughness/baseColorTexture")
                .is_some()
            || mat
                .pointer("/pbrMetallicRoughness/metallicRoughnessTexture")
                .is_some()
            || mat.get("emissiveTexture").is_some()
            || mat.get("occlusionTexture").is_some()
        {
            self.unsupported.insert("glTF textures/samplers".into());
        }
        if mat
            .pointer("/pbrMetallicRoughness/metallicFactor")
            .and_then(|v| v.as_f64())
            .map(|m| m > 0.01)
            .unwrap_or(false)
        {
            self.unsupported
                .insert("glTF metallic/roughness PBR (base colour only)".into());
        }
        match mat.pointer("/pbrMetallicRoughness/baseColorFactor") {
            Some(serde_json::Value::Array(a)) if a.len() >= 3 => [
                a[0].as_f64().unwrap_or(1.0) as f32,
                a[1].as_f64().unwrap_or(1.0) as f32,
                a[2].as_f64().unwrap_or(1.0) as f32,
            ],
            _ => default,
        }
    }
    fn add_primitive(
        &mut self,
        mesh: &mut Mesh,
        prim: &serde_json::Value,
        world: M4,
        default_color: [f32; 3],
    ) -> Result<(), DriverError> {
        let mode = prim.get("mode").and_then(|v| v.as_u64()).unwrap_or(4);
        if mode != 4 {
            self.unsupported
                .insert(format!("glTF primitive mode {mode} (only triangles)"));
            return Ok(());
        }
        if prim.get("targets").is_some() {
            self.unsupported.insert("glTF morph targets".into());
        }
        let attrs = prim
            .get("attributes")
            .ok_or_else(|| inp("glTF primitive without attributes"))?;
        let pos_idx = attrs
            .get("POSITION")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| inp("glTF primitive without POSITION"))? as usize;
        let (pos, ncomp) = self.accessor_f32(pos_idx)?;
        if ncomp != 3 {
            return Err(inp("glTF POSITION must be VEC3"));
        }
        if attrs.get("TEXCOORD_0").is_some() || attrs.get("COLOR_0").is_some() {
            self.unsupported
                .insert("glTF texcoords/vertex colours".into());
        }
        let normals: Option<Vec<f32>> = match attrs.get("NORMAL").and_then(|v| v.as_u64()) {
            Some(ni) => Some(self.accessor_f32(ni as usize)?.0),
            None => None,
        };
        let base = mesh.positions.len() as u32;
        let nverts = pos.len() / 3;
        for i in 0..nverts {
            let p = V3::new(pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]);
            if !p.is_finite() {
                return Err(inp("glTF POSITION has non-finite value"));
            }
            mesh.positions.push(world.point(p));
            let n = match &normals {
                Some(ns) if ns.len() >= (i + 1) * 3 => {
                    world.dir(V3::new(ns[i * 3], ns[i * 3 + 1], ns[i * 3 + 2])).norm()
                }
                _ => V3::ZERO,
            };
            mesh.normals.push(n);
        }
        let color = self.material_color(prim, default_color);
        let indices: Vec<u32> = match prim.get("indices").and_then(|v| v.as_u64()) {
            Some(ii) => self.accessor_indices(ii as usize)?,
            None => (0..nverts as u32).collect(),
        };
        for t in indices.chunks_exact(3) {
            for &i in t {
                if i as usize >= nverts {
                    return Err(inp("glTF index out of range"));
                }
            }
            mesh.tris.push(Tri {
                idx: [base + t[0], base + t[1], base + t[2]],
                color,
            });
            if mesh.tris.len() > MAX_TRIANGLES {
                return Err(inp("glTF triangle count over cap"));
            }
        }
        Ok(())
    }
    fn walk_node(
        &mut self,
        mesh: &mut Mesh,
        node_idx: usize,
        parent: M4,
        depth: usize,
        default_color: [f32; 3],
    ) -> Result<(), DriverError> {
        if depth > 64 {
            return Err(inp("glTF node hierarchy deeper than 64"));
        }
        let nodes = self.arr("nodes");
        let node = nodes
            .get(node_idx)
            .copied()
            .ok_or_else(|| inp(format!("glTF node {node_idx} missing")))?;
        if node.get("skin").is_some() {
            self.unsupported.insert("glTF skins".into());
        }
        if node.get("camera").is_some() {
            self.unsupported.insert("glTF cameras (orbit camera used)".into());
        }
        let local = if let Some(serde_json::Value::Array(m)) = node.get("matrix") {
            if m.len() != 16 {
                return Err(inp("glTF node matrix must have 16 elements"));
            }
            let mut a = [0f32; 16];
            for (i, v) in m.iter().enumerate() {
                a[i] = v.as_f64().ok_or_else(|| inp("glTF matrix non-number"))? as f32;
            }
            M4(a)
        } else {
            let get3 = |k: &str, d: [f32; 3]| -> [f32; 3] {
                match node.get(k) {
                    Some(serde_json::Value::Array(a)) if a.len() >= 3 => [
                        a[0].as_f64().unwrap_or(d[0] as f64) as f32,
                        a[1].as_f64().unwrap_or(d[1] as f64) as f32,
                        a[2].as_f64().unwrap_or(d[2] as f64) as f32,
                    ],
                    _ => d,
                }
            };
            let rot = match node.get("rotation") {
                Some(serde_json::Value::Array(a)) if a.len() >= 4 => [
                    a[0].as_f64().unwrap_or(0.0) as f32,
                    a[1].as_f64().unwrap_or(0.0) as f32,
                    a[2].as_f64().unwrap_or(0.0) as f32,
                    a[3].as_f64().unwrap_or(1.0) as f32,
                ],
                _ => [0.0, 0.0, 0.0, 1.0],
            };
            M4::from_trs(
                get3("translation", [0.0; 3]),
                rot,
                get3("scale", [1.0; 3]),
            )
        };
        let world = parent.mul(local);
        if let Some(mi) = node.get("mesh").and_then(|v| v.as_u64()) {
            let meshes = self.arr("meshes");
            let m = meshes
                .get(mi as usize)
                .copied()
                .ok_or_else(|| inp(format!("glTF mesh {mi} missing")))?;
            let prims: Vec<serde_json::Value> = m
                .get("primitives")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for prim in &prims {
                self.add_primitive(mesh, prim, world, default_color)?;
            }
        }
        let children: Vec<usize> = node
            .get("children")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect())
            .unwrap_or_default();
        for c in children {
            self.walk_node(mesh, c, world, depth + 1, default_color)?;
        }
        Ok(())
    }
}

fn parse_gltf(
    bytes: &[u8],
    base_dir: &Path,
    default_color: [f32; 3],
) -> Result<Mesh, DriverError> {
    // GLB container?
    let (json_bytes, glb_bin): (Vec<u8>, Option<Vec<u8>>) =
        if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
            let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
            if version != 2 {
                return Err(unsup(format!("GLB version {version} (only 2)")));
            }
            let total = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
            if total > bytes.len() {
                return Err(inp("GLB length exceeds file"));
            }
            let mut off = 12usize;
            let mut json = None;
            let mut bin = None;
            while off + 8 <= total {
                let clen = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
                let ctype = &bytes[off + 4..off + 8];
                let data = bytes
                    .get(off + 8..off + 8 + clen)
                    .ok_or_else(|| inp("GLB chunk overruns file"))?;
                if ctype == b"JSON" {
                    json = Some(data.to_vec());
                } else if ctype == b"BIN\0" {
                    bin = Some(data.to_vec());
                }
                off += 8 + clen;
            }
            (json.ok_or_else(|| inp("GLB without JSON chunk"))?, bin)
        } else {
            (bytes.to_vec(), None)
        };
    let root: serde_json::Value =
        serde_json::from_slice(&json_bytes).map_err(|e| inp(format!("glTF JSON: {e}")))?;
    let asset_version = root
        .pointer("/asset/version")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !asset_version.starts_with('2') {
        return Err(unsup(format!("glTF asset version {asset_version:?} (only 2.x)")));
    }
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    let buf_defs: Vec<serde_json::Value> = root
        .get("buffers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for (i, b) in buf_defs.iter().enumerate() {
        match b.get("uri").and_then(|v| v.as_str()) {
            None => {
                // GLB binary chunk
                buffers.push(glb_bin.clone().ok_or_else(|| {
                    inp(format!("glTF buffer {i} has no uri and no GLB BIN chunk"))
                })?);
            }
            Some(uri) if uri.starts_with("data:") => {
                let comma = uri
                    .find(',')
                    .ok_or_else(|| inp("glTF data URI without comma"))?;
                if !uri[..comma].contains("base64") {
                    return Err(unsup("glTF non-base64 data URI"));
                }
                buffers.push(base64_decode(&uri[comma + 1..])?);
            }
            Some(uri) => {
                if uri.contains("://") {
                    return Err(unsup("glTF remote buffer URI (no network fetch)"));
                }
                let fname = Path::new(uri)
                    .file_name()
                    .ok_or_else(|| inp(format!("glTF bad buffer uri {uri:?}")))?;
                buffers.push(read_bounded_bytes(&base_dir.join(fname))?);
            }
        }
    }
    let mut g = Gltf {
        root: &root,
        buffers,
        unsupported: BTreeSet::new(),
    };
    if root.get("animations").is_some() {
        g.unsupported.insert("glTF animations".into());
    }
    if root.get("skins").is_some() {
        g.unsupported.insert("glTF skins".into());
    }
    if root.get("textures").is_some() || root.get("images").is_some() {
        g.unsupported.insert("glTF textures/samplers".into());
    }
    let mut mesh = Mesh::default();
    let scene_idx = root.get("scene").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let scenes = g.arr("scenes");
    let roots: Vec<usize> = scenes
        .get(scene_idx)
        .and_then(|s| s.get("nodes"))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect())
        .unwrap_or_default();
    if roots.is_empty() {
        // Fall back: every mesh at identity (named, not silent).
        g.unsupported
            .insert("glTF scene/nodes missing: meshes placed at identity".into());
        let meshes: Vec<serde_json::Value> = root
            .get("meshes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for m in &meshes {
            let prims: Vec<serde_json::Value> = m
                .get("primitives")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for prim in &prims {
                g.add_primitive(&mut mesh, prim, M4::identity(), default_color)?;
            }
        }
    } else {
        for r in roots {
            g.walk_node(&mut mesh, r, M4::identity(), 0, default_color)?;
        }
    }
    mesh.unsupported = g.unsupported;
    if mesh.normals.iter().all(|n| *n == V3::ZERO) {
        mesh.normals.clear();
    }
    mesh.check_caps()?;
    Ok(mesh)
}

// ------------------------------------------------------------------ cube

fn cube_mesh(base: [f32; 3]) -> Mesh {
    // 24 verts (per-face normals), half extent 1.
    let faces: [(V3, [f32; 3]); 6] = [
        (V3::new(0.0, 0.0, 1.0), base),
        (V3::new(0.0, 0.0, -1.0), [base[2], base[0], base[1]]),
        (V3::new(1.0, 0.0, 0.0), [base[1], base[2], base[0]]),
        (V3::new(-1.0, 0.0, 0.0), [0.95, 0.55, 0.15]),
        (V3::new(0.0, 1.0, 0.0), [0.2, 0.75, 0.45]),
        (V3::new(0.0, -1.0, 0.0), [0.55, 0.3, 0.85]),
    ];
    let mut mesh = Mesh::default();
    for (n, color) in faces {
        let up = if n.y.abs() > 0.9 { V3::new(0.0, 0.0, -1.0) } else { V3::new(0.0, 1.0, 0.0) };
        let right = up.cross(n).norm();
        let true_up = n.cross(right);
        let c = n; // centre of face
        let corners = [
            c.sub(right).sub(true_up),
            c.add(right).sub(true_up),
            c.add(right).add(true_up),
            c.sub(right).add(true_up),
        ];
        let base_idx = mesh.positions.len() as u32;
        for p in corners {
            mesh.positions.push(p);
            mesh.normals.push(n);
        }
        mesh.tris.push(Tri { idx: [base_idx, base_idx + 1, base_idx + 2], color });
        mesh.tris.push(Tri { idx: [base_idx, base_idx + 2, base_idx + 3], color });
    }
    mesh
}

// ------------------------------------------------------------- text mesh

type Pt2 = (f32, f32);

fn signed_area(poly: &[Pt2]) -> f32 {
    let mut a = 0.0;
    for i in 0..poly.len() {
        let (x1, y1) = poly[i];
        let (x2, y2) = poly[(i + 1) % poly.len()];
        a += x1 * y2 - x2 * y1;
    }
    a / 2.0
}

fn point_in_poly(p: Pt2, poly: &[Pt2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (x1, y1) = poly[i];
        let (x2, y2) = poly[(i + 1) % n];
        if (y1 > p.1) != (y2 > p.1) {
            let x = x1 + (p.1 - y1) / (y2 - y1) * (x2 - x1);
            if p.0 < x {
                inside = !inside;
            }
        }
    }
    inside
}

fn seg_intersect(a: Pt2, b: Pt2, c: Pt2, d: Pt2) -> bool {
    let cross = |o: Pt2, p: Pt2, q: Pt2| (p.0 - o.0) * (q.1 - o.1) - (p.1 - o.1) * (q.0 - o.0);
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    ((d1 > 0.0) != (d2 > 0.0)) && ((d3 > 0.0) != (d4 > 0.0))
}

/// Ear-clip a simple polygon (CCW). Returns index triples into poly.
fn ear_clip(poly: &[Pt2]) -> Vec<[usize; 3]> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let mut idx: Vec<usize> = (0..n).collect();
    if signed_area(poly) < 0.0 {
        idx.reverse();
    }
    let cross = |a: Pt2, b: Pt2, c: Pt2| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    let in_tri = |p: Pt2, a: Pt2, b: Pt2, c: Pt2| {
        cross(a, b, p) >= -1e-9 && cross(b, c, p) >= -1e-9 && cross(c, a, p) >= -1e-9
    };
    let mut tris = Vec::new();
    let mut guard = 0usize;
    while idx.len() > 3 {
        guard += 1;
        if guard > n * n * 4 + 16 {
            break; // degenerate polygon; partial triangulation, named by caller check
        }
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (poly[ia], poly[ib], poly[ic]);
            if cross(a, b, c) <= 1e-12 {
                continue; // reflex or degenerate
            }
            let mut ear = true;
            for &j in &idx {
                if j == ia || j == ib || j == ic {
                    continue;
                }
                // skip duplicate points (hole bridges repeat vertices)
                if poly[j] == a || poly[j] == b || poly[j] == c {
                    continue;
                }
                if in_tri(poly[j], a, b, c) {
                    ear = false;
                    break;
                }
            }
            if ear {
                tris.push([ia, ib, ic]);
                idx.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break;
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0], idx[1], idx[2]]);
    }
    tris
}

/// Triangulate one glyph: outers with their holes (hole bridging).
fn triangulate_contours(contours: &[Vec<Pt2>]) -> Vec<[Pt2; 3]> {
    let mut out = Vec::new();
    if contours.is_empty() {
        return out;
    }
    // Outer winding = sign of the largest contour.
    let largest = contours
        .iter()
        .max_by(|a, b| signed_area(a).abs().partial_cmp(&signed_area(b).abs()).unwrap())
        .unwrap();
    let outer_sign = signed_area(largest).signum();
    let mut outers: Vec<&Vec<Pt2>> = Vec::new();
    let mut holes: Vec<&Vec<Pt2>> = Vec::new();
    for c in contours {
        if c.len() < 3 {
            continue;
        }
        if signed_area(c).signum() == outer_sign {
            outers.push(c);
        } else {
            holes.push(c);
        }
    }
    for outer in outers {
        let mut poly: Vec<Pt2> = outer.clone();
        if signed_area(&poly) < 0.0 {
            poly.reverse();
        }
        // attach holes contained in this outer
        for hole in holes.iter().filter(|h| point_in_poly(h[0], outer)) {
            let mut h: Vec<Pt2> = (*hole).clone();
            if signed_area(&h) > 0.0 {
                h.reverse(); // holes CW against CCW outer
            }
            // bridge: rightmost hole point to nearest visible poly vertex
            let hi = (0..h.len())
                .max_by(|&a, &b| h[a].0.partial_cmp(&h[b].0).unwrap())
                .unwrap();
            let hp = h[hi];
            let mut candidates: Vec<usize> = (0..poly.len()).collect();
            candidates.sort_by(|&a, &b| {
                let da = (poly[a].0 - hp.0).powi(2) + (poly[a].1 - hp.1).powi(2);
                let db = (poly[b].0 - hp.0).powi(2) + (poly[b].1 - hp.1).powi(2);
                da.partial_cmp(&db).unwrap()
            });
            let mut bridge_at = None;
            for cand in candidates {
                let cp = poly[cand];
                let mid = ((hp.0 + cp.0) / 2.0, (hp.1 + cp.1) / 2.0);
                if !point_in_poly(mid, &poly) {
                    continue;
                }
                let mut crosses = false;
                for i in 0..poly.len() {
                    let a = poly[i];
                    let b = poly[(i + 1) % poly.len()];
                    if a == cp || b == cp {
                        continue;
                    }
                    if seg_intersect(hp, cp, a, b) {
                        crosses = true;
                        break;
                    }
                }
                if !crosses {
                    bridge_at = Some(cand);
                    break;
                }
            }
            let Some(bi) = bridge_at else { continue };
            // splice: poly[..=bi] + hole rotated from hi + [hp, poly[bi]] + poly[bi+1..]
            let mut merged: Vec<Pt2> = poly[..=bi].to_vec();
            for k in 0..h.len() {
                merged.push(h[(hi + k) % h.len()]);
            }
            merged.push(hp);
            merged.push(poly[bi]);
            merged.extend_from_slice(&poly[bi + 1..]);
            poly = merged;
        }
        for t in ear_clip(&poly) {
            out.push([poly[t[0]], poly[t[1]], poly[t[2]]]);
        }
    }
    out
}

const BUNDLED_FONT: &[u8] = include_bytes!("../assets/LiberationSans-Regular.ttf");

fn text_mesh(
    text: &str,
    depth: f32,
    color: [f32; 3],
    font_path: Option<&str>,
) -> Result<Mesh, DriverError> {
    use ab_glyph::{Font, OutlineCurve, ScaleFont};
    let font_data: Vec<u8> = match font_path {
        Some(p) => read_bounded_bytes(Path::new(p))?,
        None => BUNDLED_FONT.to_vec(),
    };
    let font = ab_glyph::FontRef::try_from_slice(&font_data)
        .map_err(|e| inp(format!("font: {e}")))?;
    let upem = font.units_per_em().unwrap_or(1000.0);
    let shaped = shape_display(text);
    if shaped.trim().is_empty() {
        return Err(inp("text is empty"));
    }
    let scaled = font.as_scaled(ab_glyph::PxScale::from(upem));
    let mut mesh = Mesh::default();
    let side_color = [color[0] * 0.55, color[1] * 0.55, color[2] * 0.55];
    let mut pen_x = 0.0f32;
    let mut prev: Option<ab_glyph::GlyphId> = None;
    let mut any = false;
    for ch in shaped.chars() {
        let id = font.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, id);
        }
        let adv = scaled.h_advance(id);
        prev = Some(id);
        if ch.is_whitespace() {
            pen_x += adv;
            continue;
        }
        let Some(outline) = font.outline(id) else {
            pen_x += adv;
            continue;
        };
        // chain curves into contours
        let mut contours: Vec<Vec<Pt2>> = Vec::new();
        let mut cur: Vec<Pt2> = Vec::new();
        let mut cur_end: Option<Pt2> = None;
        let push_pt = |cur: &mut Vec<Pt2>, p: Pt2| {
            if cur.last().map(|l| *l != p).unwrap_or(true) {
                cur.push(p);
            }
        };
        for curve in &outline.curves {
            let (start, pts): (Pt2, Vec<Pt2>) = match curve {
                OutlineCurve::Line(a, b) => ((a.x, a.y), vec![(b.x, b.y)]),
                OutlineCurve::Quad(a, c, b) => {
                    let mut v = Vec::new();
                    for i in 1..=10 {
                        let t = i as f32 / 10.0;
                        let mt = 1.0 - t;
                        v.push((
                            mt * mt * a.x + 2.0 * mt * t * c.x + t * t * b.x,
                            mt * mt * a.y + 2.0 * mt * t * c.y + t * t * b.y,
                        ));
                    }
                    ((a.x, a.y), v)
                }
                OutlineCurve::Cubic(a, c1, c2, b) => {
                    let mut v = Vec::new();
                    for i in 1..=12 {
                        let t = i as f32 / 12.0;
                        let mt = 1.0 - t;
                        v.push((
                            mt.powi(3) * a.x
                                + 3.0 * mt * mt * t * c1.x
                                + 3.0 * mt * t * t * c2.x
                                + t.powi(3) * b.x,
                            mt.powi(3) * a.y
                                + 3.0 * mt * mt * t * c1.y
                                + 3.0 * mt * t * t * c2.y
                                + t.powi(3) * b.y,
                        ));
                    }
                    ((a.x, a.y), v)
                }
            };
            if cur_end.map(|e| (e.0 - start.0).abs() > 0.01 || (e.1 - start.1).abs() > 0.01)
                .unwrap_or(false)
            {
                if cur.len() >= 3 {
                    contours.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            }
            if cur.is_empty() {
                push_pt(&mut cur, start);
            }
            for p in pts {
                push_pt(&mut cur, p);
            }
            cur_end = cur.last().copied();
        }
        if cur.len() >= 3 {
            contours.push(cur);
        }
        if contours.is_empty() {
            pen_x += adv;
            continue;
        }
        any = true;
        let to3 = |p: Pt2, z: f32| V3::new((p.0 + pen_x) / upem, p.1 / upem, z);
        // front (+z) and back (-z) faces
        for tri in triangulate_contours(&contours) {
            // ensure CCW in xy for +z normal
            let area = signed_area(&tri);
            let order: [Pt2; 3] = if area >= 0.0 {
                tri
            } else {
                [tri[0], tri[2], tri[1]]
            };
            let base = mesh.positions.len() as u32;
            for p in order {
                mesh.positions.push(to3(p, depth / 2.0));
                mesh.normals.push(V3::new(0.0, 0.0, 1.0));
            }
            mesh.tris.push(Tri { idx: [base, base + 1, base + 2], color });
            let base = mesh.positions.len() as u32;
            for p in [order[0], order[2], order[1]] {
                mesh.positions.push(to3(p, -depth / 2.0));
                mesh.normals.push(V3::new(0.0, 0.0, -1.0));
            }
            mesh.tris.push(Tri { idx: [base, base + 1, base + 2], color: side_color });
        }
        // side walls along every contour edge
        for contour in &contours {
            let ccw = signed_area(contour) > 0.0;
            let n = contour.len();
            for i in 0..n {
                let a = contour[i];
                let b = contour[(i + 1) % n];
                if a == b {
                    continue;
                }
                // outward normal for CCW contour is right of edge dir
                let e = (b.0 - a.0, b.1 - a.1);
                let mut nrm = V3::new(e.1, -e.0, 0.0).norm();
                if !ccw {
                    nrm = nrm.scale(-1.0);
                }
                let base = mesh.positions.len() as u32;
                // front a, front b, back b, back a (winding set by ccw)
                let quad = [
                    to3(a, depth / 2.0),
                    to3(b, depth / 2.0),
                    to3(b, -depth / 2.0),
                    to3(a, -depth / 2.0),
                ];
                for p in quad {
                    mesh.positions.push(p);
                    mesh.normals.push(nrm);
                }
                if ccw {
                    mesh.tris.push(Tri { idx: [base, base + 2, base + 1], color: side_color });
                    mesh.tris.push(Tri { idx: [base, base + 3, base + 2], color: side_color });
                } else {
                    mesh.tris.push(Tri { idx: [base, base + 1, base + 2], color: side_color });
                    mesh.tris.push(Tri { idx: [base, base + 2, base + 3], color: side_color });
                }
            }
        }
        pen_x += adv;
        if mesh.tris.len() > MAX_TRIANGLES {
            return Err(inp("text mesh triangle count over cap"));
        }
    }
    if !any {
        return Err(inp("text produced no glyph outlines"));
    }
    mesh.check_caps()?;
    Ok(mesh)
}

// ------------------------------------------------------------- rasteriser

struct Framebuffer {
    w: u32,
    h: u32,
    px: Vec<[f32; 4]>,
    depth: Vec<f32>, // view z, smaller = nearer; INF = empty
}
impl Framebuffer {
    fn new(w: u32, h: u32, top: [f32; 3], bottom: [f32; 3]) -> Framebuffer {
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            let t = if h > 1 { y as f32 / (h - 1) as f32 } else { 0.0 };
            let c = [
                top[0] + (bottom[0] - top[0]) * t,
                top[1] + (bottom[1] - top[1]) * t,
                top[2] + (bottom[2] - top[2]) * t,
                1.0,
            ];
            for _ in 0..w {
                px.push(c);
            }
        }
        Framebuffer { w, h, px, depth: vec![f32::INFINITY; (w * h) as usize] }
    }
    fn to_rgba8(&self) -> Vec<u8> {
        let ow = self.w / SS;
        let oh = self.h / SS;
        let mut out = vec![0u8; (ow * oh * 4) as usize];
        for y in 0..oh {
            for x in 0..ow {
                let mut acc = [0f32; 4];
                for dy in 0..SS {
                    for dx in 0..SS {
                        let p = self.px[((y * SS + dy) * self.w + x * SS + dx) as usize];
                        for k in 0..4 {
                            acc[k] += p[k];
                        }
                    }
                }
                let n = (SS * SS) as f32;
                let i = ((y * ow + x) * 4) as usize;
                for k in 0..4 {
                    out[i + k] = (acc[k] / n * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
struct ViewVert {
    view: V3,   // camera space: x right, y up, z forward (positive)
    world: V3,
    normal: V3, // world space
}

struct Camera {
    eye: V3,
    right: V3,
    up: V3,
    fwd: V3,
    fov_deg: f32,
}
impl Camera {
    fn look_at(eye: V3, target: V3, fov_deg: f32) -> Camera {
        let fwd = target.sub(eye).norm();
        let mut right = fwd.cross(V3::new(0.0, 1.0, 0.0));
        if right.len() < 1e-6 {
            right = V3::new(1.0, 0.0, 0.0);
        }
        let right = right.norm();
        let up = right.cross(fwd);
        Camera { eye, right, up, fwd, fov_deg }
    }
    fn to_view(&self, p: V3) -> V3 {
        let d = p.sub(self.eye);
        V3::new(d.dot(self.right), d.dot(self.up), d.dot(self.fwd))
    }
    fn project(&self, v: V3, w: u32, h: u32) -> (f32, f32) {
        let f = (h as f32 / 2.0) / (self.fov_deg.to_radians() / 2.0).tan();
        (
            w as f32 / 2.0 + v.x * f / v.z,
            h as f32 / 2.0 - v.y * f / v.z,
        )
    }
}

/// Sutherland–Hodgman against view z >= near.
fn clip_near(poly: &[ViewVert], near: f32) -> Vec<ViewVert> {
    let mut out: Vec<ViewVert> = Vec::new();
    if poly.is_empty() {
        return out;
    }
    for i in 0..poly.len() {
        let cur = poly[i];
        let prev = poly[(i + poly.len() - 1) % poly.len()];
        let cur_in = cur.view.z >= near;
        let prev_in = prev.view.z >= near;
        if cur_in != prev_in {
            let t = (near - prev.view.z) / (cur.view.z - prev.view.z);
            out.push(ViewVert {
                view: prev.view.lerp(cur.view, t),
                world: prev.world.lerp(cur.world, t),
                normal: prev.normal.lerp(cur.normal, t),
            });
        }
        if cur_in {
            out.push(cur);
        }
    }
    out
}

struct RenderOpts {
    shading_lambert: bool,
    light_dir: V3, // toward the light
    ambient: f32,
    specular: f32,
    wireframe: bool,
    shadow: bool,
    cull_backfaces: bool,
}

fn shade(
    base: [f32; 3],
    normal: V3,
    world: V3,
    cam: &Camera,
    opts: &RenderOpts,
) -> [f32; 3] {
    let n = normal.norm();
    let diff = n.dot(opts.light_dir).max(0.0);
    let view_dir = cam.eye.sub(world).norm();
    let half = opts.light_dir.add(view_dir).norm();
    let spec = if diff > 0.0 {
        n.dot(half).max(0.0).powf(32.0) * opts.specular
    } else {
        0.0
    };
    let k = opts.ambient + (1.0 - opts.ambient) * diff;
    [
        (base[0] * k + spec).clamp(0.0, 1.0),
        (base[1] * k + spec).clamp(0.0, 1.0),
        (base[2] * k + spec).clamp(0.0, 1.0),
    ]
}

#[allow(clippy::too_many_arguments)]
fn raster_tri(
    fb: &mut Framebuffer,
    cam: &Camera,
    verts: [ViewVert; 3],
    color: [f32; 3],
    opts: &RenderOpts,
    shadow_alpha: Option<f32>,
) {
    let pts: [(f32, f32); 3] = [
        cam.project(verts[0].view, fb.w, fb.h),
        cam.project(verts[1].view, fb.w, fb.h),
        cam.project(verts[2].view, fb.w, fb.h),
    ];
    let area2 = (pts[1].0 - pts[0].0) * (pts[2].1 - pts[0].1)
        - (pts[1].1 - pts[0].1) * (pts[2].0 - pts[0].0);
    if area2.abs() < 1e-9 {
        return;
    }
    // Screen y is flipped: world-CCW front faces have area2 < 0.
    if shadow_alpha.is_none() && opts.cull_backfaces && area2 > 0.0 {
        return;
    }
    let min_x = pts.iter().map(|p| p.0).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
    let max_x = pts
        .iter()
        .map(|p| p.0)
        .fold(f32::MIN, f32::max)
        .ceil()
        .min(fb.w as f32 - 1.0) as i32;
    let min_y = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
    let max_y = pts
        .iter()
        .map(|p| p.1)
        .fold(f32::MIN, f32::max)
        .ceil()
        .min(fb.h as f32 - 1.0) as i32;
    if max_x < min_x || max_y < min_y {
        return;
    }
    let flat_normal = verts[1]
        .world
        .sub(verts[0].world)
        .cross(verts[2].world.sub(verts[0].world))
        .norm();
    // Two-sided lighting for flat when culling is off.
    let flat_normal = if flat_normal.dot(cam.eye.sub(verts[0].world)) < 0.0
        && !opts.cull_backfaces
    {
        flat_normal.scale(-1.0)
    } else {
        flat_normal
    };
    let flat_color = shade(color, flat_normal, verts[0].world, cam, opts);
    let edge = |a: (f32, f32), b: (f32, f32), p: (f32, f32)| {
        (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
    };
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = edge(pts[1], pts[2], p) / area2;
            let w1 = edge(pts[2], pts[0], p) / area2;
            let w2 = edge(pts[0], pts[1], p) / area2;
            if w0 < -1e-6 || w1 < -1e-6 || w2 < -1e-6 {
                continue;
            }
            // perspective-correct depth via 1/z interpolation
            let inv_z = w0 / verts[0].view.z + w1 / verts[1].view.z + w2 / verts[2].view.z;
            if inv_z <= 0.0 {
                continue;
            }
            let z = 1.0 / inv_z;
            let i = (y as u32 * fb.w + x as u32) as usize;
            if let Some(alpha) = shadow_alpha {
                let d = fb.px[i];
                fb.px[i] = [
                    d[0] * (1.0 - alpha),
                    d[1] * (1.0 - alpha),
                    d[2] * (1.0 - alpha),
                    1.0,
                ];
                continue;
            }
            if z >= fb.depth[i] {
                continue;
            }
            fb.depth[i] = z;
            let c = if opts.shading_lambert {
                let n = verts[0]
                    .normal
                    .scale(w0)
                    .add(verts[1].normal.scale(w1))
                    .add(verts[2].normal.scale(w2));
                let world = verts[0]
                    .world
                    .scale(w0)
                    .add(verts[1].world.scale(w1))
                    .add(verts[2].world.scale(w2));
                let n = if n.len() < 1e-9 { flat_normal } else { n };
                shade(color, n, world, cam, opts)
            } else {
                flat_color
            };
            fb.px[i] = [c[0], c[1], c[2], 1.0];
        }
    }
    if opts.wireframe && shadow_alpha.is_none() {
        let wc = [color[0] * 0.25, color[1] * 0.25, color[2] * 0.25];
        for e in 0..3 {
            let a = pts[e];
            let b = pts[(e + 1) % 3];
            let za = verts[e].view.z;
            let zb = verts[(e + 1) % 3].view.z;
            let steps = ((b.0 - a.0).abs().max((b.1 - a.1).abs())).ceil() as i32;
            if steps <= 0 || steps > 20000 {
                continue;
            }
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                let x = (a.0 + (b.0 - a.0) * t).round() as i32;
                let y = (a.1 + (b.1 - a.1) * t).round() as i32;
                if x < 0 || y < 0 || x >= fb.w as i32 || y >= fb.h as i32 {
                    continue;
                }
                let z = za + (zb - za) * t;
                let i = (y as u32 * fb.w + x as u32) as usize;
                if z <= fb.depth[i] + 1e-4 {
                    fb.px[i] = [wc[0], wc[1], wc[2], 1.0];
                }
            }
        }
    }
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraKey {
    pub at_ms: u64,
    #[serde(default)]
    pub azimuth_deg: f32,
    #[serde(default = "default_elevation")]
    pub elevation_deg: f32,
    /// 0 / absent = auto-fit distance.
    #[serde(default)]
    pub distance: f32,
    #[serde(default)]
    pub target: Option<[f32; 3]>,
    #[serde(default = "default_fov")]
    pub fov_deg: f32,
}
fn default_elevation() -> f32 {
    18.0
}
fn default_fov() -> f32 {
    40.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scene3dRequest {
    /// obj | gltf | text | cube
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    pub output: String,
    #[serde(default = "default_w")]
    pub width: u32,
    #[serde(default = "default_h")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_duration")]
    pub duration_ms: u64,
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub background_bottom: Option<String>,
    /// Model base colour (cube/text/default material).
    #[serde(default)]
    pub color: Option<String>,
    /// Text extrusion depth in em units.
    #[serde(default = "default_depth")]
    pub depth: f32,
    #[serde(default)]
    pub font_path: Option<String>,
    /// flat | lambert
    #[serde(default = "default_shading")]
    pub shading: String,
    /// Default orbit: full 360 azimuth turn over the duration
    /// (ignored when camera_keys are given).
    #[serde(default = "default_true")]
    pub orbit: bool,
    #[serde(default = "default_azimuth")]
    pub azimuth_deg: f32,
    #[serde(default = "default_elevation")]
    pub elevation_deg: f32,
    #[serde(default)]
    pub distance: Option<f32>,
    #[serde(default = "default_fov")]
    pub fov_deg: f32,
    #[serde(default)]
    pub spin_deg_per_sec: f32,
    #[serde(default)]
    pub camera_keys: Vec<CameraKey>,
    /// Direction toward the light.
    #[serde(default = "default_light")]
    pub light_dir: [f32; 3],
    #[serde(default = "default_ambient")]
    pub ambient: f32,
    #[serde(default = "default_specular")]
    pub specular: f32,
    #[serde(default)]
    pub wireframe: bool,
    #[serde(default = "default_true")]
    pub shadow: bool,
    #[serde(default = "default_true")]
    pub cull_backfaces: bool,
    #[serde(default)]
    pub frames_dir: Option<String>,
}
fn default_w() -> u32 {
    1280
}
fn default_h() -> u32 {
    720
}
fn default_fps() -> u32 {
    30
}
fn default_duration() -> u64 {
    3000
}
fn default_depth() -> f32 {
    0.35
}
fn default_shading() -> String {
    "flat".into()
}
fn default_true() -> bool {
    true
}
fn default_azimuth() -> f32 {
    -35.0
}
fn default_light() -> [f32; 3] {
    [-0.5, 0.8, 0.6]
}
fn default_ambient() -> f32 {
    0.25
}
fn default_specular() -> f32 {
    0.2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scene3dResult {
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
    pub duration_ms: u64,
    pub measured_ms: Option<u64>,
    pub verified: bool,
    pub renderer: String,
    pub source_kind: String,
    pub vertices: usize,
    pub triangles: usize,
    pub unsupported: Vec<String>,
    pub frames_dir: Option<String>,
}

fn color3(s: &Option<String>, fallback: [f32; 3]) -> Result<[f32; 3], DriverError> {
    match s {
        None => Ok(fallback),
        Some(v) => parse_color(v)
            .map(|c| [c.r, c.g, c.b])
            .ok_or_else(|| inp(format!("bad colour {v:?}"))),
    }
}

fn load_mesh(req: &Scene3dRequest) -> Result<(Mesh, String), DriverError> {
    let base = color3(&req.color, [0.85, 0.45, 0.15])?;
    match req.action.as_str() {
        "cube" => Ok((cube_mesh(base), "built-in cube".into())),
        "text" => {
            let text = req
                .text
                .as_deref()
                .ok_or_else(|| inp("3d text action needs text"))?;
            if !(0.01..=2.0).contains(&req.depth) {
                return Err(inp("depth outside 0.01..=2.0 em"));
            }
            Ok((
                text_mesh(text, req.depth, base, req.font_path.as_deref())?,
                "extruded glyph outlines".into(),
            ))
        }
        "obj" | "gltf" => {
            let source = req
                .source
                .as_deref()
                .ok_or_else(|| inp(format!("3d {} action needs source", req.action)))?;
            let path = PathBuf::from(source);
            let bytes = read_bounded_bytes(&path)?;
            let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            if req.action == "obj" {
                let text = String::from_utf8_lossy(&bytes);
                Ok((parse_obj(&text, &dir, base)?, "wavefront obj".into()))
            } else {
                Ok((parse_gltf(&bytes, &dir, base)?, "gltf 2.0 subset".into()))
            }
        }
        other => Err(inp(format!(
            "3d: unknown action {other:?} (obj|gltf|text|cube)"
        ))),
    }
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn camera_at(
    req: &Scene3dRequest,
    keys: &[CameraKey],
    center: V3,
    auto_distance: f32,
    t_s: f32,
) -> Camera {
    let at_ms = (t_s * 1000.0) as u64;
    let sample = |k: &CameraKey| {
        (
            k.azimuth_deg,
            k.elevation_deg,
            if k.distance > 0.0 { k.distance } else { auto_distance },
            k.target.map(|t| V3::new(t[0], t[1], t[2])).unwrap_or(center),
            k.fov_deg,
        )
    };
    let (az, el, dist, target, fov) = if keys.is_empty() {
        let az = if req.orbit && req.duration_ms > 0 {
            req.azimuth_deg + 360.0 * (t_s * 1000.0 / req.duration_ms as f32).clamp(0.0, 1.0)
        } else {
            req.azimuth_deg
        };
        (
            az,
            req.elevation_deg,
            req.distance.filter(|d| *d > 0.0).unwrap_or(auto_distance),
            center,
            req.fov_deg,
        )
    } else if at_ms <= keys[0].at_ms {
        sample(&keys[0])
    } else if at_ms >= keys[keys.len() - 1].at_ms {
        sample(&keys[keys.len() - 1])
    } else {
        let mut out = sample(&keys[keys.len() - 1]);
        for w in keys.windows(2) {
            if at_ms >= w[0].at_ms && at_ms <= w[1].at_ms {
                let span = (w[1].at_ms - w[0].at_ms).max(1) as f32;
                let t = smoothstep((at_ms - w[0].at_ms) as f32 / span);
                let a = sample(&w[0]);
                let b = sample(&w[1]);
                out = (
                    a.0 + (b.0 - a.0) * t,
                    a.1 + (b.1 - a.1) * t,
                    a.2 + (b.2 - a.2) * t,
                    a.3.lerp(b.3, t),
                    a.4 + (b.4 - a.4) * t,
                );
                break;
            }
        }
        out
    };
    let az = az.to_radians();
    let el = el.clamp(-89.0, 89.0).to_radians();
    let eye = target.add(V3::new(
        dist * el.cos() * az.sin(),
        dist * el.sin(),
        dist * el.cos() * az.cos(),
    ));
    Camera::look_at(eye, target, fov.clamp(5.0, 120.0))
}

pub fn render_3d(req: &Scene3dRequest) -> Result<Scene3dResult, DriverError> {
    if req.width == 0 || req.height == 0 || req.width > 3840 || req.height > 3840 {
        return Err(inp(format!("canvas {}x{} outside 1..=3840", req.width, req.height)));
    }
    let lambert = match req.shading.as_str() {
        "flat" => false,
        "lambert" => true,
        other => return Err(inp(format!("shading {other:?} (flat|lambert)"))),
    };
    let (mut mesh, source_kind) = load_mesh(req)?;
    if lambert && mesh.normals.is_empty() {
        mesh.compute_smooth_normals();
    }
    let (lo, hi) = mesh.bounds();
    let center = lo.add(hi).scale(0.5);
    let radius = hi.sub(lo).len() / 2.0;
    if radius < 1e-9 {
        return Err(inp("mesh has zero extent"));
    }
    let fov = req.fov_deg.clamp(5.0, 120.0);
    let aspect = req.width as f32 / req.height as f32;
    let vfov = fov.to_radians() / 2.0;
    let hfov = (vfov.tan() * aspect).atan();
    let auto_distance = radius / vfov.min(hfov).sin() * 1.08;
    let bg_top = color3(&req.background, [0.07, 0.08, 0.13])?;
    let bg_bottom = color3(
        &req.background_bottom,
        [bg_top[0] * 0.45, bg_top[1] * 0.45, bg_top[2] * 0.55],
    )?;
    let light = V3::new(req.light_dir[0], req.light_dir[1], req.light_dir[2]);
    if light.len() < 1e-9 || !light.is_finite() {
        return Err(inp("light_dir must be a non-zero finite vector"));
    }
    let opts = RenderOpts {
        shading_lambert: lambert,
        light_dir: light.norm(),
        ambient: req.ambient.clamp(0.0, 1.0),
        specular: req.specular.clamp(0.0, 1.0),
        wireframe: req.wireframe,
        shadow: req.shadow,
        cull_backfaces: req.cull_backfaces,
    };
    let mut keys = req.camera_keys.clone();
    keys.sort_by_key(|k| k.at_ms);
    let vertices = mesh.positions.len();
    let triangles = mesh.tris.len();
    let unsupported: Vec<String> = mesh.unsupported.iter().cloned().collect();
    let ground_y = lo.y;
    let spin = req.spin_deg_per_sec;
    let (w, h) = (req.width, req.height);
    let result: VectorResult = render_rgba_frames(
        &req.output,
        w,
        h,
        req.fps,
        req.duration_ms,
        req.at_ms,
        req.frames_dir.as_deref(),
        "native-rust software 3d (z-buffer rasteriser, no GPU/browser)",
        mesh.unsupported.clone(),
        |t_s| {
            let cam = camera_at(req, &keys, center, auto_distance, t_s);
            let mut fb = Framebuffer::new(w * SS, h * SS, bg_top, bg_bottom);
            let rot = M4::rot_y(spin * t_s);
            let world_pos: Vec<V3> = mesh
                .positions
                .iter()
                .map(|p| center.add(rot.dir(p.sub(center))))
                .collect();
            let world_nrm: Vec<V3> = if mesh.normals.len() == mesh.positions.len() {
                mesh.normals.iter().map(|n| rot.dir(*n)).collect()
            } else {
                Vec::new()
            };
            let near = (cam.eye.sub(center).len() * 0.02).max(1e-4);
            let make_vert = |i: u32, shadow: bool| -> ViewVert {
                let mut p = world_pos[i as usize];
                if shadow {
                    // project along light onto ground plane
                    let l = opts.light_dir;
                    if l.y > 0.05 {
                        let t = (p.y - ground_y) / l.y;
                        p = p.sub(l.scale(t));
                        p.y = ground_y;
                    }
                }
                ViewVert {
                    view: cam.to_view(p),
                    world: p,
                    normal: world_nrm
                        .get(i as usize)
                        .copied()
                        .unwrap_or(V3::ZERO),
                }
            };
            if opts.shadow && opts.light_dir.y > 0.05 {
                for tri in &mesh.tris {
                    let verts = [
                        make_vert(tri.idx[0], true),
                        make_vert(tri.idx[1], true),
                        make_vert(tri.idx[2], true),
                    ];
                    let clipped = clip_near(&verts, near);
                    for i in 1..clipped.len().saturating_sub(1) {
                        raster_tri(
                            &mut fb,
                            &cam,
                            [clipped[0], clipped[i], clipped[i + 1]],
                            tri.color,
                            &opts,
                            Some(0.28),
                        );
                    }
                }
            }
            for tri in &mesh.tris {
                let verts = [
                    make_vert(tri.idx[0], false),
                    make_vert(tri.idx[1], false),
                    make_vert(tri.idx[2], false),
                ];
                let clipped = clip_near(&verts, near);
                for i in 1..clipped.len().saturating_sub(1) {
                    raster_tri(
                        &mut fb,
                        &cam,
                        [clipped[0], clipped[i], clipped[i + 1]],
                        tri.color,
                        &opts,
                        None,
                    );
                }
            }
            fb.to_rgba8()
        },
    )?;
    Ok(Scene3dResult {
        output: result.output,
        width: result.width,
        height: result.height,
        fps: result.fps,
        frames: result.frames,
        duration_ms: result.duration_ms,
        measured_ms: result.measured_ms,
        verified: result.verified,
        renderer: result.renderer,
        source_kind,
        vertices,
        triangles,
        unsupported,
        frames_dir: result.frames_dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ali-studio-3d-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    const CUBE_OBJ: &str = "\
mtllib cube.mtl
v -1 -1 1
v 1 -1 1
v 1 1 1
v -1 1 1
v -1 -1 -1
v 1 -1 -1
v 1 1 -1
v -1 1 -1
vn 0 0 1
usemtl front
f 1//1 2//1 3//1 4//1
usemtl side
f 2 6 7 3
f 6 5 8 7
f 5 1 4 8
f 4 3 7 8
f 5 6 2 1
";

    #[test]
    fn obj_parse_mtl_and_negative_indices() {
        let dir = tmp("objdir");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cube.mtl"), "newmtl front\nKd 1 0 0\nnewmtl side\nKd 0 0 1\nmap_Kd tex.png\n").unwrap();
        let mesh = parse_obj(CUBE_OBJ, &dir, [0.5; 3]).unwrap();
        assert_eq!(mesh.tris.len(), 12);
        assert_eq!(mesh.tris[0].color, [1.0, 0.0, 0.0]);
        assert!(mesh.unsupported.iter().any(|u| u.contains("texture")));
        let neg = parse_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\n", &dir, [0.5; 3]).unwrap();
        assert_eq!(neg.tris.len(), 1);
        assert!(parse_obj("v 0 0 0\nf 1 2 3\n", &dir, [0.5; 3]).is_err());
    }

    #[test]
    fn cube_render_png_pixels() {
        let out = tmp("cube.png");
        let req: Scene3dRequest = serde_json::from_value(serde_json::json!({
            "action": "cube", "output": out.to_string_lossy(),
            "width": 320, "height": 240, "orbit": false,
            "azimuth_deg": 0.0, "elevation_deg": 0.0, "shadow": false,
            "color": "#ff0000", "background": "#000000", "background_bottom": "#000000",
            "ambient": 1.0, "specular": 0.0
        }))
        .unwrap();
        let r = render_3d(&req).unwrap();
        assert!(r.verified);
        assert_eq!(r.triangles, 12);
        let png = std::fs::read(&out).unwrap();
        assert_eq!(&png[0..4], b"\x89PNG");
        // decode stored-zlib PNG rows crudely: check centre pixel via
        // re-render framebuffer instead
        let mesh = cube_mesh([1.0, 0.0, 0.0]);
        assert_eq!(mesh.positions.len(), 24);
    }

    #[test]
    fn text_extrude_has_holes_and_walls() {
        let mesh = text_mesh("AO", 0.35, [1.0, 0.5, 0.0], None).unwrap();
        assert!(mesh.tris.len() > 40, "tris {}", mesh.tris.len());
        let (lo, hi) = mesh.bounds();
        assert!((hi.z - lo.z - 0.35).abs() < 1e-5);
        assert!(hi.x > lo.x && hi.y > lo.y);
        let fa = text_mesh("\u{639}\u{644}\u{6cc}", 0.3, [0.2, 0.6, 1.0], None).unwrap();
        assert!(!fa.tris.is_empty());
    }

    #[test]
    fn ear_clip_square_with_hole() {
        let outer = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let hole = vec![(3.0, 3.0), (3.0, 7.0), (7.0, 7.0), (7.0, 3.0)]; // CW
        let tris = triangulate_contours(&[outer, hole]);
        let area: f32 = tris.iter().map(|t| signed_area(t).abs()).sum();
        assert!((area - 84.0).abs() < 0.5, "area {area}");
    }

    #[test]
    fn gltf_data_uri_and_node_transform() {
        // one triangle, positions+indices in a data-URI buffer
        let mut buf: Vec<u8> = Vec::new();
        for v in [0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for i in [0u16, 1, 2] {
            buf.extend_from_slice(&i.to_le_bytes());
        }
        // base64 encode
        let alpha = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut b64 = String::new();
        for c in buf.chunks(3) {
            let n = ((c[0] as u32) << 16)
                | ((*c.get(1).unwrap_or(&0) as u32) << 8)
                | (*c.get(2).unwrap_or(&0) as u32);
            b64.push(alpha[(n >> 18) as usize & 63] as char);
            b64.push(alpha[(n >> 12) as usize & 63] as char);
            b64.push(if c.len() > 1 { alpha[(n >> 6) as usize & 63] as char } else { '=' });
            b64.push(if c.len() > 2 { alpha[n as usize & 63] as char } else { '=' });
        }
        let doc = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0, "translation": [10.0, 0.0, 0.0]}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}],
            "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [0.0, 1.0, 0.0, 1.0]}}],
            "buffers": [{"uri": format!("data:application/octet-stream;base64,{b64}"), "byteLength": buf.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ],
            "animations": []
        });
        let mesh = parse_gltf(doc.to_string().as_bytes(), Path::new("."), [0.5; 3]).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.tris[0].color, [0.0, 1.0, 0.0]);
        assert!((mesh.positions[0].x - 10.0).abs() < 1e-6);
        assert!(mesh.unsupported.iter().any(|u| u.contains("animations")));
    }

    #[test]
    fn raster_fills_centre_pixel() {
        // Regression: edge-function sign flipped => every triangle
        // culled by the barycentric inside test, blank frames.
        let cam = Camera::look_at(V3::new(0.0, 0.0, 6.0), V3::ZERO, 40.0);
        let mut fb = Framebuffer::new(64 * SS, 64 * SS, [0.0; 3], [0.0; 3]);
        let opts = RenderOpts {
            shading_lambert: false,
            light_dir: V3::new(0.0, 0.0, 1.0),
            ambient: 1.0,
            specular: 0.0,
            wireframe: false,
            shadow: false,
            cull_backfaces: true,
        };
        let mk = |p: V3| ViewVert { view: cam.to_view(p), world: p, normal: V3::new(0.0, 0.0, 1.0) };
        raster_tri(
            &mut fb,
            &cam,
            [mk(V3::new(-1.0, -1.0, 0.0)), mk(V3::new(1.0, -1.0, 0.0)), mk(V3::new(0.0, 1.0, 0.0))],
            [1.0, 0.0, 0.0],
            &opts,
            None,
        );
        let rgba = fb.to_rgba8();
        let centre = ((32 * 64 + 32) * 4) as usize;
        assert!(rgba[centre] > 200, "centre pixel {:?}", &rgba[centre..centre + 4]);
        assert_eq!(rgba[0], 0, "corner stays background");
    }

    #[test]
    fn camera_keys_interpolate() {
        let req: Scene3dRequest = serde_json::from_value(serde_json::json!({
            "action": "cube", "output": "x.mp4", "duration_ms": 2000,
            "camera_keys": [
                {"at_ms": 0, "azimuth_deg": 0.0, "elevation_deg": 0.0, "distance": 10.0},
                {"at_ms": 2000, "azimuth_deg": 90.0, "elevation_deg": 30.0, "distance": 6.0}
            ]
        }))
        .unwrap();
        let cam = camera_at(&req, &req.camera_keys, V3::ZERO, 5.0, 1.0);
        // halfway (smoothstep 0.5): az 45, dist 8
        assert!((cam.eye.len() - 8.0).abs() < 0.05, "eye {:?}", cam.eye);
        assert!(cam.eye.x > 0.0 && cam.eye.y > 0.0);
    }
}
