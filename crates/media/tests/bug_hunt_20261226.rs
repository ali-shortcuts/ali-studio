//! Regression tests from the 2026-12-26 bug-hunt cycle
//! (caption parsing/ASS generation + image QC robustness).

use serde_json::json;
use unified_media::caption::{caption, generate_ass, parse_srt, AssStyle, Cue};
use unified_media::qc::qc_image;
use unified_media::studio_native::RgbImage;

#[test]
fn srt_timestamps_must_be_real_clock_times() {
    // Negative, non-finite, exponential and out-of-range fields are
    // not timestamps; each such cue must be dropped, not clamped
    // into a cue at 0 or shifted by a bogus amount.
    for bad in [
        "-00:00:05,000 --> 00:00:07,000\nNeg\n",
        "inf --> 00:00:07,000\nInf\n",
        "NaN --> 00:00:07,000\nNan\n",
        "1e2 --> 00:03:00,000\nExp\n",
        "00:00:90,000 --> 00:02:00,000\nSec90\n",
        "00:90:00,000 --> 02:00:00,000\nMin90\n",
        "+00:00:05,000 --> 00:00:07,000\nPlus\n",
    ] {
        assert!(parse_srt(bad).is_empty(), "accepted bad timing: {bad:?}");
    }
    // WebVTT allows minutes past 59 when there is no hour field.
    let vtt = parse_srt("90:00.000 --> 90:02.500\nLong\n");
    assert_eq!(vtt.len(), 1);
    assert_eq!(vtt[0].start, 5400.0);
}

#[test]
fn srt_missing_blank_line_does_not_swallow_next_cue() {
    let cues = parse_srt(
        "1\n00:00:00,000 --> 00:00:02,000\nFirst\n\
         2\n00:00:03,000 --> 00:00:05,000\nSecond\n",
    );
    assert_eq!(cues.len(), 2, "{cues:?}");
    assert_eq!(cues[0].text, "First");
    assert_eq!(cues[1].text, "Second");
}

#[test]
fn vtt_note_and_style_blocks_are_not_cues() {
    let cues = parse_srt(
        "WEBVTT\n\nNOTE a comment\n00:00:01.000 --> 00:00:02.000\nstill comment\n\n\
         STYLE\n::cue { color: lime }\n\n\
         00:00:03.000 --> 00:00:05.000\nReal\n",
    );
    assert_eq!(cues.len(), 1, "{cues:?}");
    assert_eq!(cues[0].text, "Real");
}

#[test]
fn json_cues_reject_negative_times_and_malformed_sources() {
    // Negative start would be clamped to 0 in the ASS while the
    // reported duration/warnings used the negative value.
    let out = std::env::temp_dir().join("unified-media-bughunt-neg.ass");
    let _ = std::fs::remove_file(&out);
    let e = caption(&json!({
        "mode": "ass", "output": out.to_string_lossy(),
        "cues": [{"start": -5.0, "end": 2.0, "text": "hi"}],
    }))
    .unwrap_err();
    assert_eq!(e["kind"], "input");
    // A present-but-malformed cue source must not silently fall
    // through to another source.
    let out = std::env::temp_dir().join("unified-media-bughunt-malformed.ass");
    let _ = std::fs::remove_file(&out);
    let e = caption(&json!({
        "mode": "ass", "output": out.to_string_lossy(),
        "cues": {"start": 0, "end": 1, "text": "hi"},
        "words": [{"start": 0, "end": 1, "text": "fallback"}],
    }))
    .unwrap_err();
    assert_eq!(e["kind"], "input");
    let e = caption(&json!({
        "mode": "ass", "output": out.to_string_lossy(),
        "words": "not-an-array",
    }))
    .unwrap_err();
    assert_eq!(e["kind"], "input");
}

#[test]
fn words_grouping_survives_out_of_order_and_overlap() {
    // Out-of-order words used to merge into a cue whose end moved
    // backwards past its start.
    let dir = std::env::temp_dir().join("unified-media-bughunt-words");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("words.ass");
    let r = caption(&json!({
        "mode": "ass", "output": out.to_string_lossy(),
        "overwrite": true,
        "words": [
            {"start": 5.0, "end": 6.0, "text": "later"},
            {"start": 0.0, "end": 0.5, "text": "first"},
            {"start": 0.4, "end": 0.9, "text": "overlap"},
        ],
    }))
    .unwrap();
    assert_eq!(r["cues"], 2);
    let doc = std::fs::read_to_string(&out).unwrap();
    assert!(doc.contains("Dialogue: 0,0:00:00.00,0:00:00.90"), "{doc}");
    assert!(doc.contains("first overlap"), "{doc}");
}

#[test]
fn ass_font_and_cue_text_cannot_inject_lines() {
    let style = AssStyle {
        font: "Evil\nStyle: Injected,Arial,99".into(),
        ..AssStyle::default()
    };
    let cues = vec![Cue {
        start: 0.0,
        end: 2.0,
        text: "line one\rline two\r\nDialogue: 0,9:99:99.99,9:99:99.99,Default,,0,0,0,,fake".into(),
    }];
    let doc = generate_ass(&cues, &style, "t");
    assert!(!doc.contains("\nStyle: Injected"), "{doc}");
    assert!(!doc.contains('\r'), "{doc}");
    let dialogues = doc.lines().filter(|l| l.starts_with("Dialogue:")).count();
    assert_eq!(dialogues, 1, "{doc}");
    assert!(doc.contains("line one\\Nline two\\N"), "{doc}");
}

#[test]
fn margin_v_is_validated() {
    let out = std::env::temp_dir().join("unified-media-bughunt-margin.ass");
    let _ = std::fs::remove_file(&out);
    let e = caption(&json!({
        "mode": "ass", "output": out.to_string_lossy(),
        "cues": [{"start": 0, "end": 1, "text": "hi"}],
        "margin_v": -50,
    }))
    .unwrap_err();
    assert_eq!(e["kind"], "input");
    assert!(!out.exists(), "invalid margin must not write output");
}

#[test]
fn qc_image_reports_malformed_buffer_instead_of_panicking() {
    // Truncated pixel buffer: pixel-buffer-exact must fail and the
    // remaining checks must still be emitted, not panic on OOB.
    let img = RgbImage { width: 100, height: 100, pixels: vec![0u8; 3] };
    let r = qc_image(&img);
    assert_eq!(r.checks.len(), 12);
    let exact = r.checks.iter().find(|c| c.id == "image.pixel-buffer-exact").unwrap();
    assert_eq!(format!("{:?}", exact.status), "Fail");
    // Huge declared dimensions overflowed u32 in width*height*3.
    let img = RgbImage { width: 100_000, height: 100_000, pixels: Vec::new() };
    let r = qc_image(&img);
    assert_eq!(r.checks.len(), 12);
    assert!(r.failed >= 1);
    // Zero-size image must not underflow in pixel().
    let img = RgbImage { width: 0, height: 0, pixels: Vec::new() };
    let r = qc_image(&img);
    assert_eq!(r.checks.len(), 12);
}
