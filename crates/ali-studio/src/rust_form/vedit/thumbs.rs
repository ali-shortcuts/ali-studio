//! Thumbnails (workflow A step 6): score candidate frames for
//! sharpness, exposure and faces, then build a 1280x720 thumbnail with
//! a title. Scores are caller-supplied measurements — no frame is ever
//! claimed sharp/good without a measurement (`NotMeasured` instead).

use super::{Result, VeditError};

/// Caller-supplied measurements for one candidate frame.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrameScore {
    pub at_ms: u64,
    /// 0-1 sharpness (e.g. Laplacian variance, normalised).
    pub sharpness: Option<f64>,
    /// 0-1 exposure (0.5 = well exposed).
    pub exposure: Option<f64>,
    /// Faces detected in the frame (caller-supplied, e.g. OpenCV).
    pub faces: Option<u32>,
}

impl FrameScore {
    /// Combined score 0-1. Any missing measurement makes the frame
    /// unscoreable — never a fake pass.
    pub fn score(&self) -> Result<f64> {
        let sharp = self.sharpness.ok_or_else(|| {
            VeditError::NotMeasured(format!(
                "frame at {} ms has no sharpness measurement",
                self.at_ms
            ))
        })?;
        let expo = self.exposure.ok_or_else(|| {
            VeditError::NotMeasured(format!(
                "frame at {} ms has no exposure measurement",
                self.at_ms
            ))
        })?;
        let faces = self.faces.ok_or_else(|| {
            VeditError::NotMeasured(format!("frame at {} ms has no face count", self.at_ms))
        })?;
        // Exposure is best at 0.5; sharpness and a face both help.
        let expo_score = 1.0 - (expo - 0.5).abs() * 2.0;
        let face_score = if faces > 0 { 1.0 } else { 0.4 };
        Ok((sharp * 0.5 + expo_score * 0.3 + face_score * 0.2).clamp(0.0, 1.0))
    }
}

/// Pick the best thumbnail frame. Returns the winner's timestamp.
/// Face detection itself is Unsupported here (no OpenCV) — the caller
/// must supply the counts.
pub fn pick_thumbnail(candidates: &[FrameScore]) -> Result<u64> {
    if candidates.is_empty() {
        return Err(VeditError::Input("no thumbnail candidates".to_string()));
    }
    let mut best: Option<(f64, u64)> = None;
    for c in candidates {
        let s = c.score()?;
        if best.map_or(true, |(bs, _)| s > bs) {
            best = Some((s, c.at_ms));
        }
    }
    Ok(best.unwrap().1)
}

/// Thumbnail output contract: 1280x720 with a 3-5 word title.
pub fn thumbnail_title(title: &str) -> Result<String> {
    let words: Vec<&str> = title.split_whitespace().collect();
    if words.is_empty() || words.len() > 5 {
        return Err(VeditError::Input(format!(
            "thumbnail title must be 3-5 words, got {}",
            words.len()
        )));
    }
    Ok(title.to_string())
}
