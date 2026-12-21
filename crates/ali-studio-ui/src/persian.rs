//! Paste-ready Persian/Arabic display shaping for egui labels.
//!
//! egui/epaint lays text out left-to-right and does no Arabic shaping,
//! so logical-order Persian renders as disconnected, reversed letters.
//! This converts a logical string to visual order with presentation
//! forms, which the bundled Vazirmatn font covers (verified: cmap has
//! U+FB58/U+FBFF/U+FEB6/U+FE8E/...; 72 Pres-Forms-A + 141 Pres-Forms-B
//! glyphs).
//!
//! Cargo.toml (ali-studio-ui):  arabic_reshaper = "0.4"
//!                              unicode-bidi = "0.3"
//! Verified building on rustc 1.85.1 (arabic_reshaper 0.4.2,
//! unicode-bidi 0.3.18). Do NOT use arabic_reshaper 0.1.x: measured
//! bug — it deletes the letter 'e' from Latin text ("Preview" ->
//! "Prviw"). 0.4.2 does not.
//!
//! Rules:
//! - Display only: labels, chips, headings. NEVER shape text-field
//!   contents, file paths, or anything copied/searched/compared —
//!   keep those logical-order or editing/caret/copy breaks.
//! - Shape per line; egui wrapping then operates on visual order,
//!   which is correct for single-line labels (the current UI use).
//! - Cache shaped strings for static labels instead of reshaping
//!   every frame if profiling ever shows it (it is tiny either way).

/// Logical-order text -> visual-order presentation forms for egui.
pub fn fa_display(logical: &str) -> String {
    logical
        .lines()
        .map(|line| {
            let reshaped = arabic_reshaper::arabic_reshape(line);
            let bidi = unicode_bidi::BidiInfo::new(&reshaped, None);
            match bidi.paragraphs.first() {
                Some(para) => bidi.reorder_line(para, para.range.clone()).into_owned(),
                None => reshaped,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// Usage:  ui.label(fa_display("پیش‌نمایش"));
//         ui.label(fa_display("خروجی 1080p آماده است"));
// Measured visual output (scratch-bidi, 2026-12-13):
//   پیش‌نمایش            -> ﺶﯾﺎﻤﻧ‌ﺶﯿﭘ   (U+FEB6 U+FBFE U+FE8E ...)
//   خروجی 1080p آماده است -> ﺖﺳﺍ ﻩﺩﺎﻣﺁ 1080p ﯽﺟﻭﺮﺧ
// Joined Persian confirmed in Xvfb screenshots (real-render-4 and
// effects round); owner desktop/Windows confirmation still owed.
