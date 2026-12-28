//! Native DEFLATE decompression (RFC 1951) and zlib wrapper
//! (RFC 1950), wave 15. Written from the RFCs; no code copied.
//!
//! This is the piece that makes native PNG decoding possible
//! (PNG IDAT is a zlib stream). Stored, fixed-Huffman and
//! dynamic-Huffman blocks are supported. Output is size-capped so
//! a hostile stream cannot expand without bound (zip bomb guard).

use crate::{EResult, EngineError};

fn err(m: impl Into<String>) -> EngineError {
    EngineError::input(format!("inflate: {}", m.into()))
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize, // byte position
    bit: u32,   // bit position inside current byte (LSB first)
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits { data, pos: 0, bit: 0 }
    }
    fn take(&mut self, n: u32) -> EResult<u32> {
        let mut value = 0u32;
        for i in 0..n {
            if self.pos >= self.data.len() {
                return Err(err("unexpected end of stream"));
            }
            let b = (self.data[self.pos] >> self.bit) & 1;
            value |= (b as u32) << i;
            self.bit += 1;
            if self.bit == 8 {
                self.bit = 0;
                self.pos += 1;
            }
        }
        Ok(value)
    }
    fn align_byte(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
            self.pos += 1;
        }
    }
}

/// Canonical Huffman decoder built from code lengths.
struct Huffman {
    /// (code length, code) -> symbol, searched linearly; alphabets
    /// here are at most 288 symbols and media headers are small.
    /// For large PNGs this is still fast enough for still images;
    /// a table-driven decoder is a listed roadmap optimisation.
    entries: Vec<(u32, u32, u16)>, // (len, code, symbol)
    max_len: u32,
}

impl Huffman {
    fn from_lengths(lengths: &[u8]) -> EResult<Huffman> {
        let max_len = *lengths.iter().max().unwrap_or(&0) as u32;
        if max_len == 0 {
            return Err(err("empty Huffman code"));
        }
        if max_len > 15 {
            return Err(err("Huffman code length over 15"));
        }
        // Kraft check: reject over-subscribed codes.
        let mut bl_count = [0u32; 16];
        for &l in lengths {
            if l > 0 {
                bl_count[l as usize] += 1;
            }
        }
        let mut left: i64 = 1;
        for len in 1..=15usize {
            left <<= 1;
            left -= bl_count[len] as i64;
            if left < 0 {
                return Err(err("over-subscribed Huffman code"));
            }
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for len in 1..=15usize {
            code = (code + bl_count[len - 1]) << 1;
            next_code[len] = code;
        }
        let mut entries = Vec::new();
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                entries.push((l as u32, next_code[l as usize], sym as u16));
                next_code[l as usize] += 1;
            }
        }
        Ok(Huffman { entries, max_len })
    }

    fn decode(&self, bits: &mut Bits) -> EResult<u16> {
        let mut code = 0u32;
        for len in 1..=self.max_len {
            code = (code << 1) | bits.take(1)?;
            for &(l, c, sym) in &self.entries {
                if l == len && c == code {
                    return Ok(sym);
                }
            }
        }
        Err(err("invalid Huffman code in stream"))
    }
}

const LENGTH_BASE: [u32; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u32; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
    13, 13,
];

fn inflate_block(
    bits: &mut Bits,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
    cap: usize,
) -> EResult<()> {
    loop {
        let sym = lit.decode(bits)?;
        match sym {
            0..=255 => {
                out.push(sym as u8);
                if out.len() > cap {
                    return Err(err("decompressed size exceeds cap"));
                }
            }
            256 => return Ok(()),
            257..=285 => {
                let idx = (sym - 257) as usize;
                let length = LENGTH_BASE[idx] + bits.take(LENGTH_EXTRA[idx])?;
                let dsym = dist.decode(bits)? as usize;
                if dsym >= 30 {
                    return Err(err("invalid distance symbol"));
                }
                let distance = (DIST_BASE[dsym] + bits.take(DIST_EXTRA[dsym])?) as usize;
                if distance == 0 || distance > out.len() {
                    return Err(err("distance too far back"));
                }
                if out.len() + length as usize > cap {
                    return Err(err("decompressed size exceeds cap"));
                }
                let start = out.len() - distance;
                for i in 0..length as usize {
                    let b = out[start + i];
                    out.push(b);
                }
            }
            _ => return Err(err("invalid literal/length symbol")),
        }
    }
}

/// Decompress a raw DEFLATE stream, refusing output over `cap` bytes.
pub fn inflate(data: &[u8], cap: usize) -> EResult<Vec<u8>> {
    let mut bits = Bits::new(data);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let final_block = bits.take(1)? == 1;
        let block_type = bits.take(2)?;
        match block_type {
            0 => {
                bits.align_byte();
                if bits.pos + 4 > data.len() {
                    return Err(err("truncated stored block"));
                }
                let len = u16::from_le_bytes([data[bits.pos], data[bits.pos + 1]]) as usize;
                let nlen = u16::from_le_bytes([data[bits.pos + 2], data[bits.pos + 3]]);
                if len as u16 != !nlen {
                    return Err(err("stored block LEN/NLEN mismatch"));
                }
                bits.pos += 4;
                if bits.pos + len > data.len() {
                    return Err(err("truncated stored block data"));
                }
                if out.len() + len > cap {
                    return Err(err("decompressed size exceeds cap"));
                }
                out.extend_from_slice(&data[bits.pos..bits.pos + len]);
                bits.pos += len;
            }
            1 => {
                let mut lit_lengths = [8u8; 288];
                lit_lengths[144..256].fill(9);
                lit_lengths[256..280].fill(7);
                let lit = Huffman::from_lengths(&lit_lengths)?;
                let dist = Huffman::from_lengths(&[5u8; 30])?;
                inflate_block(&mut bits, &lit, &dist, &mut out, cap)?;
            }
            2 => {
                let hlit = bits.take(5)? as usize + 257;
                let hdist = bits.take(5)? as usize + 1;
                let hclen = bits.take(4)? as usize + 4;
                if hlit > 288 || hdist > 32 {
                    return Err(err("bad dynamic Huffman table sizes"));
                }
                const ORDER: [usize; 19] = [
                    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                ];
                let mut cl_lengths = [0u8; 19];
                for &idx in ORDER.iter().take(hclen) {
                    cl_lengths[idx] = bits.take(3)? as u8;
                }
                let cl = Huffman::from_lengths(&cl_lengths)?;
                let total = hlit + hdist;
                let mut lengths = vec![0u8; total];
                let mut i = 0;
                while i < total {
                    let sym = cl.decode(&mut bits)?;
                    match sym {
                        0..=15 => {
                            lengths[i] = sym as u8;
                            i += 1;
                        }
                        16 => {
                            if i == 0 {
                                return Err(err("repeat with no previous length"));
                            }
                            let prev = lengths[i - 1];
                            let repeat = 3 + bits.take(2)? as usize;
                            if i + repeat > total {
                                return Err(err("code length repeat overruns table"));
                            }
                            for _ in 0..repeat {
                                lengths[i] = prev;
                                i += 1;
                            }
                        }
                        17 => {
                            let repeat = 3 + bits.take(3)? as usize;
                            if i + repeat > total {
                                return Err(err("code length repeat overruns table"));
                            }
                            i += repeat;
                        }
                        18 => {
                            let repeat = 11 + bits.take(7)? as usize;
                            if i + repeat > total {
                                return Err(err("code length repeat overruns table"));
                            }
                            i += repeat;
                        }
                        _ => return Err(err("bad code length symbol")),
                    }
                }
                if lengths[256] == 0 {
                    return Err(err("missing end-of-block code"));
                }
                let lit = Huffman::from_lengths(&lengths[..hlit])?;
                let dist = Huffman::from_lengths(&lengths[hlit..])?;
                inflate_block(&mut bits, &lit, &dist, &mut out, cap)?;
            }
            _ => return Err(err("reserved block type")),
        }
        if final_block {
            // Padding bits in the final byte are fine; whole extra
            // bytes after the final block are trailing garbage (or,
            // in zlib, bytes smuggled before the Adler-32).
            let consumed = bits.pos + usize::from(bits.bit != 0);
            if consumed < data.len() {
                return Err(err("trailing bytes after final DEFLATE block"));
            }
            return Ok(out);
        }
    }
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in bytes {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// Decompress a zlib stream (2-byte header + DEFLATE + Adler-32,
/// verified). Preset dictionaries are refused, not ignored.
pub fn zlib_decompress(data: &[u8], cap: usize) -> EResult<Vec<u8>> {
    if data.len() < 6 {
        return Err(err("zlib stream too short"));
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf as u32 * 256 + flg as u32) % 31 != 0 {
        return Err(err("bad zlib header check bits"));
    }
    if cmf & 0x0f != 8 {
        return Err(err("zlib compression method is not DEFLATE"));
    }
    if cmf >> 4 > 7 {
        // CINFO above 7 means a window larger than 32K (RFC 1950).
        return Err(err("zlib window size (CINFO) out of range"));
    }
    if flg & 0x20 != 0 {
        return Err(err("zlib preset dictionary not supported"));
    }
    let out = inflate(&data[2..data.len() - 4], cap)?;
    let expected = u32::from_be_bytes(data[data.len() - 4..].try_into().unwrap());
    if adler32(&out) != expected {
        return Err(err("zlib Adler-32 mismatch (corrupt stream)"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_and_zlib_round_trip_and_cap() {
        // Stored block: final=1, type=00 -> first byte 0x01, pad, LEN/NLEN.
        let payload = b"hello native inflate";
        let mut stream = vec![0x01u8];
        stream.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        stream.extend_from_slice(&(!(payload.len() as u16)).to_le_bytes());
        stream.extend_from_slice(payload);
        assert_eq!(inflate(&stream, 1024).unwrap(), payload);
        assert!(inflate(&stream, 4).is_err(), "cap must be enforced");

        let mut zlib = vec![0x78, 0x01];
        zlib.extend_from_slice(&stream);
        zlib.extend_from_slice(&adler32(payload).to_be_bytes());
        assert_eq!(zlib_decompress(&zlib, 1024).unwrap(), payload);
        let mut corrupt = zlib.clone();
        *corrupt.last_mut().unwrap() ^= 0xff;
        assert!(zlib_decompress(&corrupt, 1024).is_err());
    }

    #[test]
    fn compressed_known_vector_and_garbage() {
        // zlib stream from a standard compressor for the payload
        // below (compressed Huffman block, back-references used).
        let stream: [u8; 26] = [120, 156, 203, 72, 205, 201, 201, 87, 200, 192, 32, 203,
            243, 139, 114, 82, 48, 133, 169, 34, 9, 0, 3, 78, 43, 225];
        let expected = b"hello hello hello hello world".repeat(4);
        assert_eq!(zlib_decompress(&stream, 4096).unwrap(), expected);
        for junk in [&[0xffu8; 8][..], &[0x07, 0x00][..], &[][..]] {
            assert!(inflate(junk, 1024).is_err());
        }
    }
}
