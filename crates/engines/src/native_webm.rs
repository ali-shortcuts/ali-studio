//! Native EBML / WebM / Matroska demux + mux (wave 17), from
//! RFC 8794 (EBML) and the Matroska element registry.
//!
//! Demux parses the EBML header (DocType decides webm vs
//! matroska), Info (timestamp scale, duration), Tracks (codec,
//! dimensions, sample rate, language, CodecPrivate) and every
//! Cluster SimpleBlock/BlockGroup packet with track, timestamp,
//! keyframe flag and exact payload location (Xiph/fixed/EBML
//! lacing is unpacked). Mux rebuilds a valid WebM/Matroska from
//! selected packets, so remux / trim / concat are native with
//! codec payloads copied verbatim — decoding VP8/VP9/AV1/Opus
//! stays labelled engine work.

use crate::native_media::{err, DemuxResult, MediaProbe, Packet, StreamInfo};
use crate::{EResult, Execution};

// Element IDs (with marker bits, as stored).
const ID_EBML: u32 = 0x1A45_DFA3;
const ID_DOCTYPE: u32 = 0x4282;
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_INFO: u32 = 0x1549_A966;
const ID_TIMESTAMP_SCALE: u32 = 0x2AD7_B1;
const ID_DURATION: u32 = 0x4489;
const ID_MUXING_APP: u32 = 0x4D80;
const ID_WRITING_APP: u32 = 0x5741;
const ID_TRACKS: u32 = 0x1654_AE6B;
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_TRACK_NUMBER: u32 = 0xD7;
const ID_TRACK_UID: u32 = 0x73C5;
const ID_TRACK_TYPE: u32 = 0x83;
const ID_CODEC_ID: u32 = 0x86;
const ID_CODEC_PRIVATE: u32 = 0x63A2;
const ID_LANGUAGE: u32 = 0x22B5_9C;
const ID_NAME: u32 = 0x536E;
const ID_DEFAULT_DURATION: u32 = 0x23E3_83;
const ID_VIDEO: u32 = 0xE0;
const ID_PIXEL_WIDTH: u32 = 0xB0;
const ID_PIXEL_HEIGHT: u32 = 0xBA;
const ID_AUDIO: u32 = 0xE1;
const ID_SAMPLING_FREQ: u32 = 0xB5;
const ID_CHANNELS: u32 = 0x9F;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_CLUSTER_TIMESTAMP: u32 = 0xE7;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK_GROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;
const ID_CUES: u32 = 0x1C53_BB6B;
const ID_SEEK_HEAD: u32 = 0x114D_9B74;
const ID_VOID: u32 = 0xEC;
const ID_CRC: u32 = 0xBF;

#[derive(Debug, Clone)]
pub struct WebmTrack {
    pub number: u64,
    pub kind: String,
    pub codec: String,
    pub codec_private: Vec<u8>,
    pub language: Option<String>,
    pub name: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub default_duration_ns: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct WebmPacket {
    pub track_number: u64,
    pub timestamp_ms: i64,
    pub keyframe: bool,
    pub offset: usize,
    pub size: usize,
}

#[derive(Debug, Clone)]
pub struct WebmFile {
    pub doctype: String,
    pub timestamp_scale_ns: u64,
    pub duration_s: Option<f64>,
    pub tracks: Vec<WebmTrack>,
    pub packets: Vec<WebmPacket>,
    pub metadata: Vec<(String, String)>,
}

struct Element {
    id: u32,
    data_start: usize,
    data_end: usize, // may be data.len() for unknown size
    next: usize,
}

/// Read an EBML variable-length integer. With `keep_marker`, the
/// marker bit stays (element IDs); otherwise it is stripped
/// (sizes / track numbers). Returns (value, bytes, all_ones).
fn read_vint(data: &[u8], pos: usize, keep_marker: bool) -> EResult<(u64, usize, bool)> {
    let first = *data.get(pos).ok_or_else(|| err("webm: truncated vint"))?;
    if first == 0 {
        return Err(err("webm: invalid vint (leading zero byte)"));
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || pos + len > data.len() {
        return Err(err("webm: truncated vint"));
    }
    let mut value = if keep_marker {
        first as u64
    } else {
        (first & ((0xFFu16 >> len) as u8)) as u64
    };
    for i in 1..len {
        value = (value << 8) | data[pos + i] as u64;
    }
    let all_ones = !keep_marker && value == (1u64 << (7 * len)) - 1;
    Ok((value, len, all_ones))
}

fn read_element(data: &[u8], pos: usize, limit: usize) -> EResult<Option<Element>> {
    if pos >= limit.min(data.len()) {
        return Ok(None);
    }
    let (id, id_len, _) = read_vint(data, pos, true)?;
    let (size, size_len, unknown) = read_vint(data, pos + id_len, false)?;
    let data_start = pos + id_len + size_len;
    let (data_end, next) = if unknown {
        (limit.min(data.len()), limit.min(data.len()))
    } else {
        let end = data_start.saturating_add(size as usize);
        if end > data.len() {
            return Err(err(format!(
                "webm: element {id:#x} at {pos} claims {size} bytes past end of file"
            )));
        }
        (end, end)
    };
    Ok(Some(Element { id: id as u32, data_start, data_end, next }))
}

fn uint(data: &[u8], el: &Element) -> u64 {
    data[el.data_start..el.data_end]
        .iter()
        .fold(0u64, |acc, b| (acc << 8) | *b as u64)
}
fn float(data: &[u8], el: &Element) -> f64 {
    let bytes = &data[el.data_start..el.data_end];
    match bytes.len() {
        4 => f32::from_be_bytes(bytes.try_into().unwrap()) as f64,
        8 => f64::from_be_bytes(bytes.try_into().unwrap()),
        _ => 0.0,
    }
}
fn text(data: &[u8], el: &Element) -> String {
    String::from_utf8_lossy(&data[el.data_start..el.data_end])
        .trim_end_matches('\0')
        .to_string()
}

fn parse_block(
    data: &[u8],
    el: &Element,
    cluster_ts: i64,
    scale_ms: f64,
    packets: &mut Vec<WebmPacket>,
) -> EResult<()> {
    let start = el.data_start;
    let (track_number, track_len, _) = read_vint(data, start, false)?;
    let p = start + track_len;
    if p + 3 > el.data_end {
        return Err(err("webm: truncated block header"));
    }
    let rel_ts = i16::from_be_bytes(data[p..p + 2].try_into().unwrap()) as i64;
    let flags = data[p + 2];
    let keyframe = flags & 0x80 != 0;
    let lacing = (flags >> 1) & 0x03;
    let mut cursor = p + 3;
    let timestamp_ms = ((cluster_ts + rel_ts) as f64 * scale_ms) as i64;
    if lacing == 0 {
        packets.push(WebmPacket {
            track_number,
            timestamp_ms,
            keyframe,
            offset: cursor,
            size: el.data_end - cursor,
        });
        return Ok(());
    }
    // Laced block: count byte, then lace sizes.
    if cursor >= el.data_end {
        return Err(err("webm: truncated laced block"));
    }
    let lace_count = data[cursor] as usize + 1;
    cursor += 1;
    let mut sizes: Vec<usize> = Vec::new();
    match lacing {
        1 => {
            // Xiph lacing: 255-terminated byte sums.
            for _ in 0..lace_count - 1 {
                let mut size = 0usize;
                loop {
                    let b = *data.get(cursor).ok_or_else(|| err("webm: truncated xiph lace"))?;
                    cursor += 1;
                    size += b as usize;
                    if b < 255 {
                        break;
                    }
                }
                sizes.push(size);
            }
        }
        2 => {
            // Fixed lacing: equal sizes.
            let total = el.data_end - cursor;
            if total % lace_count != 0 {
                return Err(err("webm: fixed lace size does not divide block"));
            }
            sizes = vec![total / lace_count; lace_count - 1];
        }
        3 => {
            // EBML lacing: first size unsigned vint, rest signed.
            let (first, len, _) = read_vint(data, cursor, false)?;
            cursor += len;
            sizes.push(first as usize);
            let mut prev = first as i64;
            for _ in 1..lace_count - 1 {
                let (raw, len, _) = read_vint(data, cursor, false)?;
                cursor += len;
                let bias = (1i64 << (7 * len - 1)) - 1;
                let delta = raw as i64 - bias;
                prev += delta;
                if prev < 0 {
                    return Err(err("webm: negative EBML lace size"));
                }
                sizes.push(prev as usize);
            }
        }
        _ => unreachable!(),
    }
    let used: usize = sizes.iter().sum();
    if cursor + used > el.data_end {
        return Err(err("webm: lace sizes exceed block"));
    }
    sizes.push(el.data_end - cursor - used);
    for size in sizes {
        packets.push(WebmPacket {
            track_number,
            timestamp_ms,
            keyframe,
            offset: cursor,
            size,
        });
        cursor += size;
    }
    Ok(())
}

fn parse_track(data: &[u8], el: &Element) -> EResult<WebmTrack> {
    let mut track = WebmTrack {
        number: 0,
        kind: "unknown".into(),
        codec: String::new(),
        codec_private: vec![],
        language: None,
        name: None,
        width: None,
        height: None,
        sample_rate: None,
        channels: None,
        default_duration_ns: None,
    };
    let mut pos = el.data_start;
    while let Some(child) = read_element(data, pos, el.data_end)? {
        match child.id {
            ID_TRACK_NUMBER => track.number = uint(data, &child),
            ID_TRACK_TYPE => {
                track.kind = match uint(data, &child) {
                    1 => "video".into(),
                    2 => "audio".into(),
                    17 => "subtitle".into(),
                    3 => "complex".into(),
                    16 => "logo".into(),
                    18 => "buttons".into(),
                    32 => "control".into(),
                    other => format!("type-{other}"),
                }
            }
            ID_CODEC_ID => track.codec = text(data, &child),
            ID_CODEC_PRIVATE => {
                track.codec_private = data[child.data_start..child.data_end].to_vec()
            }
            ID_LANGUAGE => track.language = Some(text(data, &child)),
            ID_NAME => track.name = Some(text(data, &child)),
            ID_DEFAULT_DURATION => track.default_duration_ns = Some(uint(data, &child)),
            ID_VIDEO => {
                let mut p = child.data_start;
                while let Some(v) = read_element(data, p, child.data_end)? {
                    match v.id {
                        ID_PIXEL_WIDTH => track.width = Some(uint(data, &v) as u32),
                        ID_PIXEL_HEIGHT => track.height = Some(uint(data, &v) as u32),
                        _ => {}
                    }
                    p = v.next;
                }
            }
            ID_AUDIO => {
                let mut p = child.data_start;
                while let Some(a) = read_element(data, p, child.data_end)? {
                    match a.id {
                        ID_SAMPLING_FREQ => track.sample_rate = Some(float(data, &a) as u32),
                        ID_CHANNELS => track.channels = Some(uint(data, &a) as u32),
                        _ => {}
                    }
                    p = a.next;
                }
            }
            _ => {}
        }
        pos = child.next;
    }
    Ok(track)
}

/// Parse WebM/Matroska into tracks + packets (native demux core).
pub fn parse_webm(data: &[u8]) -> EResult<WebmFile> {
    let mut file = WebmFile {
        doctype: String::new(),
        timestamp_scale_ns: 1_000_000,
        duration_s: None,
        tracks: vec![],
        packets: vec![],
        metadata: vec![],
    };
    let mut pos = 0usize;
    let mut saw_segment = false;
    while let Some(el) = read_element(data, pos, data.len())? {
        match el.id {
            ID_EBML => {
                let mut p = el.data_start;
                while let Some(child) = read_element(data, p, el.data_end)? {
                    if child.id == ID_DOCTYPE {
                        file.doctype = text(data, &child);
                    }
                    p = child.next;
                }
                pos = el.next;
            }
            ID_SEGMENT => {
                saw_segment = true;
                // Segment often has unknown size: walk children to EOF.
                let mut p = el.data_start;
                let limit = el.data_end;
                while p < limit {
                    let Some(child) = read_element(data, p, limit)? else { break };
                    match child.id {
                        ID_INFO => {
                            let mut q = child.data_start;
                            let mut duration_units: Option<f64> = None;
                            while let Some(info) = read_element(data, q, child.data_end)? {
                                match info.id {
                                    ID_TIMESTAMP_SCALE => {
                                        file.timestamp_scale_ns = uint(data, &info).max(1)
                                    }
                                    ID_DURATION => duration_units = Some(float(data, &info)),
                                    ID_MUXING_APP => file
                                        .metadata
                                        .push(("muxing_app".into(), text(data, &info))),
                                    ID_WRITING_APP => file
                                        .metadata
                                        .push(("writing_app".into(), text(data, &info))),
                                    _ => {}
                                }
                                q = info.next;
                            }
                            if let Some(units) = duration_units {
                                file.duration_s = Some(
                                    units * file.timestamp_scale_ns as f64 / 1e9,
                                );
                            }
                        }
                        ID_TRACKS => {
                            let mut q = child.data_start;
                            while let Some(entry) = read_element(data, q, child.data_end)? {
                                if entry.id == ID_TRACK_ENTRY {
                                    file.tracks.push(parse_track(data, &entry)?);
                                }
                                q = entry.next;
                            }
                        }
                        ID_CLUSTER => {
                            let scale_ms = file.timestamp_scale_ns as f64 / 1e6;
                            let mut cluster_ts: i64 = 0;
                            let mut q = child.data_start;
                            // Cluster may have unknown size: children
                            // run until a non-cluster-child element.
                            while q < child.data_end {
                                let Some(block) = read_element(data, q, child.data_end)?
                                else {
                                    break;
                                };
                                match block.id {
                                    ID_CLUSTER_TIMESTAMP => {
                                        cluster_ts = uint(data, &block) as i64
                                    }
                                    ID_SIMPLE_BLOCK => parse_block(
                                        data,
                                        &block,
                                        cluster_ts,
                                        scale_ms,
                                        &mut file.packets,
                                    )?,
                                    ID_BLOCK_GROUP => {
                                        let mut r = block.data_start;
                                        while let Some(inner) =
                                            read_element(data, r, block.data_end)?
                                        {
                                            if inner.id == ID_BLOCK {
                                                parse_block(
                                                    data,
                                                    &inner,
                                                    cluster_ts,
                                                    scale_ms,
                                                    &mut file.packets,
                                                )?;
                                            }
                                            r = inner.next;
                                        }
                                    }
                                    ID_CUES | ID_SEEK_HEAD | ID_INFO | ID_TRACKS
                                    | ID_CLUSTER => {
                                        // Unknown-size cluster ended.
                                        // Unknown-size cluster ended here;
                                        // sentinel tells the segment loop
                                        // to reprocess from q.
                                        cluster_ts = i64::MIN;
                                        break;
                                    }
                                    ID_VOID | ID_CRC => {}
                                    _ => {}
                                }
                                q = block.next;
                            }
                            if cluster_ts == i64::MIN {
                                p = q;
                                continue;
                            }
                        }
                        _ => {}
                    }
                    p = child.next;
                    if child.next <= child.data_start && child.id != ID_SEGMENT {
                        break;
                    }
                }
                pos = data.len();
            }
            _ => pos = el.next,
        }
        if pos <= el.data_start && el.id != ID_SEGMENT {
            break;
        }
    }
    if !saw_segment || file.tracks.is_empty() {
        return Err(err("webm: no Segment/Tracks found (not EBML media?)"));
    }
    if file.doctype.is_empty() {
        file.doctype = "matroska".into();
    }
    Ok(file)
}

/// Native WebM/Matroska demux: probe + packets.
pub fn demux_webm(data: &[u8]) -> EResult<DemuxResult> {
    let file = parse_webm(data)?;
    let index_of = |number: u64| {
        file.tracks.iter().position(|t| t.number == number).unwrap_or(usize::MAX)
    };
    let mut streams = Vec::new();
    for (index, track) in file.tracks.iter().enumerate() {
        let mut stream = StreamInfo::new(index, &track.kind, &track.codec);
        stream.width = track.width;
        stream.height = track.height;
        stream.sample_rate = track.sample_rate;
        stream.channels = track.channels;
        stream.language = track.language.clone();
        stream.duration_s = file.duration_s;
        let mine: Vec<&WebmPacket> =
            file.packets.iter().filter(|p| p.track_number == track.number).collect();
        stream.packet_count = Some(mine.len() as u64);
        if let Some(d) = file.duration_s {
            if d > 0.0 {
                let bytes: usize = mine.iter().map(|p| p.size).sum();
                stream.bitrate_bps = Some((bytes as f64 * 8.0 / d) as u64);
            }
        }
        streams.push(stream);
    }
    let packets: Vec<Packet> = file
        .packets
        .iter()
        .filter(|p| index_of(p.track_number) != usize::MAX)
        .map(|p| Packet {
            stream: index_of(p.track_number),
            pts_s: p.timestamp_ms as f64 / 1000.0,
            dts_s: p.timestamp_ms as f64 / 1000.0,
            duration_s: file
                .tracks
                .iter()
                .find(|t| t.number == p.track_number)
                .and_then(|t| t.default_duration_ns)
                .map(|ns| ns as f64 / 1e9),
            offset: p.offset,
            size: p.size,
            keyframe: p.keyframe,
        })
        .collect();
    let format = if file.doctype == "webm" { "webm" } else { "matroska" };
    Ok(DemuxResult {
        probe: MediaProbe {
            format: format.into(),
            duration_s: file.duration_s,
            size_bytes: data.len(),
            streams,
            packet_count: Some(packets.len()),
            metadata: file.metadata.clone(),
            execution: Execution::NativeRust,
            limits: "EBML tracks/packets parsed natively; codec payloads are not decoded"
                .into(),
        },
        packets,
    })
}

// -------------------------------------------------------------------- mux

fn encode_id(id: u32) -> Vec<u8> {
    let bytes = id.to_be_bytes();
    let first = bytes.iter().position(|b| *b != 0).unwrap_or(3);
    bytes[first..].to_vec()
}
fn encode_size(size: usize) -> Vec<u8> {
    // Smallest vint that can hold size (avoid all-ones = unknown).
    for len in 1..=8usize {
        let max = (1usize << (7 * len)) - 2;
        if size <= max {
            let mut value = size | (1usize << (7 * len));
            let mut out = vec![0u8; len];
            for i in (0..len).rev() {
                out[i] = (value & 0xFF) as u8;
                value >>= 8;
            }
            return out;
        }
    }
    unreachable!()
}
fn element(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = encode_id(id);
    out.extend_from_slice(&encode_size(payload.len()));
    out.extend_from_slice(payload);
    out
}
fn uint_element(id: u32, value: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut v = value;
    if v == 0 {
        bytes.push(0);
    }
    while v > 0 {
        bytes.push((v & 0xFF) as u8);
        v >>= 8;
    }
    bytes.reverse();
    element(id, &bytes)
}
fn string_element(id: u32, value: &str) -> Vec<u8> {
    element(id, value.as_bytes())
}
fn float64_element(id: u32, value: f64) -> Vec<u8> {
    element(id, &value.to_be_bytes())
}

struct MuxPacket {
    track_number: u64,
    timestamp_ms: i64,
    keyframe: bool,
    data: Vec<u8>,
}

fn mux_webm(doctype: &str, tracks: &[WebmTrack], packets: &[MuxPacket]) -> EResult<Vec<u8>> {
    if tracks.is_empty() || packets.is_empty() {
        return Err(err("webm mux: no tracks/packets to write"));
    }
    let mut out = Vec::new();
    // EBML header.
    let mut header = Vec::new();
    header.extend(uint_element(0x4286, 1)); // EBMLVersion
    header.extend(uint_element(0x42F7, 1)); // EBMLReadVersion
    header.extend(uint_element(0x42F2, 4)); // EBMLMaxIDLength
    header.extend(uint_element(0x42F3, 8)); // EBMLMaxSizeLength
    header.extend(string_element(ID_DOCTYPE, doctype));
    header.extend(uint_element(0x4287, 2)); // DocTypeVersion
    header.extend(uint_element(0x4285, 2)); // DocTypeReadVersion
    out.extend(element(ID_EBML, &header));
    // Segment with unknown size (streaming-friendly, valid EBML).
    out.extend(encode_id(ID_SEGMENT));
    out.push(0xFF); // unknown size, 1-byte vint all-ones
    // Info.
    let duration_ms = packets.iter().map(|p| p.timestamp_ms).max().unwrap_or(0) as f64;
    let mut info = Vec::new();
    info.extend(uint_element(ID_TIMESTAMP_SCALE, 1_000_000));
    info.extend(string_element(ID_MUXING_APP, "unified-engines native"));
    info.extend(string_element(ID_WRITING_APP, "unified-engines native"));
    info.extend(float64_element(ID_DURATION, duration_ms));
    out.extend(element(ID_INFO, &info));
    // Tracks.
    let mut tracks_body = Vec::new();
    for track in tracks {
        let mut entry = Vec::new();
        entry.extend(uint_element(ID_TRACK_NUMBER, track.number));
        entry.extend(uint_element(ID_TRACK_UID, track.number));
        let type_id = match track.kind.as_str() {
            "video" => 1,
            "audio" => 2,
            "subtitle" => 17,
            _ => 1,
        };
        entry.extend(uint_element(ID_TRACK_TYPE, type_id));
        entry.extend(string_element(ID_CODEC_ID, &track.codec));
        if !track.codec_private.is_empty() {
            entry.extend(element(ID_CODEC_PRIVATE, &track.codec_private));
        }
        if let Some(lang) = &track.language {
            entry.extend(string_element(ID_LANGUAGE, lang));
        }
        if let Some(name) = &track.name {
            entry.extend(string_element(ID_NAME, name));
        }
        if let Some(ns) = track.default_duration_ns {
            entry.extend(uint_element(ID_DEFAULT_DURATION, ns));
        }
        if track.kind == "video" {
            let mut video = Vec::new();
            if let Some(w) = track.width {
                video.extend(uint_element(ID_PIXEL_WIDTH, w as u64));
            }
            if let Some(h) = track.height {
                video.extend(uint_element(ID_PIXEL_HEIGHT, h as u64));
            }
            entry.extend(element(ID_VIDEO, &video));
        }
        if track.kind == "audio" {
            let mut audio = Vec::new();
            if let Some(rate) = track.sample_rate {
                audio.extend(float64_element(ID_SAMPLING_FREQ, rate as f64));
            }
            if let Some(ch) = track.channels {
                audio.extend(uint_element(ID_CHANNELS, ch as u64));
            }
            entry.extend(element(ID_AUDIO, &audio));
        }
        tracks_body.extend(element(ID_TRACK_ENTRY, &entry));
    }
    out.extend(element(ID_TRACKS, &tracks_body));
    // Clusters: new cluster at keyframes after 2 s, or every 10 s.
    let mut sorted: Vec<&MuxPacket> = packets.iter().collect();
    sorted.sort_by_key(|p| p.timestamp_ms);
    let mut cluster_start: Option<i64> = None;
    let mut cluster_body: Vec<u8> = Vec::new();
    let flush = |out: &mut Vec<u8>, body: &mut Vec<u8>, start: i64| {
        let mut cluster = uint_element(ID_CLUSTER_TIMESTAMP, start.max(0) as u64);
        cluster.extend_from_slice(body);
        out.extend(element(ID_CLUSTER, &cluster));
        body.clear();
    };
    for packet in sorted {
        let start = *cluster_start.get_or_insert(packet.timestamp_ms);
        let rel = packet.timestamp_ms - start;
        if rel > 10_000 || (packet.keyframe && rel > 2_000) {
            flush(&mut out, &mut cluster_body, start);
            cluster_start = Some(packet.timestamp_ms);
        }
        let start = cluster_start.unwrap();
        let rel = (packet.timestamp_ms - start) as i16;
        let mut block = Vec::new();
        // Track number as vint (marker bit set, minimal length).
        block.extend(encode_size(packet.track_number as usize));
        block.extend_from_slice(&rel.to_be_bytes());
        block.push(if packet.keyframe { 0x80 } else { 0x00 });
        block.extend_from_slice(&packet.data);
        cluster_body.extend(element(ID_SIMPLE_BLOCK, &block));
    }
    if let Some(start) = cluster_start {
        flush(&mut out, &mut cluster_body, start);
    }
    Ok(out)
}

fn collect(
    source: &[u8],
    file: &WebmFile,
    keep: &dyn Fn(&WebmPacket) -> bool,
    shift_ms: i64,
    rebase: bool,
) -> EResult<Vec<MuxPacket>> {
    let kept: Vec<&WebmPacket> = file.packets.iter().filter(|p| keep(p)).collect();
    let base = if rebase {
        kept.iter().map(|p| p.timestamp_ms).min().unwrap_or(0)
    } else {
        0
    };
    let mut out = Vec::new();
    for p in kept {
        let data = source
            .get(p.offset..p.offset + p.size)
            .ok_or_else(|| err("webm: packet lies outside file (truncated?)"))?
            .to_vec();
        out.push(MuxPacket {
            track_number: p.track_number,
            timestamp_ms: p.timestamp_ms - base + shift_ms,
            keyframe: p.keyframe,
            data,
        });
    }
    Ok(out)
}

/// Native remux: rebuild WebM/Matroska with identical packets.
pub fn remux_webm(data: &[u8]) -> EResult<Vec<u8>> {
    let file = parse_webm(data)?;
    let packets = collect(data, &file, &|_| true, 0, true)?;
    mux_webm(&file.doctype, &file.tracks, &packets)
}

/// Native packet-level trim (video pre-rolls to keyframe).
pub fn trim_webm(data: &[u8], start_s: f64, end_s: f64) -> EResult<Vec<u8>> {
    if start_s < 0.0 || end_s <= start_s {
        return Err(err("webm trim needs 0 <= start < end"));
    }
    let file = parse_webm(data)?;
    let video_tracks: Vec<u64> = file
        .tracks
        .iter()
        .filter(|t| t.kind == "video")
        .map(|t| t.number)
        .collect();
    let start_ms = (start_s * 1000.0) as i64;
    let end_ms = (end_s * 1000.0) as i64;
    let eff_start = file
        .packets
        .iter()
        .filter(|p| {
            video_tracks.contains(&p.track_number)
                && p.keyframe
                && p.timestamp_ms <= start_ms
        })
        .map(|p| p.timestamp_ms)
        .max()
        .unwrap_or(start_ms);
    let packets = collect(
        data,
        &file,
        &|p| {
            let from = if video_tracks.contains(&p.track_number) {
                eff_start
            } else {
                start_ms
            };
            p.timestamp_ms >= from && p.timestamp_ms < end_ms
        },
        0,
        true,
    )?;
    if packets.is_empty() {
        return Err(err("webm trim range contains no packets"));
    }
    mux_webm(&file.doctype, &file.tracks, &packets)
}

/// Native concat of WebM/Matroska with matching tracks.
pub fn concat_webm(inputs: &[&[u8]]) -> EResult<Vec<u8>> {
    if inputs.len() < 2 {
        return Err(err("webm concat needs at least two inputs"));
    }
    let files: Vec<WebmFile> =
        inputs.iter().map(|d| parse_webm(d)).collect::<EResult<_>>()?;
    let first = &files[0];
    for (i, f) in files.iter().enumerate().skip(1) {
        if f.tracks.len() != first.tracks.len()
            || f.tracks.iter().zip(first.tracks.iter()).any(|(a, b)| {
                a.codec != b.codec
                    || a.width != b.width
                    || a.height != b.height
                    || a.number != b.number
                    || a.codec_private != b.codec_private
            })
        {
            return Err(err(format!(
                "webm concat: input {} tracks do not match; re-encode via ffmpeg",
                i + 1
            )));
        }
    }
    let mut packets = Vec::new();
    let mut shift: i64 = 0;
    for (i, f) in files.iter().enumerate() {
        let part = collect(inputs[i], f, &|_| true, shift, true)?;
        if let Some(max_ts) = part.iter().map(|p| p.timestamp_ms).max() {
            // Next file starts after this one's last packet; add a
            // nominal frame step from default duration if known.
            let step = first
                .tracks
                .iter()
                .filter_map(|t| t.default_duration_ns)
                .min()
                .map(|ns| (ns / 1_000_000) as i64)
                .unwrap_or(40);
            shift = max_ts + step.max(1);
        }
        packets.extend(part);
    }
    mux_webm(&first.doctype, &first.tracks, &packets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_webm() -> Vec<u8> {
        let tracks = vec![WebmTrack {
            number: 1,
            kind: "video".into(),
            codec: "V_VP9".into(),
            codec_private: vec![],
            language: None,
            name: None,
            width: Some(320),
            height: Some(240),
            sample_rate: None,
            channels: None,
            default_duration_ns: Some(40_000_000),
        }];
        let packets: Vec<MuxPacket> = (0..5)
            .map(|i| MuxPacket {
                track_number: 1,
                timestamp_ms: i * 40,
                keyframe: i == 0,
                data: vec![0x55; 50 + i as usize],
            })
            .collect();
        mux_webm("webm", &tracks, &packets).unwrap()
    }

    #[test]
    fn mux_demux_roundtrip() {
        let bytes = synthetic_webm();
        let demuxed = demux_webm(&bytes).unwrap();
        assert_eq!(demuxed.probe.format, "webm");
        assert_eq!(demuxed.packets.len(), 5);
        assert_eq!(demuxed.probe.streams[0].codec, "V_VP9");
        assert_eq!(demuxed.probe.streams[0].width, Some(320));
        assert!(demuxed.packets[0].keyframe);
        assert!((demuxed.packets[4].pts_s - 0.16).abs() < 0.001);
        let again = remux_webm(&bytes).unwrap();
        assert_eq!(demux_webm(&again).unwrap().packets.len(), 5);
        let joined = concat_webm(&[&bytes, &bytes]).unwrap();
        assert_eq!(demux_webm(&joined).unwrap().packets.len(), 10);
        let trimmed = trim_webm(&bytes, 0.0, 0.1).unwrap();
        assert_eq!(demux_webm(&trimmed).unwrap().packets.len(), 3);
        assert!(demux_webm(b"not ebml at all......").is_err());
    }
}
