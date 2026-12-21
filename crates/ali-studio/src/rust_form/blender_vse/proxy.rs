//! Proxies: low-resolution stand-ins for heavy footage.
//!
//! From the VSE cookbook and the Blender Manual: for heavy footage,
//! enable Proxy / Timecode on a video strip (25% or 50%), press
//! "Rebuild Proxy and Timecode indices", and set the same proxy size in
//! the preview window — the preview then plays the proxy instead of the
//! full-resolution media. Blender 5.2 builds proxies only (no
//! `.blen_tc` timecode files any more).
//!
//! A proxy plan here is data only: the exact ffmpeg command that would
//! build the proxy file. Nothing is executed by this module.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::Frame;

/// Proxy render size, as a percentage of the source resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxySize {
    /// Quarter resolution (25%).
    P25,
    /// Half resolution (50%).
    P50,
    /// Full resolution (100% — effectively no proxy).
    P100,
}

impl ProxySize {
    /// The scale factor as a fraction.
    pub fn scale(self) -> f64 {
        match self {
            ProxySize::P25 => 0.25,
            ProxySize::P50 => 0.5,
            ProxySize::P100 => 1.0,
        }
    }

    /// Parse the sizes Blender offers in the strip proxy panel.
    pub fn parse(percent: u8) -> Result<Self> {
        match percent {
            25 => Ok(ProxySize::P25),
            50 => Ok(ProxySize::P50),
            100 => Ok(ProxySize::P100),
            other => Err(DriverError::Input((format!(
                "proxy size {other}% is not offered by the VSE (25/50/100)"
            )).into())),
        }
    }
}

/// Proxy settings for one strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxySettings {
    /// Whether proxy generation is enabled for this strip.
    pub enabled: bool,
    pub size: ProxySize,
    /// Whether timecode indices are built alongside the proxy
    /// (pre-5.2 behaviour; 5.2 builds proxies only).
    pub timecode: bool,
}

impl ProxySettings {
    pub fn disabled() -> Self {
        Self { enabled: false, size: ProxySize::P100, timecode: false }
    }

    pub fn enabled(size: ProxySize) -> Self {
        Self { enabled: true, size, timecode: false }
    }

    /// The proxy file name Blender would write next to the source:
    /// `<source>_proxy_<percent>.mp4`.
    pub fn proxy_file(&self, source: &str) -> String {
        let percent = match self.size {
            ProxySize::P25 => 25,
            ProxySize::P50 => 50,
            ProxySize::P100 => 100,
        };
        let stem = source.rsplit_once('.').map(|(s, _)| s).unwrap_or(source);
        format!("{stem}_proxy_{percent}.mp4")
    }

    /// The exact ffmpeg command (as data, never executed) that builds
    /// this proxy: scale to the proxy size, re-encode H.264, keep the
    /// source frame rate.
    pub fn rebuild_plan(&self, source: &str, fps: u32) -> Result<String> {
        if !self.enabled {
            return Err(DriverError::Input((
                "proxy is not enabled for this strip; enable it before rebuilding".to_string()).into()));
        }
        super::validate_fps(fps)?;
        let out = self.proxy_file(source);
        Ok(format!(
            "ffmpeg -i {source} -vf scale=iw*{:.2}:ih*{:.2} -r {fps} -c:v libx264 -preset veryfast -crf 23 -an {out}",
            self.size.scale(),
            self.size.scale()
        ))
    }

    /// How many frames of the source the proxy must cover. A proxy that
    /// is shorter than the strip's source is useless for preview.
    pub fn check_coverage(&self, proxy_frames: Frame, source_frames: Frame) -> Result<()> {
        if proxy_frames < source_frames {
            return Err(DriverError::Input((format!(
                "proxy covers {proxy_frames} frames but the source has {source_frames}; rebuild the proxy"
            )).into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_sizes_parse_only_offered_values() {
        assert_eq!(ProxySize::parse(25).unwrap(), ProxySize::P25);
        assert_eq!(ProxySize::parse(50).unwrap(), ProxySize::P50);
        assert_eq!(ProxySize::parse(100).unwrap(), ProxySize::P100);
        assert!(ProxySize::parse(75).is_err());
    }

    #[test]
    fn rebuild_plan_scales_and_keeps_fps() {
        let p = ProxySettings::enabled(ProxySize::P50);
        let cmd = p.rebuild_plan("clip.mp4", 30).unwrap();
        assert!(cmd.contains("scale=iw*0.50:ih*0.50"));
        assert!(cmd.contains("-r 30"));
        assert!(cmd.contains("clip_proxy_50.mp4"));
        assert!(cmd.contains("-an"));
    }

    #[test]
    fn rebuild_plan_refuses_disabled_proxy() {
        assert!(ProxySettings::disabled().rebuild_plan("clip.mp4", 30).is_err());
    }

    #[test]
    fn coverage_check_catches_a_short_proxy() {
        let p = ProxySettings::enabled(ProxySize::P25);
        assert!(p.check_coverage(100, 100).is_ok());
        assert!(p.check_coverage(99, 100).is_err());
    }
}
