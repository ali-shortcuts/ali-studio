//! Stagger: per-target delays, mirroring `stagger(value, options)`.
//!
//! A stagger spreads one tween across many targets: each target gets a
//! delay of `index * step_ms`, ordered from a chosen origin
//! (`from: 'first' | 'last' | 'center' | <index>`). Pure arithmetic —
//! no DOM, no randomness unless the caller supplies a fixed seed.


use crate::driver_common::DriverError;
use crate::rust_form::Result;
/// Where the stagger wave starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StaggerFrom {
    /// First target first (index 0 gets delay 0).
    #[default]
    First,
    /// Last target first.
    Last,
    /// Middle target(s) first, wave spreads outwards.
    Center,
    /// A specific target index first.
    Index(usize),
}

/// A stagger: step size plus origin. `step_ms` may be negative (wave runs
/// the other way) but must be finite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stagger {
    pub step_ms: f64,
    pub from: StaggerFrom,
}

impl Stagger {
    pub fn new(step_ms: f64, from: StaggerFrom) -> Result<Stagger> {
        if !step_ms.is_finite() {
            return Err(DriverError::Input(format!(
                "stagger step_ms must be finite, got {step_ms}"
            )));
        }
        Ok(Stagger { step_ms, from })
    }

    /// Delay in ms for target `index` out of `count` targets.
    pub fn delay_for(&self, index: usize, count: usize) -> Result<f64> {
        if count == 0 {
            return Err(DriverError::Input(
                "stagger needs at least one target".to_string(),
            ));
        }
        if index >= count {
            return Err(DriverError::Input(format!(
                "stagger index {index} out of range for {count} targets"
            )));
        }
        let origin: f64 = match self.from {
            StaggerFrom::First => 0.0,
            StaggerFrom::Last => (count - 1) as f64,
            StaggerFrom::Center => (count - 1) as f64 / 2.0,
            StaggerFrom::Index(i) => {
                if i >= count {
                    return Err(DriverError::Input(format!(
                        "stagger from index {i} out of range for {count} targets"
                    )));
                }
                i as f64
            }
        };
        Ok((index as f64 - origin).abs() * self.step_ms)
    }

    /// All delays for `count` targets, in target order.
    pub fn delays(&self, count: usize) -> Result<Vec<f64>> {
        (0..count).map(|i| self.delay_for(i, count)).collect()
    }
}

/// Deterministic "random" stagger: a seeded shuffle of the delay order.
/// The seed is caller-supplied and fixed, so the result is reproducible
/// frame-for-frame. Unseeded randomness is refused — Lane A must be
/// deterministic.
pub fn seeded_shuffle_delays(step_ms: f64, count: usize, seed: u64) -> Result<Vec<f64>> {
    if count == 0 {
        return Err(DriverError::Input(
            "stagger needs at least one target".to_string(),
        ));
    }
    if !step_ms.is_finite() {
        return Err(DriverError::Input(format!(
            "stagger step_ms must be finite, got {step_ms}"
        )));
    }
    // xorshift64* — deterministic, no system randomness.
    let mut state = seed | 1;
    let mut order: Vec<usize> = (0..count).collect();
    for i in (1..count).rev() {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let j = (state.wrapping_mul(0x2545F4914F6CDD1D) >> 32) as usize % (i + 1);
        order.swap(i, j);
    }
    let mut delays = vec![0.0; count];
    for (rank, &target) in order.iter().enumerate() {
        delays[target] = rank as f64 * step_ms;
    }
    Ok(delays)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_origin() {
        let s = Stagger::new(65.0, StaggerFrom::First).unwrap();
        assert_eq!(s.delays(4).unwrap(), vec![0.0, 65.0, 130.0, 195.0]);
    }

    #[test]
    fn last_origin_reverses() {
        let s = Stagger::new(65.0, StaggerFrom::Last).unwrap();
        assert_eq!(s.delays(3).unwrap(), vec![130.0, 65.0, 0.0]);
    }

    #[test]
    fn center_origin() {
        let s = Stagger::new(100.0, StaggerFrom::Center).unwrap();
        // 5 targets: centre index 2 first, neighbours +100, ends +200.
        assert_eq!(
            s.delays(5).unwrap(),
            vec![200.0, 100.0, 0.0, 100.0, 200.0]
        );
    }

    #[test]
    fn index_origin_and_range_errors() {
        let s = Stagger::new(10.0, StaggerFrom::Index(1)).unwrap();
        assert_eq!(s.delays(3).unwrap(), vec![10.0, 0.0, 10.0]);
        assert!(s.delay_for(3, 3).is_err());
        assert!(Stagger::new(10.0, StaggerFrom::Index(9))
            .unwrap()
            .delays(3)
            .is_err());
        assert!(Stagger::new(f64::NAN, StaggerFrom::First).is_err());
    }

    #[test]
    fn seeded_shuffle_is_deterministic() {
        let a = seeded_shuffle_delays(50.0, 6, 42).unwrap();
        let b = seeded_shuffle_delays(50.0, 6, 42).unwrap();
        assert_eq!(a, b);
        let c = seeded_shuffle_delays(50.0, 6, 7).unwrap();
        assert_ne!(a, c);
        // Delays are a permutation of 0,50,...,250.
        let mut sorted = a.clone();
        sorted.sort_by(|x, y| x.partial_cmp(y).unwrap());
        assert_eq!(sorted, vec![0.0, 50.0, 100.0, 150.0, 200.0, 250.0]);
    }
}
