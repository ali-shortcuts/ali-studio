//! LIVE PROOF (wave 17, ignored by default): real media files are
//! generated once with FFmpeg lavfi (fixtures only), then every
//! operation under test runs through the *native* Rust layer.
//! ffprobe/ffmpeg act only as independent referees that the
//! native outputs are valid media. Evidence JSON + outputs land
//! in `evidence/wave17-ffmpeg-native/`.
//!
//! Run: cargo test -p unified-engines --test live_ffmpeg_native -- --ignored --nocapture

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use unified_engines::detect::DetectionReport;
use unified_engines::ffmpeg::{parse_probe_json, FfmpegContext};
use unified_engines::native_frames::{self, InterpolateMode};
use unified_engines::native_graph;
use unified_engines::native_media::{self, RouteRequest};
use unified_engines::runner::{run, CommandSpec};
use unified_engines::{native_audio, native_mp4, native_webm, subtitles, wav};

fn evidence_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ENGINES_EVIDENCE_DIR") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evidence/wave17-ffmpeg-native")
}

fn ffmpeg(ctx: &FfmpegContext, args: &[&str]) -> String {
    let program = ctx.ffmpeg.path.clone().unwrap();
    let mut full = vec!["-nostdin".to_string(), "-hide_banner".into(), "-y".into()];
    full.extend(args.iter().map(|s| s.to_string()));
    let outcome = run(&CommandSpec::new(program, full), None).unwrap();
    assert!(outcome.success, "ffmpeg {:?} failed: {}", args, outcome.stderr_tail(6));
    outcome.stderr
}

/// ffprobe referee: parse with the crate's own probe parser.
fn referee(ctx: &FfmpegContext, path: &Path) -> unified_engines::ffmpeg::ProbeResult {
    let program = ctx.ffprobe.path.clone().unwrap();
    let outcome = run(
        &CommandSpec::new(
            program,
            vec![
                "-v".into(), "error".into(), "-show_format".into(), "-show_streams".into(),
                "-of".into(), "json".into(), path.to_string_lossy().into_owned(),
            ],
        ),
        None,
    )
    .unwrap();
    assert!(outcome.success, "ffprobe {} failed: {}", path.display(), outcome.stderr_tail(4));
    parse_probe_json(&outcome.stdout).unwrap()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    assert!(path.metadata().unwrap().len() > 0);
}

#[test]
#[ignore = "live native-media proof on real files; run explicitly"]
fn live_native_ffmpeg_equivalents() {
    let report = DetectionReport::detect();
    assert!(report.ffmpeg.present && report.ffprobe.present, "ffmpeg required as fixture generator + referee");
    let ctx = FfmpegContext { ffmpeg: report.ffmpeg.clone(), ffprobe: report.ffprobe.clone() };
    let caps = native_media::ffmpeg_capabilities(Some(&report.ffmpeg));
    eprintln!(
        "ffmpeg version={:?} minterpolate={} libx264={} licence={:?}",
        caps.version, caps.minterpolate, caps.libx264, caps.build_licence
    );
    let dir = evidence_dir();
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut evidence = serde_json::json!({
        "ffmpeg_capabilities": caps,
        "checks": [],
    });
    let mut check = |name: &str, detail: serde_json::Value| {
        eprintln!("PROVEN {name}: {detail}");
        evidence["checks"].as_array_mut().unwrap().push(
            serde_json::json!({"check": name, "detail": detail}),
        );
    };

    // ---- fixtures (ffmpeg lavfi; generation only) ----
    let mp4 = work.join("fixture.mp4");
    ffmpeg(&ctx, &[
        "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30:duration=3",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "30",
        "-c:a", "aac", "-shortest", mp4.to_str().unwrap(),
    ]);
    let mov = work.join("fixture.mov");
    ffmpeg(&ctx, &["-i", mp4.to_str().unwrap(), "-c", "copy", mov.to_str().unwrap()]);
    let webm = work.join("fixture.webm");
    ffmpeg(&ctx, &[
        "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30:duration=2",
        "-f", "lavfi", "-i", "sine=frequency=330:duration=2",
        "-c:v", "libvpx-vp9", "-b:v", "400k", "-c:a", "libopus", "-shortest",
        webm.to_str().unwrap(),
    ]);
    let mp3 = work.join("fixture.mp3");
    ffmpeg(&ctx, &[
        "-f", "lavfi", "-i", "sine=frequency=550:duration=2",
        "-metadata", "title=Native Proof", "-c:a", "libmp3lame", mp3.to_str().unwrap(),
    ]);
    let wav_path = work.join("fixture.wav");
    ffmpeg(&ctx, &[
        "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
        "-c:a", "pcm_s16le", wav_path.to_str().unwrap(),
    ]);

    // ---- MP4/MOV native probe/demux vs ffprobe ----
    for (label, path) in [("mp4", &mp4), ("mov", &mov)] {
        let bytes = std::fs::read(path).unwrap();
        let demuxed = native_media::demux(&bytes).unwrap();
        let reference = referee(&ctx, path);
        assert_eq!(demuxed.probe.streams.len(), reference.streams.len());
        assert_eq!(demuxed.probe.streams[0].width, Some(320));
        let native_dur = demuxed.probe.duration_s.unwrap();
        let ref_dur = reference.duration_secs.unwrap();
        assert!((native_dur - ref_dur).abs() < 0.15, "{label} native {native_dur} vs ffprobe {ref_dur}");
        assert!(demuxed.packets.len() > 80, "{label} packets {}", demuxed.packets.len());
        check(&format!("{label} native probe+demux agrees with ffprobe"),
              serde_json::json!({"duration_native": native_dur, "duration_ffprobe": ref_dur,
                                  "packets": demuxed.packets.len(),
                                  "streams": demuxed.probe.streams.iter().map(|s| s.codec.clone()).collect::<Vec<_>>()}));
    }

    // ---- MP4 remux / trim / concat, refereed ----
    let mp4_bytes = std::fs::read(&mp4).unwrap();
    let remuxed = work.join("native-remux.mp4");
    write(&remuxed, &native_mp4::remux_mp4(&mp4_bytes).unwrap());
    let r = referee(&ctx, &remuxed);
    assert_eq!(r.video().unwrap().codec_name, "h264");
    assert!((r.duration_secs.unwrap() - 3.0).abs() < 0.2);
    check("mp4 native remux valid per ffprobe", serde_json::json!({"duration": r.duration_secs}));

    let trimmed_bytes = native_mp4::trim_mp4(&mp4_bytes, 1.0, 2.5).unwrap();
    let trimmed = work.join("native-trim.mp4");
    write(&trimmed, &trimmed_bytes);
    let r = referee(&ctx, &trimmed);
    let trim_dur = r.duration_secs.unwrap();
    assert!((1.2..=1.8).contains(&trim_dur), "trim duration {trim_dur}");
    check("mp4 native packet trim valid per ffprobe", serde_json::json!({"duration": trim_dur}));

    let joined = work.join("native-concat.mp4");
    write(&joined, &native_mp4::concat_mp4(&[&trimmed_bytes, &trimmed_bytes]).unwrap());
    let r = referee(&ctx, &joined);
    assert!(r.duration_secs.unwrap() > 2.6, "concat duration {:?}", r.duration_secs);
    check("mp4 native concat valid per ffprobe", serde_json::json!({"duration": r.duration_secs}));

    // ---- WebM native probe/demux/remux/trim/concat ----
    let webm_bytes = std::fs::read(&webm).unwrap();
    let demuxed = native_media::demux(&webm_bytes).unwrap();
    assert_eq!(demuxed.probe.format, "webm");
    assert!(demuxed.probe.streams.iter().any(|s| s.codec == "V_VP9"));
    assert!(demuxed.packets.len() > 40);
    check("webm native probe+demux", serde_json::json!({
        "packets": demuxed.packets.len(),
        "streams": demuxed.probe.streams.iter().map(|s| s.codec.clone()).collect::<Vec<_>>(),
        "duration": demuxed.probe.duration_s}));
    let webm_remux = work.join("native-remux.webm");
    write(&webm_remux, &native_webm::remux_webm(&webm_bytes).unwrap());
    let r = referee(&ctx, &webm_remux);
    assert_eq!(r.video().unwrap().codec_name, "vp9");
    check("webm native remux valid per ffprobe", serde_json::json!({"duration": r.duration_secs}));
    let webm_trim_bytes = native_webm::trim_webm(&webm_bytes, 0.5, 1.5).unwrap();
    let webm_trim = work.join("native-trim.webm");
    write(&webm_trim, &webm_trim_bytes);
    let r = referee(&ctx, &webm_trim);
    assert!(r.duration_secs.unwrap() < 1.6);
    let webm_join = work.join("native-concat.webm");
    write(&webm_join, &native_webm::concat_webm(&[&webm_trim_bytes, &webm_trim_bytes]).unwrap());
    let r = referee(&ctx, &webm_join);
    assert!(r.duration_secs.unwrap() > 1.4);
    check("webm native trim+concat valid per ffprobe", serde_json::json!({"concat_duration": r.duration_secs}));

    // ---- MP3 native probe/trim/concat ----
    let mp3_bytes = std::fs::read(&mp3).unwrap();
    let demuxed = native_media::demux(&mp3_bytes).unwrap();
    assert_eq!(demuxed.probe.streams[0].codec, "mp3");
    assert!(demuxed.probe.metadata.iter().any(|(k, v)| k == "title" && v == "Native Proof"),
            "ID3 title: {:?}", demuxed.probe.metadata);
    let mp3_trim_bytes = native_media::mp3_trim(&mp3_bytes, 0.5, 1.5).unwrap();
    let mp3_trim = work.join("native-trim.mp3");
    write(&mp3_trim, &mp3_trim_bytes);
    let r = referee(&ctx, &mp3_trim);
    assert!((r.duration_secs.unwrap() - 1.0).abs() < 0.25);
    let mp3_join = work.join("native-concat.mp3");
    write(&mp3_join, &native_media::mp3_concat(&[&mp3_trim_bytes, &mp3_trim_bytes]).unwrap());
    let r = referee(&ctx, &mp3_join);
    assert!(r.duration_secs.unwrap() > 1.7);
    check("mp3 native probe/trim/concat valid per ffprobe",
          serde_json::json!({"concat_duration": r.duration_secs, "frames": demuxed.packets.len()}));

    // ---- WAV native audio filters + audio graph ----
    let wav_bytes = std::fs::read(&wav_path).unwrap();
    let voice = wav::parse_wav(&wav_bytes).unwrap();
    let music = wav::synthesize_tone(220.0, 2.0, voice.sample_rate, "sine", 0.5).unwrap();
    let music = if music.channels != voice.channels {
        // fixture sine is mono; keep formats matched by construction
        music
    } else { music };
    let (ducked, reduction) = native_audio::duck_native(&voice, &music, -6.0, 0.05, 8.0, 20.0, 300.0).unwrap();
    assert!(reduction > 1.0);
    let ducked_path = work.join("native-ducked.wav");
    write(&ducked_path, &wav::encode_wav_pcm16(&ducked));
    let slowed = native_graph::apply_audio_chain(voice.clone(), "volume=-3dB,atempo=0.5").unwrap();
    assert!((slowed.duration_s() - 4.0).abs() < 0.4);
    let slowed_path = work.join("native-atempo.wav");
    write(&slowed_path, &wav::encode_wav_pcm16(&slowed));
    let r = referee(&ctx, &slowed_path);
    assert!((r.duration_secs.unwrap() - 4.0).abs() < 0.4);
    check("wav native duck + audio graph (volume,atempo) valid per ffprobe",
          serde_json::json!({"duck_reduction_db": reduction, "atempo_duration": r.duration_secs}));

    // ---- decoded frames: extract PNGs (engine decode = labelled
    //      boundary), then everything else native ----
    let frames_dir = work.join("frames-in");
    std::fs::create_dir_all(&frames_dir).unwrap();
    ffmpeg(&ctx, &[
        "-i", mp4.to_str().unwrap(), "-vf", "scale=160:120,fps=10",
        "-frames:v", "12", frames_dir.join("f%03d.png").to_str().unwrap(),
    ]);
    let mut png_files: Vec<PathBuf> = std::fs::read_dir(&frames_dir).unwrap()
        .map(|e| e.unwrap().path()).collect();
    png_files.sort();
    let png_bytes: Vec<Vec<u8>> = png_files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let refs: Vec<&[u8]> = png_bytes.iter().map(|b| b.as_slice()).collect();
    let clip = native_frames::decode_png_sequence(&refs, 10.0).unwrap();
    assert_eq!(clip.frames.len(), 12);

    // Filter graph execution.
    let filtered = native_graph::apply_video_chain(
        clip.clone(), "scale=128:96,eq=saturation=1.3:contrast=1.1,drawbox=x=4:y=4:w=40:h=20:color=red:t=2",
    ).unwrap();
    assert_eq!((filtered.width, filtered.height), (128, 96));
    // Graph with labels + overlay + xfade.
    let graph = native_graph::parse_filter_graph(
        "[0:v]scale=80:60[small];[0:v][small]overlay=8:8[withpip];[withpip][1:v]xfade=duration=0.3[out]",
    ).unwrap();
    assert!(graph.all_native());
    let mut inputs = HashMap::new();
    inputs.insert("0:v".to_string(), clip.clone());
    inputs.insert("1:v".to_string(), clip.clone());
    let graph_out = native_graph::execute_video_graph(&graph, inputs).unwrap();
    assert!(graph_out["out"].frames.len() < 24);
    check("filter-graph parse/validate/execute native",
          serde_json::json!({"graph": graph.to_ffmpeg_string(), "out_frames": graph_out["out"].frames.len()}));

    // Minterpolate-equivalent: 10 -> 20 fps, motion + blend.
    let interpolated = native_frames::interpolate_clip(&clip, 20.0, InterpolateMode::Motion).unwrap();
    assert_eq!(interpolated.frames.len(), 23);
    let blended = native_frames::interpolate_clip(&clip, 20.0, InterpolateMode::Blend).unwrap();
    assert_eq!(blended.frames.len(), 23);
    let interp_dir = work.join("frames-interpolated");
    std::fs::create_dir_all(&interp_dir).unwrap();
    for (name, bytes) in native_frames::encode_png_sequence(&interpolated).unwrap() {
        write(&interp_dir.join(name), &bytes);
    }
    check("native motion interpolation 10->20fps (minterpolate-equivalent)",
          serde_json::json!({"frames_in": clip.frames.len(), "frames_out": interpolated.frames.len(),
                              "ffmpeg_minterpolate_present_but_not_used": caps.minterpolate}));

    // Subtitle burn-in + thumbnail.
    let cues = subtitles::parse_srt(
        "1\n00:00:00,000 --> 00:00:01,200\nNATIVE CAPTIONS WORK\n",
    ).unwrap();
    let burned = native_frames::burn_subtitles(&clip, &cues).unwrap();
    assert_ne!(burned.frames[2].image.pixels, clip.frames[2].image.pixels);
    let (thumb, at) = native_frames::best_thumbnail(&clip, 0.0, 1.2).unwrap();
    let thumb_path = work.join("native-thumbnail.png");
    write(&thumb_path, &unified_engines::image::encode_png(&thumb).unwrap());
    let r = referee(&ctx, &thumb_path);
    assert_eq!(r.video().unwrap().width, Some(160));
    check("native subtitle burn-in + best thumbnail",
          serde_json::json!({"thumbnail_at_s": at}));

    // Native transcode targets refereed by ffmpeg decode.
    let avi_path = work.join("native-clip.avi");
    let avi_audio = wav::trim(&voice, 0.0, 1.2).unwrap();
    write(&avi_path, &native_frames::mux_avi(&burned, Some(&avi_audio)).unwrap());
    let r = referee(&ctx, &avi_path);
    assert_eq!(r.streams.len(), 2, "avi streams: {:?}", r.streams);
    ffmpeg(&ctx, &["-i", avi_path.to_str().unwrap(), "-f", "null", "-"]);
    check("native uncompressed AVI mux (video+PCM) decodes in ffmpeg",
          serde_json::json!({"streams": r.streams.iter().map(|s| s.codec_name.clone()).collect::<Vec<_>>(),
                              "duration": r.duration_secs}));
    let raw_path = work.join("native-clip.rgb24");
    write(&raw_path, &native_frames::encode_raw_rgb24(&clip));
    ffmpeg(&ctx, &["-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "160x120", "-r", "10",
                    "-i", raw_path.to_str().unwrap(), "-f", "null", "-"]);
    let yuv_path = work.join("native-clip.yuv420p");
    write(&yuv_path, &native_frames::encode_yuv420p(&clip).unwrap());
    ffmpeg(&ctx, &["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", "160x120", "-r", "10",
                    "-i", yuv_path.to_str().unwrap(), "-f", "null", "-"]);
    check("native raw RGB24 + YUV420P transcode decodes in ffmpeg", serde_json::json!({}));

    // Routing table evidence.
    let routes: Vec<serde_json::Value> = [
        ("probe", "mp4", "", None),
        ("trim", "mp4", "mp4", None),
        ("trim", "webm", "webm", None),
        ("minterpolate", "mp4", "png-sequence", None),
        ("transcode", "mp4", "mp4", Some("h264")),
        ("transcode", "mp4", "avi", None),
        ("loudnorm", "wav", "wav", None),
        ("decode", "mp4", "rawvideo", Some("h264")),
    ]
    .iter()
    .map(|(op, input, output, codec)| {
        let decision = native_media::route(
            &RouteRequest {
                operation: op.to_string(),
                input_format: input.to_string(),
                output_format: output.to_string(),
                codec: codec.map(|c| c.to_string()),
            },
            Some(&report.ffmpeg),
        );
        serde_json::json!({
            "operation": op, "input": input, "output": output, "codec": codec,
            "execution": decision.execution.label(),
            "native_path": decision.native_path,
            "reason": decision.reason,
        })
    })
    .collect();
    evidence["routes"] = serde_json::Value::Array(routes);
    evidence["licence_map"] = serde_json::to_value(native_media::licence_map()).unwrap();
    evidence["filter_registry_native"] = serde_json::json!(
        native_graph::filter_registry().iter().filter(|f| f.native).count());
    evidence["filter_registry_engine_only"] = serde_json::json!(
        native_graph::filter_registry().iter().filter(|f| !f.native).count());

    std::fs::write(
        dir.join("evidence.json"),
        serde_json::to_string_pretty(&evidence).unwrap(),
    )
    .unwrap();
    eprintln!("evidence written to {}", dir.join("evidence.json").display());
}
