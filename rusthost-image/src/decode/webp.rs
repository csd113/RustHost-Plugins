//! Check the embedded bitstream dimensions as well as the extended canvas.
//! A small VP8X header alone cannot bound a decoder's allocations.

mod animation;

use super::Header;
use crate::{
    Result,
    api::Format,
    job::{Job, amount, length, overflow},
    read::{at, byte, le16, le24, le32, malformed, take},
    transform::Size,
    unsupported,
};
pub use animation::{Animation, visit};

fn chunk<'a>(data: &mut &'a [u8]) -> Result<([u8; 4], &'a [u8])> {
    let head = take(data, 8)?;
    let len = length(le32(head, 4)?.into())?;
    let body = take(data, len)?;
    if len % 2 == 1 && take(data, 1)? != [0] {
        return Err(malformed());
    }
    Ok((at(head, 0)?, body))
}

fn lossy(data: &[u8]) -> Result<Size> {
    let flags = le24(data, 0)?;
    // Only displayable key frames. Bound the first VP8 partition before
    // the arithmetic decoder reserves space for it.
    if flags & 0x11 != 0x10
        || &at(data, 3)? != b"\x9d\x01\x2a"
        || u64::from(flags >> 5) + 10 > amount(data.len())?
    {
        return Err(malformed());
    }
    let w = le16(data, 6)?;
    let h = le16(data, 8)?;
    if w >= 16384 || h >= 16384 {
        return Err(unsupported("scaled VP8 frames are not supported"));
    }
    Size::new(w.into(), h.into())
}

fn lossless(data: &[u8]) -> Result<Size> {
    let bits = le32(data, 1)?;
    if byte(data, 0)? != 0x2f || bits >> 29 != 0 {
        return Err(malformed());
    }
    Size::new((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
}

pub struct Frame<'a> {
    pub size: Size,
    pub lossless: bool,
    pub payload: &'a [u8],
    pub exif: Option<&'a [u8]>,
    icc: Option<&'a [u8]>,
    entropy: Option<&'a [u8]>,
    metadata: usize,
}

fn container(data: &mut &[u8]) -> Result<(Option<Size>, u8)> {
    if u64::from(le32(data, 4)?) + 8 != amount(data.len())?
        || take(data, 4)? != b"RIFF"
        || take(data, 8)?.get(4..) != Some(b"WEBP")
    {
        return Err(malformed());
    }
    let mut canvas = None;
    let mut flags = 0;
    if data.starts_with(b"VP8X") {
        let (_, info) = chunk(data)?;
        flags = byte(info, 0)?;
        if info.len() != 10 || flags & 0xc1 != 0 || le24(info, 1)? != 0 {
            return Err(malformed());
        }
        canvas = Some(Size::new(le24(info, 4)? + 1, le24(info, 7)? + 1)?);
    }
    Ok((canvas, flags))
}

fn bitstream<'a>(data: &mut &'a [u8], flags: u8) -> Result<Frame<'a>> {
    let payload = *data;
    let alpha = if data.starts_with(b"ALPH") {
        if flags & 16 == 0 {
            return Err(malformed());
        }
        Some(chunk(data)?.1)
    } else {
        None
    };
    let (id, body) = chunk(data)?;
    let (size, entropy) = match &id {
        b"VP8L" if alpha.is_none() => (lossless(body)?, body.get(5..)),
        b"VP8 " => {
            let size = lossy(body)?;
            let plane = match alpha {
                Some([mode, rest @ ..]) if mode & 0xe3 == 1 => Some(rest),
                Some([mode, rest @ ..])
                    if mode & 0xe3 == 0 && amount(rest.len())? == size.pixels() =>
                {
                    None
                }
                // The animation alpha flag applies across all frames.
                None if flags & 16 == 0 || flags & 2 != 0 => None,
                _ => return Err(malformed()),
            };
            (size, plane)
        }
        _ => return Err(malformed()),
    };
    let payload = payload
        .get(..payload.len() - data.len())
        .ok_or_else(malformed)?;
    Ok(Frame {
        size,
        lossless: &id == b"VP8L",
        payload,
        exif: None,
        icc: None,
        entropy,
        metadata: 0,
    })
}

pub fn parse(mut data: &[u8]) -> Result<Frame<'_>> {
    let (canvas, flags) = container(&mut data)?;
    if flags & 2 != 0 {
        return Err(malformed());
    }
    still(data, canvas, flags)
}

fn still(mut data: &[u8], canvas: Option<Size>, flags: u8) -> Result<Frame<'_>> {
    let before = data.len();
    let icc = if flags & 0x20 != 0 {
        let (id, body) = chunk(&mut data)?;
        if &id != b"ICCP" {
            return Err(malformed());
        }
        Some(body)
    } else {
        None
    };
    let frame = bitstream(&mut data, flags)?;
    if canvas.is_some_and(|c| c != frame.size) {
        return Err(malformed());
    }
    let mut exif = None;
    let mut xmp = false;
    while !data.is_empty() {
        let (id, body) = chunk(&mut data)?;
        match &id {
            b"EXIF" if flags & 8 != 0 && exif.is_none() => exif = Some(body),
            b"XMP " if flags & 4 != 0 && !xmp => xmp = true,
            _ => return Err(unsupported("unsupported or duplicate WebP chunk")),
        }
    }
    if exif.is_some() != (flags & 8 != 0) || xmp != (flags & 4 != 0) {
        return Err(malformed());
    }
    Ok(Frame {
        exif,
        icc,
        metadata: before - frame.payload.len(),
        ..frame
    })
}

fn table_budget(data: &[u8]) -> Result<u64> {
    // Without transforms, or with just subtract-green, the next bits select
    // colour cache and meta codes. The encoder also uses a single constant
    // predictor map (five one-symbol trees), followed by both bits clear.
    let first = byte(data, 0)?;
    if first.trailing_zeros() >= 3
        || first & 63 == 5
        || data.starts_with(&[0xcd, 0x55, 0x20, 0x22, 0x02])
    {
        return Ok(0);
    }
    // Otherwise a sparse meta image may address 65,536 groups even on a
    // tiny canvas. Charge for decoder table storage independently of area.
    // Each group has five trees. Long codes need at least 51 header bits
    // per tree for length 11, with up to 1,024 primary and 4,096 secondary
    // u16 entries (allow double secondary capacity plus group overhead).
    Ok(amount(data.len())?.min(65_536 * 5 * 6) * 3_200)
}

fn scratch(frame: &Frame<'_>) -> Result<u64> {
    let tables = frame.entropy.map(table_budget).transpose()?.unwrap_or(0);
    // image-webp reads the final VP8 partition into a growable Vec, then
    // copies it to a word array. Earlier partitions allocate from 24-bit
    // lengths *before* a short read fails. Their successful reads together
    // fit in the payload. Allow for one impossible claim as well.
    let partitions = if frame.lossless {
        0
    } else {
        amount(frame.payload.len())?
            .checked_mul(2)
            .and_then(|n| n.checked_add(1 << 24))
            .ok_or_else(overflow)?
    };
    frame
        .size
        .cost(24)?
        .checked_add(tables)
        .and_then(|n| n.checked_add(partitions))
        .ok_or_else(overflow)
}

pub fn inspect(job: &Job<'_>, data: &mut [u8]) -> Result<Header> {
    let mut chunks = &*data;
    let (canvas, flags) = container(&mut chunks)?;
    if flags & 2 != 0 {
        return animation::inspect(job, chunks, canvas.ok_or_else(malformed)?, flags);
    }
    let frame = still(chunks, canvas, flags)?;
    job.source_size(frame.size)?;
    job.metadata(frame.metadata)?;
    job.memory(scratch(&frame)?)?;
    let mut header = Header::new(Format::Webp, frame.size);
    if let Some(icc) = frame.icc {
        header.color.set_icc(icc)?;
    }
    if let Some(exif) = frame.exif {
        header.exif(exif)?;
    }
    if frame.lossless {
        // VP8L section 3 makes alpha_is_used a hint. image-webp uses it
        // (or VP8X's alpha flag) to choose RGB vs RGBA. Request all samples
        // in our private buffer so a false hint cannot discard transparency.
        let flags = if data.get(12..16) == Some(b"VP8X") {
            20
        } else {
            24
        };
        *data.get_mut(flags).ok_or_else(malformed)? |= 0x10;
    }
    Ok(header)
}
