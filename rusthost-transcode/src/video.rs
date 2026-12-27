//! Decode in presentation order. Apply the display matrix once, as part of
//! scaling the three 8-bit 4:2:0 planes to a square-pixel output.

use oxideav_core::{
    ColorSignal, Decoder, Error, ExecutionContext, Frame, Packet, PixelFormat, RuntimeContext,
    StreamInfo, VideoFrame, VideoPlane,
};
use oxideav_h264::h264_decoder::H264CodecDecoder;

use crate::{
    job::{Job, Result, decode_error, invalid, unsupported},
    media::{self, Video},
};

#[derive(Clone, Copy)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub fn fit(source: Video, max_width: Option<u32>, max_height: Option<u32>) -> Result<Self> {
        let (w, h) = if source.rotation % 180 == 0 {
            (source.width, source.height)
        } else {
            (source.height, source.width)
        };
        let w = w.min(max_width.unwrap_or(w));
        let h = h.min(max_height.unwrap_or(h));
        let (x, y) = (source.display_width, source.display_height);
        // Source dimensions are bounded to 2048 and display values to 65535.
        // Round the non-limiting axis to the nearest even sample grid.
        let (width, height) = if w * y <= h * x {
            let width = w & !1;
            (width, ((width * y + x) / (2 * x) * 2).min(h & !1))
        } else {
            let height = h & !1;
            (((height * x + y) / (2 * y) * 2).min(w & !1), height)
        };
        if width < 16 || height < 16 {
            return Err(invalid(
                "Requested display box is too small for this aspect ratio",
            ));
        }
        Ok(Self { width, height })
    }
}

enum Pictures {
    Avc(Box<H264CodecDecoder>),
    Other(Box<dyn Decoder>),
}

impl Pictures {
    fn decoder(&mut self) -> &mut dyn Decoder {
        match self {
            Self::Avc(d) => d.as_mut(),
            Self::Other(d) => d.as_mut(),
        }
    }
}

pub struct VideoDecoder {
    source: Video,
    pictures: Pictures,
    scales: Option<(Scale, Scale)>,
    last: Option<i64>,
    pub frames: u32,
}

fn damaged() -> rusthost_plugin::protocol::CallError {
    unsupported("Incomplete video, unexpected pixel layout or invalid frame timing")
}

impl VideoDecoder {
    pub fn new(
        job: &Job<'_>,
        ctx: &RuntimeContext,
        stream: &StreamInfo,
        source: Video,
        size: Size,
    ) -> Result<Self> {
        let pictures = if source.codec == "h264" {
            // The registry erases the diagnostic for concealed slice failures.
            // Retain the concrete decoder so a partial picture fails the job.
            let mut avc = Box::new(H264CodecDecoder::new(stream.params.codec_id.clone()));
            avc.consume_extradata(&stream.params.extradata)
                .map_err(decode_error)?;
            avc.set_execution_context(&ExecutionContext::serial());
            Pictures::Avc(avc)
        } else {
            Pictures::Other(media::decoder(job, ctx, stream)?)
        };
        let scales =
            if source.rotation == 0 && source.width == size.width && source.height == size.height {
                None
            } else {
                Some((Scale::new(source, size, 1)?, Scale::new(source, size, 2)?))
            };
        Ok(Self {
            source,
            pictures,
            scales,
            last: None,
            frames: 0,
        })
    }

    pub fn feed(
        &mut self,
        job: &Job<'_>,
        packet: Option<&Packet>,
        mut accept: impl FnMut(VideoFrame, ColorSignal) -> Result<()>,
    ) -> Result<()> {
        job.check()?;
        if let Some(p) = packet {
            self.pictures
                .decoder()
                .send_packet(p)
                .map_err(decode_error)?;
        } else {
            self.pictures.decoder().flush().map_err(decode_error)?;
        }
        loop {
            job.check()?;
            if matches!(&self.pictures, Pictures::Avc(d) if d.decode_error_count() != 0) {
                return Err(damaged());
            }
            let mut frame = match self.pictures.decoder().receive_frame() {
                Ok(Frame::Video(frame)) => frame,
                Ok(_) => return Err(damaged()),
                Err(Error::NeedMore | Error::Eof) => break,
                Err(e) => return Err(decode_error(e)),
            };
            let params = self
                .pictures
                .decoder()
                .output_params()
                .ok_or_else(damaged)?;
            if params.width != Some(self.source.width)
                || params.height != Some(self.source.height)
                || params.pixel_format != Some(PixelFormat::Yuv420P)
                || self.frames >= self.source.frames
            {
                return Err(damaged());
            }
            let pts = frame.pts.ok_or_else(damaged)?;
            if self.last.map_or(pts != 0, |last| last >= pts) {
                return Err(damaged());
            }
            self.last = Some(pts);
            self.frames += 1;
            if frame.image_plane_count() != 3 {
                return Err(damaged());
            }
            let signal = self.source.color.or(params.color_signal);
            frame.planes.truncate(3);
            for (i, plane) in frame.planes.iter_mut().enumerate() {
                let divisor = if i == 0 { 1 } else { 2 };
                let width = index(self.source.width / divisor)?;
                let height = index(self.source.height / divisor)?;
                if plane.stride < width
                    || plane.stride > 8192
                    || plane.data.len() < plane.stride * height
                {
                    return Err(damaged());
                }
                if let Some((luma, chroma)) = &self.scales {
                    let scale = if i == 0 { luma } else { chroma };
                    *plane = scale.apply(job, plane)?;
                }
            }
            accept(frame, signal)?;
        }
        if packet.is_none() && self.frames != self.source.frames {
            return Err(damaged());
        }
        Ok(())
    }
}

fn index(n: u32) -> Result<usize> {
    usize::try_from(n).map_err(|_e| damaged())
}

struct Axis {
    a: usize,
    b: usize,
    weight: u32,
}

impl Axis {
    fn plan(source: u32, target: u32, reverse: bool) -> Result<Vec<Self>> {
        // Pixel centres in 8.8 fixed point. Both axes are in 8..=2048.
        (0..target)
            .map(|p| {
                let i = if reverse { target - 1 - p } else { p };
                let x = ((2 * i + 1) * source * 128 / target).saturating_sub(128);
                let a = (x / 256).min(source - 1);
                Ok(Self {
                    a: index(a)?,
                    b: index((a + 1).min(source - 1))?,
                    weight: x % 256,
                })
            })
            .collect()
    }

    const fn mix(&self, a: u32, b: u32) -> u32 {
        a * (256 - self.weight) + b * self.weight
    }
}

struct Scale {
    columns: Vec<Axis>,
    rows: Vec<Axis>,
    transpose: bool,
}

impl Scale {
    fn new(video: Video, target: Size, d: u32) -> Result<Self> {
        let transpose = video.rotation % 180 != 0;
        let (w, h) = if transpose {
            (video.height, video.width)
        } else {
            (video.width, video.height)
        };
        Ok(Self {
            columns: Axis::plan(w / d, target.width / d, matches!(video.rotation, 90 | 180))?,
            rows: Axis::plan(
                h / d,
                target.height / d,
                matches!(video.rotation, 180 | 270),
            )?,
            transpose,
        })
    }

    fn apply(&self, job: &Job<'_>, plane: &VideoPlane) -> Result<VideoPlane> {
        let stride = self.columns.len();
        let mut data = Vec::with_capacity(stride * self.rows.len());
        let (dx, dy) = if self.transpose {
            (plane.stride, 1)
        } else {
            (1, plane.stride)
        };
        let pixel = |x: usize, y: usize| {
            plane
                .data
                .get(x * dx + y * dy)
                .copied()
                .map(u32::from)
                .ok_or_else(damaged)
        };
        for row in &self.rows {
            job.check()?;
            for col in &self.columns {
                let top = col.mix(pixel(col.a, row.a)?, pixel(col.b, row.a)?);
                let bottom = col.mix(pixel(col.a, row.b)?, pixel(col.b, row.b)?);
                data.push(
                    u8::try_from((row.mix(top, bottom) + 32_768) >> 16).map_err(|_e| damaged())?,
                );
            }
        }
        Ok(VideoPlane { stride, data })
    }
}
