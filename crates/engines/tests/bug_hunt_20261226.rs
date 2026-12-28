//! Regression tests from the 2026-12-26 bug-hunt cycle
//! (subtitles / inflate / wav parsers and numeric edges).

use unified_engines::inflate::{inflate, zlib_decompress};
use unified_engines::subtitles::{parse_srt, parse_timestamp, parse_vtt, shift, validate, Cue};
use unified_engines::wav::{
    analyze, encode_wav_pcm16, fade, gain_db, normalize_peak, parse_wav, resample_linear,
    spectrum_peaks, synthesize_tone, trim, Wav,
};

#[test]
fn vtt_header_metadata_and_identifier_boundaries() {
    // Real-world WebVTT: header metadata lines before the first cue.
    let vtt = "WEBVTT\nKind: captions\nLanguage: en\n\n00:01.000 --> 00:03.000\nHi\n";
    let cues = parse_vtt(vtt).unwrap();
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].text, "Hi");
    // Header must be the WEBVTT signature, not a longer word.
    assert!(parse_vtt("WEBVTTXYZ\n\n00:01.000 --> 00:03.000\nHi\n").is_err());
    // Cue identifiers that merely start with a metadata keyword are cues.
    let vtt = "WEBVTT\n\nNOTEBOOK\n00:01.000 --> 00:03.000\nHi\n\n\
               STYLE-guide\n00:04.000 --> 00:05.000\nYo\n";
    let cues = parse_vtt(vtt).unwrap();
    assert_eq!(cues.len(), 2);
    // A real NOTE block is still skipped.
    let vtt = "WEBVTT\n\nNOTE a comment\nmore\n\n00:01.000 --> 00:03.000\nHi\n";
    assert_eq!(parse_vtt(vtt).unwrap().len(), 1);
}

#[test]
fn srt_bom_and_single_identifier_line() {
    // BOM with no numeric index: timing line is first.
    let cues = parse_srt("\u{feff}00:00:01,000 --> 00:00:03,000\nHi\n").unwrap();
    assert_eq!(cues[0].start_ms, 1000);
    // Two garbage lines before the timing line are not an identifier.
    assert!(parse_srt("junk one\njunk two\n00:00:01,000 --> 00:00:03,000\nHi\n").is_err());
}

#[test]
fn timestamp_overflow_and_sign_rejected() {
    assert!(parse_timestamp("9999999999999999999:00:00,000").is_err());
    assert!(parse_timestamp("+01:00:00,000").is_err());
    assert!(parse_timestamp("01:+02:00,000").is_err());
    assert_eq!(parse_timestamp("01:02:03,004").unwrap(), 3_723_004);
}

#[test]
fn shift_extremes_do_not_panic_or_wrap() {
    let cues = vec![Cue { start_ms: u64::MAX - 10, end_ms: u64::MAX, text: "x".into() }];
    let (out, dropped) = shift(&cues, i64::MAX);
    assert_eq!(dropped, 0);
    assert_eq!(out[0].end_ms, u64::MAX);
    assert!(out[0].start_ms < out[0].end_ms);
    let cues = vec![Cue { start_ms: 1000, end_ms: 2000, text: "x".into() }];
    let (out, dropped) = shift(&cues, i64::MIN);
    assert_eq!(dropped, 1);
    assert!(out.is_empty());
    // Empty text is a quality problem validate() must name.
    let cues = vec![Cue { start_ms: 0, end_ms: 1000, text: "  ".into() }];
    assert!(validate(&cues).iter().any(|p| p.contains("empty")));
}

fn stored_stream(payload: &[u8]) -> Vec<u8> {
    let mut s = vec![0x01u8];
    s.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    s.extend_from_slice(&(!(payload.len() as u16)).to_le_bytes());
    s.extend_from_slice(payload);
    s
}

#[test]
fn inflate_trailing_garbage_and_zlib_window_rejected() {
    let mut stream = stored_stream(b"hello");
    assert_eq!(inflate(&stream, 1024).unwrap(), b"hello");
    stream.extend_from_slice(b"GARBAGE");
    assert!(inflate(&stream, 1024).is_err(), "trailing bytes after final block");
    // zlib: CINFO > 7 (window larger than 32K) is invalid (RFC 1950).
    let mut zlib = vec![0x88, 0x1c];
    zlib.extend_from_slice(&stored_stream(b"hello"));
    // Adler-32 of "hello" is 0x062c0215.
    zlib.extend_from_slice(&[0x06, 0x2c, 0x02, 0x15]);
    assert!(zlib_decompress(&zlib, 1024).is_err());
    // Extra byte smuggled between the DEFLATE stream and the Adler-32.
    let mut zlib = vec![0x78, 0x01];
    zlib.extend_from_slice(&stored_stream(b"hello"));
    zlib.push(0x00);
    zlib.extend_from_slice(&[0x06, 0x2c, 0x02, 0x15]);
    assert!(zlib_decompress(&zlib, 1024).is_err());
}

fn wav(samples: Vec<f32>, channels: u16, rate: u32) -> Wav {
    Wav { sample_rate: rate, channels, samples }
}

#[test]
fn wav_truncated_and_duplicate_chunks_rejected() {
    let bytes = encode_wav_pcm16(&wav(vec![0.1; 800], 1, 8000));
    // Data chunk declares far more than the file holds.
    let mut truncated = bytes.clone();
    truncated[40..44].copy_from_slice(&1_000_000u32.to_le_bytes());
    assert!(parse_wav(&truncated).is_err());
    // A second data chunk must not silently replace the audio.
    let mut dup = bytes.clone();
    dup.extend_from_slice(b"data");
    dup.extend_from_slice(&4u32.to_le_bytes());
    dup.extend_from_slice(&[0, 0, 0, 0]);
    assert!(parse_wav(&dup).is_err());
    // Less than one whole frame of audio is not a usable file.
    let mut short = encode_wav_pcm16(&wav(vec![0.1], 2, 8000));
    assert!(parse_wav(&short).is_err());
    short.truncate(44);
    assert!(parse_wav(&short).is_err());
}

#[test]
fn wav_float_nan_sanitised_and_analysis_finite() {
    // Hand-build a float32 WAV holding NaN / +inf / 0.5.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&8000u32.to_le_bytes());
    bytes.extend_from_slice(&32000u32.to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&12u32.to_le_bytes());
    for v in [f32::NAN, f32::INFINITY, 0.5] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let parsed = parse_wav(&bytes).unwrap();
    assert!(parsed.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    assert_eq!(parsed.samples[0], 0.0);
    // Analysis of a directly built Wav with NaN / zero rate stays finite.
    let a = analyze(&wav(vec![f32::NAN, 0.0, 0.0], 1, 0), 4, f64::NAN, f64::NAN);
    assert!(a.dc_offset.is_finite() && a.peak.is_finite() && a.rms_db.is_finite());
    assert!(a.silence_segments.iter().all(|(s, e)| s.is_finite() && e.is_finite()));
}

#[test]
fn wav_nonfinite_parameters_refused_not_silent() {
    let w = wav(vec![0.5; 8000], 1, 8000);
    assert!(trim(&w, f64::NAN, 0.5).is_err());
    assert!(trim(&w, 0.0, f64::NAN).is_err());
    assert!(fade(&w, f64::NAN, 0.0).is_err());
    assert!(normalize_peak(&w, f64::NAN).is_err());
    assert!(normalize_peak(&w, f64::NEG_INFINITY).is_err());
    // gain_db has no Result: NaN gain is a documented no-op, never NaN audio.
    let (out, clamped) = gain_db(&w, f64::NAN);
    assert_eq!(clamped, 0);
    assert!(out.samples.iter().all(|s| *s == 0.5));
}

#[test]
fn wav_resample_and_tone_guards() {
    // Zero source rate used to size an unbounded allocation.
    assert!(resample_linear(&wav(vec![0.1; 100], 1, 0), 8000).is_err());
    // Absurd expansion ratio refused before allocating.
    assert!(resample_linear(&wav(vec![0.1; 10_000], 1, 1), 192_000).is_err());
    // Unknown waveform refused even when no frame would be generated.
    assert!(synthesize_tone(440.0, 0.01, 10, "bogus", 0.5).is_err());
    // A tone that would round to zero frames is refused, not empty audio.
    assert!(synthesize_tone(440.0, 0.01, 10, "sine", 0.5).is_err());
    // Above Nyquist the tone would silently alias to another pitch.
    assert!(synthesize_tone(20_000.0, 0.1, 8000, "sine", 0.5).is_err());
    assert!(synthesize_tone(440.0, 0.1, 8000, "sine", 0.5).is_ok());
    // limit 0 means no peaks.
    let tone = synthesize_tone(440.0, 0.5, 8000, "sine", 0.5).unwrap();
    assert!(spectrum_peaks(&tone, 0).is_empty());
}
