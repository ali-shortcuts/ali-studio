//! Native container/header probing (wave 15): a bounded subset of
//! what ffprobe reports, parsed in Rust from the file bytes.
//!
//! Covered: ISO-BMFF (MP4/MOV/M4A: brands, movie duration, track
//! kind, coded size from tkhd, codec fourcc from stsd, faststart
//! layout), PNG/JPEG/GIF header dimensions. Not covered, and still
//! engine-driven via ffprobe: codec parameters beyond the fourcc,
//! bitrates, frame counts, stream language/metadata details,
//! Matroska/WebM/AVI containers, and anything needing decode.

use crate::{EResult, EngineError};
use serde::{Deserialize, Serialize};

fn err(m: impl Into<String>) -> EngineError {
    EngineError::input(format!("container probe: {}", m.into()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackInfo {
    /// "video" / "audio" / "subtitle" / raw handler fourcc.
    pub kind: String,
    /// Codec fourcc from stsd, e.g. "avc1", "mp4a", "hvc1".
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainerProbe {
    pub format: String,
    pub major_brand: Option<String>,
    pub compatible_brands: Vec<String>,
    pub duration_s: Option<f64>,
    pub tracks: Vec<TrackInfo>,
    /// MP4 only: moov box sits before mdat (streamable layout).
    pub faststart: Option<bool>,
    /// What this probe does not establish (honesty note).
    pub limits: String,
}

struct BoxHeader {
    kind: [u8; 4],
    start: usize, // payload start
    end: usize,   // payload end
}

fn read_box(data: &[u8], offset: usize, limit: usize) -> EResult<Option<BoxHeader>> {
    if offset + 8 > limit || offset + 8 > data.len() {
        return Ok(None);
    }
    let size32 = u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
    let kind: [u8; 4] = data[offset + 4..offset + 8].try_into().unwrap();
    let (header, size) = if size32 == 1 {
        if offset + 16 > data.len() {
            return Err(err("truncated 64-bit box size"));
        }
        let size64 = u64::from_be_bytes(data[offset + 8..offset + 16].try_into().unwrap());
        (16usize, size64 as usize)
    } else if size32 == 0 {
        (8usize, limit - offset) // box extends to end of parent
    } else {
        (8usize, size32)
    };
    if size < header || offset + size > limit.max(data.len()).min(data.len()) && offset + size > data.len() {
        // A box claiming more than the file holds is corrupt/truncated.
        if offset + size > data.len() {
            return Err(err(format!(
                "box {} claims {} bytes past end of file (truncated?)",
                String::from_utf8_lossy(&kind),
                offset + size - data.len()
            )));
        }
    }
    Ok(Some(BoxHeader { kind, start: offset + header, end: offset + size }))
}

fn fourcc(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end().to_string()
}

fn walk(
    data: &[u8],
    start: usize,
    end: usize,
    depth: usize,
    probe: &mut ContainerProbe,
    track: &mut Option<TrackInfo>,
) -> EResult<()> {
    if depth > 8 {
        return Err(err("box nesting too deep"));
    }
    let mut offset = start;
    while offset + 8 <= end {
        let Some(b) = read_box(data, offset, end)? else { break };
        let payload = &data[b.start..b.end.min(data.len())];
        match &b.kind {
            b"ftyp" | b"styp" => {
                if payload.len() >= 8 {
                    probe.major_brand = Some(fourcc(&payload[0..4]));
                    probe.compatible_brands = payload[8..]
                        .chunks_exact(4)
                        .map(fourcc)
                        .collect();
                }
            }
            b"mvhd" if payload.len() >= 20 => {
                let version = payload[0];
                let (timescale, duration) = if version == 1 && payload.len() >= 32 {
                    (
                        u32::from_be_bytes(payload[20..24].try_into().unwrap()),
                        u64::from_be_bytes(payload[24..32].try_into().unwrap()),
                    )
                } else {
                    (
                        u32::from_be_bytes(payload[12..16].try_into().unwrap()),
                        u32::from_be_bytes(payload[16..20].try_into().unwrap()) as u64,
                    )
                };
                if timescale > 0 {
                    probe.duration_s = Some(duration as f64 / timescale as f64);
                }
            }
            b"trak" => {
                let mut inner = Some(TrackInfo {
                    kind: "unknown".into(),
                    codec: None,
                    width: None,
                    height: None,
                });
                walk(data, b.start, b.end, depth + 1, probe, &mut inner)?;
                if let Some(t) = inner {
                    probe.tracks.push(t);
                }
            }
            b"tkhd" if payload.len() >= 8 => {
                // Width/height are the last 8 bytes, 16.16 fixed point.
                let w = u32::from_be_bytes(payload[payload.len() - 8..payload.len() - 4].try_into().unwrap());
                let h = u32::from_be_bytes(payload[payload.len() - 4..].try_into().unwrap());
                if let Some(t) = track.as_mut() {
                    if w > 0 {
                        t.width = Some(w >> 16);
                    }
                    if h > 0 {
                        t.height = Some(h >> 16);
                    }
                }
            }
            b"hdlr" if payload.len() >= 12 => {
                let handler = fourcc(&payload[8..12]);
                if let Some(t) = track.as_mut() {
                    t.kind = match handler.as_str() {
                        "vide" => "video".into(),
                        "soun" => "audio".into(),
                        "text" | "sbtl" | "subt" => "subtitle".into(),
                        other => other.to_string(),
                    };
                }
            }
            b"stsd" if payload.len() >= 16 => {
                // version/flags(4) + entry_count(4) + entry size(4) + format(4)
                if let Some(t) = track.as_mut() {
                    t.codec = Some(fourcc(&payload[12..16]));
                }
            }
            b"moov" | b"mdia" | b"minf" | b"stbl" | b"edts" | b"dinf" => {
                walk(data, b.start, b.end, depth + 1, probe, track)?;
            }
            _ => {}
        }
        if b.end <= offset {
            break;
        }
        offset = b.end;
    }
    Ok(())
}

/// Probe MP4/MOV/M4A bytes natively (subset; see module limits).
pub fn probe_mp4(data: &[u8]) -> EResult<ContainerProbe> {
    if data.len() < 16 {
        return Err(err("file too short for ISO-BMFF"));
    }
    let first_kind = &data[4..8];
    if first_kind != b"ftyp" && first_kind != b"styp" && first_kind != b"moov"
        && first_kind != b"free" && first_kind != b"skip" && first_kind != b"mdat"
    {
        return Err(err(format!(
            "not ISO-BMFF (first box is {}); use ffprobe for this container",
            fourcc(first_kind)
        )));
    }
    // Faststart: first moov position vs first mdat position.
    let mut moov_at = None;
    let mut mdat_at = None;
    let mut offset = 0usize;
    while offset + 8 <= data.len() {
        let Some(b) = read_box(data, offset, data.len())? else { break };
        match &b.kind {
            b"moov" if moov_at.is_none() => moov_at = Some(offset),
            b"mdat" if mdat_at.is_none() => mdat_at = Some(offset),
            _ => {}
        }
        if b.end <= offset {
            break;
        }
        offset = b.end;
    }
    let mut probe = ContainerProbe {
        format: "iso-bmff (mp4/mov family)".into(),
        major_brand: None,
        compatible_brands: vec![],
        duration_s: None,
        tracks: vec![],
        faststart: match (moov_at, mdat_at) {
            (Some(moov), Some(mdat)) => Some(moov < mdat),
            (Some(_), None) => Some(true),
            _ => None,
        },
        limits: "native subset: brands/duration/track kind/size/codec fourcc only; \
                 bitrate, frame rate, codec parameters and metadata stay ffprobe work"
            .into(),
    };
    let mut no_track = None;
    walk(data, 0, data.len(), 0, &mut probe, &mut no_track)?;
    Ok(probe)
}

/// Header dimensions for PNG/JPEG/GIF without decoding pixels.
/// Returns (format, width, height).
pub fn probe_image_header(data: &[u8]) -> EResult<(String, u32, u32)> {
    if data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) && data.len() >= 24 {
        let w = u32::from_be_bytes(data[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(data[20..24].try_into().unwrap());
        return Ok(("png".into(), w, h));
    }
    if data.starts_with(b"GIF8") && data.len() >= 10 {
        let w = u16::from_le_bytes(data[6..8].try_into().unwrap()) as u32;
        let h = u16::from_le_bytes(data[8..10].try_into().unwrap()) as u32;
        return Ok(("gif".into(), w, h));
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        // Walk JPEG markers to a Start-Of-Frame segment.
        let mut i = 2usize;
        while i + 4 <= data.len() {
            if data[i] != 0xFF {
                return Err(err("corrupt JPEG marker stream"));
            }
            let marker = data[i + 1];
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            let len = u16::from_be_bytes(data[i + 2..i + 4].try_into().unwrap()) as usize;
            if len < 2 || i + 2 + len > data.len() {
                return Err(err("truncated JPEG segment"));
            }
            if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
                if len < 7 {
                    return Err(err("short JPEG SOF segment"));
                }
                let h = u16::from_be_bytes(data[i + 5..i + 7].try_into().unwrap()) as u32;
                let w = u16::from_be_bytes(data[i + 7..i + 9].try_into().unwrap()) as u32;
                return Ok(("jpeg".into(), w, h));
            }
            i += 2 + len;
        }
        return Err(err("no JPEG SOF marker found"));
    }
    Err(err("unrecognised image header; use ffprobe/ffmpeg for this format"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn mp4_probe_reads_boxes() {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale
        mvhd[16..20].copy_from_slice(&4500u32.to_be_bytes()); // duration
        let mut tkhd = vec![0u8; 92];
        tkhd[84..88].copy_from_slice(&(640u32 << 16).to_be_bytes());
        tkhd[88..92].copy_from_slice(&(360u32 << 16).to_be_bytes());
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(b"vide");
        let mut stsd = vec![0u8; 8];
        stsd.extend_from_slice(&16u32.to_be_bytes());
        stsd.extend_from_slice(b"avc1");
        let trak = bx(b"trak", &[
            bx(b"tkhd", &tkhd),
            bx(b"mdia", &[bx(b"hdlr", &hdlr), bx(b"minf", &bx(b"stbl", &bx(b"stsd", &stsd)))].concat()),
        ].concat());
        let moov = bx(b"moov", &[bx(b"mvhd", &mvhd), trak].concat());
        let ftyp = bx(b"ftyp", b"isom\x00\x00\x02\x00isomiso2");
        let mdat = bx(b"mdat", &[0u8; 16]);
        let file = [ftyp, moov, mdat].concat();
        let probe = probe_mp4(&file).unwrap();
        assert_eq!(probe.major_brand.as_deref(), Some("isom"));
        assert_eq!(probe.duration_s, Some(4.5));
        assert_eq!(probe.faststart, Some(true));
        assert_eq!(probe.tracks.len(), 1);
        assert_eq!(probe.tracks[0].kind, "video");
        assert_eq!(probe.tracks[0].codec.as_deref(), Some("avc1"));
        assert_eq!((probe.tracks[0].width, probe.tracks[0].height), (Some(640), Some(360)));
        assert!(probe_mp4(b"not a container at all.....").is_err());
    }

    #[test]
    fn image_headers() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&240u16.to_le_bytes());
        assert_eq!(probe_image_header(&gif).unwrap(), ("gif".into(), 320, 240));
        // Minimal JPEG: SOI, APP0, SOF0 640x480.
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpg.extend_from_slice(&[0u8; 14]);
        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 8, 0x01, 0xE0, 0x02, 0x80]);
        jpg.extend_from_slice(&[0u8; 10]);
        assert_eq!(probe_image_header(&jpg).unwrap(), ("jpeg".into(), 640, 480));
    }
}
