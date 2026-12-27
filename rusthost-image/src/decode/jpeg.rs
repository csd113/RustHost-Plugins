use std::time::Instant;
use zune_jpeg::{JpegDecoder, ScanlineReadStatus, ScanlineStatus};
use zune_png::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

use super::Header;
use crate::{
    Result,
    api::Format,
    job::{Job, buffer, length, overflow},
    read::{at, byte, malformed, next, take},
    transform::Size,
    unsupported,
};

struct Profiles<'a> {
    exif: Option<&'a [u8]>,
    icc: Vec<Option<&'a [u8]>>,
}

impl<'a> Profiles<'a> {
    fn add(&mut self, marker: u8, data: &'a [u8]) -> Result<()> {
        if marker == 0xe1 && data.starts_with(b"Exif\0\0") && self.exif.replace(data).is_some() {
            return Err(unsupported("duplicate EXIF record"));
        }
        if marker == 0xe2 {
            if data.starts_with(b"MPF\0") {
                return Err(unsupported("multi-picture JPEG is not supported"));
            }
            if let Some(chunk) = data.strip_prefix(b"ICC_PROFILE\0") {
                let [seq, total, body @ ..] = chunk else {
                    return Err(malformed());
                };
                if *seq == 0 || *seq > *total || body.is_empty() {
                    return Err(malformed());
                }
                if self.icc.is_empty() {
                    self.icc.resize(usize::from(*total), None);
                }
                let index = usize::from(*seq - 1);
                if self.icc.len() != usize::from(*total)
                    || self
                        .icc
                        .get_mut(index)
                        .ok_or_else(malformed)?
                        .replace(body)
                        .is_some()
                {
                    return Err(malformed());
                }
            }
        }
        Ok(())
    }
}

// Skip entropy data, treating byte stuffing and restart markers as part of
// the scan. Inspect later headers too, including between progressive scans.
fn marker(job: &Job<'_>, data: &mut &[u8], entropy: bool) -> Result<u8> {
    loop {
        if entropy {
            while data.first() != Some(&0xff) {
                if data.is_empty() {
                    return Err(malformed());
                }
                job.check()?;
                let block = data.get(..65_536).unwrap_or(data);
                let n = block.iter().position(|&b| b == 0xff).unwrap_or(block.len());
                take(data, n)?;
            }
        }
        if next(data)? != 0xff {
            return Err(malformed());
        }
        let mut id = next(data)?;
        while id == 0xff {
            id = next(data)?;
        }
        if !entropy || !matches!(id, 0 | 0xd0..=0xd7) {
            return Ok(id);
        }
    }
}

pub fn inspect(job: &Job<'_>, mut data: &[u8]) -> Result<Header> {
    take(&mut data, 2)?;
    let mut profiles = Profiles {
        exif: None,
        icc: Vec::new(),
    };
    let mut size = None;
    let mut scans = 0;
    let mut entropy = false;
    loop {
        job.check()?;
        let id = marker(job, &mut data, entropy)?;
        if id == 0xd9 {
            if !data.is_empty() || scans == 0 {
                return Err(malformed());
            }
            break;
        }
        let n = u16::from_be_bytes(at(take(&mut data, 2)?, 0)?);
        let body = take(
            &mut data,
            usize::from(n.checked_sub(2).ok_or_else(malformed)?),
        )?;
        entropy = id == 0xda;
        match id {
            0xc0..=0xc2 => {
                if size.is_some() || byte(body, 0)? != 8 || !matches!(byte(body, 5)?, 1 | 3) {
                    return Err(unsupported(
                        "expected a single 8-bit grayscale or colour JPEG",
                    ));
                }
                let canvas = Size::new(
                    u16::from_be_bytes(at(body, 3)?).into(),
                    u16::from_be_bytes(at(body, 1)?).into(),
                )?;
                job.source_size(canvas)?;
                size = Some(canvas);
            }
            0xda => {
                if size.is_none() {
                    return Err(malformed());
                }
                scans += 1;
                if scans > 64 {
                    return Err(unsupported("too many JPEG scans"));
                }
            }
            0xe0..=0xef | 0xfe => {
                job.metadata(usize::from(n) + 2)?;
                profiles.add(id, body)?;
            }
            0xc4 | 0xdb | 0xdd => (),
            _ => return Err(unsupported("unsupported JPEG marker")),
        }
    }
    let mut header = Header::new(Format::Jpeg, size.ok_or_else(malformed)?);
    if let Some(exif) = profiles.exif {
        header.exif(exif)?;
    }
    if !profiles.icc.is_empty() {
        let mut profile = Vec::new();
        for chunk in profiles.icc {
            profile.extend_from_slice(chunk.ok_or_else(malformed)?);
        }
        header.color.set_icc(&profile)?;
    }
    Ok(header)
}

pub fn decode(
    job: &Job<'_>,
    data: &[u8],
    opts: DecoderOptions,
    size: Size,
) -> Result<(Vec<u8>, ColorSpace)> {
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), opts);
    let deadline = Instant::now().checked_add(job.call.remaining());
    decoder.set_cancel(move || deadline.is_some_and(|end| Instant::now() >= end));
    let mut rows = decoder.scanline_output();
    if rows.start().map_err(|_error| malformed())? != ScanlineStatus::Ready {
        return Err(malformed());
    }
    let stride = rows.output_row_bytes().ok_or_else(malformed)?;
    let height = length(u64::from(size.height))?;
    if stride == 0 || stride > size.stride()? || rows.output_height() != Some(height) {
        return Err(malformed());
    }
    let mut raw = buffer(stride.checked_mul(height).ok_or_else(overflow)?)?;
    // A successful read can return just one MCU stripe, even if more
    // output space and the whole compressed file are available.
    let mut rest = raw.as_mut_slice();
    let block_size = stride.checked_mul(32).ok_or_else(overflow)?;
    while !rest.is_empty() {
        job.check()?;
        let (block, _) = rest.split_at_mut(rest.len().min(block_size));
        let ScanlineReadStatus::RowsProcessed { rows: count } = rows
            .read_scanlines(block, stride)
            .map_err(|_error| malformed())?
        else {
            return Err(malformed());
        };
        if count == 0 || count > block.len() / stride {
            return Err(malformed());
        }
        rest = rest.get_mut(count * stride..).ok_or_else(malformed)?;
    }
    if rows.finish().map_err(|_error| malformed())? != ScanlineStatus::Complete {
        return Err(malformed());
    }
    drop(rows);
    Ok((raw, decoder.output_colorspace().ok_or_else(malformed)?))
}
