//! Identify by content, validate container structure and bound work before
//! handing compressed pixels to a decoder. All still paths produce RGBA8.

mod bmp;
mod color;
mod heic;
mod jpeg;
mod png;
mod tiff;
pub mod webp;
mod zlib;

use std::io::Cursor;
use zune_png::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

use crate::{
    Result, animation,
    api::{Format, Playback},
    job::{Job, buffer, length, overflow},
    read::{at, malformed},
    transform::{Orientation, Size},
    unsupported,
};

pub struct Header {
    pub format: Format,
    pub size: Size,
    pub orientation: Orientation,
    pub playback: Playback,
    pub webp_animation: Option<webp::Animation>,
    pub exif: Option<Vec<u8>>,
    pub extra_pixels: u64,
    color: color::Color,
}

impl Header {
    pub const fn new(format: Format, size: Size) -> Self {
        Self {
            format,
            size,
            orientation: Orientation::Upright,
            playback: Playback::STILL,
            webp_animation: None,
            exif: None,
            extra_pixels: 0,
            color: color::Color::Srgb,
        }
    }

    fn exif(&mut self, data: &[u8]) -> Result<()> {
        if self.exif.is_some() {
            return Err(unsupported("conflicting EXIF records"));
        }
        let mut copy = data.strip_prefix(b"Exif\0\0").unwrap_or(data).to_vec();
        self.orientation = tiff::normalize_exif(&mut copy)?;
        self.exif = Some(copy);
        Ok(())
    }
}

pub fn identify(job: &Job<'_>, data: &mut [u8]) -> Result<Header> {
    let format = match &at(data, 0)? {
        b"\x89PNG" => Format::Png,
        b"II*\0" | b"MM\0*" => Format::Tiff,
        b"GIF8" => Format::Gif,
        b"RIFF" if data.get(8..12) == Some(b"WEBP") => Format::Webp,
        [0xff, 0xd8, 0xff, _] => Format::Jpeg,
        [b'B', b'M', _, _] => Format::Bmp,
        _ if data.get(4..8) == Some(b"ftyp") => Format::Heic,
        _ => return Err(unsupported("unknown image format")),
    };
    if !format.accepts(&job.source.media) {
        return Err(unsupported("content does not match the source media type"));
    }
    match format {
        Format::Gif => animation::inspect(job, data),
        Format::Png => png::inspect(job, data),
        Format::Jpeg => jpeg::inspect(job, data),
        Format::Tiff => tiff::inspect(job, data),
        Format::Bmp => bmp::inspect(job, data),
        Format::Webp => webp::inspect(job, data),
        Format::Heic => heic::inspect(job, data),
    }
}

fn options(job: &Job<'_>) -> Result<DecoderOptions> {
    let metadata = length(job.limits.max_metadata_bytes)?;
    Ok(DecoderOptions::default()
        .set_strict_mode(true)
        .set_use_unsafe(false)
        .set_num_threads(1)
        .set_max_width(length(u64::from(job.limits.max_width))?)
        .set_max_height(length(u64::from(job.limits.max_height))?)
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .jpeg_set_max_metadata_size(metadata)
        .png_set_confirm_crc(true)
        .png_set_strip_to_8bit(true)
        .png_set_add_alpha_channel(true)
        .inflate_set_limit(metadata))
}

pub fn still(job: &Job<'_>, header: &Header, data: &[u8]) -> Result<Vec<u8>> {
    job.stage("decoding")?;
    let size = header.size;
    let opts = options(job)?;
    let (raw, color) = match header.format {
        Format::Png => png::decode(job, data, opts)?,
        Format::Jpeg => jpeg::decode(job, data, opts, size)?,
        Format::Bmp => {
            let mut decoder = zune_bmp::BmpDecoder::new_with_options(ZCursor::new(data), opts);
            let raw = decoder.decode().map_err(|_error| malformed())?;
            (raw, decoder.colorspace().ok_or_else(malformed)?)
        }
        Format::Tiff => tiff::decode(data, opts, size)?,
        Format::Webp => webp_pixels(job, data, size)?,
        Format::Heic => (heic::decode(job, data, size)?, ColorSpace::RGBA),
        Format::Gif => return Err(malformed()),
    };
    job.check()?;
    let mut pixels = rgba(job, raw, color, size)?;
    header.color.normalize(job, size, &mut pixels)?;
    Ok(pixels)
}

fn webp_pixels(job: &Job<'_>, data: &[u8], size: Size) -> Result<(Vec<u8>, ColorSpace)> {
    let mut decoder =
        image_webp::WebPDecoder::new(Cursor::new(data)).map_err(|_error| malformed())?;
    decoder.set_memory_limit(length(job.limits.max_working_bytes)?);
    if decoder.is_animated() || decoder.dimensions() != (size.width, size.height) {
        return Err(malformed());
    }
    let color = if decoder.has_alpha() {
        ColorSpace::RGBA
    } else {
        ColorSpace::RGB
    };
    let mut raw = buffer(decoder.output_buffer_size().ok_or_else(overflow)?)?;
    decoder.read_image(&mut raw).map_err(|_error| malformed())?;
    Ok((raw, color))
}

fn rgba(job: &Job<'_>, mut raw: Vec<u8>, color: ColorSpace, size: Size) -> Result<Vec<u8>> {
    let step = color.num_components();
    if !matches!(
        color,
        ColorSpace::Luma | ColorSpace::LumaA | ColorSpace::RGB | ColorSpace::RGBA
    ) || raw.len() != length(size.cost(u64::try_from(step).map_err(|_error| overflow())?)?)?
    {
        return Err(unsupported(
            "unsupported channel layout or incomplete pixels",
        ));
    }
    if step == 4 {
        return Ok(raw);
    }
    let bytes = size.bytes()?;
    let extra = bytes.checked_sub(raw.len()).ok_or_else(overflow)?;
    raw.try_reserve_exact(extra).map_err(|_error| overflow())?;
    raw.resize(bytes, 0);
    // Expand backwards in place, preserving alpha from grayscale images.
    for (i, pixel) in (0..length(size.pixels())?).rev().enumerate() {
        if i % 16_384 == 0 {
            job.check()?;
        }
        let start = pixel * step;
        let values = match raw.get(start..start + step) {
            Some(&[v]) => [v, v, v, 255],
            Some(&[v, a]) => [v, v, v, a],
            Some(&[r, g, b]) => [r, g, b, 255],
            _ => return Err(malformed()),
        };
        raw.get_mut(pixel * 4..pixel * 4 + 4)
            .ok_or_else(malformed)?
            .copy_from_slice(&values);
    }
    Ok(raw)
}
