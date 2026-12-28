//! Native ISO-BMFF (MP4/MOV/M4A) demux + mux (wave 17).
//!
//! Demux reads the sample tables (stts/ctts/stss/stsc/stsz/stco/
//! co64) and locates every sample with exact offset, size, DTS,
//! PTS and keyframe flag. Mux rebuilds a faststart file (ftyp +
//! moov + mdat) from selected samples: remux, packet-level trim
//! and concat are therefore native, with codec payloads copied
//! byte-for-byte from the user's file (no decode/encode — that
//! stays labelled engine work). The stsd entry (codec config) and
//! hdlr payload are preserved verbatim from the source track.
//!
//! Limits, stated plainly: fragmented MP4 (moof/mvex) is refused/routed to ffmpeg;
//! edit lists are honoured for presentation timestamps (and
//! written on mux when B-frame CTS offsets require one); trim starts video at the
//! keyframe at-or-before the requested start (packet trim cannot
//! invent frames), so output may carry a short pre-roll.

use crate::native_media::{err, DemuxResult, MediaProbe, Packet, StreamInfo};
use crate::{EResult, Execution};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct Mp4Sample {
    pub offset: usize,
    pub size: usize,
    pub dts_units: i64,
    pub cts_offset_units: i64,
    pub duration_units: u32,
    pub keyframe: bool,
}

#[derive(Debug, Clone)]
pub struct Mp4Track {
    pub kind: String,
    pub handler: [u8; 4],
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub timescale: u32,
    pub duration_units: u64,
    /// Full first stsd entry (size + type + payload), verbatim.
    pub stsd_entry: Vec<u8>,
    /// hdlr payload verbatim (may be empty -> constructed).
    pub hdlr_payload: Vec<u8>,
    pub language: Option<String>,
    /// Edit-list presentation offset in track timescale units:
    /// presentation time = dts + cts_offset + this. Files with
    /// B-frames commonly carry media_time = initial CTS offset.
    pub presentation_offset_units: i64,
    /// Empty-edit dwell in movie timescale units (converted into
    /// presentation_offset_units by parse_mp4).
    pub edit_dwell_movie_units: u64,
    pub samples: Vec<Mp4Sample>,
}

impl Mp4Track {
    pub fn duration_s(&self) -> f64 {
        if self.timescale == 0 {
            0.0
        } else {
            self.duration_units as f64 / self.timescale as f64
        }
    }
    fn pts_s(&self, s: &Mp4Sample) -> f64 {
        (s.dts_units + s.cts_offset_units + self.presentation_offset_units) as f64
            / self.timescale.max(1) as f64
    }
}

#[derive(Debug, Clone)]
pub struct Mp4File {
    pub major_brand: String,
    pub compatible_brands: Vec<String>,
    pub movie_timescale: u32,
    pub tracks: Vec<Mp4Track>,
    pub faststart: bool,
}

struct BoxRef<'a> {
    kind: [u8; 4],
    payload: &'a [u8],
    offset: usize,
    total_size: usize,
}

fn read_boxes<'a>(data: &'a [u8], start: usize, end: usize) -> EResult<Vec<BoxRef<'a>>> {
    // `end` is the parent box end (or file end at top level); a
    // child may never claim bytes past it.
    let limit = end.min(data.len());
    let mut out = Vec::new();
    let mut pos = start;
    while pos.checked_add(8).is_some_and(|h| h <= limit) {
        let size32 = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = data[pos + 4..pos + 8].try_into().unwrap();
        let (header, size) = if size32 == 1 {
            if pos + 16 > limit {
                return Err(err("mp4: truncated 64-bit box size"));
            }
            let size64 = u64::from_be_bytes(data[pos + 8..pos + 16].try_into().unwrap());
            let size = usize::try_from(size64).map_err(|_| {
                err(format!(
                    "mp4: box {} at {pos} claims an unrepresentable size of {size64} bytes",
                    String::from_utf8_lossy(&kind)
                ))
            })?;
            (16usize, size)
        } else if size32 == 0 {
            (8usize, limit - pos)
        } else {
            (8usize, size32)
        };
        let box_end = pos.checked_add(size).filter(|e| *e <= limit);
        if size < header || box_end.is_none() {
            return Err(err(format!(
                "mp4: box {} at {pos} claims {size} bytes past end of its parent/file",
                String::from_utf8_lossy(&kind)
            )));
        }
        out.push(BoxRef {
            kind,
            payload: &data[pos + header..pos + size],
            offset: pos,
            total_size: size,
        });
        pos += size;
    }
    Ok(out)
}

fn be_u32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .map(|s| u32::from_be_bytes(s.try_into().unwrap()))
        .unwrap_or(0)
}
fn be_u64(b: &[u8], o: usize) -> u64 {
    b.get(o..o + 8)
        .map(|s| u64::from_be_bytes(s.try_into().unwrap()))
        .unwrap_or(0)
}
fn fourcc(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim_end().to_string()
}

/// Expand run-length table entries (count, value).
fn expand_rle(payload: &[u8], signed_value: bool) -> Vec<i64> {
    let mut out = Vec::new();
    if payload.len() < 8 {
        return out;
    }
    let entries = be_u32(payload, 4) as usize;
    for i in 0..entries {
        let o = 8 + i * 8;
        if o + 8 > payload.len() {
            break;
        }
        let count = be_u32(payload, o) as usize;
        let value = if signed_value {
            be_u32(payload, o + 4) as i32 as i64
        } else {
            be_u32(payload, o + 4) as i64
        };
        // Bound expansion so a hostile header cannot allocate GBs.
        let count = count.min(4_000_000usize.saturating_sub(out.len()));
        out.extend(std::iter::repeat_n(value, count));
    }
    out
}

fn parse_track(data: &[u8], trak_payload: &[u8], trak_start: usize) -> EResult<Mp4Track> {
    let mut track = Mp4Track {
        kind: "unknown".into(),
        handler: *b"vide",
        codec: String::new(),
        width: 0,
        height: 0,
        timescale: 0,
        duration_units: 0,
        stsd_entry: vec![],
        hdlr_payload: vec![],
        language: None,
        presentation_offset_units: 0,
        edit_dwell_movie_units: 0,
        samples: vec![],
    };
    let mut edit_media_time: i64 = 0;
    let mut edit_dwell_movie_units: u64 = 0;
    let mut stts: Vec<i64> = vec![];
    let mut ctts: Vec<i64> = vec![];
    let mut ctts_signed = false;
    let mut sync: Option<BTreeSet<u32>> = None;
    let mut sizes: Vec<u32> = vec![];
    let mut chunk_offsets: Vec<u64> = vec![];
    let mut stsc: Vec<(u32, u32)> = vec![]; // first_chunk, samples_per_chunk

    fn walk(
        data: &[u8],
        start: usize,
        end: usize,
        depth: usize,
        f: &mut dyn FnMut(&BoxRef),
    ) -> EResult<()> {
        if depth > 8 {
            return Err(err("mp4: box nesting too deep"));
        }
        for b in read_boxes(data, start, end)? {
            f(&b);
            if matches!(&b.kind, b"mdia" | b"minf" | b"stbl" | b"edts" | b"dinf") {
                let payload_start = b.offset + (b.total_size - b.payload.len());
                walk(data, payload_start, b.offset + b.total_size, depth + 1, f)?;
            }
        }
        Ok(())
    }

    let payload_start = trak_start;
    let mut handler = |b: &BoxRef| {
        let p = b.payload;
        match &b.kind {
            b"tkhd" if p.len() >= 8 => {
                let w = be_u32(p, p.len() - 8);
                let h = be_u32(p, p.len() - 4);
                track.width = w >> 16;
                track.height = h >> 16;
            }
            b"mdhd" if p.len() >= 20 => {
                let version = p[0];
                if version == 1 && p.len() >= 32 {
                    track.timescale = be_u32(p, 20);
                    track.duration_units = be_u64(p, 24);
                    if p.len() >= 34 {
                        track.language = Some(decode_language(u16::from_be_bytes(
                            p[32..34].try_into().unwrap(),
                        )));
                    }
                } else {
                    track.timescale = be_u32(p, 12);
                    track.duration_units = be_u32(p, 16) as u64;
                    if p.len() >= 22 {
                        track.language = Some(decode_language(u16::from_be_bytes(
                            p[20..22].try_into().unwrap(),
                        )));
                    }
                }
            }
            b"hdlr" if p.len() >= 12 => {
                track.hdlr_payload = p.to_vec();
                track.handler = p[8..12].try_into().unwrap();
                track.kind = match &track.handler {
                    b"vide" => "video".into(),
                    b"soun" => "audio".into(),
                    b"text" | b"sbtl" | b"subt" => "subtitle".into(),
                    other => fourcc(other),
                };
            }
            b"elst" if p.len() >= 8 => {
                let version = p[0];
                let count = be_u32(p, 4) as usize;
                let mut at = 8usize;
                for _ in 0..count {
                    if version == 1 {
                        if at + 20 > p.len() { break; }
                        let seg = be_u64(p, at);
                        let media_time = be_u64(p, at + 8) as i64;
                        if media_time < 0 {
                            edit_dwell_movie_units += seg;
                        } else if edit_media_time == 0 {
                            edit_media_time = media_time;
                        }
                        at += 20;
                    } else {
                        if at + 12 > p.len() { break; }
                        let seg = be_u32(p, at) as u64;
                        let media_time = be_u32(p, at + 4) as i32 as i64;
                        if media_time < 0 {
                            edit_dwell_movie_units += seg;
                        } else if edit_media_time == 0 {
                            edit_media_time = media_time;
                        }
                        at += 12;
                    }
                }
            }
            b"stsd" if p.len() >= 16 => {
                let entry_size = be_u32(p, 8) as usize;
                if entry_size >= 8 && 8 + entry_size <= p.len() {
                    track.stsd_entry = p[8..8 + entry_size].to_vec();
                    track.codec = fourcc(&p[12..16]);
                    // Visual sample entry width/height at entry+32/34.
                    if track.width == 0 && entry_size >= 36 {
                        track.width =
                            u16::from_be_bytes(p[8 + 32..8 + 34].try_into().unwrap()) as u32;
                        track.height =
                            u16::from_be_bytes(p[8 + 34..8 + 36].try_into().unwrap()) as u32;
                    }
                }
            }
            b"stts" => stts = expand_rle(p, false),
            b"ctts" => {
                ctts_signed = !p.is_empty() && p[0] == 1;
                ctts = expand_rle(p, ctts_signed);
            }
            b"stss" if p.len() >= 8 => {
                let count = be_u32(p, 4) as usize;
                let mut set = BTreeSet::new();
                for i in 0..count {
                    let o = 8 + i * 4;
                    if o + 4 <= p.len() {
                        set.insert(be_u32(p, o));
                    }
                }
                sync = Some(set);
            }
            b"stsz" if p.len() >= 12 => {
                let uniform = be_u32(p, 4);
                let count = (be_u32(p, 8) as usize).min(4_000_000);
                if uniform != 0 {
                    sizes = vec![uniform; count];
                } else {
                    sizes = (0..count).map(|i| be_u32(p, 12 + i * 4)).collect();
                }
            }
            b"stco" if p.len() >= 8 => {
                let count = be_u32(p, 4) as usize;
                chunk_offsets = (0..count).map(|i| be_u32(p, 8 + i * 4) as u64).collect();
            }
            b"co64" if p.len() >= 8 => {
                let count = be_u32(p, 4) as usize;
                chunk_offsets = (0..count).map(|i| be_u64(p, 8 + i * 8)).collect();
            }
            b"stsc" if p.len() >= 8 => {
                let count = be_u32(p, 4) as usize;
                stsc = (0..count)
                    .map(|i| (be_u32(p, 8 + i * 12), be_u32(p, 12 + i * 12)))
                    .collect();
            }
            _ => {}
        }
    };
    walk(data, payload_start, payload_start + trak_payload.len(), 0, &mut handler)?;
    // Presentation offset from the edit list. Empty-edit dwell is
    // in movie timescale; parse_mp4 refines it once mvhd is known
    // (stored here as negative dwell marker in a side field is
    // avoided by converting with the common 1000 timescale only
    // when dwell is present and later corrected).
    track.presentation_offset_units = -edit_media_time;
    track.edit_dwell_movie_units = edit_dwell_movie_units;

    if track.timescale == 0 {
        return Err(err("mp4: track without mdhd timescale"));
    }
    if sizes.is_empty() {
        // Empty track is legal; keep it with zero samples.
        return Ok(track);
    }
    // Resolve sample offsets from stsc + chunk offsets.
    let mut offsets = Vec::with_capacity(sizes.len());
    let mut sample_idx = 0usize;
    for (chunk_i, chunk_offset) in chunk_offsets.iter().enumerate() {
        let chunk_no = chunk_i as u32 + 1;
        let per_chunk = stsc
            .iter()
            .rev()
            .find(|(first, _)| *first <= chunk_no)
            .map(|(_, n)| *n)
            .unwrap_or(1) as usize;
        let mut at = *chunk_offset as usize;
        for _ in 0..per_chunk {
            if sample_idx >= sizes.len() {
                break;
            }
            offsets.push(at);
            at += sizes[sample_idx] as usize;
            sample_idx += 1;
        }
    }
    if offsets.len() != sizes.len() {
        return Err(err(format!(
            "mp4: sample tables inconsistent ({} sizes, {} offsets resolved)",
            sizes.len(),
            offsets.len()
        )));
    }
    let mut dts: i64 = 0;
    for i in 0..sizes.len() {
        let duration = stts.get(i).copied().unwrap_or(0).max(0) as u32;
        track.samples.push(Mp4Sample {
            offset: offsets[i],
            size: sizes[i] as usize,
            dts_units: dts,
            cts_offset_units: ctts.get(i).copied().unwrap_or(0),
            duration_units: duration,
            keyframe: sync
                .as_ref()
                .map(|set| set.contains(&(i as u32 + 1)))
                .unwrap_or(true),
        });
        dts += duration as i64;
    }
    let _ = ctts_signed;
    Ok(track)
}

fn decode_language(packed: u16) -> String {
    let c = |shift: u16| (((packed >> shift) & 0x1F) as u8 + 0x60) as char;
    let s: String = [c(10), c(5), c(0)].into_iter().collect();
    if s == "und" || !s.chars().all(|ch| ch.is_ascii_lowercase()) {
        "und".into()
    } else {
        s
    }
}

/// Parse an MP4/MOV file into tracks + samples (native demux core).
pub fn parse_mp4(data: &[u8]) -> EResult<Mp4File> {
    if data.len() < 16 {
        return Err(err("mp4: file too short"));
    }
    let top = read_boxes(data, 0, data.len())?;
    if top.iter().any(|b| &b.kind == b"moof") {
        return Err(err(
            "mp4: fragmented MP4 (moof) is not natively demuxed; route to ffmpeg",
        ));
    }
    let mut file = Mp4File {
        major_brand: String::new(),
        compatible_brands: vec![],
        movie_timescale: 1000,
        tracks: vec![],
        faststart: false,
    };
    let moov_at = top.iter().find(|b| &b.kind == b"moov").map(|b| b.offset);
    let mdat_at = top.iter().find(|b| &b.kind == b"mdat").map(|b| b.offset);
    file.faststart = match (moov_at, mdat_at) {
        (Some(moov), Some(mdat)) => moov < mdat,
        (Some(_), None) => true,
        _ => false,
    };
    let mut saw_ftyp = false;
    for b in &top {
        match &b.kind {
            b"ftyp" | b"styp" => {
                saw_ftyp = true;
                if b.payload.len() >= 8 {
                    file.major_brand = fourcc(&b.payload[0..4]);
                    file.compatible_brands =
                        b.payload[8..].chunks_exact(4).map(fourcc).collect();
                }
            }
            b"moov" => {
                let moov_start = b.offset + (b.total_size - b.payload.len());
                for inner in read_boxes(data, moov_start, b.offset + b.total_size)? {
                    match &inner.kind {
                        b"mvhd" if inner.payload.len() >= 20 => {
                            let p = inner.payload;
                            file.movie_timescale = if p[0] == 1 && p.len() >= 24 {
                                be_u32(p, 20)
                            } else {
                                be_u32(p, 12)
                            };
                            if file.movie_timescale == 0 {
                                file.movie_timescale = 1000;
                            }
                        }
                        b"trak" => {
                            let trak_start =
                                inner.offset + (inner.total_size - inner.payload.len());
                            file.tracks.push(parse_track(data, inner.payload, trak_start)?);
                        }
                        b"mvex" => {
                            return Err(err(
                                "mp4: fragmented MP4 (mvex) is not natively demuxed; route to ffmpeg",
                            ))
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    for track in &mut file.tracks {
        if track.edit_dwell_movie_units > 0 && file.movie_timescale > 0 {
            track.presentation_offset_units += (track.edit_dwell_movie_units as f64
                * track.timescale as f64
                / file.movie_timescale as f64)
                .round() as i64;
        }
    }
    if file.tracks.is_empty() {
        return Err(err("mp4: no tracks found (not ISO-BMFF, or moov missing)"));
    }
    if !saw_ftyp && file.major_brand.is_empty() {
        file.major_brand = "isom".into();
    }
    Ok(file)
}

/// Native MP4/MOV demux: probe + every packet located.
pub fn demux_mp4(data: &[u8]) -> EResult<DemuxResult> {
    let file = parse_mp4(data)?;
    let mut packets = Vec::new();
    let mut streams = Vec::new();
    for (index, track) in file.tracks.iter().enumerate() {
        let mut stream = StreamInfo::new(index, &track.kind, &track.codec);
        if track.width > 0 {
            stream.width = Some(track.width);
            stream.height = Some(track.height);
        }
        // Audio sample entry: channels/rate at entry offsets 24/32
        // (version-0 mp4a layout), best-effort.
        if track.kind == "audio" && track.stsd_entry.len() >= 36 {
            let e = &track.stsd_entry;
            stream.channels =
                Some(u16::from_be_bytes(e[24..26].try_into().unwrap()) as u32);
            stream.sample_rate = Some(be_u32(e, 32) >> 16);
        }
        stream.language = track.language.clone();
        stream.duration_s = Some(track.duration_s());
        stream.packet_count = Some(track.samples.len() as u64);
        let bytes: usize = track.samples.iter().map(|s| s.size).sum();
        if track.duration_s() > 0.0 {
            stream.bitrate_bps = Some((bytes as f64 * 8.0 / track.duration_s()) as u64);
        }
        streams.push(stream);
        for sample in &track.samples {
            packets.push(Packet {
                stream: index,
                pts_s: track.pts_s(sample),
                dts_s: (sample.dts_units + track.presentation_offset_units) as f64 / track.timescale as f64,
                duration_s: Some(sample.duration_units as f64 / track.timescale as f64),
                offset: sample.offset,
                size: sample.size,
                keyframe: sample.keyframe,
            });
        }
    }
    packets.sort_by(|a, b| a.dts_s.partial_cmp(&b.dts_s).unwrap_or(std::cmp::Ordering::Equal));
    let duration = file.tracks.iter().map(|t| t.duration_s()).fold(0.0f64, f64::max);
    let format = if file.major_brand.starts_with("qt") { "mov" } else { "mp4" };
    Ok(DemuxResult {
        probe: MediaProbe {
            format: format.into(),
            duration_s: Some(duration),
            size_bytes: data.len(),
            streams,
            packet_count: Some(packets.len()),
            metadata: vec![
                ("major_brand".into(), file.major_brand.clone()),
                ("compatible_brands".into(), file.compatible_brands.join(",")),
                ("faststart".into(), file.faststart.to_string()),
            ],
            execution: Execution::NativeRust,
            limits: "sample tables parsed natively; codec payloads are not decoded \
                     (decoding routes to ffmpeg)"
                .into(),
        },
        packets,
    })
}

// -------------------------------------------------------------------- mux

fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}
fn full_bx(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = vec![version, (flags >> 16) as u8, (flags >> 8) as u8, flags as u8];
    body.extend_from_slice(payload);
    bx(kind, &body)
}
fn u32s(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// One track to mux: header info + samples with payload bytes.
struct MuxTrack {
    kind: String,
    handler: [u8; 4],
    codec: String,
    width: u32,
    height: u32,
    timescale: u32,
    stsd_entry: Vec<u8>,
    hdlr_payload: Vec<u8>,
    samples: Vec<MuxSample>,
}
#[derive(Clone)]
struct MuxSample {
    data: Vec<u8>,
    dts_units: i64,
    cts_offset_units: i64,
    duration_units: u32,
    keyframe: bool,
}

fn rle_encode(values: &[i64]) -> Vec<(u32, i64)> {
    let mut out: Vec<(u32, i64)> = Vec::new();
    for v in values {
        match out.last_mut() {
            Some((count, last)) if *last == *v => *count += 1,
            _ => out.push((1, *v)),
        }
    }
    out
}

fn build_moov(
    tracks: &[MuxTrack],
    movie_timescale: u32,
    chunk_offsets: &[Vec<u32>],
) -> Vec<u8> {
    let movie_duration = tracks
        .iter()
        .map(|t| {
            let units: i64 = t
                .samples
                .last()
                .map(|s| s.dts_units + s.duration_units as i64)
                .unwrap_or(0);
            (units as f64 / t.timescale.max(1) as f64 * movie_timescale as f64) as u64
        })
        .max()
        .unwrap_or(0);
    let mut mvhd = vec![0u8; 100];
    mvhd[12..16].copy_from_slice(&movie_timescale.to_be_bytes());
    mvhd[16..20].copy_from_slice(&(movie_duration as u32).to_be_bytes());
    mvhd[20..24].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    mvhd[24..26].copy_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    // unity matrix
    for (o, v) in [(36usize, 0x0001_0000u32), (52, 0x0001_0000), (68, 0x4000_0000)] {
        mvhd[o..o + 4].copy_from_slice(&v.to_be_bytes());
    }
    mvhd[96..100].copy_from_slice(&((tracks.len() as u32 + 1).to_be_bytes()));
    let mut moov_body = full_bx(b"mvhd", 0, 0, &mvhd[4..]);

    for (ti, track) in tracks.iter().enumerate() {
        let track_duration_units: i64 = track
            .samples
            .last()
            .map(|s| s.dts_units + s.duration_units as i64)
            .unwrap_or(0);
        let track_movie_duration =
            (track_duration_units as f64 / track.timescale.max(1) as f64
                * movie_timescale as f64) as u32;
        // tkhd
        let mut tkhd = vec![0u8; 84];
        tkhd[12..16].copy_from_slice(&((ti as u32 + 1).to_be_bytes())); // track id
        tkhd[20..24].copy_from_slice(&track_movie_duration.to_be_bytes());
        // layer/alternate_group/volume at 32..38; volume for audio
        if track.kind == "audio" {
            tkhd[36..38].copy_from_slice(&0x0100u16.to_be_bytes());
        }
        for (o, v) in [(40usize, 0x0001_0000u32), (56, 0x0001_0000), (72, 0x4000_0000)] {
            tkhd[o..o + 4].copy_from_slice(&v.to_be_bytes());
        }
        tkhd[76..80].copy_from_slice(&(track.width << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(track.height << 16).to_be_bytes());
        let tkhd_box = full_bx(b"tkhd", 0, 7, &tkhd[4..]);
        // mdhd
        let mut mdhd = vec![0u8; 24];
        mdhd[12..16].copy_from_slice(&track.timescale.to_be_bytes());
        mdhd[16..20].copy_from_slice(&(track_duration_units as u32).to_be_bytes());
        mdhd[20..22].copy_from_slice(&0x55C4u16.to_be_bytes()); // und
        let mdhd_box = full_bx(b"mdhd", 0, 0, &mdhd[4..]);
        // hdlr
        let hdlr_box = if track.hdlr_payload.len() >= 24 {
            bx(b"hdlr", &track.hdlr_payload)
        } else {
            let mut p = vec![0u8; 24];
            p[8..12].copy_from_slice(&track.handler);
            p.extend_from_slice(b"unified-engines native\0");
            bx(b"hdlr", &p)
        };
        // media header
        let media_header = match track.kind.as_str() {
            "video" => full_bx(b"vmhd", 0, 1, &[0u8; 8]),
            "audio" => full_bx(b"smhd", 0, 0, &[0u8; 4]),
            _ => full_bx(b"nmhd", 0, 0, &[]),
        };
        // dinf
        let url = full_bx(b"url ", 0, 1, &[]);
        let mut dref_body = 1u32.to_be_bytes().to_vec();
        dref_body.extend_from_slice(&url);
        let dinf = bx(b"dinf", &full_bx(b"dref", 0, 0, &dref_body));
        // stbl
        let mut stsd_body = 1u32.to_be_bytes().to_vec();
        stsd_body.extend_from_slice(&track.stsd_entry);
        let stsd = full_bx(b"stsd", 0, 0, &stsd_body);
        let durations: Vec<i64> =
            track.samples.iter().map(|s| s.duration_units as i64).collect();
        let stts_entries = rle_encode(&durations);
        let mut stts_body = (stts_entries.len() as u32).to_be_bytes().to_vec();
        for (count, value) in &stts_entries {
            stts_body.extend_from_slice(&count.to_be_bytes());
            stts_body.extend_from_slice(&(*value as u32).to_be_bytes());
        }
        let stts = full_bx(b"stts", 0, 0, &stts_body);
        let ctts_box = if track.samples.iter().any(|s| s.cts_offset_units != 0) {
            let offsets: Vec<i64> =
                track.samples.iter().map(|s| s.cts_offset_units).collect();
            let entries = rle_encode(&offsets);
            let signed = offsets.iter().any(|o| *o < 0);
            let mut body = (entries.len() as u32).to_be_bytes().to_vec();
            for (count, value) in &entries {
                body.extend_from_slice(&count.to_be_bytes());
                body.extend_from_slice(&(*value as i32 as u32).to_be_bytes());
            }
            full_bx(b"ctts", if signed { 1 } else { 0 }, 0, &body)
        } else {
            vec![]
        };
        let stss_box = if track.samples.iter().any(|s| !s.keyframe) {
            let sync: Vec<u32> = track
                .samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.keyframe)
                .map(|(i, _)| i as u32 + 1)
                .collect();
            let mut body = (sync.len() as u32).to_be_bytes().to_vec();
            body.extend_from_slice(&u32s(&sync));
            full_bx(b"stss", 0, 0, &body)
        } else {
            vec![]
        };
        // One sample per chunk: stsc single entry, stco per sample.
        let stsc = full_bx(b"stsc", 0, 0, &u32s(&[1, 1, 1, 1]));
        let mut stsz_body = u32s(&[0, track.samples.len() as u32]);
        stsz_body.extend_from_slice(&u32s(
            &track.samples.iter().map(|s| s.data.len() as u32).collect::<Vec<_>>(),
        ));
        let stsz = full_bx(b"stsz", 0, 0, &stsz_body);
        let mut stco_body = (chunk_offsets[ti].len() as u32).to_be_bytes().to_vec();
        stco_body.extend_from_slice(&u32s(&chunk_offsets[ti]));
        let stco = full_bx(b"stco", 0, 0, &stco_body);
        let mut stbl_body = stsd;
        stbl_body.extend_from_slice(&stts);
        stbl_body.extend_from_slice(&ctts_box);
        stbl_body.extend_from_slice(&stss_box);
        stbl_body.extend_from_slice(&stsc);
        stbl_body.extend_from_slice(&stsz);
        stbl_body.extend_from_slice(&stco);
        let stbl = bx(b"stbl", &stbl_body);
        let mut minf_body = media_header;
        minf_body.extend_from_slice(&dinf);
        minf_body.extend_from_slice(&stbl);
        let minf = bx(b"minf", &minf_body);
        let mut mdia_body = mdhd_box;
        mdia_body.extend_from_slice(&hdlr_box);
        mdia_body.extend_from_slice(&minf);
        let mdia = bx(b"mdia", &mdia_body);
        let mut trak_body = tkhd_box;
        // Edit list: shift presentation so the earliest PTS is 0
        // (B-frame CTS offset), matching how ffmpeg writes MP4.
        let min_pts_units = track
            .samples
            .iter()
            .map(|s| s.dts_units + s.cts_offset_units)
            .min()
            .unwrap_or(0);
        if min_pts_units > 0 {
            let segment_movie = ((track_duration_units - min_pts_units).max(0) as f64
                / track.timescale.max(1) as f64
                * movie_timescale as f64)
                .round() as u32;
            let mut elst_body = Vec::new();
            elst_body.extend_from_slice(&1u32.to_be_bytes());
            elst_body.extend_from_slice(&segment_movie.to_be_bytes());
            elst_body.extend_from_slice(&(min_pts_units as i32).to_be_bytes());
            elst_body.extend_from_slice(&1i16.to_be_bytes()); // rate integer
            elst_body.extend_from_slice(&0i16.to_be_bytes()); // rate fraction
            trak_body.extend_from_slice(&bx(b"edts", &full_bx(b"elst", 0, 0, &elst_body)));
        }
        trak_body.extend_from_slice(&mdia);
        moov_body.extend_from_slice(&bx(b"trak", &trak_body));
        let _ = &track.codec;
    }
    bx(b"moov", &moov_body)
}

/// Mux tracks into a faststart MP4. Samples are interleaved in
/// mdat by DTS (seconds) across tracks.
fn mux_mp4(tracks: &[MuxTrack], major_brand: &str) -> EResult<Vec<u8>> {
    if tracks.is_empty() || tracks.iter().all(|t| t.samples.is_empty()) {
        return Err(err("mp4 mux: no samples to write"));
    }
    for t in tracks {
        if t.stsd_entry.len() < 8 {
            return Err(err(format!(
                "mp4 mux: track {} has no stsd codec entry to preserve",
                t.codec
            )));
        }
    }
    let brand = if major_brand.is_empty() { "isom" } else { major_brand };
    let mut ftyp_payload = Vec::new();
    let mut brand_bytes = [b' '; 4];
    brand_bytes[..brand.len().min(4)].copy_from_slice(&brand.as_bytes()[..brand.len().min(4)]);
    ftyp_payload.extend_from_slice(&brand_bytes);
    ftyp_payload.extend_from_slice(&0x200u32.to_be_bytes());
    for b in [b"isom", b"iso2", b"avc1", b"mp41"] {
        ftyp_payload.extend_from_slice(b);
    }
    let ftyp = bx(b"ftyp", &ftyp_payload);
    // Interleave order.
    let mut order: Vec<(f64, usize, usize)> = Vec::new(); // dts_s, track, sample
    for (ti, t) in tracks.iter().enumerate() {
        for (si, s) in t.samples.iter().enumerate() {
            order.push((s.dts_units as f64 / t.timescale.max(1) as f64, ti, si));
        }
    }
    order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    // moov size is independent of offset values (fixed u32 stco),
    // so measure with zeros, then rebuild with real offsets.
    let zero_offsets: Vec<Vec<u32>> =
        tracks.iter().map(|t| vec![0u32; t.samples.len()]).collect();
    let moov_len = build_moov(tracks, 1000, &zero_offsets).len();
    let mdat_header = 8usize;
    let mut cursor = ftyp.len() + moov_len + mdat_header;
    let mut offsets: Vec<Vec<u32>> = zero_offsets;
    for (_, ti, si) in &order {
        offsets[*ti][*si] = cursor as u32;
        cursor += tracks[*ti].samples[*si].data.len();
    }
    let moov = build_moov(tracks, 1000, &offsets);
    debug_assert_eq!(moov.len(), moov_len);
    let mdat_size: usize = tracks
        .iter()
        .flat_map(|t| t.samples.iter().map(|s| s.data.len()))
        .sum();
    let mut out = Vec::with_capacity(cursor);
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out.extend_from_slice(&((mdat_size + 8) as u32).to_be_bytes());
    out.extend_from_slice(b"mdat");
    for (_, ti, si) in &order {
        out.extend_from_slice(&tracks[*ti].samples[*si].data);
    }
    Ok(out)
}

fn to_mux_track(source: &[u8], track: &Mp4Track, samples: Vec<MuxSample>) -> MuxTrack {
    let _ = source;
    MuxTrack {
        kind: track.kind.clone(),
        handler: track.handler,
        codec: track.codec.clone(),
        width: track.width,
        height: track.height,
        timescale: track.timescale,
        stsd_entry: track.stsd_entry.clone(),
        hdlr_payload: track.hdlr_payload.clone(),
        samples,
    }
}

fn copy_samples(
    source: &[u8],
    track: &Mp4Track,
    keep: &dyn Fn(&Mp4Sample) -> bool,
    dts_shift_units: i64,
) -> EResult<Vec<MuxSample>> {
    let mut out = Vec::new();
    let mut first_dts: Option<i64> = None;
    for sample in &track.samples {
        if !keep(sample) {
            continue;
        }
        let data = source
            .get(sample.offset..sample.offset + sample.size)
            .ok_or_else(|| err("mp4: sample lies outside file (truncated?)"))?
            .to_vec();
        let base = *first_dts.get_or_insert(sample.dts_units);
        out.push(MuxSample {
            data,
            dts_units: sample.dts_units - base + dts_shift_units,
            cts_offset_units: sample.cts_offset_units,
            duration_units: sample.duration_units,
            keyframe: sample.keyframe,
        });
    }
    Ok(out)
}

/// Native remux: rebuild a faststart MP4/MOV with identical
/// packets (also normalises a non-faststart file).
pub fn remux_mp4(data: &[u8]) -> EResult<Vec<u8>> {
    let file = parse_mp4(data)?;
    let mut tracks = Vec::new();
    for track in &file.tracks {
        let samples = copy_samples(data, track, &|_| true, 0)?;
        if !samples.is_empty() {
            tracks.push(to_mux_track(data, track, samples));
        }
    }
    mux_mp4(&tracks, &file.major_brand)
}

/// Native packet-level trim. Video starts at the keyframe
/// at-or-before `start_s` (pre-roll is unavoidable without
/// decoding); audio/subtitle tracks start at the first packet
/// covering `start_s`. Timestamps are rebased to zero.
pub fn trim_mp4(data: &[u8], start_s: f64, end_s: f64) -> EResult<Vec<u8>> {
    if start_s < 0.0 || end_s <= start_s {
        return Err(err("mp4 trim needs 0 <= start < end"));
    }
    let file = parse_mp4(data)?;
    let mut tracks = Vec::new();
    for track in &file.tracks {
        // Effective start for this track.
        let eff_start = if track.kind == "video" {
            track
                .samples
                .iter()
                .filter(|s| s.keyframe && track.pts_s(s) <= start_s + 1e-9)
                .map(|s| track.pts_s(s))
                .last()
                .unwrap_or(start_s)
        } else {
            start_s
        };
        let samples = copy_samples(
            data,
            track,
            &|s| {
                let pts = track.pts_s(s);
                pts + s.duration_units as f64 / track.timescale as f64 > eff_start
                    && pts < end_s
            },
            0,
        )?;
        if !samples.is_empty() {
            tracks.push(to_mux_track(data, track, samples));
        }
    }
    if tracks.is_empty() {
        return Err(err("mp4 trim range contains no packets"));
    }
    mux_mp4(&tracks, &file.major_brand)
}

/// Native concat of MP4/MOV files with matching tracks (same
/// count, codec, dimensions, timescale). Mismatches are refused
/// with a pointer to the engine re-encode path.
pub fn concat_mp4(inputs: &[&[u8]]) -> EResult<Vec<u8>> {
    if inputs.len() < 2 {
        return Err(err("mp4 concat needs at least two inputs"));
    }
    let files: Vec<Mp4File> = inputs.iter().map(|d| parse_mp4(d)).collect::<EResult<_>>()?;
    let first = &files[0];
    for (i, f) in files.iter().enumerate().skip(1) {
        if f.tracks.len() != first.tracks.len() {
            return Err(err(format!(
                "mp4 concat: input {} has {} tracks vs {}; re-encode via ffmpeg",
                i + 1,
                f.tracks.len(),
                first.tracks.len()
            )));
        }
        for (a, b) in first.tracks.iter().zip(f.tracks.iter()) {
            if a.codec != b.codec
                || a.width != b.width
                || a.height != b.height
                || a.timescale != b.timescale
                || a.stsd_entry != b.stsd_entry
            {
                return Err(err(format!(
                    "mp4 concat: track mismatch ({} {}x{} vs {} {}x{}); re-encode via ffmpeg",
                    a.codec, a.width, a.height, b.codec, b.width, b.height
                )));
            }
        }
    }
    let mut tracks = Vec::new();
    for (ti, track) in first.tracks.iter().enumerate() {
        let mut all: Vec<MuxSample> = Vec::new();
        let mut shift: i64 = 0;
        for (fi, f) in files.iter().enumerate() {
            let t = &f.tracks[ti];
            let samples = copy_samples(inputs[fi], t, &|_| true, shift)?;
            if let Some(last) = samples.last() {
                shift = last.dts_units + last.duration_units as i64;
            }
            all.extend(samples);
        }
        if !all.is_empty() {
            tracks.push(to_mux_track(inputs[0], track, all));
        }
    }
    mux_mp4(&tracks, &first.major_brand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal MP4 by hand: one video track, 3 samples.
    fn synthetic_mp4() -> Vec<u8> {
        let mut stsd_entry = Vec::new();
        // VisualSampleEntry-ish: size, type, 6 reserved, dataref,
        // version/revision/vendor, temporal/spatial quality,
        // width, height, resolutions, reserved, frame count,
        // compressor name (32), depth, pre-defined.
        let mut entry_body = vec![0u8; 78];
        entry_body[6..8].copy_from_slice(&1u16.to_be_bytes());
        entry_body[24..26].copy_from_slice(&320u16.to_be_bytes());
        entry_body[26..28].copy_from_slice(&240u16.to_be_bytes());
        entry_body[40] = 1; // frame count (at entry offset 48 overall)
        stsd_entry.extend_from_slice(&((entry_body.len() + 8) as u32).to_be_bytes());
        stsd_entry.extend_from_slice(b"avc1");
        stsd_entry.extend_from_slice(&entry_body);
        let track = MuxTrack {
            kind: "video".into(),
            handler: *b"vide",
            codec: "avc1".into(),
            width: 320,
            height: 240,
            timescale: 90000,
            stsd_entry,
            hdlr_payload: vec![],
            samples: (0..3)
                .map(|i| MuxSample {
                    data: vec![0xAA; 100 + i * 10],
                    dts_units: i as i64 * 3000,
                    cts_offset_units: 0,
                    duration_units: 3000,
                    keyframe: i == 0,
                })
                .collect(),
        };
        mux_mp4(&[track], "isom").unwrap()
    }

    #[test]
    fn mux_demux_roundtrip() {
        let bytes = synthetic_mp4();
        let demuxed = demux_mp4(&bytes).unwrap();
        assert_eq!(demuxed.probe.format, "mp4");
        assert_eq!(demuxed.packets.len(), 3);
        assert_eq!(demuxed.probe.streams[0].codec, "avc1");
        assert_eq!(demuxed.probe.streams[0].width, Some(320));
        assert!(demuxed.packets[0].keyframe);
        assert!(!demuxed.packets[1].keyframe);
        assert!(demuxed.probe.metadata.iter().any(|(k, v)| k == "faststart" && v == "true"));
        // Remux is stable.
        let again = remux_mp4(&bytes).unwrap();
        assert_eq!(demux_mp4(&again).unwrap().packets.len(), 3);
        // Trim to last two samples (start at sample 2 pts; video
        // pre-rolls to the only keyframe, so all 3 remain — that
        // is the documented packet-trim behaviour).
        let trimmed = trim_mp4(&bytes, 0.0, 0.05).unwrap();
        assert!(demux_mp4(&trimmed).unwrap().packets.len() >= 1);
        // Concat doubles packets.
        let joined = concat_mp4(&[&bytes, &bytes]).unwrap();
        let joined_demux = demux_mp4(&joined).unwrap();
        assert_eq!(joined_demux.packets.len(), 6);
        assert!(joined_demux.probe.duration_s.unwrap() > 0.19);
        assert!(demux_mp4(b"junk junk junk junk").is_err());
    }

    #[test]
    fn parse_mp4_rejects_malformed_box_sizes_without_panicking() {
        let bx = |kind: &[u8; 4], payload: &[u8]| {
            let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(payload);
            out
        };
        let ftyp = bx(b"ftyp", b"isom\x00\x00\x02\x00isomiso2");
        // 64-bit largesize so large the end offset would overflow.
        let mut huge = ftyp.clone();
        huge.extend_from_slice(&1u32.to_be_bytes());
        huge.extend_from_slice(b"free");
        huge.extend_from_slice(&u64::MAX.to_be_bytes());
        huge.extend_from_slice(&[0u8; 16]);
        assert!(parse_mp4(&huge).is_err(), "overflowing largesize must be an error");
        // Child box claiming bytes past its parent (but inside the file).
        let mut child = 100u32.to_be_bytes().to_vec();
        child.extend_from_slice(b"mvhd");
        child.extend_from_slice(&[0u8; 20]);
        let mut nested = ftyp;
        nested.extend_from_slice(&bx(b"moov", &child));
        nested.extend_from_slice(&[0u8; 100]);
        assert!(parse_mp4(&nested).is_err(), "child past parent must be an error");
    }
}
