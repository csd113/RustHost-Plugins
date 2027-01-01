//! Preflight every nested bitstream, then decode one rectangle at a time.
//! Keep disposal local to that rectangle even when the next blend spans
//! the full canvas (image-webp 0.2.5 clears the entire canvas in that case).

use super::{Header, bitstream, chunk, container, scratch};
use crate::{
    Result,
    api::{Format, Playback},
    decode::{rgba, webp_pixels},
    job::{Job, buffer, overflow},
    limit,
    read::{at, byte, le16, le24, malformed, take},
    transform::Size,
    unsupported,
};

pub struct Animation {
    pub scratch: u64,
}

struct Update<'a> {
    x: u32,
    y: u32,
    size: Size,
    delay: u32,
    blend: bool,
    dispose: bool,
    dimensions: [u8; 6],
    payload: &'a [u8],
}

impl<'a> Update<'a> {
    fn parse(mut data: &'a [u8], canvas: Size) -> Result<Self> {
        let info = take(&mut data, 16)?;
        // Coordinates are 24-bit values in units of two pixels.
        let x = le24(info, 0)? * 2;
        let y = le24(info, 3)? * 2;
        let size = Size::new(le24(info, 6)? + 1, le24(info, 9)? + 1)?;
        let flags = byte(info, 15)?;
        if flags & !3 != 0 || x + size.width > canvas.width || y + size.height > canvas.height {
            return Err(malformed());
        }
        Ok(Self {
            x,
            y,
            size,
            delay: le24(info, 12)?,
            blend: flags & 2 == 0,
            dispose: flags & 1 != 0,
            dimensions: at(info, 6)?,
            payload: data,
        })
    }

    fn decode(&self, job: &Job<'_>, header: &Header) -> Result<Vec<u8>> {
        // Wrap only the validated image chunks. Force RGBA for VP8L even
        // when its optional alpha hint is false. VP8 needs a real ALPH plane.
        let alpha = !self.payload.starts_with(b"VP8 ");
        let len = self.payload.len().checked_add(30).ok_or_else(overflow)?;
        let riff = u32::try_from(len - 8).map_err(|_error| overflow())?;
        let mut data = Vec::new();
        data.try_reserve_exact(len).map_err(|_error| overflow())?;
        data.extend(b"RIFF");
        data.extend(riff.to_le_bytes());
        data.extend(b"WEBPVP8X\x0a\0\0\0");
        data.extend([if alpha { 16 } else { 0 }, 0, 0, 0]);
        data.extend(self.dimensions);
        data.extend(self.payload);
        let (raw, color) = webp_pixels(job, &data, self.size)?;
        let mut pixels = rgba(job, raw, color, self.size)?;
        header.color.normalize(job, self.size, &mut pixels)?;
        Ok(pixels)
    }

    fn draw(
        &self,
        job: &Job<'_>,
        size: Size,
        canvas: &mut [u8],
        pixels: Option<&[u8]>,
    ) -> Result<()> {
        let stride = self.size.stride()?;
        for y in 0..self.size.height {
            job.check()?;
            let start = size.offset(self.x, self.y + y)?;
            let row = canvas
                .get_mut(start..start + stride)
                .ok_or_else(malformed)?;
            let Some(pixels) = pixels else {
                row.fill(0);
                continue;
            };
            let offset = self.size.offset(0, y)?;
            let src = pixels.get(offset..offset + stride).ok_or_else(malformed)?;
            if self.blend {
                for (dst, src) in row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                {
                    *dst = over(*src, *dst)?;
                }
            } else {
                row.copy_from_slice(src);
            }
        }
        Ok(())
    }
}

// Straight-alpha source-over in eight-bit sRGB. Keep the coverage weights
// scaled by 255 until the final rounding, including for translucent canvases.
fn over(src: [u8; 4], dst: [u8; 4]) -> Result<[u8; 4]> {
    let [r, g, b, a] = src;
    let [red, green, blue, alpha] = dst;
    if a == 0 {
        return Ok(dst);
    }
    if a == 255 || alpha == 0 {
        return Ok(src);
    }
    let front = u32::from(a) * 255;
    let back = u32::from(alpha) * (255 - u32::from(a));
    let weight = front + back;
    let channel = |s: u8, d: u8| {
        u8::try_from((u32::from(s) * front + u32::from(d) * back + weight / 2) / weight)
            .map_err(|_error| overflow())
    };
    Ok([
        channel(r, red)?,
        channel(g, green)?,
        channel(b, blue)?,
        u8::try_from((weight + 127) / 255).map_err(|_error| overflow())?,
    ])
}

pub(super) fn inspect(job: &Job<'_>, mut data: &[u8], size: Size, flags: u8) -> Result<Header> {
    job.source_size(size)?;
    if size.pixels() > u64::from(u32::MAX) {
        return Err(malformed());
    }
    let mut header = Header::new(Format::Webp, size);
    let mut playback = Playback {
        frames: 0,
        duration_ms: 0,
        play_count: 0,
    };
    let mut started = false;
    let mut metadata = flags & 0x2c;
    let mut peak = 0;
    while !data.is_empty() {
        job.check()?;
        let before = data.len();
        let (id, body) = chunk(&mut data)?;
        match &id {
            b"ANIM" if !started && body.len() == 6 => {
                // As in browser playback, ignore the optional background
                // hint and start and dispose to transparent black.
                playback.play_count = le16(body, 4)?;
                started = true;
            }
            b"ANMF" if started => {
                let update = Update::parse(body, size)?;
                playback.frames = playback.frames.checked_add(1).ok_or_else(overflow)?;
                playback.duration_ms += u64::from(update.delay);
                if playback.frames > job.limits.max_frames
                    || playback.duration_ms > job.limits.max_duration_ms
                {
                    return Err(limit("WebP frame or duration limit exceeded"));
                }
                job.total(
                    size.pixels()
                        .checked_mul(u64::from(playback.frames))
                        .ok_or_else(overflow)?,
                )?;
                let mut payload = update.payload;
                let frame = bitstream(&mut payload, flags)?;
                if !payload.is_empty() || frame.size != update.size {
                    return Err(malformed());
                }
                peak = peak.max(scratch(&frame)?);
            }
            b"ICCP" if !started && metadata & 32 != 0 => {
                job.metadata(before - data.len())?;
                header.color.set_icc(body)?;
                metadata &= !32;
            }
            b"EXIF" if metadata & 8 != 0 => {
                job.metadata(before - data.len())?;
                header.exif(body)?;
                metadata &= !8;
            }
            b"XMP " if metadata & 4 != 0 => {
                job.metadata(before - data.len())?;
                metadata &= !4;
            }
            _ => {
                return Err(unsupported(
                    "unsupported, misplaced or duplicate WebP animation chunk",
                ));
            }
        }
    }
    if playback.frames == 0 || metadata != 0 {
        return Err(malformed());
    }
    let scratch = peak.checked_add(size.cost(4)?).ok_or_else(overflow)?;
    job.memory(scratch)?;
    header.webp_animation = Some(Animation { scratch });
    header.playback = playback;
    Ok(header)
}

pub fn visit(
    job: &Job<'_>,
    header: &Header,
    mut data: &[u8],
    mut emit: impl FnMut(&[u8], u32) -> Result<()>,
) -> Result<()> {
    job.stage("decoding")?;
    container(&mut data)?;
    let mut canvas = buffer(header.size.bytes()?)?;
    let frames = header.playback.frames;
    let interval = frames.div_ceil(100);
    let mut count = 0;
    while !data.is_empty() {
        job.check()?;
        let (id, body) = chunk(&mut data)?;
        if &id != b"ANMF" {
            continue;
        }
        let update = Update::parse(body, header.size)?;
        let pixels = update.decode(job, header)?;
        update.draw(job, header.size, &mut canvas, Some(&pixels))?;
        drop(pixels);
        emit(&canvas, update.delay)?;
        if update.dispose {
            update.draw(job, header.size, &mut canvas, None)?;
        }
        count += 1;
        if count % interval == 0 || count == frames {
            job.call.progress(
                "processing frames",
                Some(f64::from(count) / f64::from(frames)),
            );
        }
    }
    if count != frames {
        return Err(malformed());
    }
    job.check()
}
