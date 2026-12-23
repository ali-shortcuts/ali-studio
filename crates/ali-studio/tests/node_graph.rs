//! Multi-round B integration: node graph execute (segment
//! collapse, shape node, fan-out, merge), plan-only refusal,
//! .aliproject persistence + old-file load.
use ali_studio::node_graph::{
    run_node_graph, GraphNode, NodeGraph, NodeGraphRequest, NodeKind, Wire,
};
use ali_studio::project_file::AliProject;
use ali_studio::rust_form::real_render::RealEffect;
use std::path::PathBuf;

fn synthetic(path: &std::path::Path, secs: f64) {
    let v = format!("testsrc2=s=320x180:r=25:d={secs}");
    let a = format!("sine=frequency=880:sample_rate=48000:d={secs}");
    let out = std::process::Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-f", "lavfi", "-i", &v,
               "-f", "lavfi", "-i", &a,
               "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
               "-c:a", "aac", "-ar", "48000", "-ac", "2", "-shortest"])
        .arg(path)
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-nodes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn effect(kind: &str, f: impl Fn(&mut RealEffect)) -> NodeKind {
    let mut e = RealEffect::new(kind);
    f(&mut e);
    NodeKind::Effect { effect: e }
}

fn source(id: &str, path: &str, x: f32) -> GraphNode {
    GraphNode::new(id, NodeKind::Source {
        path: path.into(), start_ms: None, end_ms: None,
    }, x, 0.0)
}

fn output(id: &str, path: &str, x: f32) -> GraphNode {
    GraphNode::new(id, NodeKind::Output {
        path: path.into(), vertical: false, width: None, height: None,
    }, x, 0.0)
}

// Bare CI runners have no ffmpeg/ffprobe: these are real-render
// integration tests, so skip gracefully there instead of failing
// on a missing external engine. Set UNIFIED_REQUIRE_FFMPEG=1 to
// force-run (and fail honestly) where the engines must exist.
fn ffmpeg_tools_available() -> bool {
    if std::env::var("UNIFIED_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
        return true;
    }
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        std::process::Command::new(tool)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

#[test]
fn graph_execute_shape_fanout_merge_and_persistence() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("exec");
    let src = d.join("src.mp4");
    synthetic(&src, 2.0);
    let src2 = d.join("src2.mp4");
    synthetic(&src2, 1.5);
    let out = d.join("out.mp4");
    let out2 = d.join("out2.mp4");

    // src -> eq -> blur -> shape(baocut) -> fade_out -> out
    //                        blur -> out2 (fan-out materialises)
    let graph = NodeGraph {
        nodes: vec![
            source("src", src.to_str().unwrap(), 0.0),
            GraphNode::new("eq", effect("eq", |e| e.contrast = Some(1.15)), 200.0, 0.0),
            GraphNode::new("blur", effect("blur", |e| e.radius = Some(1.5)), 400.0, 0.0),
            GraphNode::new("shape", NodeKind::Shape {
                shape: "baocut".into(), spec: serde_json::json!({
                        "scope": "cut the talking head, add subtitles, export MP4",
                        "source_duration_ms": 10000,
                        "words": [
                            {"text": "hello", "range": {"start_ms": 0, "end_ms": 1000}, "is_filler": false, "is_restart": false},
                            {"text": "world", "range": {"start_ms": 4000, "end_ms": 5000}, "is_filler": false, "is_restart": false}
                        ],
                        "subtitles": [{"range": {"start_ms": 0, "end_ms": 5000}, "text": "hello world", "track": "Original"}],
                        "cut_ops": ["RemoveFillers"],
                        "style_bundles": [{"contract": "Baocut1", "seekable": true, "assets_vendored": true}],
                        "template": "Explainer",
                        "review_approved": true,
                        "export_kinds": ["Mp4"],
                        "receipt": {"frames_checked": [0, 30], "checks": [["duration", true]], "needs_human": []},
                        "real_clips": [{"source": "upstream.mp4", "start_ms": 0, "end_ms": 2000}],
                    }),
            }, 600.0, 0.0),
            GraphNode::new("fade", effect("fade_out", |e| e.duration_ms = Some(400)), 800.0, 0.0),
            output("out", out.to_str().unwrap(), 1000.0),
            output("out2", out2.to_str().unwrap(), 600.0),
        ],
        wires: vec![
            Wire { from: "src".into(), to: "eq".into() },
            Wire { from: "eq".into(), to: "blur".into() },
            Wire { from: "blur".into(), to: "shape".into() },
            Wire { from: "shape".into(), to: "fade".into() },
            Wire { from: "fade".into(), to: "out".into() },
            Wire { from: "blur".into(), to: "out2".into() },
        ],
    };
    let req = NodeGraphRequest {
        graph: graph.clone(),
        execute_real: true,
        work_dir: d.join("work").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let r = run_node_graph(&req).unwrap();
    assert_eq!(r.outputs.len(), 2);
    assert!(r.outputs.iter().all(|o| o.verified), "{:?}", r.outputs);
    assert!(out.is_file() && out2.is_file());
    assert!(r.nodes.iter().all(|n| n.status != "planned"));
    // Segment collapse note present for eq/blur run.
    assert!(r.nodes.iter().any(|n| n.note.contains("collapsed") || n.note.contains("materialised once")), "{:?}", r.nodes);

    // Merge two sources with a cross_dissolve transition.
    let merged = d.join("merged.mp4");
    let graph2 = NodeGraph {
        nodes: vec![
            source("a", src.to_str().unwrap(), 0.0),
            source("b", src2.to_str().unwrap(), 0.0),
            GraphNode::new("merge", NodeKind::Merge {
                transitions: vec![ali_studio::rust_form::real_render::RealTransition {
                    kind: "cross_dissolve".into(), duration_ms: 500,
                }],
            }, 400.0, 0.0),
            output("out", merged.to_str().unwrap(), 800.0),
        ],
        wires: vec![
            Wire { from: "a".into(), to: "merge".into() },
            Wire { from: "b".into(), to: "merge".into() },
            Wire { from: "merge".into(), to: "out".into() },
        ],
    };
    let r2 = run_node_graph(&NodeGraphRequest {
        graph: graph2,
        execute_real: true,
        work_dir: d.join("work2").to_string_lossy().into_owned(),
        ..Default::default()
    }).unwrap();
    assert_eq!(r2.outputs.len(), 1);
    assert!(r2.outputs[0].verified);
    assert!(r2.outputs[0].duration_ms > 2500, "{}", r2.outputs[0].duration_ms);

    // Plan-only shape refuses execute with named blocker.
    let graph3 = NodeGraph {
        nodes: vec![
            GraphNode::new("shape", NodeKind::Shape {
                shape: "transcribe-fast".into(), spec: serde_json::json!({}),
            }, 0.0, 0.0),
            output("out", d.join("x.mp4").to_str().unwrap(), 400.0),
        ],
        wires: vec![Wire { from: "shape".into(), to: "out".into() }],
    };
    let err = run_node_graph(&NodeGraphRequest {
        graph: graph3, execute_real: true, ..Default::default()
    }).unwrap_err();
    assert_eq!(err.mcp_kind(), "unsupported", "{err}");
    assert!(err.to_string().contains("weights"), "{err}");

    // Persistence: graph round-trips in .aliproject; old file
    // without the field loads with an empty graph.
    let mut ap = AliProject::new(Default::default());
    ap.node_graph = graph.clone();
    let path = d.join("p.aliproject");
    ap.save(&path).unwrap();
    let loaded = AliProject::load(&path).unwrap();
    assert_eq!(loaded.node_graph, graph);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"node_graph\""));
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    value.as_object_mut().unwrap().remove("node_graph");
    let old = d.join("old.aliproject");
    std::fs::write(&old, serde_json::to_string(&value).unwrap()).unwrap();
    let loaded_old = AliProject::load(&old).unwrap();
    assert!(loaded_old.node_graph.is_empty());
    // Empty graph omitted on save.
    let ap2 = AliProject::new(Default::default());
    let path2 = d.join("empty.aliproject");
    ap2.save(&path2).unwrap();
    assert!(!std::fs::read_to_string(&path2).unwrap().contains("node_graph"));

    // project_path request loads the saved graph (plan mode).
    let r3 = run_node_graph(&NodeGraphRequest {
        project_path: path.to_string_lossy().into_owned(),
        execute_real: false,
        ..Default::default()
    }).unwrap();
    assert_eq!(r3.order.len(), 7);
    let _ = std::fs::remove_dir_all(&d);
}
