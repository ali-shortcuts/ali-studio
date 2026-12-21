//! Effect strips: transitions, filters, compositing, generators.
//!
//! From the Blender 5.3 Manual: "Effect Strips are special strips in the
//! Video Sequencer that generate or modify the visual output based on
//! other strips in the timeline. Unlike regular media strips, they do not
//! represent source footage. Instead, they apply operations such as
//! transitions, filters, compositing, or procedural generation."
//!
//! - Single-input effects modify one strip (Speed, Glow, Gaussian Blur,
//!   Transform, Compositor).
//! - Dual-input effects combine two strips (Cross, Gamma Cross, Add,
//!   Subtract, Multiply, Alpha Over/Under, Over Drop, Wipe).
//! - Generator effects create new content without an input strip (Color,
//!   Text).
//! - "Effect Strips are non-destructive and can be adjusted at any time."
//!   An effect strip's frame location and duration depend on its source
//!   strips — moving a source moves the effect.
//!
//! The effect-type list below also matches the `sequencer_prop_effect_types`
//! enum in Blender's own `sequencer_edit.c` (CROSS, ADD, SUBTRACT,
//! ALPHA_OVER, ALPHA_UNDER, GAMMA_CROSS, MULTIPLY, OVER_DROP, WIPE, GLOW,
//! TRANSFORM, COLOR, SPEED, MULTICAM, GAUSSIAN_BLUR, COMPOSITOR).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::Frame;

/// One effect-strip type from the VSE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectKind {
    /// Crossfade between two strips. Dual input.
    Cross,
    /// Gamma-corrected crossfade. Dual input.
    GammaCross,
    /// Add the two inputs. Dual input.
    Add,
    /// Subtract the second input from the first. Dual input.
    Subtract,
    /// Multiply the two inputs. Dual input.
    Multiply,
    /// Composite the second input over the first using alpha. Dual input.
    AlphaOver,
    /// Composite the first input under the second using alpha. Dual input.
    AlphaUnder,
    /// Alpha Over Drop. Dual input.
    OverDrop,
    /// Wipe transition between two strips. Dual input.
    Wipe,
    /// Glow filter. Single input.
    Glow,
    /// Gaussian blur filter. Single input.
    GaussianBlur,
    /// Scale / rotate / translate a strip. Single input.
    Transform,
    /// Solid colour background. Generator (no input).
    Color,
    /// Title text. Generator (no input).
    Text,
    /// Speed / retime control. Single input.
    Speed,
    /// Multicam selector. Multiple inputs.
    Multicam,
    /// Compositor node-tree effect (Blender 5.2+). Single input.
    Compositor,
}

impl EffectKind {
    /// How many source strips this effect needs: 0 = generator, 1 =
    /// single-input, 2 = dual-input. Multicam needs 2 or more.
    pub fn input_count(self) -> (usize, usize) {
        match self {
            EffectKind::Color | EffectKind::Text => (0, 0),
            EffectKind::Glow
            | EffectKind::GaussianBlur
            | EffectKind::Transform
            | EffectKind::Speed
            | EffectKind::Compositor => (1, 1),
            EffectKind::Cross
            | EffectKind::GammaCross
            | EffectKind::Add
            | EffectKind::Subtract
            | EffectKind::Multiply
            | EffectKind::AlphaOver
            | EffectKind::AlphaUnder
            | EffectKind::OverDrop
            | EffectKind::Wipe => (2, 2),
            EffectKind::Multicam => (2, usize::MAX),
        }
    }

    /// Whether this effect is a transition between two clips.
    pub fn is_transition(self) -> bool {
        matches!(
            self,
            EffectKind::Cross | EffectKind::GammaCross | EffectKind::Wipe
        )
    }
}

/// Where an effect is routed inside Ali Studio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Ali Studio can do this with its own engine. The `op` names the
    /// Ali Studio operation (CLI / MCP tool) that performs it.
    AliStudioOp { op: &'static str },
    /// Cannot be done in Ali Studio. The message says why, honestly.
    Refused { reason: String },
}

/// Route one effect kind to Ali Studio.
///
/// - Cross -> the Agent Y cross-dissolve render (`render` with a
///   `cross_dissolve` transition between two clips).
/// - Transform -> the overlay plan (`overlay` drawtext/transform shape).
/// - Text -> the text overlay (`overlay`, drawtext only).
/// - Color -> a colour-background clip in the render plan.
/// - Speed with factor 1.0 -> a no-op (Ali Studio refuses speed != 1.0,
///   so any other factor is refused here too).
/// - Everything else (GammaCross, Add, Subtract, Multiply, AlphaOver,
///   AlphaUnder, OverDrop, Wipe, Glow, GaussianBlur, Multicam,
///   Compositor) -> `Refused`: Ali Studio has no compositor / colour /
///   blur / wipe driver, and a wipe is not a cross-dissolve.
pub fn route_effect(kind: EffectKind, speed_factor: Option<f64>) -> Route {
    match kind {
        EffectKind::Cross => Route::AliStudioOp { op: "render (cross_dissolve)" },
        EffectKind::Transform => Route::AliStudioOp { op: "overlay" },
        EffectKind::Text => Route::AliStudioOp { op: "overlay (drawtext)" },
        EffectKind::Color => Route::AliStudioOp { op: "render (colour clip)" },
        EffectKind::Speed => match speed_factor {
            Some(f) if (f - 1.0).abs() < f64::EPSILON => {
                Route::AliStudioOp { op: "render (speed 1.0, no-op)" }
            }
            Some(f) => Route::Refused {
                reason: format!(
                    "speed factor {f} is refused: Ali Studio render refuses speed != 1.0"
                ),
            },
            None => Route::Refused {
                reason: "speed factor is missing; a Speed strip without a factor cannot be routed"
                    .to_string(),
            },
        },
        EffectKind::GammaCross => Route::Refused {
            reason: "gamma cross is not a plain cross_dissolve; Ali Studio has no gamma-corrected dissolve driver"
                .to_string(),
        },
        EffectKind::Wipe => Route::Refused {
            reason: "wipe is not a cross_dissolve; Ali Studio render only supports cross_dissolve transitions"
                .to_string(),
        },
        EffectKind::Add | EffectKind::Subtract | EffectKind::Multiply => Route::Refused {
            reason: "blend-mode compositing needs a compositor; Ali Studio has no blend-mode driver"
                .to_string(),
        },
        EffectKind::AlphaOver | EffectKind::AlphaUnder | EffectKind::OverDrop => {
            Route::Refused {
                reason: "alpha compositing needs a compositor; Ali Studio has no alpha-over driver"
                    .to_string(),
            }
        }
        EffectKind::Glow | EffectKind::GaussianBlur => Route::Refused {
            reason: "glow/blur needs an effects driver; Ali Studio has no glow or blur filter"
                .to_string(),
        },
        EffectKind::Multicam => Route::Refused {
            reason: "multicam needs synced multi-angle switching; Ali Studio has no multicam driver"
                .to_string(),
        },
        EffectKind::Compositor => Route::Refused {
            reason: "the Compositor node-tree effect needs Blender's compositor; it cannot run in Ali Studio"
                .to_string(),
        },
    }
}

/// An effect strip: an effect kind, its input strip ids, and the channel
/// it sits on (above its sources, per the manual).
#[derive(Debug, Clone, PartialEq)]
pub struct EffectStrip {
    pub id: String,
    pub kind: EffectKind,
    /// Ids of the source strips, in order. For Alpha Over the order
    /// matters (the manual: "the order in which you select the strips
    /// is important").
    pub inputs: Vec<String>,
    pub channel: u8,
    pub start_frame: Frame,
    pub length_frames: Frame,
    /// Speed factor for `EffectKind::Speed`, if any.
    pub speed_factor: Option<f64>,
}

impl EffectStrip {
    pub fn new(
        id: impl Into<String>,
        kind: EffectKind,
        inputs: Vec<String>,
        channel: u8,
        start_frame: Frame,
        length_frames: Frame,
    ) -> Result<Self> {
        let (min, max) = kind.input_count();
        if inputs.len() < min || inputs.len() > max {
            return Err(DriverError::Input((format!(
                "effect {kind:?} needs {min}..={max} input strips, got {}",
                inputs.len()
            )).into()));
        }
        if channel == 0 || channel > 32 {
            return Err(DriverError::Input((format!(
                "channel {channel} is out of range 1..=32"
            )).into()));
        }
        if start_frame < 1 || length_frames < 1 {
            return Err(DriverError::Input((
                "effect strip needs start_frame >= 1 and length_frames >= 1".to_string()).into()));
        }
        Ok(Self {
            id: id.into(),
            kind,
            inputs,
            channel,
            start_frame,
            length_frames,
            speed_factor: None,
        })
    }

    /// Route this effect to Ali Studio (see `route_effect`).
    pub fn route(&self) -> Route {
        route_effect(self.kind, self.speed_factor)
    }

    /// Last frame this effect covers (inclusive).
    pub fn end_frame(&self) -> Frame {
        self.start_frame + self.length_frames - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_counts_match_the_manual() {
        assert_eq!(EffectKind::Cross.input_count(), (2, 2));
        assert_eq!(EffectKind::Text.input_count(), (0, 0));
        assert_eq!(EffectKind::Color.input_count(), (0, 0));
        assert_eq!(EffectKind::Glow.input_count(), (1, 1));
        assert_eq!(EffectKind::Transform.input_count(), (1, 1));
        assert_eq!(EffectKind::Multicam.input_count().0, 2);
    }

    #[test]
    fn effect_rejects_wrong_input_count() {
        assert!(EffectStrip::new("e", EffectKind::Cross, vec!["a".into()], 3, 1, 12).is_err());
        assert!(EffectStrip::new("e", EffectKind::Text, vec!["a".into()], 3, 1, 12).is_err());
        assert!(EffectStrip::new(
            "e",
            EffectKind::Cross,
            vec!["a".into(), "b".into()],
            3,
            1,
            12
        )
        .is_ok());
    }

    #[test]
    fn cross_transform_text_color_route_to_ali_studio() {
        for kind in [EffectKind::Cross, EffectKind::Transform, EffectKind::Text, EffectKind::Color] {
            assert!(
                matches!(route_effect(kind, None), Route::AliStudioOp { .. }),
                "{kind:?} should route to Ali Studio"
            );
        }
    }

    #[test]
    fn wipe_gamma_blend_alpha_glow_multicam_compositor_refused() {
        for kind in [
            EffectKind::GammaCross,
            EffectKind::Wipe,
            EffectKind::Add,
            EffectKind::Subtract,
            EffectKind::Multiply,
            EffectKind::AlphaOver,
            EffectKind::AlphaUnder,
            EffectKind::OverDrop,
            EffectKind::Glow,
            EffectKind::GaussianBlur,
            EffectKind::Multicam,
            EffectKind::Compositor,
        ] {
            assert!(
                matches!(route_effect(kind, None), Route::Refused { .. }),
                "{kind:?} should be refused"
            );
        }
    }

    #[test]
    fn speed_routes_only_at_factor_one() {
        assert!(matches!(
            route_effect(EffectKind::Speed, Some(1.0)),
            Route::AliStudioOp { .. }
        ));
        assert!(matches!(
            route_effect(EffectKind::Speed, Some(2.0)),
            Route::Refused { .. }
        ));
        assert!(matches!(
            route_effect(EffectKind::Speed, None),
            Route::Refused { .. }
        ));
    }
}
