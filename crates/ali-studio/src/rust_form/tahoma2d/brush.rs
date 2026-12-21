//! MyPaint brush *data* — Tahoma2D delta. Strokes are caller-supplied
//! data, never an engine. Bundled brush files carry their own licences
//! and are never vendored, loaded, or copied; only a caller-supplied
//! brush *name* may appear as data.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushPoint {
    pub x: f64,
    pub y: f64,
    /// Stylus pressure, 0.0..=1.0.
    pub pressure: f64,
    /// Stylus tilt in degrees, -90.0..=90.0 (data only).
    pub tilt_deg: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BrushStroke {
    /// Caller-supplied brush name only — never a bundled brush asset.
    pub brush_name: String,
    pub points: Vec<BrushPoint>,
    /// Smoothing setting as data, 0.0..=1.0; never applied here.
    pub smoothing: f64,
}

impl BrushStroke {
    pub fn new(
        brush_name: impl Into<String>,
        points: Vec<BrushPoint>,
        smoothing: f64,
    ) -> Result<Self> {
        let stroke = Self {
            brush_name: brush_name.into(),
            points,
            smoothing,
        };
        stroke.validate()?;
        Ok(stroke)
    }

    pub fn validate(&self) -> Result<()> {
        if self.brush_name.trim().is_empty() {
            return Err(DriverError::Input("brush name must not be empty".into()));
        }
        if self.points.len() < 2 {
            return Err(DriverError::Input(
                "brush stroke needs at least 2 points".into(),
            ));
        }
        if !self.smoothing.is_finite() || !(0.0..=1.0).contains(&self.smoothing) {
            return Err(DriverError::Input(
                "smoothing must be finite and within 0.0..=1.0".into(),
            ));
        }
        for p in &self.points {
            if !p.x.is_finite() || !p.y.is_finite() {
                return Err(DriverError::Input(
                    "brush point coordinates must be finite".into(),
                ));
            }
            if !p.pressure.is_finite() || !(0.0..=1.0).contains(&p.pressure) {
                return Err(DriverError::Input(
                    "brush pressure must be within 0.0..=1.0".into(),
                ));
            }
            if !p.tilt_deg.is_finite() || !(-90.0..=90.0).contains(&p.tilt_deg) {
                return Err(DriverError::Input(
                    "brush tilt must be within -90..=90 degrees".into(),
                ));
            }
        }
        Ok(())
    }

    /// Polyline length of the recorded points. Pure data measurement.
    pub fn length(&self) -> f64 {
        self.points
            .windows(2)
            .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
            .sum()
    }

    pub fn mean_pressure(&self) -> f64 {
        self.points.iter().map(|p| p.pressure).sum::<f64>() / self.points.len() as f64
    }

    pub fn paint(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "painting refused: no MyPaint brush engine in Ali Studio; strokes are data only".into(),
        ))
    }

    pub fn load_brush_file(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "brush file loading refused: bundled brushes carry their own licences and are never vendored".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke() -> BrushStroke {
        BrushStroke::new(
            "caller brush",
            vec![
                BrushPoint {
                    x: 0.0,
                    y: 0.0,
                    pressure: 0.5,
                    tilt_deg: 10.0,
                },
                BrushPoint {
                    x: 3.0,
                    y: 4.0,
                    pressure: 1.0,
                    tilt_deg: -20.0,
                },
            ],
            0.25,
        )
        .unwrap()
    }

    #[test]
    fn stroke_measurements() {
        let s = stroke();
        assert_eq!(s.length(), 5.0);
        assert_eq!(s.mean_pressure(), 0.75);
    }

    #[test]
    fn validation_refuses_bad_data() {
        let one = vec![BrushPoint {
            x: 0.0,
            y: 0.0,
            pressure: 0.5,
            tilt_deg: 0.0,
        }];
        assert!(BrushStroke::new("b", one, 0.0).is_err());
        let bad_pressure = vec![
            BrushPoint {
                x: 0.0,
                y: 0.0,
                pressure: 1.5,
                tilt_deg: 0.0,
            },
            BrushPoint {
                x: 1.0,
                y: 1.0,
                pressure: 0.5,
                tilt_deg: 0.0,
            },
        ];
        assert!(BrushStroke::new("b", bad_pressure, 0.0).is_err());
        let nan = vec![
            BrushPoint {
                x: f64::NAN,
                y: 0.0,
                pressure: 0.5,
                tilt_deg: 0.0,
            },
            BrushPoint {
                x: 1.0,
                y: 1.0,
                pressure: 0.5,
                tilt_deg: 0.0,
            },
        ];
        assert!(BrushStroke::new("b", nan, 0.0).is_err());
        assert!(BrushStroke::new(" ", stroke().points, 0.0).is_err());
        assert!(BrushStroke::new("b", stroke().points, 2.0).is_err());
    }

    #[test]
    fn engine_and_brush_files_refused() {
        let s = stroke();
        assert_eq!(s.paint().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            s.load_brush_file("brush.myb").unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
