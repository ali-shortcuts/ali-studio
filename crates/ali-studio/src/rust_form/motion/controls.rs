//! `AnimationControls` — the handle `animate()` returns.
//!
//! Mirrors Motion's controls: `play() / pause() / stop() / finish() /
//! reverse() / cancel()`, plus the seek contract `controls.time` (and its
//! alias `currentTime`) in seconds, `duration`, and `speed`.
//!
//! Lane A rule: a render NEVER calls `play()` and lets wall-clock time
//! advance the animation. It only calls `set_time(frame / fps)` on a
//! paused timeline and screenshots. `advance()` exists only to model
//! interactive playback; the render plan in `job.rs` never uses it.

/// Playback state of a controls handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlsState {
    Paused,
    Playing,
    Finished,
    Cancelled,
}

/// The handle returned by `animate()` / `timeline()`.
#[derive(Debug, Clone)]
pub struct AnimationControls {
    /// Total duration in ms.
    pub duration_ms: f64,
    /// Current time in ms. `time` in Motion is seconds; this stores ms and
    /// `time_s()` / `set_time_s()` are the seconds API.
    pub time_ms: f64,
    /// Playback speed multiplier (1.0 = normal). Affects `advance()` only.
    pub speed: f64,
    pub state: ControlsState,
    /// `true` after `reverse()`: playback runs backwards from the end.
    pub reversed: bool,
}

impl AnimationControls {
    pub fn new(duration_ms: f64) -> Result<AnimationControls, String> {
        if duration_ms <= 0.0 {
            return Err("controls need a duration > 0 ms".to_string());
        }
        Ok(AnimationControls {
            duration_ms,
            time_ms: 0.0,
            speed: 1.0,
            state: ControlsState::Paused,
            reversed: false,
        })
    }

    /// `controls.time` in seconds (Motion's seek property).
    pub fn time_s(&self) -> f64 {
        self.time_ms / 1000.0
    }

    /// `controls.currentTime` in seconds (alias of `time`).
    pub fn current_time_s(&self) -> f64 {
        self.time_s()
    }

    /// Seek: `controls.time = t`. Clamped to [0, duration]. Works in any
    /// state except `Cancelled`; seeking a finished controls restarts it
    /// paused at the new time. This is the ONLY time change Lane A uses.
    pub fn set_time_s(&mut self, t_s: f64) -> Result<(), String> {
        if self.state == ControlsState::Cancelled {
            return Err("cannot seek cancelled controls".to_string());
        }
        self.time_ms = (t_s * 1000.0).clamp(0.0, self.duration_ms);
        if self.state == ControlsState::Finished {
            self.state = ControlsState::Paused;
        }
        Ok(())
    }

    /// `controls.time` in ms, same contract as `set_time_s`.
    pub fn set_time_ms(&mut self, t_ms: f64) -> Result<(), String> {
        self.set_time_s(t_ms / 1000.0)
    }

    pub fn play(&mut self) -> Result<(), String> {
        if self.state == ControlsState::Cancelled {
            return Err("cannot play cancelled controls".to_string());
        }
        self.state = ControlsState::Playing;
        Ok(())
    }

    pub fn pause(&mut self) -> Result<(), String> {
        if self.state == ControlsState::Cancelled {
            return Err("cannot pause cancelled controls".to_string());
        }
        if self.state == ControlsState::Playing {
            self.state = ControlsState::Paused;
        }
        Ok(())
    }

    /// `stop()`: halt and stay at the current time, paused.
    pub fn stop(&mut self) -> Result<(), String> {
        self.pause()
    }

    /// `finish()`: jump to the end (or the start if reversed) and pause.
    pub fn finish(&mut self) -> Result<(), String> {
        if self.state == ControlsState::Cancelled {
            return Err("cannot finish cancelled controls".to_string());
        }
        self.time_ms = if self.reversed {
            0.0
        } else {
            self.duration_ms
        };
        self.state = ControlsState::Finished;
        Ok(())
    }

    /// `reverse()`: flip direction. From the end it plays backwards.
    pub fn reverse(&mut self) -> Result<(), String> {
        if self.state == ControlsState::Cancelled {
            return Err("cannot reverse cancelled controls".to_string());
        }
        self.reversed = !self.reversed;
        self.state = ControlsState::Playing;
        Ok(())
    }

    /// `cancel()`: terminal. No further play/seek is allowed.
    pub fn cancel(&mut self) {
        self.state = ControlsState::Cancelled;
    }

    /// Advance wall-clock playback by `dt_ms` (only when `Playing`).
    /// Lane A renderers MUST NOT call this; they call `set_time_s`.
    pub fn advance(&mut self, dt_ms: f64) {
        if self.state != ControlsState::Playing {
            return;
        }
        let d = dt_ms * self.speed;
        if self.reversed {
            self.time_ms -= d;
            if self.time_ms <= 0.0 {
                self.time_ms = 0.0;
                self.state = ControlsState::Finished;
            }
        } else {
            self.time_ms += d;
            if self.time_ms >= self.duration_ms {
                self.time_ms = self.duration_ms;
                self.state = ControlsState::Finished;
            }
        }
    }

    /// Set playback speed. Must be > 0.
    pub fn set_speed(&mut self, speed: f64) -> Result<(), String> {
        if speed <= 0.0 {
            return Err("speed must be > 0".to_string());
        }
        self.speed = speed;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_contract() {
        let mut c = AnimationControls::new(2000.0).unwrap();
        // controls.time = frame / fps: frame 30 at 30 fps -> 1.0 s.
        c.set_time_s(30.0 / 30.0).unwrap();
        assert_eq!(c.time_ms, 1000.0);
        assert_eq!(c.current_time_s(), 1.0);
        assert_eq!(c.state, ControlsState::Paused);
        // Seeking clamps, never errors.
        c.set_time_s(99.0).unwrap();
        assert_eq!(c.time_ms, 2000.0);
        c.set_time_s(-5.0).unwrap();
        assert_eq!(c.time_ms, 0.0);
    }

    #[test]
    fn play_pause_finish_reverse_cancel() {
        let mut c = AnimationControls::new(1000.0).unwrap();
        c.play().unwrap();
        c.advance(400.0);
        assert_eq!(c.time_ms, 400.0);
        c.pause().unwrap();
        c.advance(400.0);
        assert_eq!(c.time_ms, 400.0, "paused controls do not advance");
        c.play().unwrap();
        c.advance(700.0);
        assert_eq!(c.state, ControlsState::Finished);
        assert_eq!(c.time_ms, 1000.0);
        c.reverse().unwrap();
        assert!(c.reversed);
        assert_eq!(c.state, ControlsState::Playing);
        c.cancel();
        assert!(c.play().is_err());
        assert!(c.set_time_s(0.5).is_err());
    }

    #[test]
    fn speed_scales_advance_only() {
        let mut c = AnimationControls::new(1000.0).unwrap();
        c.set_speed(2.0).unwrap();
        c.play().unwrap();
        c.advance(100.0);
        assert_eq!(c.time_ms, 200.0);
        assert!(c.set_speed(0.0).is_err());
        assert!(AnimationControls::new(0.0).is_err());
    }
}
