//! Wave 16 engines proof: native timeline authoring/analysis
//! rows are counted honestly; FFmpeg rows stay engine-driven and
//! the Blender row stays unproven when no blender binary exists.

use unified_engines::inventory::{conversion_roadmap, counts, Feasibility};
use unified_engines::timeline::{
    detect_scenes, edl_cmx3600, keep_intervals, loudness_gain_decision, Clip,
};
use unified_engines::{capability_table, Execution};

#[test]
fn wave16_capability_counts_are_honest() {
    // Wave 16: 16 native + 8 ffmpeg + 1 blender (unproven absent).
    // Wave 17 adds 8 native FFmpeg-native rows + 1 explicit
    // compressed-codec engine row.
    let absent = counts(true, false);
    assert_eq!(absent.native_rows, 24);
    assert_eq!(absent.engine_driven_rows, 9);
    assert_eq!(absent.engine_absent_unproven_rows, 1);
    assert_eq!(absent.capability_rows, 34);
    let present = counts(true, true);
    assert_eq!(present.native_rows, 24);
    assert_eq!(present.engine_driven_rows, 10);
    assert_eq!(present.engine_absent_unproven_rows, 0);
    assert_eq!(absent.engines_used_by_crate, 5); // wave20: + whisper.cpp/faster-whisper
    assert_eq!(absent.known_engines_inventoried, 13); // wave20: + whisper.cpp/faster-whisper/yt-dlp
    // Roadmap: wave-16 timeline work is done-native, codecs are not.
    assert!(conversion_roadmap().iter().any(|r| {
        r.capability.contains("Timeline interchange")
            && r.feasibility == Feasibility::DoneNative
    }));
    assert!(absent.roadmap_not_feasible >= 3);
    // No native row claims transcoding or 3D rendering.
    for row in capability_table(true, false) {
        if row.execution.is_native() {
            assert!(
                !row.capability.starts_with("transcode")
                    || row.capability.contains("PNG/PPM sequence"),
                "unscoped native transcode claim: {}",
                row.capability
            );
            assert!(!row.capability.starts_with("3D"));
        }
    }
    let blender = capability_table(true, false)
        .into_iter()
        .find(|c| c.capability.contains("3D scene"))
        .unwrap();
    assert!(matches!(blender.execution, Execution::EngineAbsentUnproven { .. }));
}

#[test]
fn wave16_timeline_functions_compute_real_results() {
    let clips = vec![
        Clip::new("Intro", "intro.mp4", 0.0, 4.0).unwrap(),
        Clip::new("Main", "main.mp4", 10.0, 25.0).unwrap(),
    ];
    let edl = edl_cmx3600("Demo", &clips, 25.0).unwrap();
    assert!(edl.contains("00:00:04:00 00:00:19:00"), "{edl}");
    assert_eq!(keep_intervals(30.0, vec![(10.0, 18.0)]),
               vec![(0.0, 10.0), (18.0, 30.0)]);
    assert_eq!(
        detect_scenes(&[(2.0, 0.8), (2.4, 0.95), (9.0, 0.7)], 0.6, 1.0),
        vec![2.0, 9.0]
    );
    let decision = loudness_gain_decision(-23.0, -14.0, -6.0, -1.0);
    assert_eq!(decision.applied_gain_db, 5.0);
    assert!(decision.limited_by_peak);
}
