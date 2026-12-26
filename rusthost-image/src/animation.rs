//! GIF has rectangular updates and disposal instructions. Emit the visible
//! canvas *before* disposal and let WebP replace the entire preceding frame.

use gif::{DecodeOptions, DisposalMethod, Frame, MemoryLimit};
use std::num::NonZeroU64;

use crate::{
    Result,
    api::{Format, Playback},
    decode::Header,
    job::{Job, buffer, length, overflow},
    limit,
    read::{at, byte, le16, malformed, next, take},
    transform::Size,
    unsupported,
};

fn palette(data: &mut &[u8], flags: u8) -> Result<()> {
    if flags & 0x80 != 0 {
        take(data, 6 << (flags & 7))?;
    }
    Ok(())
}

fn blocks(job: &Job<'_>, data: &mut &[u8]) -> Result<()> {
    loop {
        let n = next(data)?;
        if n == 0 {
            return Ok(());
        }
        take(data, usize::from(n))?;
        job.check()?;
    }
}

fn application(job: &Job<'_>, data: &mut &[u8], repeats: &mut Option<u16>) -> Result<()> {
    if next(data)? != 11 {
        return Err(malformed());
    }
    match take(data, 11)? {
        b"NETSCAPE2.0" | b"ANIMEXTS1.0" => {
            let [3, 1, lo, hi, 0] = at(take(data, 5)?, 0)? else {
                return Err(malformed());
            };
            if repeats.replace(u16::from_le_bytes([lo, hi])).is_some() {
                return Err(unsupported("multiple GIF loop extensions"));
            }
            Ok(())
        }
        b"ICCRGBG1012" => Err(unsupported("GIF colour profiles are not supported")),
        _ => blocks(job, data),
    }
}

fn rectangle(job: &Job<'_>, data: &mut &[u8], size: Size) -> Result<()> {
    let desc = take(data, 9)?;
    let width = u32::from(le16(desc, 4)?);
    let height = u32::from(le16(desc, 6)?);
    if width == 0
        || height == 0
        || u32::from(le16(desc, 0)?) + width > size.width
        || u32::from(le16(desc, 2)?) + height > size.height
    {
        return Err(unsupported("GIF frame outside canvas"));
    }
    let flags = byte(desc, 8)?;
    if flags & 0x18 != 0 {
        return Err(malformed());
    }
    palette(data, flags)?;
    if !(2..=8).contains(&next(data)?) || byte(data, 0)? == 0 {
        return Err(malformed());
    }
    blocks(job, data)
}

pub fn inspect(job: &Job<'_>, mut data: &[u8]) -> Result<Header> {
    let screen = take(&mut data, 13)?;
    if !matches!(&at(screen, 0)?, b"GIF87a" | b"GIF89a") {
        return Err(malformed());
    }
    let size = Size::new(le16(screen, 6)?.into(), le16(screen, 8)?.into())?;
    job.source_size(size)?;
    palette(&mut data, byte(screen, 10)?)?;
    let mut delay = None;
    let mut repeats = None;
    let mut frames = 0_u32;
    let mut duration = 0_u64;
    loop {
        job.check()?;
        let start = data.len();
        match next(&mut data)? {
            0x21 => {
                match next(&mut data)? {
                    0xf9 => {
                        let [4, flags, lo, hi, _, 0] = at(take(&mut data, 6)?, 0)? else {
                            return Err(malformed());
                        };
                        if flags & 0xf2 != 0 || delay.is_some() {
                            return Err(unsupported("unsupported GIF frame control"));
                        }
                        delay = Some(u16::from_le_bytes([lo, hi]));
                    }
                    0xff => application(job, &mut data, &mut repeats)?,
                    0xfe => blocks(job, &mut data)?,
                    _ => return Err(unsupported("unsupported GIF extension")),
                }
                job.metadata(start - data.len())?;
            }
            0x2c => {
                frames = frames.checked_add(1).ok_or_else(overflow)?;
                duration += 10 * u64::from(delay.take().unwrap_or(0));
                if frames > job.limits.max_frames || duration > job.limits.max_duration_ms {
                    return Err(limit("GIF frame or duration limit exceeded"));
                }
                job.total(
                    size.pixels()
                        .checked_mul(u64::from(frames))
                        .ok_or_else(overflow)?,
                )?;
                rectangle(job, &mut data, size)?;
            }
            0x3b if data.is_empty() && frames > 0 && delay.is_none() => break,
            _ => return Err(malformed()),
        }
    }
    let mut header = Header::new(Format::Gif, size);
    if frames > 1 {
        // The extension counts *repeats*. WebP counts complete playbacks.
        let play_count = match repeats {
            None => 1,
            Some(0) => 0,
            Some(n) => n
                .checked_add(1)
                .ok_or_else(|| unsupported("GIF playback count cannot be represented in WebP"))?,
        };
        header.playback = Playback {
            frames,
            duration_ms: duration,
            play_count,
        };
    }
    Ok(header)
}

fn draw(
    job: &Job<'_>,
    size: Size,
    canvas: &mut [u8],
    frame: &Frame<'_>,
    palette: &[u8],
    clear: bool,
) -> Result<()> {
    let width = usize::from(frame.width);
    if width == 0 || frame.buffer.len() != width * usize::from(frame.height) {
        return Err(malformed());
    }
    for (y, row) in (0..frame.height).zip(frame.buffer.chunks_exact(width)) {
        job.check()?;
        let start = size.offset(frame.left.into(), u32::from(frame.top) + u32::from(y))?;
        let dest = canvas
            .get_mut(start..start + width * 4)
            .ok_or_else(malformed)?;
        if clear {
            dest.fill(0);
            continue;
        }
        for (&index, pixel) in row.iter().zip(dest.as_chunks_mut::<4>().0) {
            if Some(index) == frame.transparent {
                continue;
            }
            let [r, g, b] = at(palette, usize::from(index) * 3)?;
            pixel.copy_from_slice(&[r, g, b, 255]);
        }
    }
    Ok(())
}

pub fn visit(
    job: &Job<'_>,
    header: &Header,
    data: &[u8],
    mut emit: impl FnMut(&[u8], u32) -> Result<()>,
) -> Result<()> {
    job.stage("decoding")?;
    let size = header.size;
    let mut options = DecodeOptions::new();
    options.check_frame_consistency(true);
    options.check_lzw_end_code(true);
    options.set_memory_limit(MemoryLimit::Bytes(
        NonZeroU64::new(size.cost(4)?.max(4096)).ok_or_else(overflow)?,
    ));
    let mut decoder = options.read_info(data).map_err(|_error| malformed())?;
    let global = decoder.global_palette().unwrap_or_default().to_vec();
    let mut canvas = buffer(size.bytes()?)?;
    let mut saved = Vec::new();
    let frames = header.playback.frames;
    let mut elapsed = 0u64;
    let interval = frames.div_ceil(100);
    for i in 1..=frames {
        job.check()?;
        decoder
            .read_next_frame()
            .map_err(|_error| malformed())?
            .ok_or_else(malformed)?;
        // The pixel buffer can fill before the final LZW code, including
        // when the code straddles sub-blocks. Drain to DataEnd and require
        // exactly the declared number of pixels before using this frame.
        if decoder
            .fill_buffer(&mut [0])
            .map_err(|_error| malformed())?
        {
            return Err(malformed());
        }
        let frame = decoder.current_frame_info().ok_or_else(malformed)?;
        let palette = frame.palette.as_deref().unwrap_or(&global);
        if frame
            .transparent
            .is_some_and(|i| usize::from(i) >= palette.len() / 3)
        {
            return Err(malformed());
        }
        if frame.dispose == DisposalMethod::Previous {
            if saved.is_empty() {
                saved = buffer(length(size.cost(4)?)?)?;
            }
            saved.copy_from_slice(&canvas);
        }
        draw(job, size, &mut canvas, frame, palette, false)?;
        let ms = u32::from(frame.delay) * 10;
        elapsed += u64::from(ms);
        emit(&canvas, ms)?;
        match frame.dispose {
            DisposalMethod::Any | DisposalMethod::Keep => (),
            DisposalMethod::Previous => std::mem::swap(&mut saved, &mut canvas),
            DisposalMethod::Background => draw(job, size, &mut canvas, frame, palette, true)?,
        }
        if frames > 1 && (i % interval == 0 || i == frames) {
            job.call
                .progress("processing frames", Some(f64::from(i) / f64::from(frames)));
        }
    }
    if decoder
        .read_next_frame()
        .map_err(|_error| malformed())?
        .is_some()
        || frames > 1 && elapsed != header.playback.duration_ms
    {
        return Err(malformed());
    }
    job.check()
}
