//! The Xsheet: frame-exact exposure table.
//!
//! Columns are layers (column 0 = bottom); cells say which drawing shows
//! on which frames, with explicit holds and repeats. This is the one
//! genuinely new shape OpenToonz brings to Ali Studio: timing as
//! *drawing per frame*, not as time ranges. A frame with no cell is an
//! empty cell (nothing shown), never an error by itself.
//!
//! Drawings are caller-supplied references (e.g. "A-001"). Nothing here
//! draws, paints, or rasterises anything.

use super::transform::TransformTrack;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// What a column holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    Level,
    Image,
    Clip,
    SubXsheet,
    Sound,
}

/// The three drawing level types. Recorded as data only: no reader for
/// `.pli` / `.tlv` / `.tif` levels exists in Ali Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelKind {
    ToonzVector,
    ToonzRaster,
    Raster,
}

/// A sequence of drawings. The palette is data (style names), independent
/// of the drawings, exactly as in the source workflow.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawingLevel {
    pub kind: LevelKind,
    pub drawings: Vec<String>,
    pub palette: Option<String>,
}

impl DrawingLevel {
    pub fn new(kind: LevelKind, drawings: Vec<String>) -> Self {
        Self {
            kind,
            drawings,
            palette: None,
        }
    }
}

/// One exposure run: drawing shown from `start_frame` for `hold_frames`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsheetCell {
    pub drawing: String,
    pub start_frame: u32,
    pub hold_frames: u32,
}

impl XsheetCell {
    pub fn new(drawing: impl Into<String>, start_frame: u32, hold_frames: u32) -> Self {
        Self {
            drawing: drawing.into(),
            start_frame,
            hold_frames,
        }
    }

    pub fn end_frame(&self) -> u32 {
        self.start_frame + self.hold_frames
    }

    pub fn covers(&self, frame: u32) -> bool {
        frame >= self.start_frame && frame < self.end_frame()
    }
}

/// One Xsheet column (layer).
#[derive(Debug, Clone, PartialEq)]
pub struct XsheetColumn {
    pub name: String,
    pub kind: ColumnKind,
    pub level: Option<DrawingLevel>,
    pub cells: Vec<XsheetCell>,
    pub visible_camera_stand: bool,
    pub visible_render: bool,
    /// Parent pegbar id; `None` = attached to the table.
    pub pegbar: Option<String>,
    /// The column's own keyframed transform, if animated.
    pub transform: Option<TransformTrack>,
    /// Sound columns only: caller-supplied file reference + frame offset.
    /// Data only — mixing it is refused (see `OpenToonzScene::mix_audio`).
    pub sound: Option<(String, u32)>,
}

impl XsheetColumn {
    pub fn level(name: impl Into<String>, level: DrawingLevel, cells: Vec<XsheetCell>) -> Self {
        Self {
            name: name.into(),
            kind: ColumnKind::Level,
            level: Some(level),
            cells,
            visible_camera_stand: true,
            visible_render: true,
            pegbar: None,
            transform: None,
            sound: None,
        }
    }

    pub fn sound(name: impl Into<String>, file: impl Into<String>, offset_frame: u32) -> Self {
        Self {
            name: name.into(),
            kind: ColumnKind::Sound,
            level: None,
            cells: Vec::new(),
            visible_camera_stand: true,
            visible_render: true,
            pegbar: None,
            transform: None,
            sound: Some((file.into(), offset_frame)),
        }
    }

    pub fn parented_to(mut self, pegbar: impl Into<String>) -> Self {
        self.pegbar = Some(pegbar.into());
        self
    }

    pub fn animated(mut self, track: TransformTrack) -> Self {
        self.transform = Some(track);
        self
    }

    /// Pure function of frame: the drawing exposed at `frame`, or `None`
    /// for an empty cell.
    pub fn drawing_at(&self, frame: u32) -> Option<&str> {
        self.cells
            .iter()
            .find(|c| c.covers(frame))
            .map(|c| c.drawing.as_str())
    }

    pub fn validate(&self, frame_count: u32) -> Result<()> {
        let mut cells: Vec<&XsheetCell> = self.cells.iter().collect();
        cells.sort_by_key(|c| c.start_frame);
        for cell in &cells {
            if cell.hold_frames == 0 {
                return Err(DriverError::Input(format!(
                    "column '{}': drawing '{}' has hold_frames 0 (must be >= 1)",
                    self.name, cell.drawing
                )));
            }
            if cell.end_frame() > frame_count {
                return Err(DriverError::Input(format!(
                    "column '{}': drawing '{}' runs to frame {}, past the scene end {}",
                    self.name,
                    cell.drawing,
                    cell.end_frame(),
                    frame_count
                )));
            }
            if let Some(level) = &self.level {
                if !level.drawings.iter().any(|d| d == &cell.drawing) {
                    return Err(DriverError::Input(format!(
                        "column '{}': drawing '{}' is not in its level",
                        self.name, cell.drawing
                    )));
                }
            }
        }
        for pair in cells.windows(2) {
            if pair[1].start_frame < pair[0].end_frame() {
                return Err(DriverError::Input(format!(
                    "column '{}': cells '{}' and '{}' overlap",
                    self.name, pair[0].drawing, pair[1].drawing
                )));
            }
        }
        if let Some(track) = &self.transform {
            track.validate(frame_count)?;
        }
        Ok(())
    }
}

/// The exposure sheet: columns in stack order (column 0 = bottom).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Xsheet {
    pub columns: Vec<XsheetColumn>,
}

impl Xsheet {
    pub fn validate(&self, frame_count: u32) -> Result<()> {
        for column in &self.columns {
            column.validate(frame_count)?;
        }
        Ok(())
    }

    /// Every distinct drawing the exposure table references.
    pub fn referenced_drawings(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for column in &self.columns {
            for cell in &column.cells {
                if !out.contains(&cell.drawing) {
                    out.push(cell.drawing.clone());
                }
            }
        }
        out
    }
}

/// Back-compat aliases (pre-merge `Ot*` names). Tahoma2D and other
/// reusers should use the clear names above.
pub type OtXsheet = Xsheet;
pub type OtColumn = XsheetColumn;
pub type OtCell = XsheetCell;
pub type OtLevel = DrawingLevel;

#[cfg(test)]
mod tests {
    use super::*;

    fn column() -> XsheetColumn {
        XsheetColumn::level(
            "A",
            DrawingLevel::new(
                LevelKind::ToonzRaster,
                vec!["A-001".into(), "A-002".into(), "A-003".into()],
            ),
            vec![
                XsheetCell::new("A-001", 0, 4), // hold on twos/fours
                XsheetCell::new("A-002", 4, 2),
                // frames 6..8 empty
                XsheetCell::new("A-001", 8, 2), // repeat
                XsheetCell::new("A-003", 10, 2),
            ],
        )
    }

    #[test]
    fn drawing_at_holds_repeats_and_empty_cells() {
        let c = column();
        assert_eq!(c.drawing_at(0), Some("A-001"));
        assert_eq!(c.drawing_at(3), Some("A-001")); // hold
        assert_eq!(c.drawing_at(4), Some("A-002"));
        assert_eq!(c.drawing_at(6), None); // empty cell, not an error
        assert_eq!(c.drawing_at(7), None);
        assert_eq!(c.drawing_at(8), Some("A-001")); // repeat
        assert_eq!(c.drawing_at(11), Some("A-003"));
        assert_eq!(c.drawing_at(12), None);
        c.validate(12).unwrap();
    }

    #[test]
    fn overlapping_cells_refused() {
        let mut c = column();
        c.cells.push(XsheetCell::new("A-002", 3, 2));
        let err = c.validate(12).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert!(format!("{err:?}").contains("overlap"));
    }

    #[test]
    fn cell_past_scene_end_refused() {
        let c = column();
        assert!(c.validate(11).is_err());
    }

    #[test]
    fn zero_hold_refused() {
        let mut c = column();
        c.cells = vec![XsheetCell::new("A-001", 0, 0)];
        assert!(c.validate(12).is_err());
    }

    #[test]
    fn drawing_not_in_level_refused() {
        let mut c = column();
        c.cells = vec![XsheetCell::new("A-999", 0, 2)];
        let err = c.validate(12).unwrap_err();
        assert!(format!("{err:?}").contains("not in its level"));
    }

    #[test]
    fn referenced_drawings_are_distinct() {
        let sheet = Xsheet {
            columns: vec![column()],
        };
        assert_eq!(sheet.referenced_drawings(), vec!["A-001", "A-002", "A-003"]);
    }
}
