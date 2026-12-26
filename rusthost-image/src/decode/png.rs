//! The raster decoder can finish once the last pixel is available. Validate
//! the enclosing chunks, zlib checksum and exact expansion independently.

use zune_png::{
    PngDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

use super::{Header, color::Color, zlib::Zlib};
use crate::{
    Result,
    api::Format,
    job::{Job, amount, length, overflow},
    limit,
    read::{at, be32, byte, malformed, take},
    transform::Size,
    unsupported,
};

const MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn chunk<'a>(job: &Job<'_>, data: &mut &'a [u8]) -> Result<([u8; 4], &'a [u8])> {
    let len = be32(take(data, 4)?, 0)?;
    let name: [u8; 4] = at(take(data, 4)?, 0)?;
    if len > 0x7fff_ffff || !name.iter().all(u8::is_ascii_alphabetic) {
        return Err(malformed());
    }
    let body = take(data, length(len.into())?)?;
    let mut checksum = crc32fast::Hasher::new();
    checksum.update(&name);
    for block in body.chunks(65_536) {
        job.check()?;
        checksum.update(block);
    }
    if checksum.finalize() != be32(take(data, 4)?, 0)? {
        return Err(malformed());
    }
    Ok((name, body))
}

fn expected(size: Size, header: &[u8]) -> Result<u64> {
    let [depth, color, 0, 0, interlace] = at(header, 8)? else {
        return Err(malformed());
    };
    let channels = match (color, depth) {
        (0, 1 | 2 | 4 | 8 | 16) | (3, 1 | 2 | 4 | 8) => 1,
        (2, 8 | 16) => 3,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return Err(malformed()),
    };
    let passes: &[(u32, u32, u32, u32)] = match interlace {
        0 => &[(0, 0, 1, 1)],
        1 => &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ],
        _ => return Err(malformed()),
    };
    let mut total = 0_u64;
    for &(x, y, dx, dy) in passes {
        let width = size.width.saturating_sub(x).div_ceil(dx);
        let height = size.height.saturating_sub(y).div_ceil(dy);
        if width > 0 {
            let stride = 1 + (u64::from(width) * channels * u64::from(depth)).div_ceil(8);
            total = stride
                .checked_mul(height.into())
                .and_then(|n| total.checked_add(n))
                .ok_or_else(overflow)?;
        }
    }
    Ok(total)
}

fn after_null(bytes: &[u8]) -> Result<&[u8]> {
    let n = bytes.iter().position(|&b| b == 0).ok_or_else(malformed)?;
    bytes.get(n + 1..).ok_or_else(malformed)
}

fn compressed(job: &Job<'_>, name: [u8; 4], data: &[u8], header: &mut Header) -> Result<()> {
    let bytes = after_null(data)?;
    let payload = if &name == b"iTXt" {
        match bytes {
            [0, 0, ..] => return Ok(()),
            [1, 0, tail @ ..] => after_null(after_null(tail)?)?,
            _ => return Err(malformed()),
        }
    } else {
        bytes.strip_prefix(&[0]).ok_or_else(malformed)?
    };
    let mut profile = Vec::new();
    let mut stream = Zlib::new()?;
    stream.push(job, payload, |block| {
        job.metadata(block.len())?;
        if &name == b"iCCP" {
            profile.extend_from_slice(block);
        }
        Ok(())
    })?;
    if !stream.finished() {
        return Err(malformed());
    }
    if &name == b"iCCP" {
        header.color.set_icc(&profile)?;
    }
    Ok(())
}

fn ancillary(job: &Job<'_>, name: [u8; 4], body: &[u8], header: &mut Header) -> Result<()> {
    job.metadata(body.len() + 12)?;
    match &name {
        b"acTL" | b"fcTL" | b"fdAT" => Err(unsupported("animated PNG is not supported")),
        b"eXIf" => header.exif(body),
        b"iCCP" | b"zTXt" | b"iTXt" => compressed(job, name, body, header),
        b"gAMA" if body != 45_455_u32.to_be_bytes() => Err(unsupported("unsupported PNG gamma")),
        b"cHRM" => {
            let srgb = [
                31_270_u32, 32_900, 64_000, 33_000, 30_000, 60_000, 15_000, 6_000,
            ];
            if body
                .iter()
                .copied()
                .ne(srgb.into_iter().flat_map(u32::to_be_bytes))
            {
                return Err(unsupported("unsupported PNG primaries"));
            }
            Ok(())
        }
        b"cICP" if body != [1, 13, 0, 1] => Err(unsupported("unsupported PNG colour signal")),
        b"sRGB" if !matches!(body, [0..=3]) => Err(malformed()),
        [b'A'..=b'Z', _, _, _] => Err(unsupported("unsupported critical PNG chunk")),
        _ => Ok(()),
    }
}

pub fn inspect(job: &Job<'_>, mut data: &[u8]) -> Result<Header> {
    if take(&mut data, 8)? != MAGIC {
        return Err(malformed());
    }
    let (name, body) = chunk(job, &mut data)?;
    if &name != b"IHDR" || body.len() != 13 {
        return Err(malformed());
    }
    let size = Size::new(be32(body, 0)?, be32(body, 4)?)?;
    job.source_size(size)?;
    job.memory(size.cost(32)?)?;
    let mut remaining = expected(size, body)?;
    let mut header = Header::new(Format::Png, size);
    let mut stream = Zlib::new()?;
    let mut started = false;
    let mut ended = false;
    let mut srgb = false;
    let mut palette = None;
    let mut transparency = false;
    let depth = byte(body, 8)?;
    let color = byte(body, 9)?;
    loop {
        job.check()?;
        let (name, body) = chunk(job, &mut data)?;
        if started && &name != b"IDAT" {
            ended = true;
        }
        match &name {
            b"IDAT" => {
                if ended || (color == 3 && palette.is_none()) {
                    return Err(malformed());
                }
                started = true;
                stream.push(job, body, |block| {
                    remaining = remaining
                        .checked_sub(amount(block.len())?)
                        .ok_or_else(|| limit("PNG expansion exceeds the image dimensions"))?;
                    Ok(())
                })?;
            }
            b"IEND" => {
                if !stream.finished() || remaining != 0 || !body.is_empty() || !data.is_empty() {
                    return Err(malformed());
                }
                return Ok(header);
            }
            b"PLTE" => {
                if started
                    || body.is_empty()
                    || transparency
                    || body.len() > 768
                    || (color == 3 && body.len() / 3 > 1 << depth)
                    || !body.len().is_multiple_of(3)
                    || palette.replace(body.len() / 3).is_some()
                    || matches!(color, 0 | 4)
                {
                    return Err(malformed());
                }
            }
            b"tRNS" => {
                let valid = match color {
                    0 => body.len() == 2,
                    2 => body.len() == 6,
                    3 => !body.is_empty() && body.len() <= palette.unwrap_or(0),
                    _ => false,
                };
                let in_range = color == 3
                    || body
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .all(|v| u32::from(u16::from_be_bytes(*v)) < 1 << depth);
                if started || transparency || !valid || !in_range {
                    return Err(malformed());
                }
                transparency = true;
            }
            _ => {
                ancillary(job, name, body, &mut header)?;
                srgb |= &name == b"sRGB";
                if srgb && !matches!(header.color, Color::Srgb) {
                    return Err(unsupported("conflicting PNG colour declarations"));
                }
            }
        }
    }
}

// zune-png pads a short palette with opaque black. In the private decoder
// copy, label valid entries with their index and a nonzero marker so a
// missing entry can never be mistaken for a real black sample.
fn indexed<'a>(mut item: &'a [u8], clean: &mut Vec<u8>) -> Result<&'a [[u8; 3]]> {
    let start = clean.len() + 4;
    clean.extend_from_slice(take(&mut item, 8)?);
    let colors = item
        .get(..item.len().checked_sub(4).ok_or_else(malformed)?)
        .ok_or_else(malformed)?
        .as_chunks::<3>()
        .0;
    for i in 0..colors.len() {
        clean.extend([1, u8::try_from(i).map_err(|_error| malformed())?, 0]);
    }
    clean.extend(crc32fast::hash(clean.get(start..).ok_or_else(malformed)?).to_be_bytes());
    Ok(colors)
}

fn restore(job: &Job<'_>, palette: &[[u8; 3]], pixels: &mut [u8], channels: usize) -> Result<()> {
    if !matches!(channels, 3 | 4) {
        return Err(malformed());
    }
    for block in pixels.chunks_mut(16_384 * channels) {
        job.check()?;
        for pixel in block.chunks_exact_mut(channels) {
            let [1, index, 0, ..] = pixel else {
                return Err(malformed());
            };
            let color = palette.get(usize::from(*index)).ok_or_else(malformed)?;
            pixel
                .first_chunk_mut::<3>()
                .ok_or_else(malformed)?
                .copy_from_slice(color);
        }
    }
    Ok(())
}

pub fn decode(job: &Job<'_>, data: &[u8], opts: DecoderOptions) -> Result<(Vec<u8>, ColorSpace)> {
    // Keep ancillary chunks out of the pixel decoder entirely. This also
    // avoids a second decompression of profiles and private text.
    let mut input = data.get(8..).ok_or_else(malformed)?;
    let mut palette = None;
    let mut clean = Vec::new();
    clean
        .try_reserve_exact(data.len())
        .map_err(|_error| overflow())?;
    clean.extend_from_slice(MAGIC);
    while !input.is_empty() {
        job.check()?;
        let size = length(u64::from(be32(input, 0)?) + 12)?;
        let item = take(&mut input, size)?;
        match &at(item, 4)? {
            b"PLTE" if byte(data, 25)? == 3 && item.len() - 12 < 3 << byte(data, 24)? => {
                palette = Some(indexed(item, &mut clean)?);
            }
            b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND" => clean.extend_from_slice(item),
            _ => (),
        }
    }
    let mut decoder = PngDecoder::new_with_options(ZCursor::new(&clean), opts);
    let mut raw = decoder.decode_raw().map_err(|_error| malformed())?;
    let color = decoder.colorspace().ok_or_else(malformed)?;
    if let Some(palette) = palette {
        restore(job, palette, &mut raw, color.num_components())?;
    }
    Ok((raw, color))
}
