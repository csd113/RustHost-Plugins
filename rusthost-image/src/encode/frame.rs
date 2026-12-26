//! One bounded frame. The codecs also allocate private scratch buffers,
//! accounted for separately by the admission checks in job.rs.

use image_webp::{ColorType, EncoderParams, WebPDecoder, WebPEncoder};
use std::io::{self, Cursor, Write};
use zune_png::{
    PngDecoder, PngEncoder,
    zune_core::{
        bit_depth::BitDepth,
        bytestream::ZCursor,
        colorspace::ColorSpace,
        options::{DecoderOptions, EncoderOptions},
    },
};

use crate::{
    Result,
    api::Encoding,
    decode::webp,
    internal, invalid,
    job::{Job, amount, buffer, length, overflow},
    limit,
    transform::Size,
};

struct Sink<'a> {
    job: &'a Job<'a>,
    data: &'a mut Vec<u8>,
    max: u64,
    exceeded: bool,
}

impl Write for Sink<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.job.call.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let len = self
            .data
            .len()
            .checked_add(bytes.len())
            .and_then(|n| u64::try_from(n).ok());
        if len.is_none_or(|n| n > self.max) || self.data.try_reserve(bytes.len()).is_err() {
            self.exceeded = true;
            return Err(io::Error::other("frame too large"));
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn failed() -> rusthost_plugin::protocol::CallError {
    internal("image encoding or output validation failed")
}

fn rgb(job: &Job<'_>, pixels: &[u8], background: Option<[u8; 3]>) -> Result<Vec<u8>> {
    let mut out = buffer(pixels.len() / 4 * 3)?;
    for (i, (to, from)) in out
        .as_chunks_mut::<3>()
        .0
        .iter_mut()
        .zip(pixels.as_chunks::<4>().0)
        .enumerate()
    {
        if i % 16_384 == 0 {
            job.check()?;
        }
        let [r, g, b, a] = *from;
        let alpha = u32::from(a);
        if let Some(bg) = background {
            for ((dest, c), base) in to.iter_mut().zip([r, g, b]).zip(bg) {
                let sum = u32::from(c) * alpha + u32::from(base) * (255 - alpha) + 127;
                *dest = u8::try_from(sum / 255).map_err(|_error| overflow())?;
            }
        } else {
            to.copy_from_slice(&[r, g, b]);
        }
    }
    Ok(out)
}

pub struct Frame<'a> {
    pub size: Size,
    pub pixels: &'a [u8],
    pub alpha: bool,
    pub mode: Encoding,
    pub exif: Option<&'a [u8]>,
}

impl Frame<'_> {
    pub fn encode(&self, job: &Job<'_>, data: &mut Vec<u8>, max: u64) -> Result<()> {
        if self.pixels.len() != self.size.bytes()? {
            return Err(failed());
        }
        if self
            .exif
            .is_some_and(|e| u64::try_from(e.len()).is_ok_and(|n| n > max))
        {
            return Err(limit("EXIF exceeds the output budget"));
        }
        data.clear();
        let mut sink = Sink {
            job,
            data,
            max,
            exceeded: false,
        };
        let result = match self.mode {
            Encoding::Webp { quality } => self.webp(job, &mut sink, quality),
            Encoding::Jpeg {
                quality,
                background,
            } => self.jpeg(job, &mut sink, quality, background),
            Encoding::Png => self.png(&mut sink),
        };
        job.check()?;
        if sink.exceeded {
            return Err(limit("encoded image exceeds the output budget"));
        }
        result
    }

    fn webp(&self, job: &Job<'_>, sink: &mut Sink<'_>, quality: Option<u8>) -> Result<()> {
        let mut encoder = WebPEncoder::new(sink);
        if let Some(data) = self.exif {
            encoder.set_exif_metadata(data.to_vec());
        }
        if let Some(quality) = quality {
            let mut options = EncoderParams::default();
            options.use_lossy = true;
            options.lossy_quality = quality;
            encoder.set_params(options);
        }
        let opaque;
        let (bytes, channels) = if self.alpha {
            (self.pixels, ColorType::Rgba8)
        } else {
            opaque = rgb(job, self.pixels, None)?;
            (opaque.as_slice(), ColorType::Rgb8)
        };
        encoder
            .encode(bytes, self.size.width, self.size.height, channels)
            .map_err(|_error| failed())
    }

    fn jpeg(
        &self,
        job: &Job<'_>,
        sink: &mut Sink<'_>,
        quality: u8,
        background: Option<[u8; 3]>,
    ) -> Result<()> {
        if self.alpha && background.is_none() {
            return Err(invalid(
                "transparent JPEG output requires a background colour",
            ));
        }
        let mut encoder = jpeg_encoder::Encoder::new(sink, quality);
        if let Some(data) = self.exif {
            encoder
                .add_exif_metadata(data)
                .map_err(|_error| invalid("EXIF is too large for JPEG"))?;
        }
        let values;
        let (bytes, channels) = if self.alpha {
            values = rgb(job, self.pixels, background)?;
            (values.as_slice(), jpeg_encoder::ColorType::Rgb)
        } else {
            (self.pixels, jpeg_encoder::ColorType::Rgba)
        };
        let w = u16::try_from(self.size.width).map_err(|_error| overflow())?;
        let h = u16::try_from(self.size.height).map_err(|_error| overflow())?;
        encoder
            .encode(bytes, w, h, channels)
            .map_err(|_error| failed())
    }

    fn png(&self, sink: &mut Sink<'_>) -> Result<()> {
        let options = EncoderOptions::new(
            length(self.size.width.into())?,
            length(self.size.height.into())?,
            ColorSpace::RGBA,
            BitDepth::Eight,
        );
        let mut encoder = PngEncoder::new(self.pixels, options);
        if let Some(exif) = self.exif {
            encoder.add_exif_segment(exif);
        }
        encoder.encode(sink).map_err(|_error| failed())?;
        Ok(())
    }

    pub fn validate<'a>(&self, job: &Job<'_>, data: &'a [u8]) -> Result<&'a [u8]> {
        job.check()?;
        let width = length(self.size.width.into())?;
        let height = length(self.size.height.into())?;
        let opts = DecoderOptions::default()
            .set_use_unsafe(false)
            .set_num_threads(1)
            .set_strict_mode(true)
            .set_max_width(width)
            .set_max_height(height);
        match self.mode {
            Encoding::Webp { quality } => {
                let frame = webp::parse(data).map_err(|_error| failed())?;
                if frame.lossless != quality.is_none()
                    || frame.size != self.size
                    || frame.exif != self.exif
                {
                    return Err(failed());
                }
                let mut decoder = WebPDecoder::new(Cursor::new(data)).map_err(|_error| failed())?;
                if decoder.has_alpha() != self.alpha {
                    return Err(failed());
                }
                let mut verified = buffer(decoder.output_buffer_size().ok_or_else(failed)?)?;
                decoder
                    .read_image(&mut verified)
                    .map_err(|_error| failed())?;
                let channels = if self.alpha { 4 } else { 3 };
                if amount(verified.len())? != self.size.cost(channels)? {
                    return Err(failed());
                }
                job.check()?;
                if frame.lossless || self.alpha {
                    let step = length(channels)?;
                    for (block, src) in verified
                        .chunks(step * 16_384)
                        .zip(self.pixels.chunks(65_536))
                    {
                        job.check()?;
                        if block.chunks_exact(step).zip(src.as_chunks::<4>().0).any(
                            |(out, pixel)| {
                                if frame.lossless {
                                    !pixel.starts_with(out)
                                } else {
                                    out.last() != pixel.last()
                                }
                            },
                        ) {
                            return Err(failed());
                        }
                    }
                }
                Ok(frame.payload)
            }
            Encoding::Png => {
                let mut decoder = PngDecoder::new_with_options(ZCursor::new(data), opts);
                if !data.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
                    || decoder.decode_raw().map_err(|_error| failed())? != self.pixels
                    || decoder.dimensions() != Some((width, height))
                {
                    return Err(failed());
                }
                Ok(data)
            }
            Encoding::Jpeg {
                quality: _,
                background: _,
            } => {
                let mut decoder =
                    zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), opts);
                if !data.ends_with(&[0xff, 0xd9])
                    || decoder.decode().map_err(|_error| failed())?.is_empty()
                    || decoder.dimensions() != Some((width, height))
                {
                    return Err(failed());
                }
                Ok(data)
            }
        }
    }
}
