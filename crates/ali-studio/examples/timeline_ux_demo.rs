//! Timeline-UX demo: move/snap/trim/group/sequence ops on a
//! synthetic project, printed as a before/after item listing.
use ali_studio::timeline_edit::*;
use ali_studio::{Clip, Project, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind};
use std::path::PathBuf;

fn clip(name: &str, dur: i64) -> TimelineItem {
    TimelineItem::Clip(Clip {
        name: name.into(),
        source: PathBuf::from(format!("{name}.mp4")),
        source_range: TimeRange::new(
            RationalTime::new(0, 30).unwrap(),
            RationalTime::new(dur, 30).unwrap(),
        )
        .unwrap(),
        available_range: Some(TimeRange::new(
            RationalTime::new(0, 30).unwrap(),
            RationalTime::new(600, 30).unwrap(),
        ).unwrap()),
        ..Default::default()
    })
}

fn show(p: &Project, label: &str) {
    let items: Vec<String> = p.timeline.tracks[0].items.iter().map(|i| match i {
        TimelineItem::Clip(c) => format!("{}({}f)", c.name, c.duration_frames()),
        TimelineItem::Gap { duration } => format!("gap({}f)", duration.value),
        TimelineItem::Transition(_) => "transition".into(),
    }).collect();
    println!("{label}: {} | total {}f", items.join(" "), p.timeline.duration_frames());
}

fn main() {
    let mut p = Project {
        name: "timeline-ux-demo".into(),
        timeline: Timeline {
            fps: 30,
            tracks: vec![Track {
                kind: TrackKind::Video,
                name: "V1".into(),
                items: vec![clip("opening", 90), clip("talking", 120), clip("outro", 60)],
                ..Default::default()
            }],
            markers: vec![ali_studio::Marker {
                time: RationalTime::new(90, 30).unwrap(),
                comment: "chapter".into(),
            }],
        },
        ..Default::default()
    };
    show(&p, "start");
    let pts = snap_points(&p, 45);
    println!("snap 93 -> {}", snap_frame(93, &pts, 5));
    move_clip(&mut p, 0, 2, 0, 0, MoveMode::Insert).unwrap();
    show(&p, "insert-move outro to front");
    trim_clip_mode(&mut p, 0, 1, 30, 0, false).unwrap();
    show(&p, "non-ripple head trim 30f");
    group_clips(&mut p, &[(0, 0), (0, 2)], "demo-group").unwrap();
    println!("group members of (0,0): {:?}", group_members(&p, 0, 0));
    let mut seq = Timeline::new(30);
    seq.tracks.push(Track {
        kind: TrackKind::Video, name: "V1".into(),
        items: vec![clip("inner", 60)], ..Default::default()
    });
    p.sequences.insert("intro-seq".into(), seq);
    let session = enter_sequence(&mut p, "intro-seq").unwrap();
    show(&p, "inside intro-seq");
    let snap = project_snapshot(&p, std::slice::from_ref(&session));
    println!("snapshot main total {}f, sequences: {:?}",
        snap.timeline.duration_frames(), snap.sequences.keys().collect::<Vec<_>>());
    exit_sequence(&mut p, session);
    show(&p, "back on main");
    println!("timeline-ux demo OK");
}
