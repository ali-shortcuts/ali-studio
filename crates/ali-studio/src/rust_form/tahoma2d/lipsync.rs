//! Lipsync-script plan — Tahoma2D delta. The script is data only
//! (caller-supplied UTF-8 path + mouth-shape cues). Generation and
//! transcription are refused; no recogniser or other tool is invoked.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptEncoding {
    Utf8,
    /// Recorded so it can be refused by name, never silently transcoded.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LipsyncCue {
    pub frame: u32,
    /// Caller-supplied mouth-shape label (e.g. "A", "O", "rest").
    pub mouth_shape: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LipsyncPlan {
    pub audio_path: String,
    pub script_path: String,
    pub encoding: ScriptEncoding,
    pub cues: Vec<LipsyncCue>,
}

impl LipsyncPlan {
    pub fn new(
        audio_path: impl Into<String>,
        script_path: impl Into<String>,
        encoding: ScriptEncoding,
        cues: Vec<LipsyncCue>,
        frame_count: u32,
    ) -> Result<Self> {
        let plan = Self {
            audio_path: audio_path.into(),
            script_path: script_path.into(),
            encoding,
            cues,
        };
        plan.validate(frame_count)?;
        Ok(plan)
    }

    pub fn validate(&self, frame_count: u32) -> Result<()> {
        if self.audio_path.trim().is_empty() {
            return Err(DriverError::Input(
                "lipsync audio path must not be empty".into(),
            ));
        }
        if self.script_path.trim().is_empty() {
            return Err(DriverError::Input(
                "lipsync script path must not be empty".into(),
            ));
        }
        if self.encoding != ScriptEncoding::Utf8 {
            return Err(DriverError::Input(
                "lipsync script must be explicit UTF-8; other encodings refused, not transcoded"
                    .into(),
            ));
        }
        let mut prev: Option<u32> = None;
        for cue in &self.cues {
            if cue.mouth_shape.trim().is_empty() {
                return Err(DriverError::Input("mouth shape must not be empty".into()));
            }
            if cue.frame >= frame_count {
                return Err(DriverError::Input(format!(
                    "lipsync cue frame {} outside scene frame range 0..{frame_count}",
                    cue.frame
                )));
            }
            if let Some(p) = prev {
                if cue.frame <= p {
                    return Err(DriverError::Input(
                        "lipsync cues must be sorted with unique frames".into(),
                    ));
                }
            }
            prev = Some(cue.frame);
        }
        Ok(())
    }

    /// Mouth shape at `frame`: last cue at or before it (hold, never morph).
    /// Pure function of frame; `None` before the first cue.
    pub fn mouth_at(&self, frame: u32) -> Option<&str> {
        self.cues
            .iter()
            .rev()
            .find(|c| c.frame <= frame)
            .map(|c| c.mouth_shape.as_str())
    }

    pub fn generate_script(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "lipsync generation refused: script is caller-supplied data only; no recogniser invoked".into(),
        ))
    }

    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe refused: no speech model weights in Ali Studio".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> LipsyncPlan {
        LipsyncPlan::new(
            "voice.wav",
            "lipsync.txt",
            ScriptEncoding::Utf8,
            vec![
                LipsyncCue {
                    frame: 0,
                    mouth_shape: "rest".into(),
                },
                LipsyncCue {
                    frame: 12,
                    mouth_shape: "A".into(),
                },
                LipsyncCue {
                    frame: 24,
                    mouth_shape: "O".into(),
                },
            ],
            48,
        )
        .unwrap()
    }

    #[test]
    fn mouth_holds_between_cues() {
        let p = plan();
        assert_eq!(p.mouth_at(0), Some("rest"));
        assert_eq!(p.mouth_at(11), Some("rest"));
        assert_eq!(p.mouth_at(12), Some("A"));
        assert_eq!(p.mouth_at(47), Some("O"));
    }

    #[test]
    fn validation_refuses_bad_cues_and_encoding() {
        assert_eq!(
            LipsyncPlan::new("a.wav", "s.txt", ScriptEncoding::Other, vec![], 48)
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        assert!(LipsyncPlan::new(
            "a.wav",
            "s.txt",
            ScriptEncoding::Utf8,
            vec![LipsyncCue {
                frame: 48,
                mouth_shape: "A".into()
            }],
            48
        )
        .is_err());
        assert!(LipsyncPlan::new(
            "a.wav",
            "s.txt",
            ScriptEncoding::Utf8,
            vec![
                LipsyncCue {
                    frame: 12,
                    mouth_shape: "A".into()
                },
                LipsyncCue {
                    frame: 12,
                    mouth_shape: "O".into()
                },
            ],
            48
        )
        .is_err());
        assert!(LipsyncPlan::new("", "s.txt", ScriptEncoding::Utf8, vec![], 48).is_err());
    }

    #[test]
    fn generation_and_transcribe_refused() {
        let p = plan();
        assert_eq!(p.generate_script().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
    }
}
