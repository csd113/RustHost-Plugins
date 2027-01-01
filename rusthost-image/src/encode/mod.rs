mod frame;

use crate::{
    Result,
    api::{Converted, Details, Encoding, Output, Playback},
    files::Pending,
    internal,
    job::{Job, amount, overflow},
    limit,
    transform::{Size, Transform},
};

use frame::Frame;

fn small(n: u32) -> Result<[u8; 3]> {
    let [a, b, c, 0] = n.to_le_bytes() else {
        return Err(overflow());
    };
    Ok([a, b, c])
}

fn dimensions(out: &mut Vec<u8>, size: Size) -> Result<()> {
    out.extend(small(size.width - 1)?);
    out.extend(small(size.height - 1)?);
    Ok(())
}

fn header(size: Size, plays: u16, alpha: bool, bytes: u64) -> Result<Vec<u8>> {
    let riff = u32::try_from(bytes.checked_sub(8).ok_or_else(overflow)?)
        .map_err(|_error| limit("animation exceeds the RIFF size limit"))?;
    let mut data = b"RIFF".to_vec();
    data.extend(riff.to_le_bytes());
    data.extend(b"WEBPVP8X\x0a\0\0\0");
    data.extend([if alpha { 0x12 } else { 2 }, 0, 0, 0]);
    dimensions(&mut data, size)?;
    data.extend(b"ANIM\x06\0\0\0\0\0\0\0");
    data.extend(plays.to_le_bytes());
    Ok(data)
}

fn append_frame(job: &Job<'_>, file: &mut Pending, size: Size, ms: u32, body: &[u8]) -> Result<()> {
    let n = u32::try_from(amount(body.len())? + 16).map_err(|_error| overflow())?;
    let mut head = b"ANMF".to_vec();
    head.extend(n.to_le_bytes());
    head.extend([0; 6]);
    dimensions(&mut head, size)?;
    head.extend(small(ms)?);
    // Full canvas, no blending. Source disposal was already performed.
    head.push(2);
    file.append(job, &head)?;
    file.append(job, body)
}

pub fn transparent(job: &Job<'_>, pixels: &[u8]) -> Result<bool> {
    for block in pixels.chunks(65_536) {
        job.check()?;
        if block.iter().skip(3).step_by(4).any(|&a| a != 255) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub struct Writer<'a> {
    pub transform: Transform,
    pub mode: Encoding,
    pub animation: Option<Playback>,
    pub exif: Option<&'a [u8]>,
}

impl Writer<'_> {
    pub fn write(&self, job: &Job<'_>, source: &crate::Source) -> Result<Converted> {
        let mut file = Pending::create(job)?;
        let size = self.transform.output;
        let animated = self.animation.is_some();
        let playback = self.animation.unwrap_or(Playback::STILL);
        let mut alpha = false;
        let mut count = 0u32;
        let mut encoded = Vec::new();
        if animated {
            file.append(job, &[0; 44])?;
        }
        source.frames(job, |canvas, ms| {
            job.check()?;
            // Validate the rest of a preview source before publication.
            if source.header.webp_animation.is_some() && !animated && count != 0 {
                return Ok(());
            }
            let pixels = self.transform.apply(job, canvas, !animated)?;
            let transparent = transparent(job, &pixels)?;
            alpha |= transparent && self.mode.format() != Output::Jpeg;
            let frame = Frame {
                size,
                pixels: &pixels,
                alpha: transparent,
                mode: self.mode,
                exif: self.exif,
            };
            if !animated {
                job.stage("encoding")?;
            }
            // An ALPH frame replaces a 30-byte RIFF/VP8X prefix with a
            // 24-byte ANMF header. The final write enforces the exact limit.
            let room = file
                .remaining(job)
                .saturating_add(if animated { 6 } else { 0 });
            frame.encode(job, &mut encoded, room)?;
            if !animated {
                job.stage("checking pixels")?;
            }
            let body = frame.validate(job, &encoded)?;
            if animated {
                append_frame(job, &mut file, size, ms, body)?;
            } else {
                file.append(job, &encoded)?;
            }
            count = count.checked_add(1).ok_or_else(overflow)?;
            Ok(())
        })?;
        if count != playback.frames {
            return Err(internal("wrong number of output frames"));
        }
        if animated {
            file.patch_header(&header(size, playback.play_count, alpha, file.written)?)?;
        }
        let format = self.mode.format();
        let bytes = file.publish(job, format)?;
        Ok(Converted {
            format,
            lossless: self.mode.lossless(),
            exif_retained: self.exif.is_some(),
            image: Details {
                size,
                bytes,
                alpha,
                playback,
            },
        })
    }
}
