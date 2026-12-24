//! Wave 17 "FFmpeg-native" layer: clean-room native equivalents of
//! the most-used FFmpeg operations, implemented in Rust from public
//! format specifications and observed CLI behaviour. No FFmpeg
//! source code was copied or translated; see [`licence_map`].
//!
//! Native here: unified probe + packet demux for MP4/MOV, WebM/
//! Matroska, WAV and MP3; packet-level remux / trim / concat for
//! MP4/MOV, WebM and MP3 (codec payloads are copied byte-for-byte
//! from the user's own file — that is remuxing, not decoding);
//! a filter-graph model that parses FFmpeg-style graph syntax,
//! validates it, renders it back for the engine fallback, and
//! executes the native subset on decoded frames/audio
//! ([`crate::native_frames`], [`crate::native_audio`]); frame
//! interpolation (blend + block-matching motion compensation) as
//! the native equivalent of `minterpolate`; subtitle burn-in with
//! a native bitmap font; native transcode to/from raw RGB24,
//! YUV420P, PNG/PPM sequences, uncompressed AVI and PCM WAV.
//!
//! Still engine-driven, and labelled as such by [`route`]:
//! decoding/encoding compressed codecs (H.264/HEVC/VP9/AV1/AAC/
//! Opus/...), JPEG/WebP decode, styled ASS rendering, LUFS
//! loudnorm processing. The fallback is used only where the
//! native path is absent, and only after a capability probe of
//! the detected ffmpeg build (version + filter/encoder presence,
//! including `minterpolate`).

use crate::detect::EngineInfo;
use crate::{EResult, EngineError, Execution};
use serde::{Deserialize, Serialize};

pub fn err(m: impl Into<String>) -> EngineError {
    EngineError::input(format!("native media: {}", m.into()))
}

// ------------------------------------------------------------ shared types

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub index: usize,
    /// "video" | "audio" | "subtitle" | "data" | raw handler name.
    pub kind: String,
    /// Codec identifier as stored in the container ("avc1", "mp4a",
    /// "V_VP9", "A_OPUS", "pcm_s16le", "mp3", ...).
    pub codec: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub language: Option<String>,
    pub duration_s: Option<f64>,
    pub bitrate_bps: Option<u64>,
    /// Packet/sample/frame count when the container states it.
    pub packet_count: Option<u64>,
    pub metadata: Vec<(String, String)>,
}

impl StreamInfo {
    pub fn new(index: usize, kind: &str, codec: &str) -> Self {
        StreamInfo {
            index,
            kind: kind.into(),
            codec: codec.into(),
            width: None,
            height: None,
            sample_rate: None,
            channels: None,
            language: None,
            duration_s: None,
            bitrate_bps: None,
            packet_count: None,
            metadata: vec![],
        }
    }
}

/// One compressed packet/sample as located by the native demuxer.
/// `offset`/`size` address the payload inside the source bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Packet {
    pub stream: usize,
    pub pts_s: f64,
    pub dts_s: f64,
    pub duration_s: Option<f64>,
    pub offset: usize,
    pub size: usize,
    pub keyframe: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaProbe {
    /// "mp4" | "mov" | "webm" | "matroska" | "wav" | "mp3" |
    /// "png" | "jpeg" | "gif" | "avi" | "srt" | "webvtt"
    pub format: String,
    pub duration_s: Option<f64>,
    pub size_bytes: usize,
    pub streams: Vec<StreamInfo>,
    pub packet_count: Option<usize>,
    pub metadata: Vec<(String, String)>,
    pub execution: Execution,
    /// What this probe does not establish (honesty note).
    pub limits: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DemuxResult {
    pub probe: MediaProbe,
    pub packets: Vec<Packet>,
}

impl DemuxResult {
    pub fn packet_bytes<'a>(&self, source: &'a [u8], packet: &Packet) -> EResult<&'a [u8]> {
        source
            .get(packet.offset..packet.offset.saturating_add(packet.size))
            .ok_or_else(|| err("packet lies outside the source file (truncated?)"))
    }
}

// ------------------------------------------------------------ format sniff

/// Identify a container from magic bytes (not the file name).
pub fn sniff_format(data: &[u8]) -> Option<&'static str> {
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE" {
        return Some("wav");
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"AVI " {
        return Some("avi");
    }
    if data.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("ebml"); // webm or matroska; DocType decides
    }
    if data.len() >= 8 && matches!(&data[4..8], b"ftyp" | b"styp" | b"moov" | b"free" | b"skip" | b"mdat") {
        // QuickTime brand check happens in the MP4 parser.
        return Some("iso-bmff");
    }
    if data.starts_with(b"ID3") || mp3_frame_at(data, 0).is_some() {
        return Some("mp3");
    }
    if data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return Some("png");
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        return Some("jpeg");
    }
    if data.starts_with(b"GIF8") {
        return Some("gif");
    }
    if data.starts_with(b"WEBVTT") {
        return Some("webvtt");
    }
    None
}

/// Unified native probe: MP4/MOV, WebM/Matroska, WAV, MP3, AVI,
/// PNG/JPEG/GIF headers. Anything else is refused with a pointer
/// to the labelled engine fallback — never guessed.
pub fn probe_media(data: &[u8]) -> EResult<MediaProbe> {
    match sniff_format(data) {
        Some("iso-bmff") => Ok(crate::native_mp4::demux_mp4(data)?.probe),
        Some("ebml") => Ok(crate::native_webm::demux_webm(data)?.probe),
        Some("wav") => probe_wav(data),
        Some("mp3") => Ok(demux_mp3(data)?.probe),
        Some("avi") => probe_avi(data),
        Some(fmt @ ("png" | "jpeg" | "gif")) => {
            let (_, w, h) = crate::container::probe_image_header(data)?;
            let mut stream = StreamInfo::new(0, "video", fmt);
            stream.width = Some(w);
            stream.height = Some(h);
            stream.packet_count = Some(1);
            Ok(MediaProbe {
                format: fmt.into(),
                duration_s: None,
                size_bytes: data.len(),
                streams: vec![stream],
                packet_count: Some(1),
                metadata: vec![],
                execution: Execution::NativeRust,
                limits: "header dimensions only; pixel decode of jpeg/gif stays engine-driven \
                         (png decode is native, see image::parse_png)"
                    .into(),
            })
        }
        Some("webvtt") => {
            let text = String::from_utf8_lossy(data);
            let cues = crate::subtitles::parse_vtt(&text)?;
            subtitle_probe("webvtt", data.len(), &cues)
        }
        _ => {
            // SRT has no magic; accept only if it parses as cues.
            if let Ok(text) = std::str::from_utf8(data) {
                if let Ok(cues) = crate::subtitles::parse_srt(text) {
                    if !cues.is_empty() {
                        return subtitle_probe("srt", data.len(), &cues);
                    }
                }
            }
            Err(err(
                "unrecognised container for the native probe; route() labels this \
                 for the ffmpeg/ffprobe engine fallback",
            ))
        }
    }
}

fn subtitle_probe(format: &str, size: usize, cues: &[crate::subtitles::Cue]) -> EResult<MediaProbe> {
    let duration = cues.iter().map(|c| c.end_ms).max().map(|ms| ms as f64 / 1000.0);
    let mut stream = StreamInfo::new(0, "subtitle", format);
    stream.duration_s = duration;
    stream.packet_count = Some(cues.len() as u64);
    Ok(MediaProbe {
        format: format.into(),
        duration_s: duration,
        size_bytes: size,
        streams: vec![stream],
        packet_count: Some(cues.len()),
        metadata: vec![("cues".into(), cues.len().to_string())],
        execution: Execution::NativeRust,
        limits: "cue timings/text only".into(),
    })
}

/// Unified native demux (packet locations + timestamps). WAV is
/// returned as one PCM packet; decode it with `wav::parse_wav`.
pub fn demux(data: &[u8]) -> EResult<DemuxResult> {
    match sniff_format(data) {
        Some("iso-bmff") => crate::native_mp4::demux_mp4(data),
        Some("ebml") => crate::native_webm::demux_webm(data),
        Some("mp3") => demux_mp3(data),
        Some("wav") => {
            let probe = probe_wav(data)?;
            let duration = probe.duration_s;
            Ok(DemuxResult {
                packets: vec![Packet {
                    stream: 0,
                    pts_s: 0.0,
                    dts_s: 0.0,
                    duration_s: duration,
                    offset: 0,
                    size: data.len(),
                    keyframe: true,
                }],
                probe,
            })
        }
        _ => Err(err(
            "native demux covers mp4/mov, webm/matroska, mp3 and wav; \
             other containers route to the labelled ffmpeg fallback",
        )),
    }
}

fn probe_wav(data: &[u8]) -> EResult<MediaProbe> {
    let wav = crate::wav::parse_wav(data)?;
    let mut stream = StreamInfo::new(0, "audio", "pcm");
    stream.sample_rate = Some(wav.sample_rate);
    stream.channels = Some(wav.channels as u32);
    stream.duration_s = Some(wav.duration_s());
    stream.bitrate_bps = Some(wav.sample_rate as u64 * wav.channels as u64 * 16);
    stream.packet_count = Some(wav.frames() as u64);
    Ok(MediaProbe {
        format: "wav".into(),
        duration_s: Some(wav.duration_s()),
        size_bytes: data.len(),
        streams: vec![stream],
        packet_count: Some(1),
        metadata: vec![("frames".into(), wav.frames().to_string())],
        execution: Execution::NativeRust,
        limits: "uncompressed PCM/float WAV only; compressed WAV codecs route to ffmpeg".into(),
    })
}

/// Minimal native AVI (RIFF) header probe: avih dimensions/fps/
/// frame count and stream handler kinds. Full AVI demux of
/// compressed streams stays engine work; our own uncompressed
/// AVI mux output round-trips through this probe and ffprobe.
pub fn probe_avi(data: &[u8]) -> EResult<MediaProbe> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"AVI " {
        return Err(err("not an AVI file"));
    }
    let mut streams = Vec::new();
    let mut duration = None;
    let mut metadata = Vec::new();
    // Walk top-level and hdrl/strl chunks shallowly by scanning for
    // the well-known chunk ids (bounded, size-checked).
    let mut pos = 12usize;
    let mut avih: Option<(u32, u32, u32, u32)> = None; // usec/frame, frames, w, h
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        let end = start.saturating_add(size).min(data.len());
        match id {
            b"LIST" if end - start >= 4 => {
                // Descend one level into hdrl/strl lists.
                let mut inner = start + 4;
                while inner + 8 <= end {
                    let iid = &data[inner..inner + 4];
                    let isize =
                        u32::from_le_bytes(data[inner + 4..inner + 8].try_into().unwrap()) as usize;
                    let istart = inner + 8;
                    let iend = istart.saturating_add(isize).min(data.len());
                    if iid == b"avih" && iend - istart >= 40 {
                        let u32at = |o: usize| {
                            u32::from_le_bytes(data[istart + o..istart + o + 4].try_into().unwrap())
                        };
                        avih = Some((u32at(0), u32at(16), u32at(32), u32at(36)));
                    } else if iid == b"LIST" && iend - istart >= 4 && &data[istart..istart + 4] == b"strl" {
                        let mut p = istart + 4;
                        let mut kind = "data".to_string();
                        let mut codec = String::new();
                        while p + 8 <= iend {
                            let cid = &data[p..p + 4];
                            let csize =
                                u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap()) as usize;
                            let cstart = p + 8;
                            if cid == b"strh" && cstart + 8 <= data.len() {
                                kind = match &data[cstart..cstart + 4] {
                                    b"vids" => "video".into(),
                                    b"auds" => "audio".into(),
                                    b"txts" => "subtitle".into(),
                                    other => String::from_utf8_lossy(other).into_owned(),
                                };
                                codec = String::from_utf8_lossy(&data[cstart + 4..cstart + 8])
                                    .trim_end_matches('\0')
                                    .to_string();
                            }
                            p = cstart + csize + (csize % 2);
                        }
                        let idx = streams.len();
                        streams.push(StreamInfo::new(idx, &kind, if codec.is_empty() { "unknown" } else { &codec }));
                    }
                    inner = istart + isize + (isize % 2);
                }
            }
            b"movi" => break,
            _ => {}
        }
        if size == 0 && id != b"LIST" {
            break;
        }
        pos = start + size + (size % 2);
    }
    if let Some((usec_per_frame, frames, w, h)) = avih {
        if usec_per_frame > 0 {
            duration = Some(frames as f64 * usec_per_frame as f64 / 1_000_000.0);
            metadata.push(("fps".into(), format!("{:.3}", 1_000_000.0 / usec_per_frame as f64)));
        }
        metadata.push(("frames".into(), frames.to_string()));
        if let Some(v) = streams.iter_mut().find(|s| s.kind == "video") {
            v.width = Some(w);
            v.height = Some(h);
            v.packet_count = Some(frames as u64);
            v.duration_s = duration;
        }
    }
    Ok(MediaProbe {
        format: "avi".into(),
        duration_s: duration,
        size_bytes: data.len(),
        streams,
        packet_count: None,
        metadata,
        execution: Execution::NativeRust,
        limits: "header/stream kinds only; compressed AVI stream demux stays engine work".into(),
    })
}

// ------------------------------------------------------------------- MP3

#[derive(Debug, Clone, PartialEq)]
pub struct Mp3Frame {
    pub offset: usize,
    pub size: usize,
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    pub channels: u32,
    pub samples: u32,
    pub version: &'static str,
    pub layer: u32,
}

const MP3_BITRATES_V1: [[u32; 15]; 3] = [
    // Layer I, II, III (index 1..=14 used; slot 0 unused)
    [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
    [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
];
const MP3_BITRATES_V2: [[u32; 15]; 3] = [
    [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
];

/// Parse one MPEG-audio frame header at `offset` (public spec
/// layout). Returns None when the bytes are not a valid header.
pub fn mp3_frame_at(data: &[u8], offset: usize) -> Option<Mp3Frame> {
    let h = data.get(offset..offset + 4)?;
    if h[0] != 0xFF || h[1] & 0xE0 != 0xE0 {
        return None;
    }
    let version_bits = (h[1] >> 3) & 0x03;
    let layer_bits = (h[1] >> 1) & 0x03;
    if version_bits == 1 || layer_bits == 0 {
        return None;
    }
    let (version, v2) = match version_bits {
        3 => ("MPEG-1", false),
        2 => ("MPEG-2", true),
        _ => ("MPEG-2.5", true),
    };
    let layer = 4 - layer_bits as u32; // 1, 2 or 3
    let bitrate_idx = (h[2] >> 4) as usize;
    let rate_idx = ((h[2] >> 2) & 0x03) as usize;
    if bitrate_idx == 0 || bitrate_idx == 15 || rate_idx == 3 {
        return None;
    }
    let table = if v2 { &MP3_BITRATES_V2 } else { &MP3_BITRATES_V1 };
    let bitrate_kbps = table[(layer - 1) as usize][bitrate_idx];
    let base_rate = [44100u32, 48000, 32000][rate_idx];
    let sample_rate = if version == "MPEG-2.5" {
        base_rate / 4
    } else if v2 {
        base_rate / 2
    } else {
        base_rate
    };
    let padding = ((h[2] >> 1) & 0x01) as usize;
    let channel_mode = (h[3] >> 6) & 0x03;
    let channels = if channel_mode == 3 { 1 } else { 2 };
    let bitrate = bitrate_kbps as usize * 1000;
    let (size, samples) = match layer {
        1 => (((12 * bitrate / sample_rate as usize) + padding) * 4, 384),
        2 => (144 * bitrate / sample_rate as usize + padding, 1152),
        _ => {
            let coeff = if v2 { 72 } else { 144 };
            (
                coeff * bitrate / sample_rate as usize + padding,
                if v2 { 576 } else { 1152 },
            )
        }
    };
    if size < 4 {
        return None;
    }
    Some(Mp3Frame {
        offset,
        size,
        bitrate_kbps,
        sample_rate,
        channels,
        samples,
        version,
        layer,
    })
}

/// ID3v2 size (header + tag) or 0. Also returns text metadata.
fn parse_id3v2(data: &[u8]) -> (usize, Vec<(String, String)>) {
    let mut metadata = Vec::new();
    if data.len() < 10 || &data[0..3] != b"ID3" {
        return (0, metadata);
    }
    let major = data[3];
    let size = ((data[6] as usize & 0x7F) << 21)
        | ((data[7] as usize & 0x7F) << 14)
        | ((data[8] as usize & 0x7F) << 7)
        | (data[9] as usize & 0x7F);
    let total = (10 + size).min(data.len());
    let names = [
        ("TIT2", "title"),
        ("TPE1", "artist"),
        ("TALB", "album"),
        ("TYER", "year"),
        ("TDRC", "date"),
        ("TCON", "genre"),
        ("TRCK", "track"),
    ];
    let mut pos = 10usize;
    while pos + 10 <= total {
        let id = String::from_utf8_lossy(&data[pos..pos + 4]).into_owned();
        if !id.chars().all(|c| c.is_ascii_alphanumeric()) {
            break;
        }
        let frame_size = if major >= 4 {
            ((data[pos + 4] as usize & 0x7F) << 21)
                | ((data[pos + 5] as usize & 0x7F) << 14)
                | ((data[pos + 6] as usize & 0x7F) << 7)
                | (data[pos + 7] as usize & 0x7F)
        } else {
            u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize
        };
        let start = pos + 10;
        let end = start.saturating_add(frame_size).min(total);
        if let Some((_, label)) = names.iter().find(|(k, _)| *k == id) {
            if end > start {
                let encoding = data[start];
                let raw = &data[start + 1..end];
                let text = match encoding {
                    1 => {
                        // UTF-16 with BOM.
                        let units: Vec<u16> = raw
                            .chunks_exact(2)
                            .map(|c| {
                                if raw.starts_with(&[0xFE, 0xFF]) {
                                    u16::from_be_bytes([c[0], c[1]])
                                } else {
                                    u16::from_le_bytes([c[0], c[1]])
                                }
                            })
                            .filter(|u| *u != 0xFEFF && *u != 0)
                            .collect();
                        String::from_utf16_lossy(&units)
                    }
                    2 => {
                        let units: Vec<u16> = raw
                            .chunks_exact(2)
                            .map(|c| u16::from_be_bytes([c[0], c[1]]))
                            .filter(|u| *u != 0)
                            .collect();
                        String::from_utf16_lossy(&units)
                    }
                    _ => String::from_utf8_lossy(raw)
                        .trim_end_matches('\0')
                        .to_string(),
                };
                let text = text.trim().to_string();
                if !text.is_empty() {
                    metadata.push((label.to_string(), text));
                }
            }
        }
        if frame_size == 0 {
            break;
        }
        pos = start + frame_size;
    }
    (total, metadata)
}

/// Native MP3 demux: ID3v2 metadata + every MPEG-audio frame
/// located with exact offsets/sizes/duration. Decoding the audio
/// itself stays engine work; trim/concat below are frame-exact.
pub fn demux_mp3(data: &[u8]) -> EResult<DemuxResult> {
    let (mut pos, mut metadata) = parse_id3v2(data);
    // Resync to the first valid frame header (bounded scan).
    let mut first = None;
    let scan_limit = (pos + 64 * 1024).min(data.len());
    while pos + 4 <= scan_limit {
        if let Some(f) = mp3_frame_at(data, pos) {
            // Confirm by checking the following frame syncs too
            // (or the frame reaches EOF), avoiding false syncs.
            let next = pos + f.size;
            if next + 4 > data.len() || mp3_frame_at(data, next).is_some() {
                first = Some(f);
                break;
            }
        }
        pos += 1;
    }
    let first = first.ok_or_else(|| err("no MPEG-audio frames found (not an MP3?)"))?;
    let mut packets = Vec::new();
    let mut frames = Vec::new();
    let mut at = first.offset;
    let mut pts = 0.0f64;
    while at + 4 <= data.len() {
        let Some(frame) = mp3_frame_at(data, at) else {
            // Tolerate a trailing ID3v1 tag (128 bytes, "TAG").
            if data.len() - at == 128 && &data[at..at + 3] == b"TAG" {
                metadata.push(("id3v1".into(), "present".into()));
            }
            break;
        };
        if at + frame.size > data.len() {
            break; // truncated final frame: stop, do not invent
        }
        let dur = frame.samples as f64 / frame.sample_rate as f64;
        packets.push(Packet {
            stream: 0,
            pts_s: pts,
            dts_s: pts,
            duration_s: Some(dur),
            offset: at,
            size: frame.size,
            keyframe: true,
        });
        pts += dur;
        at += frame.size;
        frames.push(frame);
    }
    if frames.is_empty() {
        return Err(err("no complete MP3 frames"));
    }
    // Xing/Info header detection in the first frame.
    let f0 = &frames[0];
    let window_end = (f0.offset + f0.size).min(data.len());
    let window = &data[f0.offset..window_end];
    for tag in [b"Xing".as_slice(), b"Info".as_slice()] {
        if window.windows(4).any(|w| w == tag) {
            metadata.push(("xing_header".into(), String::from_utf8_lossy(tag).into_owned()));
        }
    }
    let total_bytes: usize = frames.iter().map(|f| f.size).sum();
    let avg_bitrate = if pts > 0.0 {
        (total_bytes as f64 * 8.0 / pts) as u64
    } else {
        0
    };
    let vbr = frames.iter().any(|f| f.bitrate_kbps != f0.bitrate_kbps);
    metadata.push(("mpeg_version".into(), f0.version.into()));
    metadata.push(("layer".into(), f0.layer.to_string()));
    metadata.push(("vbr".into(), vbr.to_string()));
    let mut stream = StreamInfo::new(0, "audio", "mp3");
    stream.sample_rate = Some(f0.sample_rate);
    stream.channels = Some(f0.channels);
    stream.duration_s = Some(pts);
    stream.bitrate_bps = Some(avg_bitrate);
    stream.packet_count = Some(frames.len() as u64);
    Ok(DemuxResult {
        probe: MediaProbe {
            format: "mp3".into(),
            duration_s: Some(pts),
            size_bytes: data.len(),
            streams: vec![stream],
            packet_count: Some(packets.len()),
            metadata,
            execution: Execution::NativeRust,
            limits: "frame table + ID3 metadata; MP3 audio decoding stays engine work".into(),
        },
        packets,
    })
}

/// Frame-exact MP3 trim (native). ID3v2 tag is preserved.
pub fn mp3_trim(data: &[u8], start_s: f64, end_s: f64) -> EResult<Vec<u8>> {
    if start_s < 0.0 || end_s <= start_s {
        return Err(err("mp3 trim needs 0 <= start < end"));
    }
    let demuxed = demux_mp3(data)?;
    let (tag_len, _) = parse_id3v2(data);
    let mut out = data[..tag_len].to_vec();
    let mut kept = 0usize;
    for packet in &demuxed.packets {
        let end = packet.pts_s + packet.duration_s.unwrap_or(0.0);
        if end > start_s && packet.pts_s < end_s {
            out.extend_from_slice(demuxed.packet_bytes(data, packet)?);
            kept += 1;
        }
    }
    if kept == 0 {
        return Err(err("mp3 trim range contains no frames"));
    }
    Ok(out)
}

/// MP3 concat (native): frames of every input in order, first
/// input's ID3v2 tag kept. Sample rate must match.
pub fn mp3_concat(inputs: &[&[u8]]) -> EResult<Vec<u8>> {
    if inputs.len() < 2 {
        return Err(err("mp3 concat needs at least two inputs"));
    }
    let mut out = Vec::new();
    let mut rate: Option<u32> = None;
    for (i, data) in inputs.iter().enumerate() {
        let demuxed = demux_mp3(data)?;
        let this_rate = demuxed.probe.streams[0].sample_rate;
        match rate {
            None => rate = this_rate,
            Some(r) if Some(r) != this_rate => {
                return Err(err(format!(
                    "mp3 concat sample-rate mismatch ({r} vs {:?}); resampling routes to ffmpeg",
                    this_rate
                )))
            }
            _ => {}
        }
        if i == 0 {
            let (tag_len, _) = parse_id3v2(data);
            out.extend_from_slice(&data[..tag_len]);
        }
        for packet in &demuxed.packets {
            out.extend_from_slice(demuxed.packet_bytes(data, packet)?);
        }
    }
    Ok(out)
}

// ------------------------------------------------------- fallback routing

/// Capability summary of a detected ffmpeg build, for routing.
/// `minterpolate` is probed explicitly (filter list), as are the
/// encoders/filters the fallback jobs need.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FfmpegCapabilities {
    pub present: bool,
    pub version: Option<String>,
    pub version_line: Option<String>,
    pub build_licence: Option<String>,
    pub minterpolate: bool,
    pub libx264: bool,
    pub subtitles_filter: bool,
    pub loudnorm: bool,
    pub capabilities: Vec<String>,
}

pub fn ffmpeg_capabilities(info: Option<&EngineInfo>) -> FfmpegCapabilities {
    match info {
        Some(info) if info.present => FfmpegCapabilities {
            present: true,
            version: info.version.clone(),
            version_line: info.version_line.clone(),
            build_licence: info.build_licence.map(|l| l.label().to_string()),
            minterpolate: info.has_capability("filter:minterpolate"),
            libx264: info.has_capability("encoder:libx264"),
            subtitles_filter: info.has_capability("filter:subtitles"),
            loudnorm: info.has_capability("filter:loudnorm"),
            capabilities: info.capabilities.clone(),
        },
        _ => FfmpegCapabilities {
            present: false,
            version: None,
            version_line: None,
            build_licence: None,
            minterpolate: false,
            libx264: false,
            subtitles_filter: false,
            loudnorm: false,
            capabilities: vec![],
        },
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteRequest {
    /// probe | demux | remux | trim | concat | transcode |
    /// filter | thumbnail | retime | minterpolate | subtitles |
    /// audio_mix | loudnorm | decode | encode
    pub operation: String,
    pub input_format: String,
    pub output_format: String,
    /// Target codec for transcode/encode, when relevant.
    pub codec: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteDecision {
    pub execution: Execution,
    /// Native entry point to call, when native.
    pub native_path: Option<String>,
    pub reason: String,
    pub ffmpeg: FfmpegCapabilities,
}

/// Decide native vs labelled engine fallback. Native is chosen
/// wherever this crate implements the operation; the engine is
/// chosen only where native is absent, and is labelled unproven
/// when no ffmpeg was detected.
pub fn route(request: &RouteRequest, ffmpeg: Option<&EngineInfo>) -> RouteDecision {
    let caps = ffmpeg_capabilities(ffmpeg);
    let op = request.operation.to_ascii_lowercase();
    let input = request.input_format.to_ascii_lowercase();
    let output = request.output_format.to_ascii_lowercase();
    let codec = request.codec.clone().unwrap_or_default().to_ascii_lowercase();
    let native = |path: &str, reason: &str| RouteDecision {
        execution: Execution::NativeRust,
        native_path: Some(path.into()),
        reason: reason.into(),
        ffmpeg: caps.clone(),
    };
    let engine = |reason: &str| RouteDecision {
        execution: if caps.present {
            Execution::EngineDriven { engine: "ffmpeg".into() }
        } else {
            Execution::EngineAbsentUnproven { engine: "ffmpeg".into() }
        },
        native_path: None,
        reason: reason.into(),
        ffmpeg: caps.clone(),
    };
    let packet_containers = ["mp4", "mov", "m4a", "webm", "matroska", "mkv", "mp3", "wav"];
    match op.as_str() {
        "probe" if packet_containers.contains(&input.as_str())
            || ["png", "jpeg", "jpg", "gif", "avi", "srt", "webvtt", "vtt"].contains(&input.as_str()) =>
        {
            native("native_media::probe_media", "container/header parsing is native")
        }
        "demux" if packet_containers.contains(&input.as_str()) => {
            native("native_media::demux", "packet tables are parsed natively")
        }
        "remux" | "trim" | "concat"
            if ["mp4", "mov", "m4a"].contains(&input.as_str())
                && ["mp4", "mov", "m4a"].contains(&output.as_str()) =>
        {
            native(
                "native_mp4::{remux_mp4,trim_mp4,concat_mp4}",
                "packet-level ISO-BMFF rewrite; codec payloads copied, not decoded",
            )
        }
        "remux" | "trim" | "concat"
            if ["webm", "matroska", "mkv"].contains(&input.as_str())
                && ["webm", "matroska", "mkv"].contains(&output.as_str()) =>
        {
            native(
                "native_webm::{remux_webm,trim_webm,concat_webm}",
                "packet-level EBML rewrite; codec payloads copied, not decoded",
            )
        }
        "trim" | "concat" if input == "mp3" && output == "mp3" => {
            native("native_media::{mp3_trim,mp3_concat}", "frame-exact MP3 editing")
        }
        "trim" | "concat" | "audio_mix" if input == "wav" => {
            native("wav::{trim,concat,mix}", "PCM audio editing is native")
        }
        "transcode" | "encode"
            if ["png-sequence", "ppm-sequence", "rawvideo", "rgb24", "yuv420p", "avi", "wav", "pcm"]
                .contains(&output.as_str())
                || ["rawvideo", "rgb24", "yuv420p", "pcm", "png", "none"].contains(&codec.as_str()) =>
        {
            native(
                "native_frames::{encode_png_sequence,encode_raw_rgb24,encode_yuv420p,mux_avi} / wav::encode_wav_pcm16",
                "raw/PCM/PNG-sequence transcode needs no compressed codec",
            )
        }
        "filter" | "thumbnail" | "retime" => native(
            "native_frames::{parse_filter_graph,apply_video_chain,thumbnail_at,retime_clip}",
            "native filter subset over decoded frames; registry marks any engine-only node",
        ),
        "minterpolate" => native(
            "native_frames::interpolate_clip",
            "native blend + block-matching motion-compensated interpolation \
             (equivalent operation, not FFmpeg's algorithm or quality claim)",
        ),
        "subtitles" => native(
            "native_frames::burn_subtitles + subtitles::*",
            "native bitmap-font burn-in and SRT/WebVTT handling; styled ASS rendering routes to libass",
        ),
        "audio_mix" => native(
            "native_audio::{mix,duck_native,acrossfade} / wav::mix",
            "PCM mixing/ducking/crossfade are native",
        ),
        "loudnorm" => engine(
            "LUFS measurement/processing stays with ffmpeg loudnorm; \
             the linear-vs-dynamic decision is native (ffmpeg::loudnorm_linear_possible)",
        ),
        "decode" | "encode" | "transcode" => engine(&format!(
            "compressed codec work ({}) is not reimplemented natively; \
             ffmpeg subprocess, capability-probed (version {:?}, minterpolate {})",
            if codec.is_empty() { output.as_str() } else { codec.as_str() },
            caps.version,
            caps.minterpolate
        )),
        _ => engine("no native path for this operation/format pair; labelled ffmpeg fallback"),
    }
}

// ---------------------------------------------------------- licence map

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LicenceMapEntry {
    pub pattern: String,
    /// Where the pattern comes from (spec / observed behaviour).
    pub pattern_source: String,
    pub our_implementation: String,
    pub reference_licence: String,
    pub copied_code: bool,
}

/// Pattern-learned, licence-mapped clean-room record. Engineering
/// summary, not legal advice.
pub fn licence_map() -> Vec<LicenceMapEntry> {
    let e = |pattern: &str, source: &str, ours: &str, licence: &str| LicenceMapEntry {
        pattern: pattern.into(),
        pattern_source: source.into(),
        our_implementation: ours.into(),
        reference_licence: licence.into(),
        copied_code: false,
    };
    vec![
        e("ISO-BMFF boxes (ftyp/moov/trak/stbl sample tables)",
          "ISO/IEC 14496-12 public box layout; observed files",
          "native_mp4.rs parser + muxer written from the box layout",
          "format specification; no FFmpeg code used"),
        e("EBML / Matroska / WebM elements",
          "RFC 8794 (EBML) + Matroska/WebM element registry",
          "native_webm.rs vint/element codec + muxer",
          "open specification (IETF/Matroska); no FFmpeg code used"),
        e("RIFF/WAVE + AVI chunks",
          "Microsoft RIFF/WAV/AVI public chunk layout",
          "wav.rs, probe_avi, native_frames::mux_avi",
          "format specification; no FFmpeg code used"),
        e("MPEG-audio frame headers + ID3v2 tags",
          "ISO/IEC 11172-3 header layout; id3.org ID3v2 layout",
          "demux_mp3/mp3_trim/mp3_concat frame scanner",
          "format specification; no decoder implemented or copied"),
        e("PNG chunks/filters, DEFLATE",
          "W3C PNG spec; RFC 1950/1951",
          "image.rs PNG codec + inflate.rs",
          "open specifications; no libpng/zlib code used"),
        e("Filter names + graph syntax (scale=, overlay, amix, ...)",
          "FFmpeg CLI behaviour/documentation as an interface",
          "native_frames graph parser + own filter math; graph can be \
           rendered back to ffmpeg syntax for the fallback",
          "FFmpeg itself is LGPL/GPL per build (classified at detection); \
           we implement the operations ourselves and only invoke the \
           binary as a separate subprocess for codec work"),
        e("Motion interpolation (minterpolate-equivalent)",
          "generic block-matching motion estimation (textbook algorithm)",
          "native_frames::interpolate_pair (blend + motion-compensated)",
          "own algorithm; not FFmpeg's minterpolate code or tuning"),
        e("SRT / WebVTT cue formats",
          "W3C WebVTT; de-facto SRT layout",
          "subtitles.rs + native bitmap-font burn-in",
          "open/de-facto formats; font is an own 3x5 bitmap design"),
        e("Codec payloads during remux/trim/concat",
          "the user's own media file",
          "payload bytes copied verbatim into a rebuilt container",
          "user's data; no codec is decoded, encoded or copied from FFmpeg"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mp3_frame_bytes(bitrate_idx: u8) -> Vec<u8> {
        // MPEG-1 Layer III, 128 kbps (idx 9), 44100 Hz, stereo.
        let header = [0xFF, 0xFB, (bitrate_idx << 4), 0x00];
        let frame = mp3_frame_at(&header, 0).unwrap();
        let mut out = header.to_vec();
        out.resize(frame.size, 0);
        out
    }

    #[test]
    fn mp3_demux_trim_concat_and_id3() {
        let mut data = Vec::new();
        // ID3v2.3 with TIT2 "Hi".
        let mut tag = b"ID3\x03\x00\x00".to_vec();
        let frame_payload = [0u8, b'H', b'i'];
        let mut frames = Vec::new();
        frames.extend_from_slice(b"TIT2");
        frames.extend_from_slice(&(frame_payload.len() as u32).to_be_bytes());
        frames.extend_from_slice(&[0, 0]);
        frames.extend_from_slice(&frame_payload);
        let size = frames.len();
        tag.extend_from_slice(&[
            ((size >> 21) & 0x7F) as u8,
            ((size >> 14) & 0x7F) as u8,
            ((size >> 7) & 0x7F) as u8,
            (size & 0x7F) as u8,
        ]);
        tag.extend_from_slice(&frames);
        data.extend_from_slice(&tag);
        for _ in 0..10 {
            data.extend_from_slice(&mp3_frame_bytes(9));
        }
        let demuxed = demux_mp3(&data).unwrap();
        assert_eq!(demuxed.packets.len(), 10);
        assert_eq!(demuxed.probe.streams[0].sample_rate, Some(44100));
        assert!(demuxed.probe.metadata.iter().any(|(k, v)| k == "title" && v == "Hi"));
        let dur = demuxed.probe.duration_s.unwrap();
        assert!((dur - 10.0 * 1152.0 / 44100.0).abs() < 0.001);
        let trimmed = mp3_trim(&data, 0.05, 0.15).unwrap();
        assert!(demux_mp3(&trimmed).unwrap().packets.len() < 10);
        let joined = mp3_concat(&[&data, &data]).unwrap();
        assert_eq!(demux_mp3(&joined).unwrap().packets.len(), 20);
        assert!(demux_mp3(b"not mp3 at all, plain text here").is_err());
        assert_eq!(probe_media(&data).unwrap().format, "mp3");
    }

    #[test]
    fn routing_labels_native_vs_engine() {
        let none = route(
            &RouteRequest {
                operation: "transcode".into(),
                input_format: "mp4".into(),
                output_format: "mp4".into(),
                codec: Some("h264".into()),
            },
            None,
        );
        assert!(matches!(none.execution, Execution::EngineAbsentUnproven { .. }));
        let native = route(
            &RouteRequest {
                operation: "minterpolate".into(),
                input_format: "mp4".into(),
                output_format: "png-sequence".into(),
                codec: None,
            },
            None,
        );
        assert!(native.execution.is_native());
        assert!(!native.ffmpeg.minterpolate);
        let remux = route(
            &RouteRequest {
                operation: "trim".into(),
                input_format: "webm".into(),
                output_format: "webm".into(),
                codec: None,
            },
            None,
        );
        assert!(remux.execution.is_native());
        assert!(licence_map().iter().all(|e| !e.copied_code));
    }
}
