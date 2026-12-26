//! UI/engine-gaps round: speed, wipe/slide, PiP 2nd video track,
//! image overlay, 2 audio tracks — real ffmpeg on synthetic media.
use ali_studio::*;
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    // One directory per test: parallel tests in this binary share the
    // process id, and sharing fixture files let one test read a clip
    // another was still writing (ffmpeg: moov atom not found).
    let test = std::thread::current().name().unwrap_or("test").replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let d = std::env::temp_dir().join(format!("ali-studio-gaps-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap(); d
}
fn clip_file(name:&str,color:&str,freq:u32,dur:u32)->PathBuf{
    let p=dir().join(name);
    if !p.is_file(){ let st=Command::new("ffmpeg").args(["-y","-f","lavfi","-i",&format!("color={color}:duration={dur}:size=640x360:rate=30"),"-f","lavfi","-i",&format!("sine=frequency={freq}:duration={dur}"),"-shortest","-c:v","libx264","-pix_fmt","yuv420p","-c:a","aac",p.to_str().unwrap()]).status().unwrap(); assert!(st.success()); }
    p
}
fn mkclip(name:&str,src:PathBuf,dur_frames:i64,speed:f64)->TimelineItem{
    TimelineItem::Clip(Clip{name:name.into(),source:src,
      source_range:TimeRange{start:RationalTime{value:0,rate:30},duration:RationalTime{value:dur_frames,rate:30}},
      available_range:None,speed,enabled:true,effects:vec![],metadata:serde_json::Map::new(),..Default::default()})
}
fn track(kind:TrackKind,items:Vec<TimelineItem>)->Track{Track{kind,name:String::new(),items,..Default::default()}}
async fn render(tracks:Vec<Track>,out:&str)->RenderResult{
    let project=Project{name:"gaps".into(),timeline:Timeline{fps:30,tracks,markers:vec![]},..Default::default()};
    FfmpegEngine.render(RenderRequest{project,output:dir().join(out),progress:None,cancel:None}).await.unwrap()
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

#[tokio::test]
async fn speed_2x_and_half(){
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let a=clip_file("red.mp4","red",440,4);
    let r=render(vec![track(TrackKind::Video,vec![mkclip("a",a.clone(),120,2.0)])],"speed2.mp4").await;
    assert!((r.duration_s-2.0).abs()<0.15,"{}",r.duration_s);
    let r=render(vec![track(TrackKind::Video,vec![mkclip("a",a,60,0.5)])],"speed05.mp4").await;
    assert!((r.duration_s-4.0).abs()<0.2,"{}",r.duration_s);
}
#[tokio::test]
async fn wipe_and_slide_transitions(){
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let a=clip_file("red.mp4","red",440,4); let b=clip_file("blue.mp4","blue",660,4);
    for kind in ["wipe","slide"] {
        let t=TimelineItem::Transition(Transition{kind:kind.into(),
          in_offset:RationalTime{value:8,rate:30},out_offset:RationalTime{value:7,rate:30}});
        let r=render(vec![track(TrackKind::Video,vec![mkclip("a",a.clone(),60,1.0),t,mkclip("b",b.clone(),60,1.0)])],&format!("{kind}.mp4")).await;
        assert!((r.duration_s-3.5).abs()<0.15,"{kind} {}",r.duration_s);
    }
}
#[tokio::test]
async fn pip_second_video_and_image_overlay_and_two_audio(){
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let a=clip_file("red.mp4","red",440,4); let b=clip_file("blue.mp4","blue",660,4);
    // PNG overlay fixture
    let png=dir().join("box.png");
    if !png.is_file(){ let st=Command::new("ffmpeg").args(["-y","-f","lavfi","-i","color=orange:size=160x90","-frames:v","1",png.to_str().unwrap()]).status().unwrap(); assert!(st.success()); }
    let music=clip_file("music.mp4","black",880,4);
    let r=render(vec![
        track(TrackKind::Video,vec![mkclip("a",a,120,1.0)]),
        track(TrackKind::Video,vec![TimelineItem::Gap{duration:RationalTime{value:30,rate:30}},mkclip("pip",b,60,1.0)]),
        track(TrackKind::Audio,vec![mkclip("m1",music.clone(),120,1.0)]),
        track(TrackKind::Audio,vec![mkclip("m2",music,120,1.0)]),
    ],"pip.mp4").await;
    assert!((r.duration_s-4.0).abs()<0.2,"{}",r.duration_s);
    let a=clip_file("red.mp4","red",440,4);
    let r=render(vec![
        track(TrackKind::Video,vec![mkclip("a",a,120,1.0)]),
        track(TrackKind::Video,vec![mkclip("img",png,60,1.0)]),
    ],"imgpip.mp4").await;
    assert!((r.duration_s-4.0).abs()<0.2,"{}",r.duration_s);
}
