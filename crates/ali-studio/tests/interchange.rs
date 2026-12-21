//! Interchange round integration: every format exports and
//! re-imports a project with transitions, gaps, speed, markers,
//! effects, disabled clips and an audio track; lossy fields are
//! named in warnings; subtitle files convert SRT->VTT->ASS->SRT.

use ali_studio::interchange::{convert_subtitles, export_timeline, import_timeline};
use ali_studio::{
    Clip, Marker, Project, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind,
    Transition,
};
use std::path::PathBuf;

fn rt(v: i64) -> RationalTime {
    RationalTime { value: v, rate: 30 }
}

fn demo() -> Project {
    let clip = |name: &str, src: &str, start: i64, dur: i64| Clip {
        name: name.to_string(),
        source: PathBuf::from(src),
        source_range: TimeRange {
            start: rt(start),
            duration: rt(dur),
        },
        available_range: Some(TimeRange {
            start: rt(0),
            duration: rt(900),
        }),
        effects: vec!["eq".to_string(), "vignette".to_string()],
        ..Default::default()
    };
    let mut disabled = clip("alt-take", "/media/alt.mp4", 0, 45);
    disabled.enabled = false;
    let mut fast = clip("fast", "/media/fast.mp4", 0, 120);
    fast.speed = 2.0;
    Project {
        name: "Interchange Demo".to_string(),
        timeline: Timeline {
            fps: 30,
            tracks: vec![
                Track {
                    kind: TrackKind::Video,
                    name: "V1".to_string(),
                    items: vec![
                        TimelineItem::Clip(clip("opening", "/media/opening.mp4", 30, 90)),
                        TimelineItem::Transition(Transition {
                            kind: "wipe".to_string(),
                            in_offset: rt(5),
                            out_offset: rt(5),
                        }),
                        TimelineItem::Clip(clip("middle", "/media/middle.mp4", 0, 60)),
                        TimelineItem::Gap { duration: rt(30) },
                        TimelineItem::Clip(disabled),
                        TimelineItem::Clip(fast),
                    ],
                    ..Default::default()
                },
                Track {
                    kind: TrackKind::Audio,
                    name: "A1".to_string(),
                    items: vec![TimelineItem::Clip(clip("music", "/media/music.wav", 0, 240))],
                    ..Default::default()
                },
            ],
            markers: vec![
                Marker {
                    time: rt(0),
                    comment: "Intro".to_string(),
                },
                Marker {
                    time: rt(200),
                    comment: "Outro".to_string(),
                },
            ],
        },
        ..Default::default()
    }
}

#[test]
fn all_timeline_formats_roundtrip() {
    let project = demo();
    let dir = std::env::temp_dir().join(format!("ali-interchange-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (format, ext) in [
        ("edl", "edl"),
        ("fcpxml", "fcpxml"),
        ("xmeml", "xml"),
        ("otio", "otio"),
        ("csv", "csv"),
    ] {
        let path = dir.join(format!("demo.{ext}"));
        let report = export_timeline(&project, format, &path).unwrap();
        assert_eq!(report.clips, 5, "{format}");
        assert!(path.is_file(), "{format} file written");
        let (back, import) = import_timeline(&path, None, 30).unwrap();
        assert_eq!(import.clips, 5, "{format}: {import:?}");
        assert_eq!(back.timeline.markers.len(), 2, "{format} markers");
        let v1 = &back.timeline.tracks[0];
        let kinds: Vec<&str> = v1
            .items
            .iter()
            .map(|i| match i {
                TimelineItem::Clip(_) => "clip",
                TimelineItem::Gap { .. } => "gap",
                TimelineItem::Transition(_) => "transition",
            })
            .collect();
        assert_eq!(
            kinds,
            vec!["clip", "transition", "clip", "gap", "clip", "clip"],
            "{format} item order"
        );
        // Wipe survives every format (EDL W001, FCPXML Wipe,
        // XMEML Wipe, OTIO metadata, CSV column).
        match &v1.items[1] {
            TimelineItem::Transition(t) => {
                assert_eq!(t.kind, "wipe", "{format} transition kind")
            }
            other => panic!("{format}: expected transition, got {other:?}"),
        }
        // Disabled + speed survive.
        let clips: Vec<&Clip> = v1
            .items
            .iter()
            .filter_map(|i| match i {
                TimelineItem::Clip(c) => Some(c),
                _ => None,
            })
            .collect();
        assert!(!clips[2].enabled, "{format} disabled clip");
        assert!((clips[3].speed - 2.0).abs() < 0.01, "{format} speed {}", clips[3].speed);
        assert_eq!(clips[0].effects.len(), 2, "{format} effects");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn subtitle_files_convert() {
    let dir = std::env::temp_dir().join(format!("ali-interchange-subs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let srt = dir.join("in.srt");
    std::fs::write(
        &srt,
        "1\n00:00:00,500 --> 00:00:02,000\nسلام دنیا\n\n2\n00:00:02,500 --> 00:00:04,000\nSecond\n\n",
    )
    .unwrap();
    let vtt = dir.join("out.vtt");
    let r = convert_subtitles(&srt, &vtt, None, None).unwrap();
    assert_eq!(r.clips, 2);
    assert!(std::fs::read_to_string(&vtt).unwrap().starts_with("WEBVTT"));
    let ass = dir.join("out.ass");
    convert_subtitles(&vtt, &ass, None, None).unwrap();
    let back = dir.join("back.srt");
    let r2 = convert_subtitles(&ass, &back, None, None).unwrap();
    assert_eq!(r2.clips, 2);
    let text = std::fs::read_to_string(&back).unwrap();
    assert!(text.contains("سلام دنیا"), "{text}");
    assert!(text.contains("00:00:02,500 --> 00:00:04,000"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}
