//! Licence notes for engine integration. Engineering summary, not
//! legal advice; the coordinator/user should confirm before any
//! public release that bundles an engine binary.
//!
//! The load-bearing design decision in this crate: **subprocess
//! only, no linking.** The unified binary never links libavcodec /
//! libavformat / Blender code, and no engine source is copied in.
//! Engines are separate programs the user (or a licence-compliant
//! bundle) provides, invoked through argv like any other tool.
//! That is the standard "mere aggregation / separate program"
//! posture and keeps the unified tool's own licence (MIT OR
//! Apache-2.0) from being forced by the engines' copyleft, provided
//! distribution rules for any bundled binary itself are honoured.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LicenceNote {
    pub engine: String,
    pub licence: String,
    pub how_we_use_it: String,
    pub bundling_rule: String,
    pub detected_build_note: String,
}

pub fn licence_notes() -> Vec<LicenceNote> {
    let mut notes = vec![
        LicenceNote {
            engine: "ffmpeg / ffprobe".into(),
            licence: "LGPL-2.1-or-later for a plain build; GPL-2.0-or-later when built with \
                      --enable-gpl components (libx264, libx265, ...); non-redistributable \
                      when built with --enable-nonfree. The exact licence is a property of \
                      the specific binary, which is why detection classifies the build \
                      from its own configuration line."
                .into(),
            how_we_use_it: "Separate subprocess via argv only. No libav* linking, no copied \
                            source, no plugin loading. Output media files are the user's."
                .into(),
            bundling_rule: "Prefer detecting a user/system ffmpeg. If bundling: ship an \
                            LGPL build (no GPL components — note: then no libx264; use \
                            native encoders such as mpeg4/aac or OpenH264 where available) \
                            with licence text + source offer, OR ship a GPL build and \
                            comply with GPL for that binary (licence text, corresponding \
                            source). Never bundle a --enable-nonfree build. Keep the \
                            engine in engines/ as a clearly separate program."
                .into(),
            detected_build_note: "Filled from detection at runtime; see DetectionReport."
                .into(),
        },
        LicenceNote {
            engine: "blender".into(),
            licence: "GPL-2.0-or-later (Blender as a whole). Python scripts that use the \
                      bpy API are, per Blender's own guidance, generally treated as \
                      needing GPL-compatible licensing when distributed as add-ons; \
                      scripts generated at runtime on the user's machine for the \
                      user's own render are the user's files."
                .into(),
            how_we_use_it: "Separate headless subprocess (`blender -b -P script.py`). No \
                            linking against Blender libraries, no embedded Python, no \
                            copied Blender source. Generated scripts are plain files the \
                            user can inspect."
                .into(),
            bundling_rule: "Do not bundle Blender into the unified installer without a \
                            deliberate GPL-compliance decision (it is also ~300 MB+). \
                            Detect a user-installed Blender; if absent, offer the \
                            generated script + install guidance and label rendering \
                            unproven. If ever bundled, ship it unmodified with GPL text \
                            and source offer as a separate program."
                .into(),
            detected_build_note: "Filled from detection at runtime; see DetectionReport."
                .into(),
        },
    ];
    // Wave 20: every other external engine the media surface can
    // touch gets its note from the single licence-label registry
    // (wave20::licence_labels) so labels cannot drift apart.
    for label in crate::wave20::licence_labels() {
        if matches!(label.id.as_str(), "ffmpeg" | "ffprobe" | "blender") {
            continue;
        }
        notes.push(LicenceNote {
            engine: label.name.clone(),
            licence: label.licence.clone(),
            how_we_use_it: format!(
                "execution: {}; subprocess only where used, never linked, no copied source",
                label.execution
            ),
            bundling_rule: label.bundling_rule.clone(),
            detected_build_note: format!("licence label id: {}", label.id),
        });
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_cover_both_engines_and_no_linking() {
        let notes = licence_notes();
        // ffmpeg + blender detailed notes + wave20 registry rows
        // (whisper.cpp, faster-whisper, yt-dlp, Remotion, ...).
        assert!(notes.len() >= 8, "{}", notes.len());
        assert!(notes.iter().any(|n| n.engine.contains("whisper.cpp")));
        assert!(notes.iter().any(|n| n.engine.contains("Remotion")));
        for n in &notes {
            assert!(n.how_we_use_it.contains("subprocess"), "{}", n.engine);
            assert!(!n.bundling_rule.is_empty());
        }
        assert!(notes[0].licence.contains("LGPL") && notes[0].licence.contains("GPL"));
        assert!(notes[1].licence.contains("GPL"));
    }
}
