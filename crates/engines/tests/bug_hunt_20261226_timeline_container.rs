//! Regression tests from the 2026-12-26 bug-hunt cycle
//! (engines timeline interchange/measurement + container probe
//! + bundle inventory honesty).

use unified_engines::container::{probe_image_header, probe_mp4};
use unified_engines::inventory::audit_bundle_dir;
use unified_engines::timeline::{
    blender_vse_script, edl_cmx3600, exposure_sheet, fcpxml, keep_intervals,
    loudness_gain_decision, merge_intervals, mlt_xml, sample_keyframes, silence_intervals,
    sprite_sheet, Clip, Easing,
};
use unified_engines::wave19::parse_mlt_xml;

fn clip(name: &str, start: f64, end: f64) -> Clip {
    Clip::new(name, "src.mp4", start, end).unwrap()
}

#[test]
fn carriage_returns_cannot_inject_edl_or_python_lines() {
    // A title/name carrying CR must not start a new EDL record or
    // a new Python statement in the generated Blender script
    // (Python treats CR as a line boundary, ending the comment).
    let clips = vec![clip("a\r002  AX       V     C", 0.0, 4.0)];
    let edl = edl_cmx3600("Demo\rinjected", &clips, 25.0).unwrap();
    assert!(!edl.contains('\r'), "{edl:?}");
    let script = blender_vse_script("Demo\ropen('/tmp/pwned','w')", &clips, 25.0);
    assert!(!script.contains('\r'), "{script:?}");
    assert!(
        !script.lines().any(|l| l.starts_with("open(")),
        "{script}"
    );
}

#[test]
fn xml_documents_drop_xml_invalid_control_characters() {
    let clips = vec![clip("bad\u{1}name\u{b}", 0.0, 4.0)];
    let mlt = mlt_xml("ti\u{2}tle", &clips, 25.0);
    assert!(!mlt.chars().any(|c| (c as u32) < 0x20 && c != '\n'), "{mlt:?}");
    let fcp = fcpxml("ti\u{2}tle", &clips, 25.0, 1920, 1080);
    assert!(!fcp.chars().any(|c| (c as u32) < 0x20 && c != '\n'), "{fcp:?}");
}

#[test]
fn sub_one_fps_never_produces_zero_denominator() {
    let clips = vec![clip("a", 0.0, 4.0)];
    let fcp = fcpxml("Demo", &clips, 0.4, 0, 0);
    assert!(!fcp.contains("/0s"), "{fcp}");
    assert!(!fcp.contains("width=\"0\""), "{fcp}");
    let script = blender_vse_script("Demo", &clips, 0.4);
    assert!(!script.contains("fps = 0"), "{script}");
    // A clip shorter than half a frame still gets a 1-frame strip.
    let tiny = vec![clip("a", 0.0, 0.01)];
    let script = blender_vse_script("Demo", &tiny, 25.0);
    assert!(script.contains("frame_final_duration = 1"), "{script}");
}

#[test]
fn mlt_entry_out_is_the_inclusive_last_frame() {
    // MLT in/out are inclusive frame positions: a 0..4s clip at
    // 25fps covers frames 0..=99, so out is 00:00:03:24, and the
    // importer must add the frame back to recover end=4s.
    let clips = vec![clip("a", 0.0, 4.0), clip("b", 10.0, 25.0)];
    let mlt = mlt_xml("Demo", &clips, 25.0);
    assert!(mlt.contains("in=\"00:00:00:00\" out=\"00:00:03:24\""), "{mlt}");
    assert!(mlt.contains("in=\"00:00:10:00\" out=\"00:00:24:24\""), "{mlt}");
    let imported = parse_mlt_xml(&mlt, 25.0).unwrap();
    assert_eq!(imported.clips.len(), 2);
    assert_eq!(imported.clips[0].end_s, 4.0);
    assert_eq!(imported.clips[1].end_s, 25.0);
}

#[test]
fn interval_math_normalises_reversed_and_rejects_infinite_duration() {
    assert_eq!(merge_intervals(vec![(8.0, 5.0), (20.0, 21.0)]), vec![(5.0, 8.0), (20.0, 21.0)]);
    assert_eq!(keep_intervals(30.0, vec![(18.0, 10.0)]), vec![(0.0, 10.0), (18.0, 30.0)]);
    assert!(keep_intervals(f64::INFINITY, vec![(1.0, 2.0)]).is_empty());
}

#[test]
fn silence_run_breaks_across_a_sample_gap() {
    // Two silent samples 100s apart are not 100s of measured silence.
    let levels = [(0.0, -60.0), (0.5, -60.0), (100.0, -60.0), (100.5, -60.0)];
    assert_eq!(
        silence_intervals(&levels, 0.5, -45.0, 0.5),
        vec![(0.0, 1.0), (100.0, 101.0)]
    );
    assert!(silence_intervals(&levels, f64::INFINITY, -45.0, 0.0).is_empty());
}

#[test]
fn loudness_decision_stays_finite_on_non_finite_input() {
    let d = loudness_gain_decision(f64::NAN, -14.0, -6.0, -1.0);
    assert!(d.wanted_gain_db.is_finite() && d.applied_gain_db.is_finite());
    assert!(d.predicted_peak_dbtp.is_finite());
    assert!(!d.reaches_target);
}

#[test]
fn keyframe_sampling_honours_hold_steps_and_duplicate_times() {
    // Hold: the new value applies from its keyframe instant.
    let track = [(0.0, 0.0), (1.0, 10.0), (2.0, 20.0)];
    assert_eq!(sample_keyframes(&track, 1.0, Easing::Hold), Some(10.0));
    assert_eq!(sample_keyframes(&track, 0.999, Easing::Hold), Some(0.0));
    // Duplicate times: the later keyframe at that instant wins.
    let dup = [(0.0, 0.0), (1.0, 10.0), (1.0, 20.0), (2.0, 30.0)];
    assert_eq!(sample_keyframes(&dup, 1.0, Easing::Linear), Some(20.0));
    assert_eq!(sample_keyframes(&track, f64::NAN, Easing::Linear), None);
    assert_eq!(Easing::Linear.apply(f64::NAN), 0.0);
}

#[test]
fn exposure_and_sprite_math_do_not_overflow() {
    let sheet = exposure_sheet(3, usize::MAX / 2, 24.0);
    assert_eq!(sheet.len(), 3);
    assert!(sheet[2].end_frame >= sheet[1].end_frame);
    // Sheet dimensions past u32 must error, not panic/wrap.
    assert!(sprite_sheet(2, u32::MAX, 64, 2, 0).is_err());
    assert!(sprite_sheet(4, 64, u32::MAX, 2, 8).is_err());
    assert!(sprite_sheet(2, 64, 64, 2, u32::MAX).is_err());
}

fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

#[test]
fn image_headers_validate_structure_and_dimensions() {
    // PNG signature but no IHDR chunk: bytes 16..24 are not dimensions.
    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png.extend_from_slice(&[0u8; 16]);
    assert!(probe_image_header(&png).is_err());
    // Real IHDR shape but zero width is invalid PNG.
    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png.extend_from_slice(&13u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&0u32.to_be_bytes());
    png.extend_from_slice(&480u32.to_be_bytes());
    assert!(probe_image_header(&png).is_err());
    // Only GIF87a/GIF89a exist; zero dimensions are invalid.
    let mut gif = b"GIF99x".to_vec();
    gif.extend_from_slice(&320u16.to_le_bytes());
    gif.extend_from_slice(&240u16.to_le_bytes());
    assert!(probe_image_header(&gif).is_err());
    let mut gif = b"GIF89a".to_vec();
    gif.extend_from_slice(&0u16.to_le_bytes());
    gif.extend_from_slice(&240u16.to_le_bytes());
    assert!(probe_image_header(&gif).is_err());
    // JPEG fill bytes (repeated FF) and standalone RST markers
    // carry no length and must be skipped, not misparsed.
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xFF, 0xFF, 0xE0, 0x00, 0x10];
    jpg.extend_from_slice(&[0u8; 14]);
    jpg.extend_from_slice(&[0xFF, 0xD0]); // RST0, standalone
    jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 8, 0x01, 0xE0, 0x02, 0x80]);
    jpg.extend_from_slice(&[0u8; 10]);
    assert_eq!(probe_image_header(&jpg).unwrap(), ("jpeg".into(), 640, 480));
}

#[test]
fn mp4_probe_rejects_truncated_or_lying_boxes() {
    let ftyp = bx(b"ftyp", b"isom\x00\x00\x02\x00isomiso2");
    // Truncated ftyp payload (no minor version / brands area).
    let short_ftyp = bx(b"ftyp", b"isom");
    let moov = bx(b"moov", &[]);
    assert!(probe_mp4(&[short_ftyp, moov.clone()].concat()).is_err());
    // Compatible-brands area not a multiple of four bytes.
    let odd_ftyp = bx(b"ftyp", b"isom\x00\x00\x02\x00iso");
    assert!(probe_mp4(&[odd_ftyp, moov.clone()].concat()).is_err());
    // Trailing garbage shorter than a box header is corruption,
    // not padding to silently ignore.
    let mut trailing = [ftyp.clone(), moov.clone()].concat();
    trailing.extend_from_slice(b"junk!");
    assert!(probe_mp4(&trailing).is_err());
    // moov with no mdat: faststart is unknown, not proven true.
    let probe = probe_mp4(&[ftyp.clone(), moov].concat()).unwrap();
    assert_eq!(probe.faststart, None);
    // mvhd version 1 truncated below its 32-byte field area must
    // not be misread with version-0 offsets.
    let mut mvhd = vec![0u8; 20];
    mvhd[0] = 1;
    mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd[16..20].copy_from_slice(&4500u32.to_be_bytes());
    let moov = bx(b"moov", &bx(b"mvhd", &mvhd));
    let probe = probe_mp4(&[ftyp.clone(), moov].concat()).unwrap();
    assert_eq!(probe.duration_s, None);
    // A stub tkhd must not invent dimensions from header bytes,
    // and an stsd with zero entries must not invent a codec.
    let mut tkhd = vec![0u8; 8];
    tkhd[0..4].copy_from_slice(&(640u32 << 16).to_be_bytes());
    tkhd[4..8].copy_from_slice(&(360u32 << 16).to_be_bytes());
    let mut stsd = vec![0u8; 8]; // entry_count = 0
    stsd.extend_from_slice(&16u32.to_be_bytes());
    stsd.extend_from_slice(b"avc1");
    stsd.extend_from_slice(&[0u8; 8]);
    let trak = bx(
        b"trak",
        &[
            bx(b"tkhd", &tkhd),
            bx(b"mdia", &bx(b"minf", &bx(b"stbl", &bx(b"stsd", &stsd)))),
        ]
        .concat(),
    );
    let moov = bx(b"moov", &trak);
    let probe = probe_mp4(&[ftyp, moov].concat()).unwrap();
    assert_eq!(probe.tracks.len(), 1);
    assert_eq!((probe.tracks[0].width, probe.tracks[0].height), (None, None));
    assert_eq!(probe.tracks[0].codec, None);
}

#[test]
fn bundle_audit_requires_real_files_and_covers_used_engines() {
    let dir = std::env::temp_dir().join(format!(
        "engines-bundle-audit-bughunt-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A directory named LICENSE and a zero-byte ffmpeg are not a
    // licence text and not a bundled binary.
    std::fs::create_dir_all(dir.join("LICENSE")).unwrap();
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    std::fs::write(dir.join(exe), b"").unwrap();
    let audit = audit_bundle_dir(&dir);
    assert!(!audit.anything_actually_bundled, "{audit:?}");
    assert!(audit.entries.iter().all(|e| !e.licence_text_present));
    // Every engine this crate invokes is audited, whisper included.
    let names: Vec<&str> = audit.entries.iter().map(|e| e.engine.as_str()).collect();
    assert!(names.contains(&"whisper-cli"), "{names:?}");
    assert!(names.contains(&"faster-whisper-sidecar"), "{names:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
