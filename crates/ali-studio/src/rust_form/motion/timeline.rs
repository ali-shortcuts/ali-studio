//! `timeline(sequence, options)` — one paused sequence of animation segments.
//!
//! A sequence is an array of segments `[subject, keyframes, options]`.
//! Each segment starts when the previous one ends unless `at` overrides it:
//! an absolute time in seconds, a label, or `+`/`-` relative to the previous
//! segment's start/end. Labels mark times. A sequence-level `duration`
//! stretches every segment, label, and callback to fit.
//!
//! Everything is a pure function of time: `Timeline::value_at(subject,
//! property, t_ms)` returns the animated value at any millisecond, which is
//! exactly what Lane A needs to screenshot frame `n` at `t = n / fps`.
//! Segments can mix subjects (HTML, SVG, motion values, objects) in one
//! sequence; here a subject is an id string and a property is a name
//! (`x`, `y`, `opacity`, `scale`, `rotate`, ...).

use super::ease::{Ease, Spring};

/// One keyframe: value at an offset (ms) inside its segment.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Keyframe {
    pub at_ms: f64,
    pub value: f64,
}

impl Keyframe {
    pub fn new(at_ms: f64, value: f64) -> Keyframe {
        Keyframe { at_ms, value }
    }
}

/// How a segment interpolates between its keyframes.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Transition {
    /// Keyframe interpolation with an easing. Default easing is `easeOut`
    /// in Motion; here the caller must name it (no silent default).
    Keyframes(Ease),
    /// Spring physics. The spring is integrated from the segment start, so
    /// a seek goes through the paused timeline's time, never wall-clock.
    Spring(Spring),
}

impl Transition {
    /// Value between keyframes `from` -> `to` at local progress `p in [0,1]`,
    /// or at local time `t_s` for a spring. `segment_ms` is the segment's
    /// total duration; a spring segment must declare one (springs never end
    /// on their own).
    pub fn value_between(
        &self,
        from: f64,
        to: f64,
        p: f64,
        t_s: f64,
        _segment_ms: f64,
    ) -> f64 {
        match self {
            Transition::Keyframes(ease) => from + (to - from) * ease.apply(p),
            Transition::Spring(spring) => spring.value_at(from, to, t_s),
        }
    }
}

/// Where a segment starts, mirroring Motion's `at` option.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum At {
    /// Default: when the previous segment ends.
    AfterPrevious,
    /// Absolute time in seconds from the timeline start.
    Seconds(f64),
    /// At a label defined earlier in the sequence.
    Label(String),
    /// Relative to the previous segment's start: `+2` / `-0.5` seconds.
    RelativeToPrevStart(f64),
    /// Relative to the previous segment's end: `+2` / `-0.5` seconds.
    RelativeToPrevEnd(f64),
}

impl At {
    /// Parse Motion's `at` strings: `"label"`, `"+2"`, `"-0.5"`,
    /// `"<label>"` is a label name; a bare number is absolute seconds.
    /// `None` means the default (after previous).
    pub fn parse(s: Option<&str>) -> Result<At, String> {
        let Some(s) = s else {
            return Ok(At::AfterPrevious);
        };
        let s = s.trim();
        if s.is_empty() {
            return Ok(At::AfterPrevious);
        }
        if let Some(rest) = s.strip_prefix('+') {
            let v: f64 = rest
                .parse()
                .map_err(|_| format!("bad relative at: {s}"))?;
            return Ok(At::RelativeToPrevEnd(v));
        }
        if let Some(rest) = s.strip_prefix('-') {
            let v: f64 = rest
                .parse()
                .map_err(|_| format!("bad relative at: {s}"))?;
            return Ok(At::RelativeToPrevEnd(-v));
        }
        if let Ok(v) = s.parse::<f64>() {
            if v < 0.0 {
                return Err("absolute at must be >= 0 seconds".to_string());
            }
            return Ok(At::Seconds(v));
        }
        Ok(At::Label(s.to_string()))
    }
}

/// One animation segment: one subject, one property, keyframes, transition.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Segment {
    pub subject: String,
    pub property: String,
    pub keyframes: Vec<Keyframe>,
    pub transition: Transition,
    pub at: At,
    /// Stagger delay (ms) added per index when this segment is one of a
    /// group. Resolved relative to the previous segment's START, so a group
    /// of N starts at group_start + i * stagger_ms. 0 for a single segment.
    pub stagger_ms: f64,
    /// Duration override (ms). Required for spring segments; for keyframe
    /// segments it defaults to the last keyframe's time.
    pub duration_ms: Option<f64>,
}

impl Segment {
    pub fn new(
        subject: &str,
        property: &str,
        keyframes: Vec<Keyframe>,
        transition: Transition,
    ) -> Result<Segment, String> {
        if subject.is_empty() || property.is_empty() {
            return Err("segment needs a non-empty subject and property".to_string());
        }
        if keyframes.len() < 2 {
            return Err("a segment needs at least 2 keyframes".to_string());
        }
        let mut sorted = keyframes.clone();
        sorted.sort_by(|a, b| a.at_ms.partial_cmp(&b.at_ms).unwrap());
        if sorted[0].at_ms < 0.0 {
            return Err("keyframe times must be >= 0".to_string());
        }
        if sorted.windows(2).any(|w| w[0].at_ms == w[1].at_ms) {
            return Err("duplicate keyframe times in one segment".to_string());
        }
        Ok(Segment {
            subject: subject.to_string(),
            property: property.to_string(),
            keyframes: sorted,
            transition,
            at: At::AfterPrevious,
            stagger_ms: 0.0,
            duration_ms: None,
        })
    }

    pub fn at(mut self, at: At) -> Segment {
        self.at = at;
        self
    }

    pub fn stagger(mut self, stagger_ms: f64) -> Result<Segment, String> {
        if stagger_ms < 0.0 {
            return Err("stagger must be >= 0 ms".to_string());
        }
        self.stagger_ms = stagger_ms;
        Ok(self)
    }

    pub fn duration(mut self, duration_ms: f64) -> Result<Segment, String> {
        if duration_ms <= 0.0 {
            return Err("segment duration must be > 0 ms".to_string());
        }
        self.duration_ms = Some(duration_ms);
        Ok(self)
    }

    /// Segment length in ms: explicit duration, else last keyframe time.
    pub fn length_ms(&self) -> f64 {
        match self.duration_ms {
            Some(d) => d,
            None => self.keyframes.last().map(|k| k.at_ms).unwrap_or(0.0),
        }
    }

    /// Value of this segment at local time `t_ms` (ms since segment start).
    /// Before the first keyframe: first value. After the last: last value
    /// for keyframes; for a spring, the integrated value at `t_ms`.
    pub fn value_at_local(&self, t_ms: f64) -> f64 {
        let first = self.keyframes[0];
        let last = *self.keyframes.last().unwrap();
        if t_ms <= first.at_ms {
            return first.value;
        }
        match &self.transition {
            Transition::Spring(_) => {
                // A spring runs from the first keyframe value towards the
                // last keyframe value over the whole segment.
                let t_s = (t_ms - first.at_ms) / 1000.0;
                let p = t_ms / self.length_ms().max(1.0);
                self.transition
                    .value_between(first.value, last.value, p, t_s, self.length_ms())
            }
            Transition::Keyframes(_) => {
                if t_ms >= last.at_ms {
                    return last.value;
                }
                for w in self.keyframes.windows(2) {
                    if t_ms >= w[0].at_ms && t_ms <= w[1].at_ms {
                        let span = w[1].at_ms - w[0].at_ms;
                        let p = if span == 0.0 {
                            1.0
                        } else {
                            (t_ms - w[0].at_ms) / span
                        };
                        return self.transition.value_between(
                            w[0].value,
                            w[1].value,
                            p,
                            t_ms / 1000.0,
                            self.length_ms(),
                        );
                    }
                }
                last.value
            }
        }
    }
}

/// A paused timeline: resolved segment start times + labels, and a pure
/// `value_at` over the whole sequence.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Timeline {
    pub segments: Vec<Segment>,
    /// Resolved start time (ms) per segment, same order as `segments`.
    pub starts_ms: Vec<f64>,
    pub labels_ms: Vec<(String, f64)>,
    /// Sequence-level duration stretch: if set, every segment/label time is
    /// scaled so the timeline lasts exactly this long.
    pub duration_ms: Option<f64>,
}

impl Timeline {
    /// Build and resolve a timeline. Labels are declared with
    /// `labels: &[("name", seconds)]` and must point at or before the
    /// timeline end; a segment may reference a label defined anywhere in
    /// the list (labels are timeline-wide, like Motion's).
    pub fn new(
        segments: Vec<Segment>,
        labels: &[(&str, f64)],
        duration_ms: Option<f64>,
    ) -> Result<Timeline, String> {
        if segments.is_empty() {
            return Err("a timeline needs at least one segment".to_string());
        }
        // Spring segments must declare a duration: a spring never ends alone.
        for seg in &segments {
            if matches!(seg.transition, Transition::Spring(_)) && seg.duration_ms.is_none() {
                return Err(format!(
                    "spring segment {}:{} needs an explicit duration_ms",
                    seg.subject, seg.property
                ));
            }
        }
        let mut labels_ms: Vec<(String, f64)> = labels
            .iter()
            .map(|(n, s)| {
                if *s < 0.0 {
                    Err(format!("label {n} must be >= 0 seconds"))
                } else {
                    Ok((n.to_string(), s * 1000.0))
                }
            })
            .collect::<Result<_, _>>()?;
        labels_ms.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());

        let mut starts_ms = Vec::with_capacity(segments.len());
        let mut prev_start = 0.0f64;
        let mut prev_end = 0.0f64;
        for seg in &segments {
            let start = match &seg.at {
                At::AfterPrevious => prev_end,
                At::Seconds(s) => s * 1000.0,
                At::Label(name) => labels_ms
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, t)| *t)
                    .ok_or_else(|| format!("unknown label: {name}"))?,
                At::RelativeToPrevStart(d) => prev_start + d * 1000.0,
                At::RelativeToPrevEnd(d) => prev_end + d * 1000.0,
            };
            if start < 0.0 {
                return Err("segment start must be >= 0 ms".to_string());
            }
            // Stagger delays a segment relative to the PREVIOUS segment's
            // start (not its end): in a stagger group of N, segment i
            // starts at group_start + i * stagger_ms. Without this, the
            // chain (prev_end) and the stagger would compound and the
            // group would spread out far beyond the intended delay.
            let start = if seg.stagger_ms > 0.0 && seg.at == At::AfterPrevious {
                prev_start + seg.stagger_ms
            } else {
                start + seg.stagger_ms
            };
            starts_ms.push(start);
            prev_start = start;
            prev_end = (start + seg.length_ms()).max(prev_end);
        }

        let mut tl = Timeline {
            segments,
            starts_ms,
            labels_ms,
            duration_ms: None,
        };
        if let Some(d) = duration_ms {
            tl = tl.stretch_to(d)?;
        }
        Ok(tl)
    }

    /// Total duration in ms (last segment end, or the stretch target).
    pub fn total_ms(&self) -> f64 {
        match self.duration_ms {
            Some(d) => d,
            None => self
                .segments
                .iter()
                .zip(self.starts_ms.iter())
                .map(|(s, st)| st + s.length_ms())
                .fold(0.0f64, f64::max),
        }
    }

    /// Stretch every segment/label to fit exactly `duration_ms`.
    /// This mirrors Motion's sequence-level `duration`: it scales times,
    /// it does not change values.
    pub fn stretch_to(mut self, duration_ms: f64) -> Result<Timeline, String> {
        if duration_ms <= 0.0 {
            return Err("timeline duration must be > 0 ms".to_string());
        }
        let current = self.total_ms();
        if current <= 0.0 {
            return Err("cannot stretch a zero-length timeline".to_string());
        }
        let k = duration_ms / current;
        for st in self.starts_ms.iter_mut() {
            *st *= k;
        }
        for (_, t) in self.labels_ms.iter_mut() {
            *t *= k;
        }
        for seg in self.segments.iter_mut() {
            for kf in seg.keyframes.iter_mut() {
                kf.at_ms *= k;
            }
            if let Some(d) = seg.duration_ms {
                seg.duration_ms = Some(d * k);
            }
        }
        self.duration_ms = Some(duration_ms);
        Ok(self)
    }

    /// Value of `subject.property` at absolute time `t_ms`.
    /// Before the first segment covering it: the first keyframe value.
    /// After the last: the last value (keyframes) or the spring's value at
    /// the segment's end (springs freeze at their declared duration).
    /// No segment for that subject/property: `None`.
    pub fn value_at(&self, subject: &str, property: &str, t_ms: f64) -> Option<f64> {
        let mut found: Option<(f64, f64)> = None; // (segment start, value)
        for (seg, start) in self.segments.iter().zip(self.starts_ms.iter()) {
            if seg.subject != subject || seg.property != property {
                continue;
            }
            let end = start + seg.length_ms();
            if t_ms < *start {
                // Segment has not started yet: value is its first keyframe.
                let v = seg.keyframes[0].value;
                found = Some((*start, v));
                break;
            }
            if t_ms <= end {
                return Some(seg.value_at_local(t_ms - start));
            }
            found = Some((*start, seg.value_at_local(seg.length_ms())));
        }
        found.map(|(_, v)| v)
    }

    /// `stagger()` helper: build `count` copies of a segment template for
    /// subjects `{base}[0..count]`, each delayed `stagger_ms` after the last.
    pub fn stagger_group(
        template: &Segment,
        base_subject: &str,
        count: usize,
        stagger_ms: f64,
    ) -> Result<Vec<Segment>, String> {
        if count == 0 {
            return Err("stagger group needs at least 1 subject".to_string());
        }
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let mut seg = template.clone();
            seg.subject = format!("{base_subject}[{i}]");
            // The step, not the cumulative delay: Timeline resolves a
            // staggered segment relative to the previous segment's start,
            // so segment i starts at group_start + i * stagger_ms.
            seg.stagger_ms = if i == 0 { 0.0 } else { stagger_ms };
            out.push(seg);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ease::Ease;

    fn kf(pairs: &[(f64, f64)]) -> Vec<Keyframe> {
        pairs.iter().map(|&(t, v)| Keyframe::new(t, v)).collect()
    }

    fn seg(subject: &str, property: &str, pairs: &[(f64, f64)]) -> Segment {
        Segment::new(
            subject,
            property,
            kf(pairs),
            Transition::Keyframes(Ease::EaseOut),
        )
        .unwrap()
    }

    #[test]
    fn sequential_segments_chain() {
        let opacity = Segment::new(
            "#box",
            "opacity",
            kf(&[(0.0, 0.0), (500.0, 1.0)]),
            Transition::Keyframes(Ease::Linear),
        )
        .unwrap();
        let tl = Timeline::new(
            vec![
                seg("#box", "x", &[(0.0, 0.0), (1000.0, 100.0)]),
                opacity,
            ],
            &[],
            None,
        )
        .unwrap();
        assert_eq!(tl.starts_ms, vec![0.0, 1000.0]);
        assert_eq!(tl.total_ms(), 1500.0);
        assert_eq!(tl.value_at("#box", "x", 0.0), Some(0.0));
        assert_eq!(tl.value_at("#box", "x", 1000.0), Some(100.0));
        assert_eq!(tl.value_at("#box", "opacity", 1250.0), Some(0.5));
        assert_eq!(tl.value_at("#box", "y", 500.0), None);
    }

    #[test]
    fn at_absolute_label_and_relative() {
        let tl = Timeline::new(
            vec![
                seg("#a", "x", &[(0.0, 0.0), (1000.0, 10.0)]),
                seg("#b", "x", &[(0.0, 0.0), (1000.0, 20.0)])
                    .at(At::Seconds(0.5)),
                seg("#c", "x", &[(0.0, 0.0), (1000.0, 30.0)])
                    .at(At::Label("mid".to_string())),
                seg("#d", "x", &[(0.0, 0.0), (500.0, 40.0)])
                    .at(At::RelativeToPrevEnd(-0.25)),
            ],
            &[("mid", 1.0)],
            None,
        )
        .unwrap();
        // #d is 0.25 s before #c's end (1000 + 1000 = 2000 ms).
        assert_eq!(tl.starts_ms, vec![0.0, 500.0, 1000.0, 1750.0]);
    }

    #[test]
    fn at_parse_forms() {
        assert_eq!(At::parse(None).unwrap(), At::AfterPrevious);
        assert_eq!(At::parse(Some("1.5")).unwrap(), At::Seconds(1.5));
        assert_eq!(At::parse(Some("+2")).unwrap(), At::RelativeToPrevEnd(2.0));
        assert_eq!(
            At::parse(Some("-0.5")).unwrap(),
            At::RelativeToPrevEnd(-0.5)
        );
        assert_eq!(
            At::parse(Some("intro")).unwrap(),
            At::Label("intro".to_string())
        );
        assert!(At::parse(Some("-1.5")).is_ok()); // relative, may go negative -> caught at build
        assert!(At::parse(Some("abc+")).is_ok()); // label
    }

    #[test]
    fn unknown_label_is_an_error() {
        let r = Timeline::new(
            vec![seg("#a", "x", &[(0.0, 0.0), (100.0, 1.0)])
                .at(At::Label("nope".to_string()))],
            &[],
            None,
        );
        assert!(r.is_err());
    }

    #[test]
    fn spring_segment_needs_duration() {
        let spring = Segment::new(
            "#box",
            "x",
            kf(&[(0.0, 0.0), (1000.0, 100.0)]),
            Transition::Spring(Spring::new(170.0, 26.0, 1.0).unwrap()),
        )
        .unwrap();
        assert!(Timeline::new(vec![spring.clone()], &[], None).is_err());
        let spring = spring.duration(1200.0).unwrap();
        let tl = Timeline::new(vec![spring], &[], None).unwrap();
        assert_eq!(tl.total_ms(), 1200.0);
        // Spring is a pure function of time: same t, same value.
        let a = tl.value_at("#box", "x", 600.0).unwrap();
        let b = tl.value_at("#box", "x", 600.0).unwrap();
        assert_eq!(a, b);
        assert!(a > 0.0 && a < 200.0);
    }

    #[test]
    fn stretch_scales_times_not_values() {
        let tl = Timeline::new(
            vec![seg("#box", "x", &[(0.0, 0.0), (1000.0, 100.0)])],
            &[],
            Some(2000.0),
        )
        .unwrap();
        assert_eq!(tl.total_ms(), 2000.0);
        assert_eq!(tl.value_at("#box", "x", 2000.0), Some(100.0));
        assert!(tl.value_at("#box", "x", 1000.0).unwrap() > 0.0);
    }

    #[test]
    fn stagger_group_delays_each_subject() {
        let template = seg("#badge", "opacity", &[(0.0, 0.0), (300.0, 1.0)]);
        let group = Timeline::stagger_group(&template, "#badge", 3, 100.0).unwrap();
        assert_eq!(group[0].subject, "#badge[0]");
        assert_eq!(group[0].stagger_ms, 0.0);
        assert_eq!(group[2].stagger_ms, 100.0, "stagger stores the step, not the cumulative delay");
        let tl = Timeline::new(group, &[], None).unwrap();
        assert_eq!(tl.starts_ms, vec![0.0, 100.0, 200.0]);
    }

    #[test]
    fn segment_validation() {
        assert!(Segment::new("#a", "x", kf(&[(0.0, 0.0)]), Transition::Keyframes(Ease::Linear)).is_err());
        assert!(Segment::new("#a", "x", kf(&[(500.0, 1.0), (0.0, 0.0)]), Transition::Keyframes(Ease::Linear)).is_ok());
        assert!(Segment::new("", "x", kf(&[(0.0, 0.0), (1.0, 1.0)]), Transition::Keyframes(Ease::Linear)).is_err());
        assert!(Segment::new("#a", "x", kf(&[(0.0, 0.0), (0.0, 1.0)]), Transition::Keyframes(Ease::Linear)).is_err());
    }
}
