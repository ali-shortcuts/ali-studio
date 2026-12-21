//! Multi-round-18 Round AZ: recipe / social-commerce live
//! shopping overlays, native Rust. Products, prices, stock,
//! codes and ticker text are caller-supplied — nothing is
//! invented, no platform is contacted, no weights.

use crate::frameio::decode_rgba_image;
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShopProduct {
    pub name: String,
    /// Caller price (major units); 0 = price not shown.
    #[serde(default)]
    pub price: f64,
    /// Caller old price for a discount badge; 0 = none.
    #[serde(default)]
    pub old_price: f64,
    #[serde(default)]
    pub currency: String,
    /// Caller order/discount code shown as text (never a fake QR).
    #[serde(default)]
    pub code: String,
    /// Caller stock left; 0 = stock bar not shown.
    #[serde(default)]
    pub stock: u32,
    /// Caller stock at start for the bar fraction; 0 = stock.
    #[serde(default)]
    pub stock_total: u32,
    #[serde(default)]
    pub hold_ms: u64,
    #[serde(default)]
    pub image_path: String,
    /// Recipe mode: caller ingredient/step line.
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShopLiveRequest {
    /// product | countdown | ticker | recipe | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub host_name: String,
    /// Caller clip/image backdrop (host camera / kitchen).
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub products: Vec<ShopProduct>,
    /// Sale countdown length; 0 = no countdown.
    #[serde(default)]
    pub countdown_ms: u64,
    #[serde(default)]
    pub ticker_text: String,
    #[serde(default)]
    pub discount_code: String,
    /// live | recipe | minimal
    #[serde(default)]
    pub style: String,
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

impl Default for ShopLiveRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            host_name: String::new(), source_path: None, products: Vec::new(),
            countdown_ms: 0, ticker_text: String::new(), discount_code: String::new(),
            style: String::new(), width: 0, height: 0, duration_ms: 0, fps: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShopLiveResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub products: u32,
    pub max_discount_pct: f64,
    pub countdown_ms: u64,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Discount percent from caller prices; 0 when not a real cut.
pub fn discount_pct(price: f64, old_price: f64) -> f64 {
    if price > 0.0 && old_price > price {
        (1.0 - price / old_price) * 100.0
    } else {
        0.0
    }
}

/// Remaining countdown at `ms` into the render.
pub fn countdown_remaining(countdown_ms: u64, ms: u64) -> u64 {
    countdown_ms.saturating_sub(ms)
}

pub fn fmt_clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], muted: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "live" => Style { bg: [24, 16, 28, 255], panel: [36, 26, 44], ink: [250, 246, 252], accent: [255, 84, 112], muted: [198, 186, 210] },
        "recipe" => Style { bg: [252, 246, 236, 255], panel: [255, 255, 255], ink: [44, 34, 26], accent: [226, 110, 40], muted: [130, 112, 96] },
        "minimal" => Style { bg: [16, 18, 22, 255], panel: [26, 29, 36], ink: [244, 246, 250], accent: [250, 190, 70], muted: [158, 166, 180] },
        other => return Err(inp(format!("unknown style {other:?} (live|recipe|minimal)"))),
    })
}

fn fmt_price(v: f64) -> String {
    if (v - v.round()).abs() < 0.005 {
        // Thousands separators, deterministic.
        let n = v.round() as i64;
        let s = n.abs().to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        if n < 0 { format!("-{out}") } else { out }
    } else {
        format!("{v:.2}")
    }
}

pub fn run_shop_live(req: &ShopLiveRequest) -> Result<ShopLiveResult> {
    let action = req.action.as_str();
    if !matches!(action, "product" | "countdown" | "ticker" | "recipe" | "full") {
        return Err(inp(format!(
            "unknown shop-live action {action:?} (product|countdown|ticker|recipe|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("shop-live needs output"));
    }
    if req.products.len() > 32 {
        return Err(inp("shop-live caps: products 32"));
    }
    let has_source = req.source_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    if let Some(p) = req.source_path.as_deref().filter(|s| !s.trim().is_empty()) {
        if !Path::new(p).exists() {
            return Err(inp(format!("source_path {p} not found")));
        }
    }
    match action {
        "product" | "recipe" if req.products.is_empty() => {
            return Err(inp("shop-live product/recipe needs products[] (caller items/prices)"));
        }
        "countdown" if req.countdown_ms == 0 => {
            return Err(inp("shop-live countdown needs countdown_ms > 0 (caller sale end)"));
        }
        "ticker" if req.ticker_text.trim().is_empty() && req.discount_code.trim().is_empty() => {
            return Err(inp("shop-live ticker needs ticker_text or discount_code (caller text)"));
        }
        "full" if req.products.is_empty() && req.countdown_ms == 0 && req.ticker_text.trim().is_empty() => {
            return Err(inp("shop-live full needs products[], countdown_ms or ticker_text"));
        }
        _ => {}
    }
    let style_name = if req.style.is_empty() {
        if action == "recipe" { "recipe" } else { "live" }
    } else {
        &req.style
    };
    let st = style_colors(style_name)?;

    // Product rotation spans.
    let mut spans: Vec<(usize, u64, u64)> = Vec::new();
    let mut t = 0u64;
    if matches!(action, "product" | "recipe" | "full") {
        for (i, p) in req.products.iter().enumerate() {
            let hold = if p.hold_ms == 0 { 4000 } else { p.hold_ms.max(1000) };
            spans.push((i, t, t + hold));
            t += hold;
        }
    }
    let planned = if req.duration_ms > 0 {
        req.duration_ms
    } else if t > 0 {
        t
    } else if req.countdown_ms > 0 {
        req.countdown_ms.min(30_000)
    } else {
        8000
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1080 } else { req.width },
        if req.height == 0 { 1920 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    let backdrop: Option<Vec<u8>> = if has_source {
        let info = probe_media(Path::new(req.source_path.as_ref().unwrap())).ok();
        match info {
            Some(info) if info.width > 0 => {
                decode_rgba_image(Path::new(req.source_path.as_ref().unwrap()), w, h).ok()
            }
            _ => None,
        }
    } else {
        None
    };
    // Product images decoded once at card size.
    let mut product_imgs: Vec<Option<Vec<u8>>> = Vec::new();
    for p in &req.products {
        if p.image_path.trim().is_empty() {
            product_imgs.push(None);
        } else {
            let path = Path::new(p.image_path.trim());
            if !path.exists() {
                return Err(inp(format!("product image {} not found", p.image_path)));
            }
            product_imgs.push(decode_rgba_image(path, 480, 480).ok());
        }
    }
    let audio: Option<PathBuf> = if has_source {
        pad_audio(Path::new(req.source_path.as_ref().unwrap()), duration_ms, "shop").ok()
    } else {
        None
    };

    let products = req.products.clone();
    let title = req.title.clone();
    let host = req.host_name.clone();
    let ticker = if req.ticker_text.trim().is_empty() {
        if req.discount_code.trim().is_empty() {
            String::new()
        } else {
            format!("CODE: {}", req.discount_code)
        }
    } else if req.discount_code.trim().is_empty() {
        req.ticker_text.clone()
    } else {
        format!("{}   ·   CODE: {}", req.ticker_text, req.discount_code)
    };
    let countdown_ms = req.countdown_ms;
    let fa = req.fa_digits;
    let show_card = matches!(action, "product" | "recipe" | "full") && !products.is_empty();
    let show_count = matches!(action, "countdown" | "full") && countdown_ms > 0;
    let show_ticker = matches!(action, "ticker" | "full") && !ticker.is_empty();
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        if let Some(img) = &backdrop {
            cv.blit_rgba(img, w, h, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 1.0);
            cv.rect(0.0, 0.0, fw, fh * 0.16, [0, 0, 0], 0.35);
        }
        // LIVE badge (pulsing dot) + host/title.
        let pulse = 0.65 + 0.35 * ((ms as f32 / 500.0).sin() * 0.5 + 0.5);
        cv.rounded_rect(fw * 0.04, fh * 0.03, fw * 0.30, fh * 0.075, 14.0, [220, 30, 50], 1.0);
        cv.disc(fw * 0.085, fh * 0.0525, fh * 0.011, [255, 255, 255], pulse);
        cv.text("LIVE", fw * 0.185, fh * 0.0525, (fh * 0.032).clamp(18.0, 64.0), [255, 255, 255]);
        let head = if !host.trim().is_empty() { &host } else { &title };
        if !head.trim().is_empty() {
            cv.text(head, fw * 0.62, fh * 0.0525, (fh * 0.034).clamp(18.0, 68.0), st.ink);
        }
        if show_count {
            let remain = countdown_remaining(countdown_ms, ms);
            let label = if remain == 0 { "ENDED".to_string() } else { fmt_clock(remain) };
            let label = if fa { crate::dataviz::fa_digits(&label) } else { label };
            cv.rounded_rect(fw * 0.30, fh * 0.09, fw * 0.70, fh * 0.15, 16.0, [0, 0, 0], 0.62);
            cv.text(&label, fw / 2.0, fh * 0.12, (fh * 0.045).clamp(24.0, 90.0), [255, 220, 90]);
        }
        if show_card {
            let (idx, a, b) = spans.iter().find(|&&(_, a, b)| ms >= a && ms < b)
                .copied().unwrap_or(*spans.last().unwrap());
            let p = &products[idx];
            let prog = (ms - a) as f32 / (b - a).max(1) as f32;
            let slide = crate::raster::ease_out((prog * 6.0).min(1.0) as f64) as f32;
            let card_y = fh * (0.60 + 0.06 * (1.0 - slide));
            cv.rounded_rect(fw * 0.05, card_y, fw * 0.95, fh * 0.88, 26.0, st.panel, 0.96);
            cv.rect(fw * 0.05, card_y, fw * 0.95, card_y + fh * 0.012, st.accent, 1.0);
            if let Some(Some(img)) = product_imgs.get(idx) {
                cv.blit_rgba(img, 480, 480, fw * 0.08, card_y + fh * 0.03, fw * 0.40, card_y + fh * 0.20, "cover", 1.0, 0.0, 0.0, 1.0);
            }
            let tx = if product_imgs.get(idx).map(|o| o.is_some()).unwrap_or(false) { fw * 0.68 } else { fw / 2.0 };
            draw_wrapped(&mut cv, &p.name, tx, card_y + fh * 0.07, (fh * 0.040).clamp(22.0, 80.0), fw * 0.52, st.ink);
            if p.price > 0.0 {
                let cur = if p.currency.trim().is_empty() { "" } else { p.currency.trim() };
                let price = format!("{} {}", fmt_price(p.price), cur);
                let price = if fa { crate::dataviz::fa_digits(&price) } else { price };
                cv.text(&price, tx, card_y + fh * 0.14, (fh * 0.048).clamp(26.0, 96.0), st.accent);
                if p.old_price > p.price {
                    let old = format!("{}", fmt_price(p.old_price));
                    let old = if fa { crate::dataviz::fa_digits(&old) } else { old };
                    let ow = cv.text_width(&old, (fh * 0.032).clamp(18.0, 64.0));
                    cv.text(&old, tx, card_y + fh * 0.185, (fh * 0.032).clamp(18.0, 64.0), st.muted);
                    cv.line(tx - ow / 2.0, card_y + fh * 0.185, tx + ow / 2.0, card_y + fh * 0.185, 3.0, st.accent, 1.0);
                    let pct = format!("-{:.0}%", discount_pct(p.price, p.old_price));
                    let pct = if fa { crate::dataviz::fa_digits(&pct) } else { pct };
                    cv.rounded_rect(fw * 0.78, card_y + fh * 0.02, fw * 0.93, card_y + fh * 0.065, 12.0, st.accent, 1.0);
                    cv.text(&pct, fw * 0.855, card_y + fh * 0.0425, (fh * 0.030).clamp(16.0, 60.0), [255, 255, 255]);
                }
            }
            if !p.note.trim().is_empty() {
                draw_wrapped(&mut cv, &p.note, fw / 2.0, card_y + fh * 0.208, (fh * 0.030).clamp(16.0, 60.0), fw * 0.84, st.muted);
            }
            if p.stock > 0 {
                let total = if p.stock_total == 0 { p.stock } else { p.stock_total.max(p.stock) };
                let frac = p.stock as f32 / total as f32;
                cv.rounded_rect(fw * 0.10, fh * 0.845, fw * 0.90, fh * 0.862, 8.0, st.muted, 0.35);
                cv.rounded_rect(fw * 0.10, fh * 0.845, fw * (0.10 + 0.80 * frac), fh * 0.862, 8.0, st.accent, 1.0);
                let stock = format!("{} left", p.stock);
                let stock = if fa { crate::dataviz::fa_digits(&stock) } else { stock };
                cv.text(&stock, fw / 2.0, fh * 0.836, (fh * 0.026).clamp(14.0, 52.0), st.muted);
            }
            if !p.code.trim().is_empty() {
                cv.text(&format!("CODE: {}", p.code), fw / 2.0, fh * 0.905, (fh * 0.030).clamp(16.0, 60.0), st.ink);
            }
            let counter = format!("{} / {}", idx + 1, products.len());
            let counter = if fa { crate::dataviz::fa_digits(&counter) } else { counter };
            cv.text(&counter, fw * 0.12, card_y + fh * 0.035, (fh * 0.026).clamp(14.0, 52.0), st.muted);
        }
        if show_ticker {
            cv.rect(0.0, fh * 0.94, fw, fh, [0, 0, 0], 0.78);
            let size = (fh * 0.032).clamp(18.0, 64.0);
            let tw = cv.text_width(&ticker, size).max(1.0);
            let speed = fw * 0.25; // px per second
            let travel = tw + fw;
            let x = fw - ((ms as f32 / 1000.0 * speed) % travel) + tw / 2.0;
            cv.text(&ticker, x, fh * 0.97, size, [255, 255, 255]);
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    Ok(ShopLiveResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        products: req.products.len() as u32,
        max_discount_pct: req.products.iter().map(|p| discount_pct(p.price, p.old_price)).fold(0.0, f64::max),
        countdown_ms,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller products/prices/stock/codes only; nothing invented, no platform contacted".into(),
            "order code shown as text; no fake QR is drawn".into(),
            "backdrop is the caller source still; source audio carried when present".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discount_clock_and_refusals() {
        assert!((discount_pct(75.0, 100.0) - 25.0).abs() < 1e-9);
        assert_eq!(discount_pct(100.0, 100.0), 0.0);
        assert_eq!(discount_pct(0.0, 100.0), 0.0);
        assert_eq!(countdown_remaining(10_000, 3_000), 7_000);
        assert_eq!(countdown_remaining(10_000, 99_000), 0);
        assert_eq!(fmt_clock(65_000), "01:05");
        assert_eq!(fmt_clock(3_725_000), "1:02:05");
        assert_eq!(fmt_price(1234567.0), "1,234,567");
        for req in [
            ShopLiveRequest { action: "product".into(), output: "o.mp4".into(), ..Default::default() },
            ShopLiveRequest { action: "countdown".into(), output: "o.mp4".into(), ..Default::default() },
            ShopLiveRequest { action: "ticker".into(), output: "o.mp4".into(), ..Default::default() },
            ShopLiveRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
        ] {
            assert!(run_shop_live(&req).is_err());
        }
    }
}
