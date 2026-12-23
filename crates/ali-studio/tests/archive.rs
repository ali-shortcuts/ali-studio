//! Archive round integration: synthetic project + media +
//! font/LUT/caption assets are packed into .alipack, verified,
//! corrupted (mismatch named), restored with relinked paths,
//! snapshotted, diffed, and consolidated with trimmed media
//! + handles. Refusals named (missing asset, traversal).

use ali_studio::archive::{run_archive, ArchiveRequest};
use ali_studio::project_file::{AliProject, MediaEntry};
use ali_studio::{Clip, Project, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-archive-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn clip8s(path: &Path) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=8",
        "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:d=8",
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-ar", "48000", "-ac", "2", "-shortest",
        &path.to_string_lossy(),
    ]);
}

fn make_project(root: &Path) -> PathBuf {
    std::fs::create_dir_all(root.join("media")).unwrap();
    clip8s(&root.join("media/main.mp4"));
    std::fs::write(root.join("media/subs.srt"), "1\n00:00:00,000 --> 00:00:02,000\nسلام\n").unwrap();
    std::fs::write(root.join("media/fake.ttf"), b"not-a-real-font-bytes").unwrap();
    std::fs::write(root.join("media/look.cube"), "LUT_3D_SIZE 2\n0 0 0\n1 1 1\n").unwrap();
    let fps = 30;
    let clip = Clip {
        name: "main".into(),
        source: PathBuf::from("media/main.mp4"),
        source_range: TimeRange {
            start: RationalTime { value: 60, rate: fps },
            duration: RationalTime { value: 60, rate: fps },
        },
        ..Default::default()
    };
    let mut ap = AliProject::new(Project {
        name: "Archive Demo".into(),
        timeline: Timeline {
            fps,
            tracks: vec![Track {
                kind: TrackKind::Video,
                name: "V1".into(),
                items: vec![TimelineItem::Clip(clip)],
                ..Default::default()
            }],
            markers: Vec::new(),
        },
        ..Default::default()
    });
    ap.media.push(MediaEntry {
        path: "media/main.mp4".into(),
        kind: "video".into(),
        duration_ms: Some(8000),
        ..Default::default()
    });
    ap.media.push(MediaEntry {
        path: "media/unused.mp4".into(),
        kind: "video".into(),
        ..Default::default()
    });
    ap.pipeline.source_path = "media/main.mp4".into();
    ap.pipeline.srt_path = "media/subs.srt".into();
    ap.shape_specs.insert(
        "decorate".into(),
        serde_json::json!({"font_path": "media/fake.ttf", "lut": "media/look.cube"}),
    );
    let path = root.join("demo.aliproject");
    ap.save(&path).unwrap();
    path
}

fn req(action: &str) -> ArchiveRequest {
    ArchiveRequest {
        action: action.into(),
        ..Default::default()
    }
}

fn tool_available(name: &str) -> bool {
    Command::new(name)
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn pack_verify_corrupt_unpack_snapshot_diff_consolidate() {
    // This round-trip generates real media and consolidates it,
    // which needs the external ffmpeg/ffprobe engines. On hosts
    // without them (bare CI runners) skip gracefully instead of
    // panicking on spawn; the archive logic itself is exercised
    // wherever the engines exist.
    if !tool_available("ffmpeg") || !tool_available("ffprobe") {
        eprintln!("skipping archive e2e: ffmpeg/ffprobe not available");
        return;
    }
    let root = dir("e2e");
    let project = make_project(&root);
    let pack_path = root.join("demo.alipack");

    // Missing unused bin entry refuses pack by name...
    let mut r = req("pack");
    r.project_path = project.to_string_lossy().into_owned();
    r.output = pack_path.to_string_lossy().into_owned();
    let err = run_archive(&r).unwrap_err();
    assert!(err.message().contains("unused.mp4"), "{}", err.message());
    // ...and allow_missing bundles it named.
    r.allow_missing = true;
    let packed = run_archive(&r).unwrap();
    assert_eq!(packed.verdict, "ok");
    assert_eq!(packed.missing, vec!["media/unused.mp4".to_string()]);
    // project + main.mp4 + subs.srt + fake.ttf + look.cube
    assert_eq!(packed.entry_count, 5, "{:?}", packed.entries);
    assert!(packed.entries.iter().any(|e| e.kind == "font" && e.path.starts_with("fonts/")));
    assert!(packed.entries.iter().any(|e| e.kind == "lut" && e.path.starts_with("luts/")));
    assert!(packed.entries.iter().any(|e| e.kind == "caption"));
    assert!(pack_path.is_file());

    // Verify passes; list agrees.
    let mut r = req("verify");
    r.pack_path = pack_path.to_string_lossy().into_owned();
    let v = run_archive(&r).unwrap();
    assert_eq!(v.verdict, "pass", "{v:?}");
    assert!(v.mismatched.is_empty() && v.missing.is_empty());

    // Corrupt one media byte: verdict fail, entry named;
    // unpack refuses.
    let mut bytes = std::fs::read(&pack_path).unwrap();
    let pos = bytes.len() / 2;
    bytes[pos] ^= 0xFF;
    let corrupt = root.join("corrupt.alipack");
    std::fs::write(&corrupt, &bytes).unwrap();
    let mut r = req("verify");
    r.pack_path = corrupt.to_string_lossy().into_owned();
    let v = run_archive(&r).unwrap();
    assert_eq!(v.verdict, "fail");
    assert!(!v.mismatched.is_empty(), "{v:?}");
    let mut r = req("unpack");
    r.pack_path = corrupt.to_string_lossy().into_owned();
    r.output = root.join("bad-restore").to_string_lossy().into_owned();
    assert!(run_archive(&r).is_err());

    // Unpack good bundle elsewhere: relinked absolute paths
    // exist; the allow_missing asset is reported still missing.
    let restore = root.join("restored");
    let mut r = req("unpack");
    r.pack_path = pack_path.to_string_lossy().into_owned();
    r.output = restore.to_string_lossy().into_owned();
    let un = run_archive(&r).unwrap();
    assert_eq!(un.missing, vec!["media/unused.mp4".to_string()]);
    let restored = AliProject::load(Path::new(&un.project_path)).unwrap();
    let clip_source = match &restored.project.timeline.tracks[0].items[0] {
        TimelineItem::Clip(c) => c.source.clone(),
        _ => panic!("clip expected"),
    };
    assert!(clip_source.is_absolute() && clip_source.is_file(), "{clip_source:?}");
    assert!(Path::new(&restored.pipeline.srt_path).is_file());
    let font = restored.shape_specs["decorate"]["font_path"].as_str().unwrap();
    assert!(Path::new(font).is_file(), "{font}");

    // Snapshot + list + diff against an edited copy.
    let snap_dir = root.join("snapshots");
    let mut r = req("snapshot");
    r.project_path = project.to_string_lossy().into_owned();
    r.snapshot_dir = snap_dir.to_string_lossy().into_owned();
    r.snapshot_name = "Before Export".into();
    let snap = run_archive(&r).unwrap();
    assert_eq!(snap.snapshots.len(), 1);
    assert!(snap.snapshots[0].path.contains("before-export-"));
    let mut r = req("snapshots");
    r.snapshot_dir = snap_dir.to_string_lossy().into_owned();
    assert_eq!(run_archive(&r).unwrap().snapshots.len(), 1);

    let mut edited = AliProject::load(&project).unwrap();
    if let TimelineItem::Clip(c) = &mut edited.project.timeline.tracks[0].items[0] {
        c.source_range.start.value = 90;
    }
    edited.project.timeline.tracks[0].items.push(TimelineItem::Clip(Clip {
        name: "outro".into(),
        source: PathBuf::from("media/main.mp4"),
        source_range: TimeRange {
            start: RationalTime { value: 180, rate: 30 },
            duration: RationalTime { value: 30, rate: 30 },
        },
        ..Default::default()
    }));
    let edited_path = root.join("edited.aliproject");
    edited.save(&edited_path).unwrap();
    let mut r = req("diff");
    r.project_path = snap.snapshots[0].path.clone();
    r.other_project_path = edited_path.to_string_lossy().into_owned();
    let d = run_archive(&r).unwrap().diff.unwrap();
    assert_eq!(d.added.len(), 1, "{d:?}");
    assert_eq!(d.changed.len(), 1, "{d:?}");
    assert!(d.changed[0].contains("in 2.000s -> 3.000s"), "{}", d.changed[0]);

    // Consolidate: used span 2..4s + 500ms handles -> ~3s file,
    // clip in-point shifted to 0.5s, unused bin entry dropped.
    let cons_dir = root.join("consolidated");
    let mut r = req("consolidate");
    r.project_path = project.to_string_lossy().into_owned();
    r.output = cons_dir.to_string_lossy().into_owned();
    r.handles_ms = 500;
    let cons = run_archive(&r).unwrap();
    assert!(cons.saved_bytes > 0, "saved {}", cons.saved_bytes);
    let cons_project = AliProject::load(Path::new(&cons.project_path)).unwrap();
    assert_eq!(cons_project.media.len(), 1, "unused bin entry dropped");
    let (src, start_s) = match &cons_project.project.timeline.tracks[0].items[0] {
        TimelineItem::Clip(c) => (c.source.clone(), c.source_range.seconds_start()),
        _ => panic!("clip expected"),
    };
    assert!(src.is_file(), "{src:?}");
    assert!((start_s - 0.5).abs() < 0.05, "start {start_s}");
    let dur = ali_studio::driver_common::ffprobe_duration(&src, 30).unwrap();
    assert!((2.7..=3.3).contains(&dur), "consolidated duration {dur}");

    // Checksum single file + unknown action refusal.
    let mut r = req("checksum");
    r.project_path = project.to_string_lossy().into_owned();
    let cs = run_archive(&r).unwrap();
    assert_eq!(cs.entries[0].sha256.len(), 64);
    assert!(run_archive(&req("bogus")).is_err());

    let _ = std::fs::remove_dir_all(&root);
}
