//! Motion.md — the Markdown format OpenMotion uses to record a reference
//! video's shot order, timing and transitions, so a remake can be shared
//! and reused shot by shot.
//!
//! Format (this module's own definition, from the public description):
//!
//! ```text
//! # Motion.md
//!
//! | # | start_ms | end_ms | description | transition |
//! |---|----------|--------|-------------|------------|
//! | 1 | 0 | 2000 | Logo on black | cut |
//! | 2 | 2000 | 5000 | Product spin | fade |
//! ```
//!
//! Rules enforced here: shots are sorted by start, never overlap, the
//! first shot starts at 0, transitions come from the known set only, and
//! shot numbers run 1..=n in order. Anything else is an `Input` error.

use super::{Shot, Transition};
use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// A parsed Motion.md document: the ordered shots of one video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotionMd {
    pub shots: Vec<Shot>,
}

impl MotionMd {
    /// Validate a shot list: sorted, non-overlapping, first starts at 0.
    pub fn from_shots(shots: Vec<Shot>) -> Result<Self> {
        if shots.is_empty() {
            return Err(DriverError::Input(
                "Motion.md needs at least one shot".to_string(),
            ));
        }
        if shots[0].range.start_ms != 0 {
            return Err(DriverError::Input(
                "first shot must start at 0 ms".to_string(),
            ));
        }
        if shots[0].transition_in != Transition::Cut {
            return Err(DriverError::Input(
                "first shot's transition must be \"cut\" (there is no previous shot)".to_string(),
            ));
        }
        for pair in shots.windows(2) {
            let (prev, next) = (&pair[0], &pair[1]);
            if next.range.start_ms < prev.range.end_ms {
                return Err(DriverError::Input(format!(
                    "shots overlap: {}..{} and {}..{}",
                    prev.range.start_ms, prev.range.end_ms, next.range.start_ms, next.range.end_ms
                )));
            }
            if next.range.start_ms != prev.range.end_ms {
                return Err(DriverError::Input(format!(
                    "gap between shots: {}..{} then {}..{} (shots must be contiguous)",
                    prev.range.start_ms, prev.range.end_ms, next.range.start_ms, next.range.end_ms
                )));
            }
        }
        Ok(Self { shots })
    }

    pub fn total_ms(&self) -> u64 {
        self.shots.last().map(|s| s.range.end_ms).unwrap_or(0)
    }

    /// Serialise to the Motion.md text format.
    pub fn to_text(&self) -> String {
        let mut out = String::from("# Motion.md\n\n");
        out.push_str("| # | start_ms | end_ms | description | transition |\n");
        out.push_str("|---|----------|--------|-------------|------------|\n");
        for (i, shot) in self.shots.iter().enumerate() {
            let desc = shot.description.replace('|', "/");
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                i + 1,
                shot.range.start_ms,
                shot.range.end_ms,
                desc,
                shot.transition_in.name()
            ));
        }
        out
    }

    /// Parse Motion.md text back. Any malformed row is an `Input` error.
    pub fn parse(text: &str) -> Result<Self> {
        let mut shots = Vec::new();
        for (lineno, line) in text.lines().enumerate() {
            let line = line.trim();
            if !line.starts_with('|') || line.starts_with("| #") || line.starts_with("|---") {
                continue;
            }
            let cells: Vec<&str> = line
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim())
                .collect();
            if cells.len() != 5 {
                return Err(DriverError::Input(format!(
                    "line {}: expected 5 cells, found {}",
                    lineno + 1,
                    cells.len()
                )));
            }
            let number: usize = cells[0].parse().map_err(|_| {
                DriverError::Input(format!(
                    "line {}: bad shot number {:?}",
                    lineno + 1,
                    cells[0]
                ))
            })?;
            if number != shots.len() + 1 {
                return Err(DriverError::Input(format!(
                    "line {}: shot numbers must run 1..=n in order, found {}",
                    lineno + 1,
                    number
                )));
            }
            let start_ms: u64 = cells[1].parse().map_err(|_| {
                DriverError::Input(format!("line {}: bad start_ms {:?}", lineno + 1, cells[1]))
            })?;
            let end_ms: u64 = cells[2].parse().map_err(|_| {
                DriverError::Input(format!("line {}: bad end_ms {:?}", lineno + 1, cells[2]))
            })?;
            let range = TimeRangeMs::new(start_ms, end_ms).map_err(|e| {
                // DEDUP (Agent W): DriverError's message is not a
                // public field, so the line number is prefixed into a
                // new Input error instead of mutating the old one.
                DriverError::Input(format!("line {}: {}", lineno + 1, e.message()))
            })?;
            let transition = Transition::from_name(cells[4])
                .map_err(|e| DriverError::Input(format!("line {}: {}", lineno + 1, e.message())))?;
            shots.push(Shot {
                range,
                description: cells[3].to_string(),
                transition_in: transition,
            });
        }
        let doc = Self::from_shots(shots)?;
        Ok(doc)
    }
}

/// Compare two Motion.md documents shot by shot. Returns the list of
/// mismatched shot numbers (empty = identical structure). A remake is
/// compared against its reference this way; a mismatch is reported, never
/// silently accepted.
pub fn compare(reference: &MotionMd, remake: &MotionMd) -> Vec<usize> {
    let mut mismatches = Vec::new();
    let n = reference.shots.len().max(remake.shots.len());
    for i in 0..n {
        let a = reference.shots.get(i);
        let b = remake.shots.get(i);
        let same = match (a, b) {
            (Some(a), Some(b)) => a.range == b.range && a.transition_in == b.transition_in,
            _ => false,
        };
        if !same {
            mismatches.push(i + 1);
        }
    }
    mismatches
}

#[cfg(test)]
mod tests {
    use super::super::{Shot, Transition};
    use super::*;

    fn two_shots() -> Vec<Shot> {
        vec![
            Shot {
                range: TimeRangeMs::new(0, 2000).unwrap(),
                description: "Logo on black".to_string(),
                transition_in: Transition::Cut,
            },
            Shot {
                range: TimeRangeMs::new(2000, 5000).unwrap(),
                description: "Product spin".to_string(),
                transition_in: Transition::Fade,
            },
        ]
    }

    #[test]
    fn round_trip() {
        let doc = MotionMd::from_shots(two_shots()).unwrap();
        assert_eq!(doc.total_ms(), 5000);
        let text = doc.to_text();
        let back = MotionMd::parse(&text).unwrap();
        assert_eq!(back, doc);
    }

    #[test]
    fn rejects_gap_overlap_and_bad_first_shot() {
        let mut gap = two_shots();
        gap[1].range = TimeRangeMs::new(2500, 5000).unwrap();
        assert_eq!(MotionMd::from_shots(gap).unwrap_err().mcp_kind(), "input");
        let mut overlap = two_shots();
        overlap[1].range = TimeRangeMs::new(1500, 5000).unwrap();
        assert!(MotionMd::from_shots(overlap).is_err());
        let mut late_start = two_shots();
        late_start[0].range = TimeRangeMs::new(100, 2000).unwrap();
        assert!(MotionMd::from_shots(late_start).is_err());
        let mut bad_first_transition = two_shots();
        bad_first_transition[0].transition_in = Transition::Fade;
        assert!(MotionMd::from_shots(bad_first_transition).is_err());
        assert!(MotionMd::from_shots(vec![]).is_err());
    }

    #[test]
    fn parse_rejects_bad_rows() {
        let bad_number = "# Motion.md\n| 2 | 0 | 2000 | Logo | cut |\n";
        assert!(MotionMd::parse(bad_number).is_err());
        let bad_transition = "# Motion.md\n| 1 | 0 | 2000 | Logo | dissolve |\n";
        assert!(MotionMd::parse(bad_transition).is_err());
        let bad_cells = "# Motion.md\n| 1 | 0 | 2000 | Logo |\n";
        assert!(MotionMd::parse(bad_cells).is_err());
    }

    #[test]
    fn compare_finds_mismatches() {
        let a = MotionMd::from_shots(two_shots()).unwrap();
        let mut shots_b = two_shots();
        shots_b[1].transition_in = Transition::Slide;
        let b = MotionMd::from_shots(shots_b).unwrap();
        assert_eq!(compare(&a, &b), vec![2]);
        assert!(compare(&a, &a).is_empty());
        let short = MotionMd::from_shots(vec![two_shots()[0].clone()]).unwrap();
        assert_eq!(compare(&a, &short), vec![2]);
    }
}
