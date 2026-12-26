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
    // `limit` is the end of the parent box (or of the file at top
    // level); a child may never claim bytes past it.
    let limit = limit.min(data.len());
    match offset.checked_add(8) {
        Some(header_end) if header_end <= limit => {}
        _ => return Ok(None),
    }
    let size32 = u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
    let kind: [u8; 4] = data[offset + 4..offset + 8].try_into().unwrap();
    let (header, size) = if size32 == 1 {
        if offset + 16 > limit {
            return Err(err("truncated 64-bit box size"));
        }
        let size64 = u64::from_be_bytes(data[offset + 8..offset + 16].try_into().unwrap());
        let size = usize::try_from(size64).map_err(|_| {
            err(format!(
                "box {} claims an unrepresentable size of {size64} bytes",
                String::from_utf8_lossy(&kind)
            ))
        })?;
        (16usize, size)
    } else if size32 == 0 {
        (8usize, limit - offset) // box extends to end of parent
    } else {
        (8usize, size32)
    };
    if size < header {
        return Err(err(format!(
            "box {} claims {size} bytes, smaller than its {header}-byte header (corrupt?)",
            String::from_utf8_lossy(&kind)
        )));
    }
    let end = offset.checked_add(size).ok_or_else(|| {
        err(format!(
            "box {} claims {size} bytes, overflowing the file offset (corrupt?)",
            String::from_utf8_lossy(&kind)
        ))
    })?;
    if end > limit {
        return Err(err(format!(
            "box {} claims {} bytes past end of its parent/file (truncated?)",
            String::from_utf8_lossy(&kind),
            end - limit
        )));
    }
    Ok(Some(BoxHeader { kind, start: offset + header, end }))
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
    if end > start && end - start < 8 {
        return Err(err("truncated box header"));
    }
    while offset + 8 <= end {
        let Some(b) = read_box(data, offset, end)? else { break };
        let payload = &data[b.start..b.end.min(data.len())];
        match &b.kind {
            b"ftyp" | b"styp" => {
                if payload.len() < 8 || (payload.len() - 8) % 4 != 0 {
                    return Err(err("malformed ftyp/styp brand list"));
                }
                if probe.major_brand.is_none() {
                    probe.major_brand = Some(fourcc(&payload[0..4]));
                    probe.compatible_brands = payload[8..]
                        .chunks_exact(4)
                        .map(fourcc)
                        .collect();
                }
            }
            b"mvhd" if payload.len() >= 20 => {
                // Version decides the field offsets; a truncated
                // v1 or an unknown version must not be misread
                // with v0 offsets.
                let version = payload[0];
                let fields = if version == 1 && payload.len() >= 32 {
                    Some((
                        u32::from_be_bytes(payload[20..24].try_into().unwrap()),
                        u64::from_be_bytes(payload[24..32].try_into().unwrap()),
                    ))
                } else if version == 0 {
                    Some((
                        u32::from_be_bytes(payload[12..16].try_into().unwrap()),
                        u32::from_be_bytes(payload[16..20].try_into().unwrap()) as u64,
                    ))
                } else {
                    None
                };
                if let Some((timescale, duration)) = fields {
                    if timescale > 0 && probe.duration_s.is_none() {
                        probe.duration_s = Some(duration as f64 / timescale as f64);
                    }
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
            b"tkhd"
                if payload.len() >= 92
                    && (payload[0] == 0 || (payload[0] == 1 && payload.len() >= 104)) =>
            {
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
            b"hdlr" if payload.len() >= 24 => {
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
                // version/flags(4) + entry_count(4) + entry size(4) + format(4);
                // a zero entry count or an entry claiming bytes past
                // the box must not invent a codec.
                let entry_count =
                    u32::from_be_bytes(payload[4..8].try_into().unwrap());
                let entry_size =
                    u32::from_be_bytes(payload[8..12].try_into().unwrap()) as usize;
                if entry_count >= 1 && entry_size >= 16 && 8 + entry_size <= payload.len() {
                    if let Some(t) = track.as_mut() {
                        t.codec = Some(fourcc(&payload[12..16]));
                    }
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
    if offset < end {
        return Err(err("trailing bytes shorter than a box header (corrupt?)"));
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
            // No mdat: streamability is unproven, not true.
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
    if data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        // First chunk must be a 13-byte IHDR; anything else means
        // bytes 16..24 are not width/height at all.
        if data.len() < 24
            || data[8..12] != 13u32.to_be_bytes()
            || &data[12..16] != b"IHDR"
        {
            return Err(err("PNG without a leading IHDR chunk"));
        }
        let w = u32::from_be_bytes(data[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(data[20..24].try_into().unwrap());
        if w == 0 || h == 0 {
            return Err(err("PNG with zero dimensions"));
        }
        return Ok(("png".into(), w, h));
    }
    if data.starts_with(b"GIF8") {
        if data.len() < 10 || (&data[0..6] != b"GIF87a" && &data[0..6] != b"GIF89a") {
            return Err(err("not a GIF87a/GIF89a header"));
        }
        let w = u16::from_le_bytes(data[6..8].try_into().unwrap()) as u32;
        let h = u16::from_le_bytes(data[8..10].try_into().unwrap()) as u32;
        if w == 0 || h == 0 {
            return Err(err("GIF with zero dimensions"));
        }
        return Ok(("gif".into(), w, h));
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        // Walk JPEG markers to a Start-Of-Frame segment.
        let mut i = 2usize;
        while i + 2 <= data.len() {
            if data[i] != 0xFF {
                return Err(err("corrupt JPEG marker stream"));
            }
            // Fill bytes: repeated FF before the marker code.
            let mut j = i + 1;
            while j < data.len() && data[j] == 0xFF {
                j += 1;
            }
            if j >= data.len() {
                break;
            }
            let marker = data[j];
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            // Standalone markers carry no length field: TEM and
            // RST0..RST7 (and a repeated SOI).
            if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
                i = j + 1;
                continue;
            }
            if marker == 0x00 {
                return Err(err("corrupt JPEG marker stream"));
            }
            if j + 3 > data.len() {
                return Err(err("truncated JPEG segment"));
            }
            let len = u16::from_be_bytes(data[j + 1..j + 3].try_into().unwrap()) as usize;
            if len < 2 || j + 1 + len > data.len() {
                return Err(err("truncated JPEG segment"));
            }
            if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
                if len < 7 {
                    return Err(err("short JPEG SOF segment"));
                }
                let h = u16::from_be_bytes(data[j + 4..j + 6].try_into().unwrap()) as u32;
                let w = u16::from_be_bytes(data[j + 6..j + 8].try_into().unwrap()) as u32;
                if w == 0 || h == 0 {
                    return Err(err("JPEG SOF with zero dimensions"));
                }
                return Ok(("jpeg".into(), w, h));
            }
            i = j + 1 + len;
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
        let mut stsd = vec![0u8; 4];
        stsd.extend_from_slice(&1u32.to_be_bytes()); // entry_count
        stsd.extend_from_slice(&16u32.to_be_bytes()); // entry size
        stsd.extend_from_slice(b"avc1");
        stsd.extend_from_slice(&[0u8; 8]); // rest of the 16-byte entry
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
    fn mp4_probe_rejects_malformed_box_sizes_without_panicking() {
        let ftyp = bx(b"ftyp", b"isom\x00\x00\x02\x00isomiso2");
        // Box size smaller than its own 8-byte header.
        let mut tiny = ftyp.clone();
        tiny.extend_from_slice(&4u32.to_be_bytes());
        tiny.extend_from_slice(b"free");
        tiny.extend_from_slice(&[0u8; 16]);
        assert!(probe_mp4(&tiny).is_err(), "size < header must be an error");
        // 64-bit largesize smaller than the 16-byte header.
        let mut tiny64 = ftyp.clone();
        tiny64.extend_from_slice(&1u32.to_be_bytes());
        tiny64.extend_from_slice(b"free");
        tiny64.extend_from_slice(&8u64.to_be_bytes());
        tiny64.extend_from_slice(&[0u8; 16]);
        assert!(probe_mp4(&tiny64).is_err(), "largesize < header must be an error");
        // 64-bit largesize so large the end offset would overflow.
        let mut huge = ftyp.clone();
        huge.extend_from_slice(&1u32.to_be_bytes());
        huge.extend_from_slice(b"free");
        huge.extend_from_slice(&u64::MAX.to_be_bytes());
        huge.extend_from_slice(&[0u8; 16]);
        assert!(probe_mp4(&huge).is_err(), "overflowing largesize must be an error");
        // Child box claiming bytes past its parent (but inside the file).
        let mut child = 100u32.to_be_bytes().to_vec();
        child.extend_from_slice(b"mvhd");
        child.extend_from_slice(&[0u8; 20]);
        let mut nested = ftyp;
        nested.extend_from_slice(&bx(b"moov", &child));
        nested.extend_from_slice(&[0u8; 100]);
        assert!(probe_mp4(&nested).is_err(), "child past parent must be an error");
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
