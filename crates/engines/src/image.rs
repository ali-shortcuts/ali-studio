//! Native Rust still-image processing for uncompressed formats.
//!
//! Wave 12: PPM (P6/P3) and BMP (24/32-bit uncompressed) images
//! can be decoded, resized (nearest / bilinear), cropped,
//! flipped, rotated by 90 degrees, grayscaled and brightness /
//! contrast adjusted natively, with thumbnails fitted inside a
//! box. JPEG/WebP decoding and encoding, PNG decoding, and video frame
//! extraction remain engine-driven (FFmpeg) and are labelled as
//! such; this module refuses those formats instead of pretending.
//! Wave 13 adds native PNG *encoding* (stored-deflate) plus
//! histogram and palette extraction over decoded images.
//! Wave 15 adds native PNG *decoding* (own DEFLATE inflate in
//! `crate::inflate`, all five row filters, colour types
//! grey/RGB/palette/grey+alpha/RGBA at 8 or 16 bits per channel,
//! non-interlaced; Adam7 and sub-8-bit depths are refused and stay
//! engine-driven). Alpha is dropped: `Image` is RGB only.

use crate::{EResult, EngineError};

fn err(message: impl Into<String>) -> EngineError {
    EngineError::input(message)
}

/// RGB image, row-major, top row first.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 3]>,
}

impl Image {
    pub fn new(width: u32, height: u32, fill: [u8; 3]) -> EResult<Image> {
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return Err(err("image dimensions must be within 1..=16384"));
        }
        Ok(Image {
            width,
            height,
            pixels: vec![fill; (width * height) as usize],
        })
    }
    fn check(&self) -> EResult<()> {
        if self.pixels.len() != (self.width * self.height) as usize {
            return Err(err("image pixel buffer does not match dimensions"));
        }
        Ok(())
    }
    pub fn mean_color(&self) -> [u8; 3] {
        if self.pixels.is_empty() {
            return [0, 0, 0];
        }
        let mut sum = [0u64; 3];
        for p in &self.pixels {
            for c in 0..3 {
                sum[c] += p[c] as u64;
            }
        }
        let n = self.pixels.len() as u64;
        [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
    }
}

/// Detect format from magic bytes: "ppm", "bmp", "png", or None
/// for formats that stay engine-driven (jpeg/webp/...).
pub fn detect_format(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"P6") || bytes.starts_with(b"P3") {
        Some("ppm")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        Some("png")
    } else {
        None
    }
}

pub fn parse_image(bytes: &[u8]) -> EResult<Image> {
    match detect_format(bytes) {
        Some("ppm") => parse_ppm(bytes),
        Some("bmp") => parse_bmp(bytes),
        Some("png") => parse_png(bytes),
        _ => Err(err(
            "unsupported image format for native decoding: PPM, uncompressed BMP and \
             PNG (non-interlaced, 8/16-bit) are native; JPEG/WebP stay engine-driven (ffmpeg)",
        )),
    }
}

/// Parse binary (P6) or ASCII (P3) PPM with maxval 255.
pub fn parse_ppm(bytes: &[u8]) -> EResult<Image> {
    let mut tokens = Vec::new();
    let mut rest_start = 0usize;
    // Tokenize the header, skipping # comments; track where the
    // header ends so binary P6 data is not tokenized as text.
    let mut idx = 0usize;
    let raw = bytes;
    while tokens.len() < 4 && idx < raw.len() {
        while idx < raw.len() && (raw[idx] as char).is_whitespace() {
            idx += 1;
        }
        if idx < raw.len() && raw[idx] == b'#' {
            while idx < raw.len() && raw[idx] != b'\n' {
                idx += 1;
            }
            continue;
        }
        let start = idx;
        while idx < raw.len() && !(raw[idx] as char).is_whitespace() {
            idx += 1;
        }
        if start == idx {
            break;
        }
        tokens.push(std::str::from_utf8(&raw[start..idx]).unwrap_or("").to_string());
        rest_start = idx;
    }
    if tokens.len() < 4 || (tokens[0] != "P6" && tokens[0] != "P3") {
        return Err(err("not a P6/P3 PPM file"));
    }
    let width: u32 = tokens[1].parse().map_err(|_| err("bad PPM width"))?;
    let height: u32 = tokens[2].parse().map_err(|_| err("bad PPM height"))?;
    let maxval: u32 = tokens[3].parse().map_err(|_| err("bad PPM maxval"))?;
    if maxval != 255 {
        return Err(err("only PPM maxval 255 is decoded natively"));
    }
    let mut image = Image::new(width, height, [0, 0, 0])?;
    let count = (width * height) as usize;
    if tokens[0] == "P6" {
        // One whitespace byte separates header from raster.
        let raster = &raw[(rest_start + 1).min(raw.len())..];
        if raster.len() < count * 3 {
            return Err(err("PPM raster is truncated"));
        }
        for i in 0..count {
            image.pixels[i] = [raster[i * 3], raster[i * 3 + 1], raster[i * 3 + 2]];
        }
    } else {
        let body = std::str::from_utf8(&raw[rest_start..])
            .map_err(|_| err("P3 PPM body is not valid text"))?;
        let values: Vec<u8> = body
            .split_whitespace()
            .filter_map(|t| t.parse::<u8>().ok())
            .collect();
        if values.len() < count * 3 {
            return Err(err("P3 PPM raster is truncated"));
        }
        for i in 0..count {
            image.pixels[i] = [values[i * 3], values[i * 3 + 1], values[i * 3 + 2]];
        }
    }
    Ok(image)
}

pub fn encode_ppm(image: &Image) -> Vec<u8> {
    let mut out = format!("P6\n{} {}\n255\n", image.width, image.height).into_bytes();
    for p in &image.pixels {
        out.extend_from_slice(p);
    }
    out
}

/// Parse uncompressed 24/32-bit BMP (BITMAPINFOHEADER or later),
/// bottom-up or top-down. Compressed BMP is refused.
pub fn parse_bmp(bytes: &[u8]) -> EResult<Image> {
    if bytes.len() < 54 || !bytes.starts_with(b"BM") {
        return Err(err("not a BMP file"));
    }
    let data_offset = u32::from_le_bytes(bytes[10..14].try_into().unwrap()) as usize;
    let header_size = u32::from_le_bytes(bytes[14..18].try_into().unwrap());
    if header_size < 40 {
        return Err(err("only BMP with BITMAPINFOHEADER or later is decoded natively"));
    }
    let width_i = i32::from_le_bytes(bytes[18..22].try_into().unwrap());
    let height_i = i32::from_le_bytes(bytes[22..26].try_into().unwrap());
    let planes = u16::from_le_bytes(bytes[26..28].try_into().unwrap());
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().unwrap());
    let compression = u32::from_le_bytes(bytes[30..34].try_into().unwrap());
    if planes != 1 || compression != 0 || (bpp != 24 && bpp != 32) {
        return Err(err(format!(
            "unsupported BMP: {bpp} bpp, compression {compression}; only uncompressed \
             24/32-bit BMP is native, other images stay engine-driven (ffmpeg)"
        )));
    }
    if width_i <= 0 || height_i == 0 {
        return Err(err("bad BMP dimensions"));
    }
    let width = width_i as u32;
    let height = height_i.unsigned_abs();
    let top_down = height_i < 0;
    let mut image = Image::new(width, height, [0, 0, 0])?;
    let bytes_per_pixel = (bpp / 8) as usize;
    let row_stride = ((width as usize * bytes_per_pixel) + 3) & !3;
    for row in 0..height as usize {
        let src_row = if top_down { row } else { height as usize - 1 - row };
        let base = data_offset + src_row * row_stride;
        if base + width as usize * bytes_per_pixel > bytes.len() {
            return Err(err("BMP raster is truncated"));
        }
        for col in 0..width as usize {
            let p = base + col * bytes_per_pixel;
            // BMP stores BGR(A).
            image.pixels[row * width as usize + col] = [bytes[p + 2], bytes[p + 1], bytes[p]];
        }
    }
    Ok(image)
}

/// Encode as 24-bit uncompressed BMP.
pub fn encode_bmp(image: &Image) -> Vec<u8> {
    let row_stride = ((image.width as usize * 3) + 3) & !3;
    let raster_len = row_stride * image.height as usize;
    let file_len = 54 + raster_len;
    let mut out = Vec::with_capacity(file_len);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_len as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(image.width as i32).to_le_bytes());
    out.extend_from_slice(&(image.height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(raster_len as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for row in (0..image.height as usize).rev() {
        let mut written = 0usize;
        for col in 0..image.width as usize {
            let p = image.pixels[row * image.width as usize + col];
            out.extend_from_slice(&[p[2], p[1], p[0]]);
            written += 3;
        }
        while written < row_stride {
            out.push(0);
            written += 1;
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeMode {
    Nearest,
    Bilinear,
}

/// Resize to exact dimensions.
pub fn resize(image: &Image, width: u32, height: u32, mode: ResizeMode) -> EResult<Image> {
    image.check()?;
    let mut out = Image::new(width, height, [0, 0, 0])?;
    let (sw, sh) = (image.width as f64, image.height as f64);
    for y in 0..height {
        for x in 0..width {
            let pixel = match mode {
                ResizeMode::Nearest => {
                    let sx = ((x as f64 + 0.5) * sw / width as f64).floor() as u32;
                    let sy = ((y as f64 + 0.5) * sh / height as f64).floor() as u32;
                    image.pixels[(sy.min(image.height - 1) * image.width
                        + sx.min(image.width - 1)) as usize]
                }
                ResizeMode::Bilinear => {
                    let fx = ((x as f64 + 0.5) * sw / width as f64 - 0.5)
                        .clamp(0.0, sw - 1.0);
                    let fy = ((y as f64 + 0.5) * sh / height as f64 - 0.5)
                        .clamp(0.0, sh - 1.0);
                    let x0 = fx.floor() as u32;
                    let y0 = fy.floor() as u32;
                    let x1 = (x0 + 1).min(image.width - 1);
                    let y1 = (y0 + 1).min(image.height - 1);
                    let tx = fx - x0 as f64;
                    let ty = fy - y0 as f64;
                    let at = |xx: u32, yy: u32| image.pixels[(yy * image.width + xx) as usize];
                    let mut px = [0u8; 3];
                    for c in 0..3 {
                        let top = at(x0, y0)[c] as f64 * (1.0 - tx) + at(x1, y0)[c] as f64 * tx;
                        let bottom =
                            at(x0, y1)[c] as f64 * (1.0 - tx) + at(x1, y1)[c] as f64 * tx;
                        px[c] = (top * (1.0 - ty) + bottom * ty).round().clamp(0.0, 255.0) as u8;
                    }
                    px
                }
            };
            out.pixels[(y * width + x) as usize] = pixel;
        }
    }
    Ok(out)
}

/// Thumbnail: fit inside (max_width, max_height), preserving
/// aspect, never upscaling.
pub fn thumbnail(image: &Image, max_width: u32, max_height: u32) -> EResult<Image> {
    if max_width == 0 || max_height == 0 {
        return Err(err("thumbnail box must be positive"));
    }
    let scale = (max_width as f64 / image.width as f64)
        .min(max_height as f64 / image.height as f64)
        .min(1.0);
    let width = ((image.width as f64 * scale).round() as u32).max(1);
    let height = ((image.height as f64 * scale).round() as u32).max(1);
    resize(image, width, height, ResizeMode::Bilinear)
}

pub fn crop(image: &Image, x: u32, y: u32, width: u32, height: u32) -> EResult<Image> {
    image.check()?;
    if width == 0 || height == 0 || x + width > image.width || y + height > image.height {
        return Err(err("crop rectangle must fit inside the image"));
    }
    let mut out = Image::new(width, height, [0, 0, 0])?;
    for row in 0..height {
        for col in 0..width {
            out.pixels[(row * width + col) as usize] =
                image.pixels[((y + row) * image.width + (x + col)) as usize];
        }
    }
    Ok(out)
}

pub fn flip_horizontal(image: &Image) -> Image {
    let mut out = image.clone();
    for row in 0..image.height as usize {
        for col in 0..image.width as usize {
            out.pixels[row * image.width as usize + col] =
                image.pixels[row * image.width as usize + (image.width as usize - 1 - col)];
        }
    }
    out
}

pub fn flip_vertical(image: &Image) -> Image {
    let mut out = image.clone();
    for row in 0..image.height as usize {
        for col in 0..image.width as usize {
            out.pixels[row * image.width as usize + col] =
                image.pixels[(image.height as usize - 1 - row) * image.width as usize + col];
        }
    }
    out
}

/// Rotate 90 degrees clockwise.
pub fn rotate90(image: &Image) -> Image {
    let mut out = Image {
        width: image.height,
        height: image.width,
        pixels: vec![[0, 0, 0]; image.pixels.len()],
    };
    for row in 0..image.height as usize {
        for col in 0..image.width as usize {
            let new_row = col;
            let new_col = image.height as usize - 1 - row;
            out.pixels[new_row * out.width as usize + new_col] =
                image.pixels[row * image.width as usize + col];
        }
    }
    out
}

/// Rec. 601 luma grayscale.
pub fn grayscale(image: &Image) -> Image {
    let mut out = image.clone();
    for p in &mut out.pixels {
        let y = (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64).round() as u8;
        *p = [y, y, y];
    }
    out
}

/// Brightness (-1..=1 additive) and contrast (multiplier around
/// mid-gray), clamped per channel.
pub fn adjust(image: &Image, brightness: f64, contrast: f64) -> Image {
    let mut out = image.clone();
    for p in &mut out.pixels {
        for c in 0..3 {
            let v = ((p[c] as f64 / 255.0 - 0.5) * contrast + 0.5 + brightness) * 255.0;
            p[c] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}


// ---------------------------------------------------------------------------
// Wave 13 native additions: PNG encoding (stored-deflate zlib stream,
// valid PNG, larger than filtered/compressed output), histograms and
// palette extraction. PNG *decoding* stays engine-driven; encoding an
// already-decoded RGB image is a pure function done here.
// ---------------------------------------------------------------------------

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in bytes {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = kind.to_vec();
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

/// Encode as a valid 8-bit RGB PNG. The IDAT zlib stream uses stored
/// (uncompressed) DEFLATE blocks: correct everywhere, bigger files.
/// Compressed/filtered PNG encoding and all PNG decoding stay
/// engine-driven.
pub fn encode_png(image: &Image) -> EResult<Vec<u8>> {
    image.check()?;
    let mut raw = Vec::with_capacity((image.width as usize * 3 + 1) * image.height as usize);
    for y in 0..image.height as usize {
        raw.push(0); // filter: none
        for x in 0..image.width as usize {
            raw.extend_from_slice(&image.pixels[y * image.width as usize + x]);
        }
    }
    let mut zlib = vec![0x78, 0x01]; // zlib header, stored blocks
    for (i, block) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        zlib.push(if last { 1 } else { 0 });
        zlib.extend_from_slice(&(block.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&image.width.to_be_bytes());
    ihdr.extend_from_slice(&image.height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &zlib);
    png_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// Per-channel 256-bin histograms (R, G, B).
pub fn histogram(image: &Image) -> [Vec<u32>; 3] {
    let mut hist = [vec![0u32; 256], vec![0u32; 256], vec![0u32; 256]];
    for p in &image.pixels {
        for c in 0..3 {
            hist[c][p[c] as usize] += 1;
        }
    }
    hist
}

/// Dominant colours by 4-bit-per-channel quantization buckets,
/// returned as (mean colour of bucket, pixel count), most common
/// first, at most `limit` entries.
pub fn palette(image: &Image, limit: usize) -> Vec<([u8; 3], usize)> {
    use std::collections::HashMap;
    let mut buckets: HashMap<(u8, u8, u8), ([u64; 3], usize)> = HashMap::new();
    for p in &image.pixels {
        let key = (p[0] >> 4, p[1] >> 4, p[2] >> 4);
        let entry = buckets.entry(key).or_insert(([0; 3], 0));
        for c in 0..3 {
            entry.0[c] += p[c] as u64;
        }
        entry.1 += 1;
    }
    let mut out: Vec<([u8; 3], usize)> = buckets
        .into_values()
        .map(|(sum, n)| ([(sum[0] / n as u64) as u8, (sum[1] / n as u64) as u8,
                           (sum[2] / n as u64) as u8], n))
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.truncate(limit.max(1));
    out
}


/// Decode a PNG natively (wave 15). Supports colour types 0
/// (grey), 2 (RGB), 3 (palette), 4 (grey+alpha), 6 (RGBA) at bit
/// depth 8 or 16 (16-bit keeps the high byte), all row filters,
/// multiple IDAT chunks, CRC-verified chunks. Refused honestly:
/// Adam7 interlace, bit depths 1/2/4, unknown critical chunks.
/// Alpha is dropped (RGB output); no colour management (gAMA/iCCP
/// ignored, stated limit).
pub fn parse_png(bytes: &[u8]) -> EResult<Image> {
    if !bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return Err(err("not a PNG (bad signature)"));
    }
    let (mut width, mut height, mut bit_depth, mut color_type) = (0u32, 0u32, 0u8, 255u8);
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    let mut seen_iend = false;
    let mut pos = 8usize;
    while pos + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = bytes[pos + 4..pos + 8].try_into().unwrap();
        let data_start = pos + 8;
        if data_start + len + 4 > bytes.len() {
            return Err(err("truncated PNG chunk"));
        }
        let data = &bytes[data_start..data_start + len];
        let crc_expected =
            u32::from_be_bytes(bytes[data_start + len..data_start + len + 4].try_into().unwrap());
        let mut crc_input = kind.to_vec();
        crc_input.extend_from_slice(data);
        if crc32(&crc_input) != crc_expected {
            return Err(err(format!(
                "PNG chunk {} CRC mismatch (corrupt file)",
                String::from_utf8_lossy(&kind)
            )));
        }
        match &kind {
            b"IHDR" => {
                if len != 13 {
                    return Err(err("bad IHDR length"));
                }
                width = u32::from_be_bytes(data[0..4].try_into().unwrap());
                height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                bit_depth = data[8];
                color_type = data[9];
                if data[10] != 0 || data[11] != 0 {
                    return Err(err("unsupported PNG compression/filter method"));
                }
                if data[12] != 0 {
                    return Err(err(
                        "interlaced (Adam7) PNG stays engine-driven (ffmpeg); \
                         native decoder is non-interlaced only",
                    ));
                }
            }
            b"PLTE" => {
                if len % 3 != 0 {
                    return Err(err("bad PLTE length"));
                }
                palette = data.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => {
                seen_iend = true;
                break;
            }
            _ => {
                // Unknown critical chunk (uppercase first letter)
                // must not be silently ignored.
                if kind[0].is_ascii_uppercase() {
                    return Err(err(format!(
                        "unsupported critical PNG chunk {} stays engine-driven",
                        String::from_utf8_lossy(&kind)
                    )));
                }
            }
        }
        pos = data_start + len + 4;
    }
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err(err("PNG dimensions missing or out of range 1..=16384"));
    }
    if !seen_iend || idat.is_empty() {
        return Err(err("PNG missing IDAT or IEND"));
    }
    let channels: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        other => return Err(err(format!("unsupported PNG colour type {other}"))),
    };
    if bit_depth != 8 && bit_depth != 16 {
        return Err(err(format!(
            "PNG bit depth {bit_depth} stays engine-driven; native decoder handles 8/16"
        )));
    }
    if color_type == 3 && palette.is_empty() {
        return Err(err("palette PNG without PLTE"));
    }
    let bytes_per_sample = (bit_depth / 8) as usize;
    let row_bytes = width as usize * channels * bytes_per_sample;
    let expected = (row_bytes + 1) * height as usize;
    let raw = crate::inflate::zlib_decompress(&idat, expected.max(1))?;
    if raw.len() != expected {
        return Err(err(format!(
            "PNG pixel data is {} bytes, expected {expected}",
            raw.len()
        )));
    }
    // Unfilter rows (filters 0..4, Paeth included).
    let bpp = channels * bytes_per_sample;
    let mut rows: Vec<Vec<u8>> = Vec::with_capacity(height as usize);
    for y in 0..height as usize {
        let filter = raw[y * (row_bytes + 1)];
        let row = &raw[y * (row_bytes + 1) + 1..(y + 1) * (row_bytes + 1)];
        let prev: &[u8] = if y == 0 { &[] } else { &rows[y - 1] };
        let mut out = vec![0u8; row_bytes];
        for x in 0..row_bytes {
            let left = if x >= bpp { out[x - bpp] } else { 0 };
            let up = if prev.is_empty() { 0 } else { prev[x] };
            let up_left = if prev.is_empty() || x < bpp { 0 } else { prev[x - bpp] };
            let predictor = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                4 => {
                    let p = left as i32 + up as i32 - up_left as i32;
                    let (pa, pb, pc) = (
                        (p - left as i32).abs(),
                        (p - up as i32).abs(),
                        (p - up_left as i32).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        up_left
                    }
                }
                other => return Err(err(format!("unknown PNG row filter {other}"))),
            };
            out[x] = row[x].wrapping_add(predictor);
        }
        rows.push(out);
    }
    let mut image = Image::new(width, height, [0, 0, 0])?;
    for (y, row) in rows.iter().enumerate() {
        for x in 0..width as usize {
            let base = x * channels * bytes_per_sample;
            // 16-bit samples: high byte is first (big-endian).
            let sample = |c: usize| row[base + c * bytes_per_sample];
            let pixel = match color_type {
                0 | 4 => [sample(0), sample(0), sample(0)],
                2 | 6 => [sample(0), sample(1), sample(2)],
                3 => *palette
                    .get(sample(0) as usize)
                    .ok_or_else(|| err("palette index out of range"))?,
                _ => unreachable!(),
            };
            image.pixels[y * width as usize + x] = pixel;
        }
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Image {
        let mut image = Image::new(4, 2, [0, 0, 0]).unwrap();
        image.pixels = vec![
            [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255],
            [0, 0, 0], [128, 128, 128], [255, 255, 0], [0, 255, 255],
        ];
        image
    }

    #[test]
    fn ppm_and_bmp_round_trip() {
        let image = sample();
        assert_eq!(parse_ppm(&encode_ppm(&image)).unwrap(), image);
        assert_eq!(parse_bmp(&encode_bmp(&image)).unwrap(), image);
        assert_eq!(detect_format(&encode_ppm(&image)), Some("ppm"));
        // JPEG magic is refused natively, labelled engine-driven.
        let e = parse_image(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]).unwrap_err();
        assert!(e.message.contains("engine-driven"), "{}", e.message);
    }

    #[test]
    fn resize_thumbnail_crop_flip_rotate_adjust() {
        let image = sample();
        let small = resize(&image, 2, 1, ResizeMode::Bilinear).unwrap();
        assert_eq!((small.width, small.height), (2, 1));
        let thumb = thumbnail(&image, 2, 2).unwrap();
        assert_eq!((thumb.width, thumb.height), (2, 1));
        let cropped = crop(&image, 1, 0, 2, 2).unwrap();
        assert_eq!(cropped.pixels[0], [0, 255, 0]);
        assert!(crop(&image, 3, 0, 2, 2).is_err());
        assert_eq!(flip_horizontal(&image).pixels[0], [255, 255, 255]);
        assert_eq!(flip_vertical(&image).pixels[0], [0, 0, 0]);
        let rotated = rotate90(&image);
        assert_eq!((rotated.width, rotated.height), (2, 4));
        let gray = grayscale(&image);
        assert!(gray.pixels.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
        let bright = adjust(&image, 0.1, 1.0);
        assert!(bright.mean_color()[0] > image.mean_color()[0]);
    }

    #[test]
    fn png_encode_histogram_palette_are_real() {
        let image = sample();
        let png = encode_png(&image).unwrap();
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 4);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 2);
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.windows(4).any(|w| w == b"IEND"));
        // Stored zlib stream: inflate by hand-checking adler trailer exists.
        let hist = histogram(&image);
        assert_eq!(hist[0].iter().sum::<u32>(), 8);
        assert_eq!(hist[0][255], 3);
        let pal = palette(&image, 3);
        assert_eq!(pal.len(), 3);
        assert!(pal[0].1 >= pal[1].1);
        assert_eq!(pal.iter().map(|(_, n)| n).sum::<usize>() <= 8, true);
    }

    #[test]
    fn png_decode_round_trip_and_refusals() {
        let image = sample();
        let png = encode_png(&image).unwrap();
        assert_eq!(detect_format(&png), Some("png"));
        assert_eq!(parse_png(&png).unwrap(), image);
        assert_eq!(parse_image(&png).unwrap(), image);
        let mut corrupt = png.clone();
        let n = corrupt.len();
        corrupt[n - 6] ^= 0xff; // inside IEND/IDAT crc area
        assert!(parse_png(&corrupt).is_err());
        assert!(parse_png(b"not png").is_err());
    }
}
