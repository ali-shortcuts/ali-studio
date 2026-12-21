//! Frame tags: named frame ranges with a playback direction, as
//! data (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of LibreSprite's
//! code (GPL-2.0-only, reference only). Direction is evaluated as
//! a pure function of time: `forward` plays first->last,
//! `reverse` last->first, `ping-pong` first->last->first with
//! the endpoints not repeated (0,1,2,3,2,1,...). `loops: None`
//! plays once; `Some(n)` plays n cycles in total; elapsed time
//! at or past the allowed cycles is `Input`.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::project::SpriteProject;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AniDir {
    Forward,
    Reverse,
    PingPong,
}

impl AniDir {
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "forward" => Ok(AniDir::Forward),
            "reverse" => Ok(AniDir::Reverse),
            "ping-pong" | "ping_pong" | "pingpong" => Ok(AniDir::PingPong),
            other => Err(DriverError::Input(format!(
                "unknown animation direction '{other}' (forward | reverse | ping-pong)"
            ))),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            AniDir::Forward => "forward",
            AniDir::Reverse => "reverse",
            AniDir::PingPong => "ping-pong",
        }
    }
}

/// A named frame range with a playback direction, as data.
/// Ranges are validated sorted and non-overlapping in
/// `SpriteProject::validate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameTag {
    pub name: String,
    pub from_frame: usize,
    pub to_frame: usize,
    pub direction: AniDir,
    /// `None` = play once; `Some(n)` = n cycles in total.
    pub loops: Option<u32>,
}

impl SpriteProject {
    pub fn tag(&self, name: &str) -> Result<&FrameTag> {
        self.tags
            .iter()
            .find(|t| t.name == name)
            .ok_or_else(|| DriverError::Input(format!("unknown frame tag '{name}'")))
    }

    /// Frame indices of one tag cycle, in playback order. Ping-pong
    /// folds without repeating the endpoints: 0,1,2,1 then repeat.
    fn tag_cycle(&self, tag: &FrameTag) -> Vec<usize> {
        let range: Vec<usize> = (tag.from_frame..=tag.to_frame).collect();
        match tag.direction {
            AniDir::Forward => range,
            AniDir::Reverse => range.into_iter().rev().collect(),
            AniDir::PingPong => {
                if range.len() <= 2 {
                    range
                } else {
                    let mut cycle = range.clone();
                    cycle.extend(range[1..range.len() - 1].iter().rev());
                    cycle
                }
            }
        }
    }

    pub fn tag_cycle_duration_ms(&self, tag: &FrameTag) -> u64 {
        self.tag_cycle(tag)
            .iter()
            .map(|&f| u64::from(self.frames[f].duration_ms))
            .sum()
    }

    /// Map elapsed ms inside a tag to a frame index under its
    /// direction. Pure function of time.
    pub fn tag_frame_at(&self, tag: &FrameTag, ms: u64) -> Result<usize> {
        if tag.to_frame >= self.frames.len() || tag.from_frame > tag.to_frame {
            return Err(DriverError::Input(format!(
                "tag '{}' range is outside the sprite",
                tag.name
            )));
        }
        let cycle = self.tag_cycle(tag);
        let cycle_ms: u64 = cycle
            .iter()
            .map(|&f| u64::from(self.frames[f].duration_ms))
            .sum();
        let allowed = match tag.loops {
            None => cycle_ms,
            Some(n) => cycle_ms.saturating_mul(u64::from(n)),
        };
        if ms >= allowed {
            return Err(DriverError::Input(format!(
                "ms {ms} is past the end of tag '{}' ({allowed} ms allowed)",
                tag.name
            )));
        }
        let mut elapsed = ms % cycle_ms;
        for &frame in &cycle {
            let d = u64::from(self.frames[frame].duration_ms);
            if elapsed < d {
                return Ok(frame);
            }
            elapsed -= d;
        }
        unreachable!("elapsed < cycle_ms guarantees a frame")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::libresprite::project::{test_dir, test_project};

    #[test]
    fn tag_forward_loops_and_end() {
        let dir = test_dir("tag-fwd");
        let p = test_project(&dir);
        let idle = p.tag("idle").unwrap().clone();
        assert_eq!(p.tag_cycle_duration_ms(&idle), 600);
        assert_eq!(p.tag_frame_at(&idle, 0).unwrap(), 0);
        assert_eq!(p.tag_frame_at(&idle, 100).unwrap(), 1);
        assert_eq!(p.tag_frame_at(&idle, 600).unwrap(), 0); // second loop
        assert_eq!(p.tag_frame_at(&idle, 1199).unwrap(), 1);
        assert_eq!(p.tag_frame_at(&idle, 1200).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn tag_reverse_and_pingpong_folding() {
        let dir = test_dir("tag-pp");
        let mut p = test_project(&dir);
        // 4-frame ping-pong over all frames: 0,1,2,3,2,1 then repeat.
        let pp = FrameTag {
            name: "all".into(),
            from_frame: 0,
            to_frame: 3,
            direction: AniDir::PingPong,
            loops: Some(2),
        };
        // cycle = 100+500+100+200+100+500 = 1500
        assert_eq!(p.tag_cycle_duration_ms(&pp), 1500);
        assert_eq!(p.tag_frame_at(&pp, 0).unwrap(), 0);
        assert_eq!(p.tag_frame_at(&pp, 600).unwrap(), 2);
        assert_eq!(p.tag_frame_at(&pp, 700).unwrap(), 3);
        assert_eq!(p.tag_frame_at(&pp, 900).unwrap(), 2); // folded back
        assert_eq!(p.tag_frame_at(&pp, 1000).unwrap(), 1);
        assert_eq!(p.tag_frame_at(&pp, 1500).unwrap(), 0); // next cycle
        let rev = FrameTag {
            direction: AniDir::Reverse,
            loops: None,
            ..pp.clone()
        };
        assert_eq!(p.tag_frame_at(&rev, 0).unwrap(), 3);
        assert_eq!(p.tag_frame_at(&rev, 200).unwrap(), 2);
        assert_eq!(p.tag_frame_at(&rev, 900).unwrap_err().mcp_kind(), "input");
        p.tags.clear();
        assert_eq!(p.tag("idle").unwrap_err().mcp_kind(), "input");
        assert_eq!(AniDir::parse("sideways").unwrap_err().mcp_kind(), "input");
    }
}
