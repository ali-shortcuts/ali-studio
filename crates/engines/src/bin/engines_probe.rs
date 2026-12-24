//! engines_probe: print the engine detection report, honest
//! capability table and licence notes as JSON (or a short summary).
//!
//! Usage:
//!   engines_probe            # human-readable summary
//!   engines_probe --json     # full JSON report
//!
//! Exit code 0 when ffmpeg+ffprobe are present, 2 when an engine
//! needed for media jobs is missing (blender absence alone is
//! reported, not an error, since rendering is optional).

use unified_engines::detect::DetectionReport;
use unified_engines::inventory;
use unified_engines::{capability_table, license, native_graph, native_media};

fn main() {
    let json = std::env::args().any(|a| a == "--json");
    let report = DetectionReport::detect();
    let table = capability_table(report.ffmpeg.present, report.blender.present);
    if json {
        let out = serde_json::json!({
            "detection": report,
            "capabilities": table.iter().map(|c| serde_json::json!({
                "capability": c.capability,
                "execution": c.execution.label(),
                "native": c.execution.is_native(),
                "notes": c.notes,
            })).collect::<Vec<_>>(),
            "licence_notes": license::licence_notes(),
            "counts": inventory::counts(report.ffmpeg.present, report.blender.present),
            "engine_inventory": inventory::engine_inventory(),
            "conversion_roadmap": inventory::conversion_roadmap(),
            "ffmpeg_capabilities": native_media::ffmpeg_capabilities(Some(&report.ffmpeg)),
            "native_filter_registry": native_graph::filter_registry(),
            "licence_map": native_media::licence_map(),
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        for line in &report.summary {
            println!("{line}");
        }
        println!("\nCapability labels:");
        for row in &table {
            println!("- {}: {}", row.capability, row.execution.label());
        }
        let c = inventory::counts(report.ffmpeg.present, report.blender.present);
        println!(
            "\nCounts: {} capability rows = {} native + {} engine-driven + {} unproven; {} engines inventoried, {} used",
            c.capability_rows, c.native_rows, c.engine_driven_rows,
            c.engine_absent_unproven_rows, c.known_engines_inventoried, c.engines_used_by_crate
        );
    }
    if !(report.ffmpeg.present && report.ffprobe.present) {
        std::process::exit(2);
    }
}
