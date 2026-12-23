//! Remotion Lane B adapter — Rust-form design for Ali Studio.
//!
//! Original Rust code written for Ali Studio. It does NOT copy, import,
//! or execute any Remotion code. It defines the *contract* between a
//! Remotion composition and Ali Studio's Timeline v0.2 + FFmpeg engine,
//! and it enforces the licence gate.
//!
//! Facts this design rests on (verified 2026-12-02 from the public
//! Remotion License at raw.githubusercontent.com/remotion-dev/remotion
//! /main/LICENSE.md and remotion.dev/docs/license/faq + /pricing):
//! - Remotion is SOURCE-AVAILABLE under the Remotion License, NOT an
//!   OSI open-source licence. Free License: individual, for-profit
//!   organisation of up to 3 people, non-profit, or evaluating before
//!   commercial use. Above that a Company License is required
//!   (Creators $25/mo/seat; Automators $0.01/render, $100/mo minimum).
//! - Copying or modifying Remotion code to sell, rent, license,
//!   relicense or sublicense your own derivative of Remotion is NOT
//!   allowed. So Ali Studio must NEVER vendor or re-implement Remotion
//!   itself — Lane B invokes the installed Remotion CLI/renderer as a
//!   subprocess (or refuses), and only the *rendered frames/video*
//!   enter Ali Studio as an ordinary clip.
//! - No functionality difference between Free and Company License.
//! - Remotion 5.0 will change the licence slightly (telemetry becomes
//!   mandatory for Company License holders).
//! - Render contract (remotion.dev docs, @remotion/renderer v4):
//!   `getCompositions(serveUrl)` -> list; `selectComposition()` ->
//!   one composition; `renderMedia({composition, serveUrl, codec,
//!   outputLocation, inputProps, ...})` = renderFrames (Puppeteer /
//!   headless Chrome, one PNG per frame) + stitchFramesToVideo
//!   (FFmpeg, baked into @remotion/renderer since v4.0).
//!   A composition is: id, width, height, fps, durationInFrames,
//!   defaultProps, and a React component. Inside the component,
//!   `useCurrentFrame()` makes pixels a pure function of the frame —
//!   the same seek-by-frame contract as Ali Studio Lane A.
//! - Node 16+ required (v4); Windows/macOS/Linux; FFmpeg is baked in.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::path::PathBuf;

/// Who is using Remotion, for the licence gate. Ali Studio must ask
/// the owner once and record the answer; it must never be guessed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LicenseEligibility {
    /// Individual, any use (personal or commercial).
    Individual,
    /// For-profit organisation with up to 3 people in total.
    SmallTeam3,
    /// Non-profit / not-for-profit organisation.
    NonProfit,
    /// Evaluating whether Remotion fits; not yet used commercially.
    Evaluating,
    /// For-profit organisation of 4+ people — Company License needed.
    Company4Plus,
}

impl LicenseEligibility {
    /// Free License covers the first four; Company4Plus needs a paid
    /// Company License before ANY Remotion render may run.
    pub fn free_license_eligible(&self) -> bool {
        !matches!(self, LicenseEligibility::Company4Plus)
    }
}

/// The licence gate. Returns Ok(()) only when the owner has declared
/// an eligibility AND (for Company4Plus) a Company License key is
/// present. `eligibility: None` = never declared -> refuse, never guess.
pub fn licence_gate(
    eligibility: Option<&LicenseEligibility>,
    company_license_key_present: bool,
) -> Result<()> {
    let Some(e) = eligibility else {
        return Err(DriverError::Unsupported(
            "Remotion licence eligibility not declared by the owner; \
             Lane B is gated until the owner declares it (individual / \
             <=3 people / non-profit / evaluating / company 4+)"
                .to_string(),
        ));
    };
    if e.free_license_eligible() {
        Ok(())
    } else if company_license_key_present {
        // Company4Plus with a Company License key set.
        Ok(())
    } else {
        Err(DriverError::Unsupported(
            "Company License required (for-profit organisation of \
             4+ people); no Company License key is set"
                .to_string(),
        ))
    }
}

/// A Remotion composition, as returned by `getCompositions()` /
/// `selectComposition()`. The React component itself is NOT modelled
/// here — Rust never executes React. The component lives in the
/// Remotion project directory and is rendered by Remotion itself.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RemotionComposition {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub fps: i32,
    /// Total length, in frames. Remotion's own unit.
    pub duration_in_frames: i64,
    /// Codec for the final file, e.g. "h264" | "h265" | "vp8" | "vp9".
    pub codec: String,
    /// Directory of the Remotion project (contains remotion.config /
    /// src/RemotionRoot). Used only as the subprocess working dir.
    pub project_dir: PathBuf,
}

impl RemotionComposition {
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err(DriverError::Input("composition id is empty".to_string()));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input(format!(
                "composition {} has zero size {}x{}",
                self.id, self.width, self.height
            )));
        }
        if self.fps <= 0 {
            return Err(DriverError::Input(format!(
                "composition {} fps must be > 0, got {}",
                self.id, self.fps
            )));
        }
        if self.duration_in_frames <= 0 {
            return Err(DriverError::Input(format!(
                "composition {} duration_in_frames must be > 0, got {}",
                self.id, self.duration_in_frames
            )));
        }
        match self.codec.as_str() {
            "h264" | "h265" | "vp8" | "vp9" | "prores" | "gif" => Ok(()),
            other => Err(DriverError::Unsupported(format!(
                "codec {other} is not in Ali Studio's Lane B set \
                 (h264/h265/vp8/vp9/prores/gif)"
            ))),
        }
    }

    /// Duration in seconds, derived from frames / fps. Never stored.
    pub fn duration_seconds(&self) -> f64 {
        self.duration_in_frames as f64 / self.fps as f64
    }

    /// Frame number for a time in seconds (rounded to nearest frame),
    /// the same quantisation Ali Studio's RationalTime uses.
    pub fn frame_at_seconds(&self, seconds: f64) -> Result<i64> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(DriverError::Input(format!(
                "seconds must be finite and >= 0, got {seconds}"
            )));
        }
        let frame = (seconds * self.fps as f64).round() as i64;
        if frame >= self.duration_in_frames {
            return Err(DriverError::Input(format!(
                "{seconds}s is past the end of composition {} ({} frames)",
                self.id, self.duration_in_frames
            )));
        }
        Ok(frame)
    }
}

/// What Remotion renders, in Ali Studio terms. Lane B has exactly two
/// shapes, and the adapter must pick one up front:
/// - Frames: renderFrames -> one PNG per frame (for frame checks).
/// - Media: renderMedia -> one finished video file (the normal path).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LaneBOutput {
    /// A directory of frame images, one per frame, for verification.
    FramesDir(PathBuf),
    /// The finished video file (MP4/WebM/MOV) from renderMedia.
    MediaFile(PathBuf),
}

/// A planned Lane B render: everything the Rust side needs to invoke
/// Remotion once and then treat the result as an Ali Studio clip.
/// Nothing here executes React or Remotion — `execute()` is a
/// subprocess call the merge step wires to `npx remotion render`.
#[derive(Debug, Clone)]
pub struct LaneBPlan {
    pub composition: RemotionComposition,
    /// The command the merge step will run (recorded, not executed
    /// here): `npx remotion render <project> <id> <out>`.
    pub command: Vec<String>,
    pub output: LaneBOutput,
    /// Frame-check requirement: at least one rendered frame must be
    /// verified (ffprobe / frame hash) before the clip is trusted.
    pub frame_check_required: bool,
}

impl LaneBPlan {
    /// Build the plan. Refuses when the licence gate fails, when the
    /// composition is invalid, or when the output path is unusable.
    /// `remotion_available` is a caller-supplied probe result
    /// (e.g. `npx remotion --version` exit 0) — never assumed.
    pub fn new(
        composition: RemotionComposition,
        eligibility: Option<&LicenseEligibility>,
        company_license_key_present: bool,
        remotion_available: bool,
        output: LaneBOutput,
    ) -> Result<Self> {
        licence_gate(eligibility, company_license_key_present)?;
        composition.validate()?;
        if !remotion_available {
            return Err(DriverError::MissingTool(
                "Remotion CLI not found (npx remotion --version failed); \
                 install the Remotion project tooling first"
                    .to_string(),
            ));
        }
        let out_path = match &output {
            LaneBOutput::FramesDir(p) | LaneBOutput::MediaFile(p) => p,
        };
        if out_path.as_os_str().is_empty() {
            return Err(DriverError::Input("output path is empty".to_string()));
        }
        let command = vec![
            "npx".to_string(),
            "remotion".to_string(),
            "render".to_string(),
            composition.project_dir.to_string_lossy().into_owned(),
            composition.id.clone(),
            out_path.to_string_lossy().into_owned(),
        ];
        Ok(Self {
            composition,
            command,
            output,
            frame_check_required: true,
        })
    }

    /// Map the planned render onto Ali Studio Timeline v0.2, in
    /// numbers only (the merge step builds the real `Timeline`):
    /// ONE video track, ONE clip, whose source is the rendered media
    /// file, source_range = the whole composition (0..duration), at
    /// the composition's fps. Positions are derived, never stored.
    /// Returns (fps, total_frames, clip_start_frame, clip_frames).
    pub fn to_timeline_shape(&self) -> Result<(i32, i64, i64, i64)> {
        match &self.output {
            LaneBOutput::MediaFile(_) => Ok((
                self.composition.fps,
                self.composition.duration_in_frames,
                0,
                self.composition.duration_in_frames,
            )),
            // A frames directory is not a clip yet — it must first be
            // stitched (renderMedia / stitchFramesToVideo) into media.
            LaneBOutput::FramesDir(_) => Err(DriverError::Unsupported(
                "frames directory is not a Timeline clip yet; stitch it \
                 to media first (renderMedia / stitchFramesToVideo)"
                    .to_string(),
            )),
        }
    }
}

/// Remotion features that Lane B must NOT silently absorb. Each maps
/// to an honest refusal, with the reason, so the merge step never
/// guesses.
pub fn unsupported_feature(feature: &str) -> DriverError {
    DriverError::Unsupported(match feature {
        "react-execution" => "Rust cannot execute a React component; \
             Remotion renders it (Node + headless Chrome)"
            .to_string(),
        "lambda" | "cloudrun" | "vercel" => format!(
            "cloud rendering ({feature}) needs a paid cloud setup and a \
             Company License; Lane B is local-only"
        ),
        "transitions" => "Remotion transitions (@remotion/transitions) \
             have no Timeline v0.2 equivalent yet; Ali Studio render \
             refuses transitions"
            .to_string(),
        "audio-tracks" => "Remotion audio mixing has no Ali Studio \
             audio-track mixer yet; render with audio muted or refuse"
            .to_string(),
        "player-embed" => "the <Player> component is a browser preview, \
             not a render path; Ali Studio has no GUI player"
            .to_string(),
        other => format!("Remotion feature {other} is not mapped to Ali Studio yet"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp() -> RemotionComposition {
        RemotionComposition {
            id: "Main".to_string(),
            width: 1920,
            height: 1080,
            fps: 30,
            duration_in_frames: 300,
            codec: "h264".to_string(),
            project_dir: PathBuf::from("/tmp/remotion-demo"),
        }
    }

    #[test]
    fn gate_free_eligible_passes() {
        for e in [
            LicenseEligibility::Individual,
            LicenseEligibility::SmallTeam3,
            LicenseEligibility::NonProfit,
            LicenseEligibility::Evaluating,
        ] {
            assert!(licence_gate(Some(&e), false).is_ok(), "{e:?}");
        }
    }

    #[test]
    fn gate_undeclared_refuses() {
        assert!(matches!(
            licence_gate(None, false),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn gate_company_needs_key() {
        assert!(matches!(
            licence_gate(Some(&LicenseEligibility::Company4Plus), false),
            Err(DriverError::Unsupported(_))
        ));
        assert!(licence_gate(Some(&LicenseEligibility::Company4Plus), true).is_ok());
    }

    #[test]
    fn composition_duration_and_frame_math() {
        let c = comp();
        assert!(c.validate().is_ok());
        assert!((c.duration_seconds() - 10.0).abs() < 1e-9);
        assert_eq!(c.frame_at_seconds(0.0).unwrap(), 0);
        assert_eq!(c.frame_at_seconds(5.0).unwrap(), 150);
        assert!(c.frame_at_seconds(10.0).is_err());
    }

    #[test]
    fn composition_bad_inputs_refused() {
        let mut c = comp();
        c.fps = 0;
        assert!(matches!(c.validate(), Err(DriverError::Input(_))));
        let mut c = comp();
        c.codec = "av1".to_string();
        assert!(matches!(c.validate(), Err(DriverError::Unsupported(_))));
        let mut c = comp();
        c.duration_in_frames = 0;
        assert!(matches!(c.validate(), Err(DriverError::Input(_))));
    }

    #[test]
    fn plan_requires_gate_and_tool() {
        // No eligibility declared -> gate refuses before anything else.
        assert!(matches!(
            LaneBPlan::new(
                comp(),
                None,
                false,
                true,
                LaneBOutput::MediaFile(PathBuf::from("/tmp/out.mp4")),
            ),
            Err(DriverError::Unsupported(_))
        ));
        // Eligible but Remotion not installed -> MissingTool.
        assert!(matches!(
            LaneBPlan::new(
                comp(),
                Some(&LicenseEligibility::Individual),
                false,
                false,
                LaneBOutput::MediaFile(PathBuf::from("/tmp/out.mp4")),
            ),
            Err(DriverError::MissingTool(_))
        ));
    }

    #[test]
    fn plan_happy_path_and_timeline_shape() {
        let plan = LaneBPlan::new(
            comp(),
            Some(&LicenseEligibility::SmallTeam3),
            false,
            true,
            LaneBOutput::MediaFile(PathBuf::from("/tmp/out.mp4")),
        )
        .unwrap();
        assert_eq!(plan.command[0], "npx");
        assert_eq!(plan.command[4], "Main");
        assert!(plan.frame_check_required);
        assert_eq!(plan.to_timeline_shape().unwrap(), (30, 300, 0, 300));
    }

    #[test]
    fn frames_dir_is_not_a_clip_yet() {
        let plan = LaneBPlan::new(
            comp(),
            Some(&LicenseEligibility::Individual),
            false,
            true,
            LaneBOutput::FramesDir(PathBuf::from("/tmp/frames")),
        )
        .unwrap();
        assert!(matches!(
            plan.to_timeline_shape(),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn unsupported_features_are_named() {
        for f in [
            "react-execution",
            "lambda",
            "transitions",
            "audio-tracks",
            "player-embed",
        ] {
            let e = unsupported_feature(f);
            assert!(matches!(e, DriverError::Unsupported(_)), "{f}");
        }
    }
}

impl LicenseEligibility {
    /// Parse an eligibility name. Anything else is an Input error —
    /// eligibility is never guessed.
    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "individual" => Ok(LicenseEligibility::Individual),
            "small-team-3" | "small_team_3" | "<=3" => Ok(LicenseEligibility::SmallTeam3),
            "non-profit" | "nonprofit" => Ok(LicenseEligibility::NonProfit),
            "evaluating" => Ok(LicenseEligibility::Evaluating),
            "company-4-plus" | "company4plus" | "4+" => Ok(LicenseEligibility::Company4Plus),
            other => Err(DriverError::Input(format!(
                "unknown Remotion eligibility {other:?} \
                 (individual | small-team-3 | non-profit | evaluating | company-4-plus)"
            ))),
        }
    }
}

/// Request for a one-shot Remotion Lane B render (CLI / VideoEngine
/// wrapper). The licence gate runs first: eligibility must be
/// declared by the owner (never guessed), and a for-profit
/// organisation of 4+ people needs a Company License key. Then the
/// Remotion CLI is probed (`npx remotion --version`); while it is
/// not installed the run refuses `MissingTool`. No real Remotion
/// render has run in this VM — this returns the plan only.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RemotionRequest {
    pub composition: RemotionComposition,
    /// Declared eligibility, or None (refused: never guessed).
    #[serde(default)]
    pub eligibility: Option<String>,
    #[serde(default)]
    pub company_license_key_present: bool,
    pub output: LaneBOutput,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

/// Result of a Remotion Lane B plan.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RemotionResult {
    pub command: Vec<String>,
    pub output: LaneBOutput,
    pub duration_seconds: f64,
    /// Timeline v0.2 shape (fps, total_frames, clip_start_frame,
    /// clip_frames) — None for a frames directory, which is not a
    /// clip until it is stitched to media.
    pub timeline_shape: Option<(i32, i64, i64, i64)>,
    pub frame_check_required: bool,
}

/// Probe whether the Remotion CLI is installed, without running a
/// render: `npx remotion --version` must exit 0 within 30 s.
/// npx may try to fetch Remotion when it is absent; offline that
/// fails fast and the result is simply "not installed".
fn remotion_available() -> bool {
    let npx = crate::driver_common::find_on_path("npx")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "npx".to_string());
    match crate::driver_common::run_with_timeout(
        &npx,
        &["remotion".to_string(), "--version".to_string()],
        None,
        30,
        None,
    ) {
        Ok((0, _, _)) => true,
        _ => false,
    }
}

/// Build the Lane B plan: licence gate -> composition validation
/// -> Remotion availability probe -> plan. The plan's command is
/// recorded, never executed here.
pub fn run_remotion_render(req: RemotionRequest) -> Result<RemotionResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "remotion-render", req.execute_real,
        "Remotion Lane B is licence-gated (source-available); render never executed here")?;
    let eligibility = match &req.eligibility {
        Some(name) => Some(LicenseEligibility::from_name(name)?),
        None => None,
    };
    let plan = LaneBPlan::new(
        req.composition.clone(),
        eligibility.as_ref(),
        req.company_license_key_present,
        remotion_available(),
        req.output.clone(),
    )?;
    let timeline_shape = plan.to_timeline_shape().ok();
    Ok(RemotionResult {
        command: plan.command,
        output: plan.output,
        duration_seconds: plan.composition.duration_seconds(),
        timeline_shape,
        frame_check_required: plan.frame_check_required,
    })
}
