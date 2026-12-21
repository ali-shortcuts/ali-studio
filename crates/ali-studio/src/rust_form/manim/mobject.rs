//! Mobjects: the drawable objects a Manim scene is built from.
//! Re-expressed shape only — geometry as plain data (centre, size,
//! fill/stroke), no rendering code, no Manim source.
//!
//! Two hard gates live here, because they are properties of the object
//! itself: `Tex` / `MathTex` need a TeX installation (refused
//! `Unsupported`), and 3-D mobjects need the OpenGL renderer (refused
//! `Unsupported`). Plain `Text` is allowed: Lane A draws it with
//! `drawtext`, so it stays inside the seekable contract.


use crate::driver_common::DriverError;
use crate::rust_form::Result;
/// A 2-D point in Manim's coordinate plane (x right, y up), in scene units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn lerp(a: Point, b: Point, alpha: f64) -> Point {
        Point {
            x: a.x + (b.x - a.x) * alpha,
            y: a.y + (b.y - a.y) * alpha,
        }
    }
}

/// What kind of object this is. Only the kinds Lane A can draw are
/// renderable; the rest are data that must be refused at plan time.
#[derive(Debug, Clone, PartialEq)]
pub enum MobjectKind {
    /// Circle of `radius` around `centre`.
    Circle { radius: f64 },
    /// Axis-aligned square of `side` around `centre`.
    Square { side: f64 },
    /// Axis-aligned rectangle.
    Rectangle { width: f64, height: f64 },
    /// Straight segment from `start` to `end`.
    Line { start: Point, end: Point },
    /// Closed polygon through `points` (≥ 3).
    Polygon { points: Vec<Point> },
    /// Arrow from `start` to `end`.
    Arrow { start: Point, end: Point },
    /// Plain text (no TeX): rendered by Lane A with drawtext.
    Text { content: String },
    /// LaTeX text — needs a TeX installation. Refused.
    Tex { source: String },
    /// LaTeX math — needs a TeX installation. Refused.
    MathTex { source: String },
    /// Coordinate axes + graph area (data only; the plotted curve is a
    /// separate `FunctionGraph` entry in a scene, refused unless supplied
    /// as sampled points).
    Axes,
    /// A named numeric value other objects can read (Manim's
    /// `ValueTracker`); the value is a pure function of frame via the
    /// scene's animation timeline.
    ValueTracker { name: String, value: f64 },
    /// A group of child mobjects, transformed together.
    Group { children: Vec<Mobject> },
    /// A 3-D object — needs the OpenGL renderer. Refused.
    ThreeD { description: String },
}

/// One drawable object: kind + placement + paint.
#[derive(Debug, Clone, PartialEq)]
pub struct Mobject {
    pub kind: MobjectKind,
    /// Centre of the object in scene units (default origin).
    pub centre: Point,
    /// Fill colour as `#rrggbb`; `None` = no fill.
    pub fill: Option<String>,
    /// Fill opacity in [0, 1].
    pub fill_opacity: f64,
    /// Stroke colour as `#rrggbb`; `None` = no stroke.
    pub stroke: Option<String>,
    /// Stroke width in points.
    pub stroke_width: f64,
    /// Overall opacity in [0, 1]; animations interpolate this.
    pub opacity: f64,
}

impl Mobject {
    pub fn new(kind: MobjectKind) -> Result<Self> {
        let m = Self {
            kind,
            centre: Point::new(0.0, 0.0),
            fill: None,
            fill_opacity: 1.0,
            stroke: None,
            stroke_width: 4.0,
            opacity: 1.0,
        };
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<()> {
        if !(0.0..=1.0).contains(&self.fill_opacity) {
            return Err(DriverError::Input(format!(
                "fill_opacity {} out of 0..=1",
                self.fill_opacity
            )));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(DriverError::Input(format!(
                "opacity {} out of 0..=1",
                self.opacity
            )));
        }
        if self.stroke_width < 0.0 {
            return Err(DriverError::Input(format!(
                "stroke_width {} is negative",
                self.stroke_width
            )));
        }
        match &self.kind {
            MobjectKind::Circle { radius } if *radius <= 0.0 => {
                Err(DriverError::Input(format!("circle radius {radius} must be > 0")))
            }
            MobjectKind::Square { side } if *side <= 0.0 => {
                Err(DriverError::Input(format!("square side {side} must be > 0")))
            }
            MobjectKind::Rectangle { width, height }
                if *width <= 0.0 || *height <= 0.0 =>
            {
                Err(DriverError::Input(format!(
                    "rectangle {width}x{height} must be > 0"
                )))
            }
            MobjectKind::Polygon { points } if points.len() < 3 => Err(
                DriverError::Input("polygon needs at least 3 points".into()),
            ),
            MobjectKind::Text { content } | MobjectKind::Tex { source: content }
            | MobjectKind::MathTex { source: content }
                if content.trim().is_empty() =>
            {
                Err(DriverError::Input("text content is empty".into()))
            }
            _ => Ok(()),
        }
    }

    /// True when this object can be drawn by Lane A without extra
    /// software. `Tex`/`MathTex` (TeX) and `ThreeD` (OpenGL) cannot.
    pub fn renderable(&self) -> Result<()> {
        match &self.kind {
            MobjectKind::Tex { .. } | MobjectKind::MathTex { .. } => {
                Err(DriverError::Unsupported(
                    "Tex/MathTex needs a TeX installation; no TeX is available here"
                        .into(),
                ))
            }
            MobjectKind::ThreeD { .. } => Err(DriverError::Unsupported(
                "3-D mobjects need the OpenGL renderer and a GPU; neither is available here"
                    .into(),
            )),
            MobjectKind::Group { children } => {
                for c in children {
                    c.renderable()?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Linear interpolation of the numeric paint/placement between two
    /// mobjects of the same kind (what `Transform` does at `alpha`).
    /// Different kinds cannot interpolate — Manim would need a matching
    /// point structure; here that is an honest `Input` error, not a guess.
    pub fn lerp(a: &Mobject, b: &Mobject, alpha: f64) -> Result<Mobject> {
        if std::mem::discriminant(&a.kind) != std::mem::discriminant(&b.kind) {
            return Err(DriverError::Input(
                "Transform needs two mobjects of the same kind".into(),
            ));
        }
        let alpha = alpha.clamp(0.0, 1.0);
        let mut out = a.clone();
        out.centre = Point::lerp(a.centre, b.centre, alpha);
        out.opacity = a.opacity + (b.opacity - a.opacity) * alpha;
        out.fill_opacity = a.fill_opacity + (b.fill_opacity - a.fill_opacity) * alpha;
        out.stroke_width = a.stroke_width + (b.stroke_width - a.stroke_width) * alpha;
        match (&a.kind, &b.kind) {
            (
                MobjectKind::Circle { radius: r0 },
                MobjectKind::Circle { radius: r1 },
            ) => out.kind = MobjectKind::Circle { radius: r0 + (r1 - r0) * alpha },
            (
                MobjectKind::Square { side: s0 },
                MobjectKind::Square { side: s1 },
            ) => out.kind = MobjectKind::Square { side: s0 + (s1 - s0) * alpha },
            (
                MobjectKind::Rectangle { width: w0, height: h0 },
                MobjectKind::Rectangle { width: w1, height: h1 },
            ) => {
                out.kind = MobjectKind::Rectangle {
                    width: w0 + (w1 - w0) * alpha,
                    height: h0 + (h1 - h0) * alpha,
                }
            }
            (
                MobjectKind::Line { start: s0, end: e0 },
                MobjectKind::Line { start: s1, end: e1 },
            ) => {
                out.kind = MobjectKind::Line {
                    start: Point::lerp(*s0, *s1, alpha),
                    end: Point::lerp(*e0, *e1, alpha),
                }
            }
            (
                MobjectKind::ValueTracker { name, value: v0 },
                MobjectKind::ValueTracker { value: v1, .. },
            ) => {
                out.kind = MobjectKind::ValueTracker {
                    name: name.clone(),
                    value: v0 + (v1 - v0) * alpha,
                }
            }
            _ => {}
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_validates() {
        assert!(Mobject::new(MobjectKind::Circle { radius: 1.0 }).is_ok());
        assert!(Mobject::new(MobjectKind::Circle { radius: 0.0 }).is_err());
        assert!(Mobject::new(MobjectKind::Circle { radius: -2.0 }).is_err());
    }

    #[test]
    fn polygon_needs_three_points() {
        let two = vec![Point::new(0.0, 0.0), Point::new(1.0, 0.0)];
        assert!(Mobject::new(MobjectKind::Polygon { points: two }).is_err());
    }

    #[test]
    fn tex_refused() {
        let t = Mobject::new(MobjectKind::MathTex { source: "x^2".into() }).unwrap();
        assert!(matches!(t.renderable(), Err(DriverError::Unsupported(_))));
        let t = Mobject::new(MobjectKind::Tex { source: "\\frac12".into() }).unwrap();
        assert!(matches!(t.renderable(), Err(DriverError::Unsupported(_))));
    }

    #[test]
    fn three_d_refused() {
        let t = Mobject::new(MobjectKind::ThreeD { description: "sphere".into() }).unwrap();
        assert!(matches!(t.renderable(), Err(DriverError::Unsupported(_))));
    }

    #[test]
    fn plain_text_is_renderable() {
        let t = Mobject::new(MobjectKind::Text { content: "hello".into() }).unwrap();
        assert!(t.renderable().is_ok());
    }

    #[test]
    fn lerp_circle_midpoint() {
        let a = Mobject::new(MobjectKind::Circle { radius: 1.0 }).unwrap();
        let mut b = Mobject::new(MobjectKind::Circle { radius: 3.0 }).unwrap();
        b.centre = Point::new(2.0, 0.0);
        let mid = Mobject::lerp(&a, &b, 0.5).unwrap();
        assert_eq!(mid.kind, MobjectKind::Circle { radius: 2.0 });
        assert_eq!(mid.centre, Point::new(1.0, 0.0));
    }

    #[test]
    fn lerp_different_kinds_is_input_error() {
        let a = Mobject::new(MobjectKind::Circle { radius: 1.0 }).unwrap();
        let b = Mobject::new(MobjectKind::Square { side: 1.0 }).unwrap();
        assert!(matches!(
            Mobject::lerp(&a, &b, 0.5),
            Err(DriverError::Input(_))
        ));
    }
}
