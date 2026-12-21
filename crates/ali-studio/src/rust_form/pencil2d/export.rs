//! Export plan as data: preset sizes/caps, the single -14 LUFS
//! audio track, and an ffmpeg command that is recorded, never
//! executed. MP4 via ffmpeg is the only claimed renderable output;
//! GIF/APNG/AVI/WebM/image-sequence are refused `Unsupported`.
//!
//! Rust-form workflow shape only — NOT a port of Pencil2D's code
//! (GPL-2.0-only, reference only).
//!
//! DEDUP at merge: the work dir's local `ExportPreset` enum is
//! dropped. `reels` / `shorts` / `tiktok` resolve through the
//! crate's single `tools::export::lookup_preset` (1080x1920;
//! caps 90 s / 180 s / 600 s), so sizes and caps live in one
//! place. `camera-field` (the authored field, default 800x600,
//! no cap) has no `lookup_preset` equivalent and stays a local
//! name resolved against the project's camera field. Note the
//! kind for an unknown preset: `lookup_preset` refuses it as
//! `Unsupported` (opencut precedent, round 12).

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;

use super::project::PencilProject;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Mp4,
    Avi,
    Webm,
    Gif,
    Apng,
    ImageSequence,
}

/// A resolved preset: name, output size, optional duration cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPreset {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub cap_ms: Option<u64>,
}

/// Resolve a preset name. `camera-field` is the authored field
/// with no cap; every other name goes to `lookup_preset`.
pub fn resolve_preset(name: &str, camera_field: (u32, u32)) -> Result<ResolvedPreset> {
    match name {
        "camera-field" | "camera_field" | "CameraField" => Ok(ResolvedPreset {
            name: "camera-field".to_string(),
            width: camera_field.0,
            height: camera_field.1,
            cap_ms: None,
        }),
        other => {
            let preset = lookup_preset(other)?;
            Ok(ResolvedPreset {
                name: preset.name.to_string(),
                width: preset.width,
                height: preset.height,
                cap_ms: Some((preset.duration_cap_s * 1000.0) as u64),
            })
        }
    }
}

/// A plan, never media. The ffmpeg command is data and is not executed.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: String,
    pub format: ExportFormat,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_frames: u32,
    pub duration_ms: u64,
    pub audio_lufs: f64,
    pub sound_clips: Vec<String>,
    pub ffmpeg_command: String,
}

pub fn export_plan(project: &PencilProject, preset_name: &str, format: ExportFormat) -> Result<ExportPlan> {
    project.validate()?;
    if format != ExportFormat::Mp4 {
        return Err(DriverError::Unsupported(format!(
            "{format:?} export is plan-only and not proven; only MP4 via ffmpeg is claimed renderable"
        )));
    }
    let vector = project.visible_vector_layers();
    if !vector.is_empty() {
        return Err(DriverError::Unsupported(format!(
            "vector stroke rasterisation is unsupported (visible vector layer(s): {}); bitmap layers only reach a render plan",
            vector.join(", ")
        )));
    }
    if project.duration_frames() == 0 {
        return Err(DriverError::Input(
            "cannot plan an export for an empty project (0 frames)".into(),
        ));
    }
    let preset = resolve_preset(preset_name, project.camera_field)?;
    let duration_ms = project.duration_ms();
    if let Some(cap_ms) = preset.cap_ms {
        if duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "duration {duration_ms} ms exceeds the {} cap of {} s",
                preset.name,
                cap_ms / 1000
            )));
        }
    }
    let (width, height) = (preset.width, preset.height);
    let sound_clips: Vec<String> = project.sound_clips().iter().map(|c| c.path.clone()).collect();
    let ffmpeg_command = format!(
        "ffmpeg -framerate {} -i frame_%06d.png{} -vf scale={}:{} -c:v libx264 -pix_fmt yuv420p -r {} out.mp4",
        project.fps,
        if sound_clips.is_empty() { "" } else { " -i sound.wav" },
        width,
        height,
        project.fps
    );
    Ok(ExportPlan {
        preset: preset.name,
        format,
        width,
        height,
        fps: project.fps,
        duration_frames: project.duration_frames(),
        duration_ms,
        audio_lufs: -14.0,
        sound_clips,
        ffmpeg_command,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::pencil2d::project::tests::{bitmap, kf, project};
    use crate::rust_form::pencil2d::project::{DrawingKind, DrawingLayer, Layer};

    #[test]
    fn export_plan_mp4_camera_field() {
        let plan = export_plan(&project(), "camera-field", ExportFormat::Mp4).unwrap();
        assert_eq!(plan.preset, "camera-field");
        assert_eq!((plan.width, plan.height), (800, 600));
        assert_eq!(plan.audio_lufs, -14.0);
        assert_eq!(plan.sound_clips, vec!["voice.wav".to_string()]);
        assert!(plan.ffmpeg_command.contains("libx264"));
    }

    #[test]
    fn export_plan_reels_size_and_cap() {
        let plan = export_plan(&project(), "reels", ExportFormat::Mp4).unwrap();
        assert_eq!(plan.preset, "reels");
        assert_eq!((plan.width, plan.height), (1080, 1920));
        let mut long = project();
        long.layers[0] = bitmap("bg", vec![kf(0, 12 * 91, "bg.png")]);
        assert_eq!(
            export_plan(&long, "reels", ExportFormat::Mp4).unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn unknown_preset_is_unsupported_via_lookup_preset() {
        assert_eq!(
            export_plan(&project(), "4k", ExportFormat::Mp4).unwrap_err().mcp_kind(),
            "unsupported"
        );
        // The shared caps, via lookup_preset: reels 90 / shorts 180 / tiktok 600.
        assert_eq!(resolve_preset("reels", (800, 600)).unwrap().cap_ms, Some(90_000));
        assert_eq!(resolve_preset("shorts", (800, 600)).unwrap().cap_ms, Some(180_000));
        assert_eq!(resolve_preset("tiktok", (800, 600)).unwrap().cap_ms, Some(600_000));
        assert_eq!(resolve_preset("camera-field", (800, 600)).unwrap().cap_ms, None);
    }

    #[test]
    fn non_mp4_formats_are_unsupported() {
        for fmt in [ExportFormat::Gif, ExportFormat::Apng, ExportFormat::Avi, ExportFormat::Webm, ExportFormat::ImageSequence] {
            assert_eq!(
                export_plan(&project(), "camera-field", fmt).unwrap_err().mcp_kind(),
                "unsupported"
            );
        }
    }

    #[test]
    fn visible_vector_layer_blocks_export_hidden_does_not() {
        let mut p = project();
        p.layers.push(Layer::Drawing(
            DrawingLayer::new("ink", DrawingKind::Vector, vec![kf(0, 12, "ink.png")]).unwrap(),
        ));
        assert_eq!(
            export_plan(&p, "camera-field", ExportFormat::Mp4).unwrap_err().mcp_kind(),
            "unsupported"
        );
        if let Layer::Drawing(d) = p.layers.last_mut().unwrap() {
            d.visible = false;
        }
        assert!(export_plan(&p, "camera-field", ExportFormat::Mp4).is_ok());
    }
}
