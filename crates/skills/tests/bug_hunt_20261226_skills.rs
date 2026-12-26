//! Regression tests from the 2026-12-26 bug-hunt cycle (skills):
//! multibyte input must never panic a skill closure.

use serde_json::json;
use unified_skills::seed::default_registry;

fn call(id: &str, input: serde_json::Value) -> Result<serde_json::Value, unified_skills::SkillError> {
    default_registry().call(id, &input)
}

#[test]
fn music_note_names_with_multibyte_chars_error_instead_of_panicking() {
    // `split_at(len - 1)` landed inside a multibyte char for names
    // like "é" / "Cé" and panicked the whole caller.
    for name in ["é", "Cé", "€4", "C€"] {
        let err = call("music.midi-note", json!({"name": name})).unwrap_err();
        assert_eq!(err.kind, "invalid_input", "{name}");
    }
    let err = call(
        "music.transpose",
        json!({"notes": ["é"], "semitones": 2}),
    )
    .unwrap_err();
    assert_eq!(err.kind, "invalid_input");
    let err = call("music.interval", json!({"from": "Cé", "to": "G4"})).unwrap_err();
    assert_eq!(err.kind, "invalid_input");
}

#[test]
fn music_note_names_support_negative_and_two_digit_octaves() {
    // C-1 is MIDI 0 and G9 is MIDI 127; the old last-char split
    // rejected both ("C-" / "G9"-as-pitch). Out-of-range and huge
    // octaves must be a clean invalid_input, never overflow.
    let out = call("music.midi-note", json!({"name": "C-1"})).unwrap();
    assert_eq!(out["result"]["midi"], 0);
    assert_eq!(out["result"]["name"], "C-1");
    let out = call("music.midi-note", json!({"name": "G9"})).unwrap();
    assert_eq!(out["result"]["midi"], 127);
    for name in ["C10", "C-2", "C9223372036854775807", "C99999999999999999999999"] {
        let err = call("music.midi-note", json!({"name": name})).unwrap_err();
        assert_eq!(err.kind, "invalid_input", "{name}");
    }
    // Interval across the full range and a huge transpose shift
    // must not overflow either.
    let out = call("music.interval", json!({"from": "C-1", "to": "G9"})).unwrap();
    assert_eq!(out["result"]["semitones"], 127);
    let err = call(
        "music.transpose",
        json!({"notes": ["C4"], "semitones": 1e30}),
    )
    .unwrap_err();
    assert_eq!(err.kind, "invalid_input");
}

#[test]
fn kokoro_chunking_multibyte_without_spaces_does_not_panic() {
    // Hard-split fallback used `max_chars` as a *byte* index; with
    // 3-byte chars and no space in the window that lands inside a
    // char and panics.
    let text = "€".repeat(100);
    let out = call(
        "media.kokoro-tts",
        json!({"args": {"text": text, "max_chars": 20}}),
    )
    .unwrap();
    let chunks = out["result"]["chunks"].as_array().expect("chunks array");
    assert!(!chunks.is_empty(), "{out}");
    for chunk in chunks {
        assert!(chunk["chars"].as_u64().unwrap() <= 20, "{chunk}");
    }
    let joined: String = chunks
        .iter()
        .map(|c| c["text"].as_str().unwrap())
        .collect();
    assert_eq!(joined, "€".repeat(100));
}
