//! Multi-round-21 Round BK: countdown / event promo, native
//! Rust. Caller event name/date/venue, caller ticket tiers and
//! prices, caller schedule sessions. The countdown ticks from
//! a caller-supplied remaining-seconds value (the tool never
//! guesses a date or invents a price).

use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TicketTier {
    pub name: String,
    /// Caller price text (never invented).
    pub price: String,
    #[serde(default)]
    pub perks: Vec<String>,
    /// Caller remaining count; 0 = not shown.
    #[serde(default)]
    pub remaining: u32,
    #[serde(default)]
    pub featured: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduleItem {
    /// Caller time text e.g. "18:30".
    pub time: String,
    pub title: String,
    #[serde(default)]
    pub speaker: String,
    #[serde(default)]
    pub room: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventPromoRequest {
    /// countdown | tickets | schedule | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub event_name: String,
    /// Caller date text e.g. "1405/01/15" (display only).
    #[serde(default)]
    pub date_text: String,
    #[serde(default)]
    pub venue: String,
    #[serde(default)]
    pub tagline: String,
    /// Seconds remaining at render start (caller-supplied;
    /// the on-screen clock ticks down in real time).
    #[serde(default)]
    pub countdown_s: u64,
    #[serde(default)]
    pub tickets: Vec<TicketTier>,
    #[serde(default)]
    pub schedule: Vec<ScheduleItem>,
    #[serde(default)]
    pub cta: String,
    /// neon | gala | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for EventPromoRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(),
            event_name: String::new(), date_text: String::new(),
            venue: String::new(), tagline: String::new(), countdown_s: 0,
            tickets: Vec::new(), schedule: Vec::new(), cta: String::new(),
            style: String::new(), audio_path: None, width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventPromoResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub tickets: u32,
    pub sessions: u32,
    pub countdown_s: u64,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Split remaining seconds into (days, hours, mins, secs),
/// clamped at zero.
pub fn countdown_parts(remaining_s: u64) -> (u64, u64, u64, u64) {
    let d = remaining_s / 86_400;
    let h = (remaining_s % 86_400) / 3_600;
    let m = (remaining_s % 3_600) / 60;
    let s = remaining_s % 60;
    (d, h, m, s)
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3], accent: [u8; 3], accent2: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "neon" => Style { bg: [14, 16, 34, 255], panel: [28, 32, 58], ink: [245, 248, 255], muted: [165, 175, 215], accent: [90, 230, 255], accent2: [255, 110, 200] },
        "gala" => Style { bg: [20, 16, 12, 255], panel: [38, 30, 22], ink: [252, 246, 232], muted: [205, 190, 165], accent: [225, 185, 90], accent2: [255, 220, 150] },
        "minimal" => Style { bg: [247, 248, 250, 255], panel: [255, 255, 255], ink: [26, 30, 40], muted: [108, 116, 130], accent: [220, 60, 90], accent2: [40, 110, 220] },
        other => return Err(inp(format!("unknown style {other:?} (neon|gala|minimal)"))),
    })
}

pub fn run_event_promo(req: &EventPromoRequest) -> Result<EventPromoResult> {
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "countdown" | "tickets" | "schedule" | "full") {
        return Err(inp(format!(
            "unknown event-promo action {:?} (countdown|tickets|schedule|full)", req.action)));
    }
    if req.output.trim().is_empty() {
        return Err(inp(format!("event-promo {action} needs output")));
    }
    if req.tickets.len() > 6 || req.schedule.len() > 16 {
        return Err(inp("event-promo caps: tickets 6, schedule 16"));
    }
    for t in &req.tickets {
        if t.name.trim().is_empty() || t.price.trim().is_empty() {
            return Err(inp("ticket tier needs name and price (caller data; prices are never invented)"));
        }
        if t.perks.len() > 6 {
            return Err(inp("ticket perks cap 6"));
        }
    }
    for s in &req.schedule {
        if s.time.trim().is_empty() || s.title.trim().is_empty() {
            return Err(inp("schedule item needs time and title (caller data)"));
        }
    }
    if req.countdown_s > 400 * 86_400 {
        return Err(inp("countdown_s cap 400 days"));
    }
    let show_count = matches!(action.as_str(), "countdown" | "full");
    let show_tickets = matches!(action.as_str(), "tickets" | "full") && !req.tickets.is_empty();
    let show_sched = matches!(action.as_str(), "schedule" | "full") && !req.schedule.is_empty();
    if action == "tickets" && req.tickets.is_empty() {
        return Err(inp("event-promo tickets needs tickets[] (caller tiers/prices)"));
    }
    if action == "schedule" && req.schedule.is_empty() {
        return Err(inp("event-promo schedule needs schedule[] (caller sessions)"));
    }
    if action == "countdown" && req.countdown_s == 0 && req.event_name.trim().is_empty() {
        return Err(inp("event-promo countdown needs countdown_s or event_name (caller data)"));
    }
    let style_name = if req.style.is_empty() { "neon" } else { &req.style };
    let st = style_colors(style_name)?;

    let count_ms = if show_count { 6000 } else { 0 };
    let tickets_ms = if show_tickets { 6000 } else { 0 };
    let sched_ms = if show_sched { 6000 } else { 0 };
    let planned = if req.duration_ms > 0 { req.duration_ms }
        else { (count_ms + tickets_ms + sched_ms).max(5000) };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let total_seg = (count_ms + tickets_ms + sched_ms).max(1);
    let scale = duration_ms as f64 / total_seg as f64;
    let count_seg = (count_ms as f64 * scale) as u64;
    let tickets_seg = (tickets_ms as f64 * scale) as u64;

    let event_name = if req.event_name.trim().is_empty() { "Event".to_string() }
        else { req.event_name.clone() };
    let date_text = req.date_text.clone();
    let venue = req.venue.clone();
    let tagline = req.tagline.clone();
    let cta = req.cta.clone();
    let tickets = req.tickets.clone();
    let schedule = req.schedule.clone();
    let countdown_s = req.countdown_s;
    let fa = req.fa_digits;
    let num = move |s: String| if fa { crate::dataviz::fa_digits(&s) } else { s };
    let output = PathBuf::from(&req.output);
    let audio = req.audio_path.as_deref()
        .filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.is_file() {
            return Err(inp(format!("audio not found: {}", a.display())));
        }
    }
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let t = ms as f32 / 1000.0;
        let (fw, fh) = (w as f32, h as f32);
        let mut cv = Canvas::new(w, h, st.bg);
        // Confetti-ish accent dots (deterministic drift).
        for i in 0..36 {
            let seed = (i * 137 % 100) as f32 / 100.0;
            let x = (seed * fw + t * (12.0 + seed * 30.0)) % fw;
            let y = ((i * 89 % 100) as f32 / 100.0 * fh + t * 26.0) % fh;
            let color = if i % 2 == 0 { st.accent } else { st.accent2 };
            cv.disc(x, y, (fh * 0.006).clamp(2.5, 8.0), color, 0.35);
        }
        cv.text(&event_name, fw / 2.0, fh * 0.10, (fh * 0.068).clamp(30.0, 96.0), st.ink);
        let sub = [date_text.as_str(), venue.as_str()].iter()
            .filter(|s| !s.trim().is_empty()).cloned().collect::<Vec<_>>().join("  ·  ");
        if !sub.is_empty() {
            cv.text(&num(sub), fw / 2.0, fh * 0.175, (fh * 0.038).clamp(16.0, 54.0), st.accent);
        }
        if !tagline.trim().is_empty() {
            cv.text(&tagline, fw / 2.0, fh * 0.225, (fh * 0.033).clamp(14.0, 46.0), st.muted);
        }
        if show_count && ms < count_seg {
            let elapsed = ms / 1000;
            let remain = countdown_s.saturating_sub(elapsed);
            let (d, hh, mm, ss) = countdown_parts(remain);
            let cells = [(d, "DAYS"), (hh, "HOURS"), (mm, "MINS"), (ss, "SECS")];
            let pulse = 1.0 + 0.03 * (t * std::f32::consts::TAU).sin();
            for (i, (v, label)) in cells.iter().enumerate() {
                let cx = fw * (0.20 + 0.20 * i as f32);
                let card_w = fw * 0.165;
                let card_h = fh * 0.34 * if i == 3 { pulse } else { 1.0 };
                cv.rounded_rect(cx - card_w / 2.0, fh * 0.52 - card_h / 2.0,
                                cx + card_w / 2.0, fh * 0.52 + card_h / 2.0,
                                22.0, st.panel, 0.97);
                cv.rounded_rect(cx - card_w / 2.0, fh * 0.52 - card_h / 2.0,
                                cx + card_w / 2.0, fh * 0.52 - card_h / 2.0 + fh * 0.016,
                                6.0, if i % 2 == 0 { st.accent } else { st.accent2 }, 0.95);
                cv.text(&num(format!("{v:02}")), cx, fh * 0.50,
                        (fh * 0.15).clamp(54.0, 210.0), st.ink);
                cv.text(label, cx, fh * 0.63, (fh * 0.034).clamp(15.0, 48.0), st.muted);
            }
            if remain == 0 {
                cv.text("LIVE NOW", fw / 2.0, fh * 0.82,
                        (fh * 0.06).clamp(26.0, 84.0), st.accent2);
            }
            return cv.px;
        }
        let ms2 = ms - count_seg;
        if show_tickets && ms2 < tickets_seg {
            let prog = ms2 as f64 / tickets_seg.max(1) as f64;
            let n = tickets.len().min(4);
            for (i, tier) in tickets.iter().take(n).enumerate() {
                let pop = ease_out(((prog * n as f64 * 1.3) - i as f64).clamp(0.0, 1.0)) as f32;
                let cx = fw * (0.5 + (i as f32 - (n - 1) as f32 / 2.0) * 0.235);
                let card_w = fw * 0.215;
                let lift = if tier.featured { fh * 0.035 } else { 0.0 };
                let y0 = fh * (0.34 - 0.04 * pop) - lift;
                let y1 = fh * 0.86 - lift;
                let edge = if tier.featured { st.accent2 } else { st.accent };
                cv.rounded_rect(cx - card_w / 2.0 - 3.0, y0 - 3.0,
                                cx + card_w / 2.0 + 3.0, y1 + 3.0, 22.0, edge, 0.9 * pop);
                cv.rounded_rect(cx - card_w / 2.0, y0, cx + card_w / 2.0, y1,
                                20.0, st.panel, 0.98);
                if tier.featured {
                    cv.text("★", cx, y0 + fh * 0.045, (fh * 0.04).clamp(18.0, 56.0), st.accent2);
                }
                cv.text(&tier.name, cx, y0 + fh * 0.11,
                        (fh * 0.045).clamp(20.0, 64.0), st.ink);
                cv.text(&num(tier.price.clone()), cx, y0 + fh * 0.22,
                        (fh * 0.062).clamp(28.0, 88.0), edge);
                for (j, perk) in tier.perks.iter().take(4).enumerate() {
                    cv.text(&format!("✓ {perk}"), cx, y0 + fh * (0.32 + 0.065 * j as f32),
                            (fh * 0.03).clamp(13.0, 42.0), st.muted);
                }
                if tier.remaining > 0 {
                    cv.text(&num(format!("{} left", tier.remaining)), cx, y1 - fh * 0.05,
                            (fh * 0.032).clamp(14.0, 46.0), st.accent2);
                }
            }
            if !cta.trim().is_empty() {
                cv.text(&cta, fw / 2.0, fh * 0.935, (fh * 0.042).clamp(18.0, 60.0), st.accent);
            }
            return cv.px;
        }
        // Schedule.
        let ms3 = ms - count_seg - tickets_seg;
        let sched_seg = (sched_ms as f64 * scale).max(1.0);
        let prog = (ms3 as f64 / sched_seg).clamp(0.0, 1.0);
        let shown = ((prog * schedule.len() as f64 * 1.25).ceil() as usize)
            .min(schedule.len());
        let rows = schedule.len().min(8);
        let row_h = fh * 0.58 / rows.max(1) as f32;
        for (i, item) in schedule.iter().take(shown.min(8)).enumerate() {
            let y = fh * 0.30 + row_h * i as f32;
            let pop = ease_out(((prog * schedule.len() as f64 * 1.25) - i as f64).clamp(0.0, 1.0)) as f32;
            cv.rounded_rect(fw * 0.12, y, fw * (0.12 + 0.76 * pop), y + row_h * 0.84,
                            14.0, st.panel, 0.97);
            cv.disc(fw * 0.155, y + row_h * 0.42, (fh * 0.014).clamp(6.0, 20.0),
                    if i % 2 == 0 { st.accent } else { st.accent2 }, 1.0);
            let size = (row_h * 0.44).clamp(15.0, 54.0);
            let time = num(item.time.clone());
            let tw = cv.text_width(&time, size);
            cv.text(&time, fw * 0.19 + tw / 2.0, y + row_h * 0.42, size, st.accent);
            let title_w = cv.text_width(&item.title, size);
            cv.text(&item.title, fw * 0.34 + title_w / 2.0, y + row_h * 0.42, size, st.ink);
            let meta = [item.speaker.as_str(), item.room.as_str()].iter()
                .filter(|s| !s.trim().is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            if !meta.is_empty() {
                let mw = cv.text_width(&meta, size * 0.82);
                cv.text(&meta, fw * 0.86 - mw / 2.0, y + row_h * 0.42, size * 0.82, st.muted);
            }
        }
        if schedule.len() > 8 {
            cv.text(&num(format!("+{} more", schedule.len() - 8)), fw / 2.0, fh * 0.93,
                    (fh * 0.034).clamp(15.0, 48.0), st.muted);
        } else if !cta.trim().is_empty() {
            cv.text(&cta, fw / 2.0, fh * 0.93, (fh * 0.042).clamp(18.0, 60.0), st.accent);
        }
        cv.px
    })?;
    let info = probe_media(&output)?;
    Ok(EventPromoResult {
        action, output: output.display().to_string(),
        width: info.width, height: info.height,
        duration_ms: info.duration_ms, frames,
        tickets: req.tickets.len() as u32,
        sessions: req.schedule.len() as u32,
        countdown_s,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller event/tickets/schedule only; prices and dates never invented".into(),
            "countdown ticks in real time from caller countdown_s".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_math_and_refusals() {
        assert_eq!(countdown_parts(0), (0, 0, 0, 0));
        assert_eq!(countdown_parts(90_061), (1, 1, 1, 1));
        assert_eq!(countdown_parts(59), (0, 0, 0, 59));
        for req in [
            EventPromoRequest { action: "tickets".into(), output: "o.mp4".into(), ..Default::default() },
            EventPromoRequest { action: "schedule".into(), output: "o.mp4".into(), ..Default::default() },
            EventPromoRequest { action: "countdown".into(), output: "o.mp4".into(), ..Default::default() },
            EventPromoRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
            EventPromoRequest { action: "tickets".into(), output: "o.mp4".into(),
                tickets: vec![TicketTier { name: "VIP".into(), ..Default::default() }],
                ..Default::default() },
        ] {
            assert!(run_event_promo(&req).is_err());
        }
    }
}
