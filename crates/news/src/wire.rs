//! Wire-format decoding for fetched bodies: gzip/deflate content
//! encoding (own DEFLATE implementation, RFC 1951/1952, bounded
//! output so a zip bomb cannot expand past the caller's cap) and
//! legacy charset decoding (UTF-8/UTF-16, windows-1256 and
//! ISO-8859-1, which older fa/ps outlets still publish).
//!
//! No new dependencies, matching the rest of the crate. The fetch
//! path advertises `Accept-Encoding: gzip, deflate, identity` — on
//! slow connections a compressed feed is several times smaller — and
//! every decode is capped at the same `max_bytes` as a plain body.

/// Decode a `Content-Encoding` body. `identity`/empty passes through;
/// `gzip`/`x-gzip` and `deflate` (zlib-wrapped or raw) are inflated.
/// Output longer than `max_bytes` is an error, never a truncation:
/// a truncated feed parses as silently-missing stories.
pub fn decode_content_encoding(
    encoding: &str,
    body: &[u8],
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let enc = encoding.trim().to_ascii_lowercase();
    // Stacked encodings ("gzip, gzip") are applied in listed order by
    // the sender, so decode in reverse; bound the stack depth.
    let parts: Vec<&str> = enc.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() > 3 {
        return Err(format!("fetcher: unsupported content-encoding {encoding:?}"));
    }
    let mut current = body.to_vec();
    for part in parts.iter().rev() {
        current = match *part {
            "identity" => current,
            "gzip" | "x-gzip" => gunzip(&current, max_bytes)?,
            "deflate" => inflate_zlib_or_raw(&current, max_bytes)?,
            other => {
                return Err(format!(
                    "fetcher: unsupported content-encoding {other:?}"
                ))
            }
        };
    }
    if current.len() > max_bytes {
        return Err("fetcher: response too large".into());
    }
    Ok(current)
}

fn gunzip(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    // RFC 1952: a gzip body is one or more members concatenated;
    // the decoded body is the concatenation of theirs. Trailing
    // bytes that are not another whole member are corruption.
    let mut out: Vec<u8> = Vec::new();
    let mut rest = data;
    loop {
        let (member, consumed) = gunzip_member(rest, max_bytes - out.len())?;
        out.extend_from_slice(&member);
        rest = &rest[consumed..];
        if rest.is_empty() {
            return Ok(out);
        }
    }
}

/// Decode one gzip member at the start of `data`, returning its
/// output and the member's total byte length (header + deflate
/// stream + trailer).
fn gunzip_member(data: &[u8], max_bytes: usize) -> Result<(Vec<u8>, usize), String> {
    // RFC 1952 header: magic, method, flags, mtime, xfl, os, then
    // optional extra field / filename / comment / header CRC.
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return Err("fetcher: malformed gzip body".into());
    }
    let flags = data[3];
    if flags & 0xe0 != 0 {
        // Reserved flag bits must be zero (RFC 1952).
        return Err("fetcher: malformed gzip body".into());
    }
    let mut pos = 10usize;
    if flags & 0x04 != 0 {
        // FEXTRA
        if pos + 2 > data.len() {
            return Err("fetcher: malformed gzip body".into());
        }
        let xlen = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    for flag in [0x08u8, 0x10] {
        // FNAME, FCOMMENT: zero-terminated.
        if flags & flag != 0 {
            match data[pos.min(data.len())..].iter().position(|b| *b == 0) {
                Some(end) => pos += end + 1,
                None => return Err("fetcher: malformed gzip body".into()),
            }
        }
    }
    if flags & 0x02 != 0 {
        pos += 2; // FHCRC
    }
    if pos + 8 > data.len() {
        return Err("fetcher: malformed gzip body".into());
    }
    let (out, deflate_len) = inflate_consumed(&data[pos..], max_bytes)?;
    let trailer_start = pos + deflate_len;
    if trailer_start + 8 > data.len() {
        return Err("fetcher: malformed gzip body".into());
    }
    let trailer = &data[trailer_start..trailer_start + 8];
    let expected_crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let expected_len = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    if out.len() as u64 % (1u64 << 32) != expected_len as u64 || crc32(&out) != expected_crc {
        return Err("fetcher: gzip body corrupt (crc/length mismatch)".into());
    }
    Ok((out, trailer_start + 8))
}

fn inflate_zlib_or_raw(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    // zlib (RFC 1950): 2-byte header whose check bits make the pair a
    // multiple of 31, Adler-32 trailer. Some servers send raw DEFLATE
    // under the same "deflate" label; accept both.
    if data.len() >= 6 && (data[0] as u16 * 256 + data[1] as u16) % 31 == 0 && data[0] & 0x0f == 8 {
        let out = inflate(&data[2..data.len() - 4], max_bytes)?;
        let trailer = &data[data.len() - 4..];
        let expected = u32::from_be_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
        if adler32(&out) != expected {
            return Err("fetcher: deflate body corrupt (adler mismatch)".into());
        }
        Ok(out)
    } else {
        inflate(data, max_bytes)
    }
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += byte as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

// ---------------------------------------------------------------------------
// DEFLATE (RFC 1951)
// ---------------------------------------------------------------------------

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_len: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, bit_buf: 0, bit_len: 0 }
    }
    fn bits(&mut self, count: u32) -> Result<u32, String> {
        while self.bit_len < count {
            let byte = *self
                .data
                .get(self.pos)
                .ok_or("fetcher: truncated deflate stream")?;
            self.pos += 1;
            self.bit_buf |= (byte as u32) << self.bit_len;
            self.bit_len += 8;
        }
        let value = self.bit_buf & ((1u32 << count) - 1);
        self.bit_buf >>= count;
        self.bit_len -= count;
        Ok(value)
    }
    fn align_byte(&mut self) {
        let drop = self.bit_len % 8;
        self.bit_buf >>= drop;
        self.bit_len -= drop;
    }
}

/// Canonical Huffman decoder built from per-symbol code lengths.
struct Huffman {
    /// (code, length, symbol) sorted by (length, code).
    entries: Vec<(u32, u32, u16)>,
    max_len: u32,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let max_len = *lengths.iter().max().unwrap_or(&0) as u32;
        if max_len == 0 || max_len > 15 {
            return Err("fetcher: malformed deflate huffman table".into());
        }
        let mut bl_count = [0u32; 16];
        for &len in lengths {
            if len > 0 {
                bl_count[len as usize] += 1;
            }
        }
        // Over-subscribed tables are corrupt; incomplete tables are
        // legal only for the single-code special case (RFC 1951).
        let mut left: i64 = 1;
        for len in 1..=15 {
            left <<= 1;
            left -= bl_count[len] as i64;
            if left < 0 {
                return Err("fetcher: malformed deflate huffman table".into());
            }
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for len in 1..=15 {
            code = (code + bl_count[len - 1]) << 1;
            next_code[len] = code;
        }
        let mut entries = Vec::new();
        for (symbol, &len) in lengths.iter().enumerate() {
            if len > 0 {
                entries.push((next_code[len as usize], len as u32, symbol as u16));
                next_code[len as usize] += 1;
            }
        }
        entries.sort_by_key(|&(c, l, _)| (l, c));
        Ok(Huffman { entries, max_len })
    }

    fn decode(&self, reader: &mut BitReader) -> Result<u16, String> {
        // Bit-by-bit canonical walk; codes are at most 15 bits and
        // feed bodies are capped, so this stays cheap enough.
        let mut code = 0u32;
        for len in 1..=self.max_len {
            code = (code << 1) | reader.bits(1)?;
            if let Some(&(_, _, symbol)) =
                self.entries.iter().find(|&&(c, l, _)| l == len && c == code)
            {
                return Ok(symbol);
            }
        }
        Err("fetcher: malformed deflate huffman code".into())
    }
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Inflate a raw DEFLATE stream, refusing output over `max_bytes`.
pub fn inflate(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    inflate_consumed(data, max_bytes).map(|(out, _)| out)
}

/// [`inflate`] plus the stream's byte length: the final block may
/// end mid-byte, and the padding bits of that last byte belong to
/// the stream, while whole buffered-but-unread bytes do not. A
/// gzip member's trailer (or the next member) starts there.
fn inflate_consumed(data: &[u8], max_bytes: usize) -> Result<(Vec<u8>, usize), String> {
    let mut reader = BitReader::new(data);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let final_block = reader.bits(1)? == 1;
        match reader.bits(2)? {
            0 => {
                // Stored block: byte-aligned LEN/NLEN + raw bytes.
                reader.align_byte();
                let mut header = [0u8; 4];
                for slot in &mut header {
                    *slot = reader.bits(8)? as u8;
                }
                let len = u16::from_le_bytes([header[0], header[1]]) as usize;
                let nlen = u16::from_le_bytes([header[2], header[3]]);
                if len as u16 != !nlen {
                    return Err("fetcher: malformed deflate stored block".into());
                }
                if out.len() + len > max_bytes {
                    return Err("fetcher: response too large".into());
                }
                for _ in 0..len {
                    out.push(reader.bits(8)? as u8);
                }
            }
            1 => {
                // Fixed Huffman tables (RFC 1951 section 3.2.6).
                let mut lit_lengths = [8u8; 288];
                lit_lengths[144..256].fill(9);
                lit_lengths[256..280].fill(7);
                let lit = Huffman::new(&lit_lengths)?;
                let dist = Huffman::new(&[5u8; 30])?;
                inflate_block(&mut reader, &lit, &dist, &mut out, max_bytes)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut reader)?;
                inflate_block(&mut reader, &lit, &dist, &mut out, max_bytes)?;
            }
            _ => return Err("fetcher: malformed deflate block type".into()),
        }
        if final_block {
            break;
        }
    }
    let consumed = reader.pos - (reader.bit_len / 8) as usize;
    Ok((out, consumed))
}

fn dynamic_tables(reader: &mut BitReader) -> Result<(Huffman, Huffman), String> {
    let hlit = reader.bits(5)? as usize + 257;
    let hdist = reader.bits(5)? as usize + 1;
    let hclen = reader.bits(4)? as usize + 4;
    if hlit > 288 || hdist > 32 {
        return Err("fetcher: malformed deflate dynamic table".into());
    }
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut code_lengths = [0u8; 19];
    for &idx in ORDER.iter().take(hclen) {
        code_lengths[idx] = reader.bits(3)? as u8;
    }
    let code_huffman = Huffman::new(&code_lengths)?;
    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0;
    while i < total {
        match code_huffman.decode(reader)? {
            sym @ 0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err("fetcher: malformed deflate repeat".into());
                }
                let prev = lengths[i - 1];
                let repeat = reader.bits(2)? as usize + 3;
                if i + repeat > total {
                    return Err("fetcher: malformed deflate repeat".into());
                }
                lengths[i..i + repeat].fill(prev);
                i += repeat;
            }
            17 => {
                let repeat = reader.bits(3)? as usize + 3;
                if i + repeat > total {
                    return Err("fetcher: malformed deflate repeat".into());
                }
                i += repeat;
            }
            18 => {
                let repeat = reader.bits(7)? as usize + 11;
                if i + repeat > total {
                    return Err("fetcher: malformed deflate repeat".into());
                }
                i += repeat;
            }
            _ => return Err("fetcher: malformed deflate dynamic table".into()),
        }
    }
    if lengths[256] == 0 {
        return Err("fetcher: malformed deflate dynamic table".into());
    }
    Ok((Huffman::new(&lengths[..hlit])?, Huffman::new(&lengths[hlit..])?))
}

fn inflate_block(
    reader: &mut BitReader,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<(), String> {
    loop {
        let symbol = lit.decode(reader)?;
        match symbol {
            0..=255 => {
                if out.len() >= max_bytes {
                    return Err("fetcher: response too large".into());
                }
                out.push(symbol as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let idx = (symbol - 257) as usize;
                let length = LENGTH_BASE[idx] + reader.bits(LENGTH_EXTRA[idx])? as usize;
                let dist_symbol = dist.decode(reader)? as usize;
                if dist_symbol >= 30 {
                    return Err("fetcher: malformed deflate distance".into());
                }
                let distance =
                    DIST_BASE[dist_symbol] + reader.bits(DIST_EXTRA[dist_symbol])? as usize;
                if distance > out.len() {
                    return Err("fetcher: malformed deflate distance".into());
                }
                if out.len() + length > max_bytes {
                    return Err("fetcher: response too large".into());
                }
                let start = out.len() - distance;
                for k in 0..length {
                    let byte = out[start + k];
                    out.push(byte);
                }
            }
            _ => return Err("fetcher: malformed deflate literal".into()),
        }
    }
}

// ---------------------------------------------------------------------------
// Charset decoding
// ---------------------------------------------------------------------------

/// windows-1256 codepoints for bytes 0x80..=0xFF (0x00..=0x7F is
/// ASCII). Numeric table: no Arabic-script literals in the binary.
const CP1256_HIGH: [u32; 128] = [
    0x20ac, 0x67e, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x679, 0x2039,
    0x152, 0x686, 0x698, 0x688, 0x6af, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
    0x6a9, 0x2122, 0x691, 0x203a, 0x153, 0x200c, 0x200d, 0x6ba, 0xa0, 0x60c, 0xa2, 0xa3, 0xa4,
    0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0x6be, 0xab, 0xac, 0xad, 0xae, 0xaf, 0xb0, 0xb1, 0xb2, 0xb3,
    0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0x61b, 0xbb, 0xbc, 0xbd, 0xbe, 0x61f, 0x6c1, 0x621,
    0x622, 0x623, 0x624, 0x625, 0x626, 0x627, 0x628, 0x629, 0x62a, 0x62b, 0x62c, 0x62d, 0x62e,
    0x62f, 0x630, 0x631, 0x632, 0x633, 0x634, 0x635, 0x636, 0xd7, 0x637, 0x638, 0x639, 0x63a,
    0x640, 0x641, 0x642, 0x643, 0xe0, 0x644, 0xe2, 0x645, 0x646, 0x647, 0x648, 0xe7, 0xe8, 0xe9,
    0xea, 0xeb, 0x649, 0x64a, 0xee, 0xef, 0x64b, 0x64c, 0x64d, 0x64e, 0xf4, 0x64f, 0x650, 0xf7,
    0x651, 0xf9, 0x652, 0xfb, 0xfc, 0x200e, 0x200f, 0x6d2,
];

fn decode_cp1256(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| {
            if b < 0x80 {
                b as char
            } else {
                char::from_u32(CP1256_HIGH[(b - 0x80) as usize]).unwrap_or('\u{fffd}')
            }
        })
        .collect()
}

fn decode_latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// windows-1252 codepoints for bytes 0x80..=0x9F (smart quotes,
/// dashes, euro sign); the rest matches Latin-1. Decoding it as
/// Latin-1 turned publisher punctuation into C1 control characters.
const CP1252_C1: [u32; 32] = [
    0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
    0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
    0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
];

fn decode_cp1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| {
            if (0x80..=0x9f).contains(&b) {
                char::from_u32(CP1252_C1[(b - 0x80) as usize]).unwrap_or('\u{fffd}')
            } else {
                b as char
            }
        })
        .collect()
}

fn decode_utf16(bytes: &[u8], big_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| {
            if big_endian {
                u16::from_be_bytes([pair[0], pair[1]])
            } else {
                u16::from_le_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

/// Charset named by a Content-Type header value, lowercased.
pub fn charset_of(content_type: &str) -> Option<String> {
    for part in content_type.split(';').skip(1) {
        // `charset = 'windows-1256'` (spaces, single quotes) is a
        // legal header shape and must not be silently ignored.
        let Some((key, value)) = part.split_once('=') else { continue };
        if key.trim().eq_ignore_ascii_case("charset") {
            let value = value.trim().trim_matches(['"', '\'']).trim();
            if !value.is_empty() {
                return Some(value.to_ascii_lowercase());
            }
        }
    }
    None
}

/// Charset declared in an XML prolog or HTML meta tag in the first
/// kilobyte (ASCII-safe scan; the declaration itself is ASCII).
fn sniff_declared_charset(bytes: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    for needle in ["encoding=", "charset="] {
        if let Some(idx) = head.find(needle) {
            let rest = head[idx + needle.len()..].trim_start_matches(['"', '\'', ' ']);
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// Decode a fetched body to text: BOM first, then the header
/// charset, then an XML/HTML declaration, then UTF-8 lossy (the
/// historical behaviour). windows-1256 / ISO-8859-6 / ISO-8859-1
/// fa/ps pages decode to real text instead of replacement chars.
pub fn decode_body(bytes: &[u8], content_type: &str) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return decode_utf16(rest, false);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return decode_utf16(rest, true);
    }
    let charset = charset_of(content_type).or_else(|| sniff_declared_charset(bytes));
    match charset.as_deref() {
        Some("windows-1256") | Some("cp1256") | Some("iso-8859-6") | Some("arabic") => {
            decode_cp1256(bytes)
        }
        Some("iso-8859-1") | Some("latin1") => decode_latin1(bytes),
        Some("windows-1252") | Some("cp1252") => decode_cp1252(bytes),
        Some("utf-16") | Some("utf-16le") => decode_utf16(bytes, false),
        Some("utf-16be") => decode_utf16(bytes, true),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    const BODY: &str = "<rss><channel><item><title>Gzip story from Herat</title>\
        <link>https://e.af/gz1</link></item></channel></rss>";

    #[test]
    fn gzip_zlib_and_raw_deflate_roundtrip() {
        let gz = hex("1f8b08000000000002033d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d783637e2ec38126c000000");
        assert_eq!(decode_content_encoding("gzip", &gz, 1 << 20).unwrap(), BODY.as_bytes());
        let zl = hex("789c3d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d78363753b02659");
        assert_eq!(decode_content_encoding("deflate", &zl, 1 << 20).unwrap(), BODY.as_bytes());
        let raw = hex("3d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d783637");
        assert_eq!(inflate(&raw, 1 << 20).unwrap(), BODY.as_bytes());
        assert_eq!(
            decode_content_encoding("identity", BODY.as_bytes(), 1 << 20).unwrap(),
            BODY.as_bytes()
        );
    }

    #[test]
    fn zip_bomb_and_corruption_rejected() {
        // Highly compressible payload, tiny cap: must error, not OOM.
        let gz = hex("1f8b08000000000002033d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d783637e2ec38126c000000");
        assert!(decode_content_encoding("gzip", &gz, 16).is_err());
        let mut corrupt = gz.clone();
        let n = corrupt.len();
        corrupt[n - 5] ^= 0xff; // CRC byte
        assert!(decode_content_encoding("gzip", &corrupt, 1 << 20).is_err());
        assert!(decode_content_encoding("br", &gz, 1 << 20).is_err());
        assert!(inflate(&[0xff, 0xff, 0xff], 1 << 20).is_err());
        assert!(inflate(&[], 1 << 20).is_err());
    }

    #[test]
    fn gzip_multi_member_concatenated() {
        // RFC 1952: a gzip body may be several members back to
        // back; the decoded body is their concatenation.
        let gz = hex("1f8b08000000000002033d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d783637e2ec38126c000000");
        let mut multi = gz.clone();
        multi.extend_from_slice(&gz);
        let mut expected = BODY.as_bytes().to_vec();
        expected.extend_from_slice(BODY.as_bytes());
        assert_eq!(
            decode_content_encoding("gzip", &multi, 1 << 20).unwrap(),
            expected
        );
        // The cap applies to the concatenated output, and trailing
        // garbage after the last member is corruption, not ignored.
        assert!(decode_content_encoding("gzip", &multi, BODY.len()).is_err());
        let mut trailing = gz.clone();
        trailing.extend_from_slice(b"junk");
        assert!(decode_content_encoding("gzip", &trailing, 1 << 20).is_err());
        // A corrupt second member fails the whole body.
        let mut bad_second = gz.clone();
        let mut second = gz.clone();
        let n = second.len();
        second[n - 5] ^= 0xff;
        bad_second.extend_from_slice(&second);
        assert!(decode_content_encoding("gzip", &bad_second, 1 << 20).is_err());
    }

    #[test]
    fn charset_windows1256_and_bom() {
        // fa text in windows-1256 (Arabic yeh/kaf forms), declared.
        let bytes = hex("d3ede1c7c820cfd120e5d1c7ca20dfd4cae5");
        let text = decode_body(&bytes, "text/html; charset=windows-1256");
        assert!(text.contains('\u{633}'), "{text}");
        assert!(text.chars().count() >= 10);
        // UTF-16LE BOM.
        let mut utf16 = vec![0xff, 0xfe];
        for unit in "Herat floods".encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_body(&utf16, "text/html"), "Herat floods");
        // XML declaration encoding sniffed when header is silent.
        let mut xml = b"<?xml version=\"1.0\" encoding=\"windows-1256\"?><rss><title>".to_vec();
        xml.extend_from_slice(&bytes);
        xml.extend_from_slice(b"</title></rss>");
        assert!(decode_body(&xml, "application/rss+xml").contains('\u{633}'));
        // Plain UTF-8 untouched.
        assert_eq!(decode_body("Herat".as_bytes(), ""), "Herat");
    }
}
