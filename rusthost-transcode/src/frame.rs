//! Select in decoded presentation order. The app can grant the resulting
//! uncompressed picture to Image for thumbnail sizing and WebP encoding.

use std::io::Write;

use oxideav_core::{ColorRange, ColorSignal, VideoFrame, VideoPlane};
use rusthost_plugin::Call;
use serde::{Deserialize, Serialize};

use crate::{
    files::{self, Output},
    job::{Job, Progress, Result, internal, invalid, limit, unsupported, write_error},
    media::{self, MICROS, Reader},
    video::{Size, VideoDecoder},
};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    time_us: Option<u32>,
}

#[derive(Serialize)]
pub struct Picture {
    pts_us: i64,
    width: u32,
    height: u32,
    bytes: u32,
}

pub fn extract(call: &Call, request: Request) -> Result<Picture> {
    let job = Job::start(call)?;
    let file = files::source(&job)?;
    let ctx = media::context();
    let info = media::inspect(&job, &ctx, &file)?;
    let missing = || unsupported("Missing picture or invalid presentation timestamp");
    let source = info.video.ok_or_else(missing)?;
    let target = request
        .time_us
        .map_or_else(|| (source.end_us / 10).min(1_000_000), i64::from);
    if target >= source.end_us || target >= job.max_us() {
        return Err(invalid("Requested time is outside the video"));
    }
    let size = Size::fit(source, None, None)?;
    let stride = (size.width * 3).next_multiple_of(4);
    let bytes = 54 + stride * size.height;
    if u64::from(bytes) > call.max_output_bytes() {
        return Err(limit("Frame exceeds max_job_output"));
    }
    let mut reader = Reader::reopen(&ctx, info.container, &file)?;
    let stream = reader
        .demux()
        .streams()
        .iter()
        .find(|s| s.index == source.track)
        .ok_or_else(missing)?;
    let mut decoder = VideoDecoder::new(&job, &ctx, stream, source, size)?;
    let mut progress = Progress::new("Selecting video frame");
    let mut selected = None;
    let mut reached = false;
    while !reached {
        job.check()?;
        let packet = reader.next()?;
        if packet
            .as_ref()
            .is_some_and(|p| p.stream_index != source.track)
        {
            continue;
        }
        progress.report(&job, decoder.frames, Some(source.frames))?;
        // Flush at EOF for delayed pictures. A frame stays on screen until
        // the next decoded PTS, even at a variable frame rate.
        decoder.feed(&job, packet.as_ref(), |frame, signal| {
            let pts = frame
                .pts
                .and_then(|p| source.time_base.rescale_checked(p, MICROS))
                .filter(|&p| (0..source.end_us).contains(&p))
                .ok_or_else(missing)?;
            if pts <= target {
                selected = Some((pts, frame, signal));
            }
            reached = pts >= target;
            Ok(())
        })?;
        if packet.is_none() {
            break;
        }
    }
    let (pts_us, frame, signal) = selected.ok_or_else(missing)?;
    let picture = Picture {
        pts_us,
        width: size.width,
        height: size.height,
        bytes,
    };
    picture.write(&job, &frame, signal)?;
    Ok(picture)
}

fn layout() -> rusthost_plugin::protocol::CallError {
    internal("Unexpected decoded picture layout")
}

fn sample(plane: &VideoPlane, x: usize, y: usize) -> Result<i32> {
    plane
        .data
        .get(y * plane.stride + x)
        .copied()
        .map(i32::from)
        .ok_or_else(layout)
}

impl Picture {
    fn write(&self, job: &Job<'_>, frame: &VideoFrame, signal: ColorSignal) -> Result<()> {
        let [y, u, v] = frame.planes.as_slice() else {
            return Err(layout());
        };
        let color = Matrix::new(signal)?;
        let width = usize::try_from(self.width).map_err(|_e| layout())?;
        let height = usize::try_from(self.height).map_err(|_e| layout())?;
        let stride = (width * 3).next_multiple_of(4);
        let mut row = Vec::with_capacity(stride);
        let output = Output::create(job, "frame.bmp", "image/bmp")?;
        let mut writer = output.writer()?;
        // BITMAPFILEHEADER and BITMAPINFOHEADER. Positive height means
        // bottom-up, packed BGR24 with each row aligned to four bytes.
        writer.write_all(b"BM").map_err(|e| write_error(&e))?;
        for word in [
            self.bytes,
            0,
            54,
            40,
            self.width,
            self.height,
            1 | (24 << 16),
            0,
            self.bytes - 54,
            0,
            0,
            0,
            0,
        ] {
            writer
                .write_all(&word.to_le_bytes())
                .map_err(|e| write_error(&e))?;
        }
        for j in (0..height).rev() {
            job.check()?;
            row.clear();
            for i in 0..width {
                row.extend(color.bgr(
                    sample(y, i, j)?,
                    sample(u, i / 2, j / 2)?,
                    sample(v, i / 2, j / 2)?,
                )?);
            }
            row.resize(stride, 0);
            writer.write_all(&row).map_err(|e| write_error(&e))?;
        }
        writer.flush().map_err(|e| write_error(&e))?;
        drop(writer);
        output.publish(job)
    }
}

// Fixed-point Y'CbCr to RGB, scaled by 256. Unspecified video defaults
// to limited-range BT.601. Do not reinterpret HDR as an SDR thumbnail.
struct Matrix {
    offset: i32,
    gain: i32,
    chroma: [i32; 4],
}

impl Matrix {
    fn new(signal: ColorSignal) -> Result<Self> {
        let full = signal.range == ColorRange::Full;
        let chroma = match (signal.matrix.code_point(), full) {
            (1, true) => [475, 48, 120, 403],
            (1, false) => [541, 55, 136, 459],
            (2 | 5 | 6, true) => [454, 88, 183, 359],
            (2 | 5 | 6, false) => [516, 100, 208, 409],
            _ => return Err(unsupported("Unsupported frame color matrix")),
        };
        if matches!(signal.transfer.code_point(), 16 | 18) {
            return Err(unsupported("HDR frame extraction is unsupported"));
        }
        let (offset, gain) = if full { (0, 256) } else { (16, 298) };
        Ok(Self {
            offset,
            gain,
            chroma,
        })
    }

    fn bgr(&self, y: i32, u: i32, v: i32) -> Result<[u8; 3]> {
        let [bu, gu, gv, rv] = self.chroma;
        let (u, v) = (u - 128, v - 128);
        let luma = (y - self.offset) * self.gain + 128;
        let channel = |c: i32| u8::try_from(((luma + c) >> 8).clamp(0, 255)).map_err(|_e| layout());
        Ok([
            channel(bu * u)?,
            channel(-gu * u - gv * v)?,
            channel(rv * v)?,
        ])
    }
}
