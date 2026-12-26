//! Only explicit low-delay encoders. Submit, drain and join on this job's
//! thread. No executor, detached stages or unbounded frame channels.

mod color;
mod hevc;
mod mux;
pub mod sound;

use oxideav_core::{
    CodecId, CodecOptions, CodecParameters, Encoder as Codec, Error, ExecutionContext, Frame,
    PixelFormat, Rational, RuntimeContext, StreamInfo, TimeBase,
};
use serde::Deserialize;
use std::collections::VecDeque;

use crate::{
    job::{Job, Result, encode_error, internal, invalid},
    media::{Container, MICROS},
    video::Size,
};
pub use mux::Mux;
use sound::Format;

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    #[default]
    WebmVp9,
    Mp4H264,
    Mp4H265,
}

impl Profile {
    pub const fn target(self) -> (Container, &'static str, &'static str) {
        match self {
            Self::WebmVp9 => (Container::Webm, "video.webm", "video/webm"),
            Self::Mp4H264 | Self::Mp4H265 => (Container::Mp4, "video.mp4", "video/mp4"),
        }
    }

    pub const fn codec(self) -> &'static str {
        match self {
            Self::WebmVp9 => "vp9",
            Self::Mp4H264 => "h264",
            Self::Mp4H265 => "h265",
        }
    }

    pub const fn audio(self) -> Format {
        match self {
            Self::WebmVp9 => Format::Opus,
            Self::Mp4H264 | Self::Mp4H265 => Format::Aac,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoRequest {
    #[serde(default)]
    pub profile: Profile,
    #[serde(default)]
    pub video_only: bool,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    quality: Option<u32>,
    gop: Option<u32>,
    effort: Option<u32>,
}

impl VideoRequest {
    pub fn validate(&self) -> Result<()> {
        if self.quality.is_some_and(|q| !(1..=100).contains(&q))
            || self.gop.is_some_and(|g| !(1..=300).contains(&g))
            || self
                .effort
                .is_some_and(|e| e > 2 || self.profile != Profile::WebmVp9)
            || [self.max_width, self.max_height]
                .into_iter()
                .flatten()
                .any(|n| !(16..=2048).contains(&n))
        {
            return Err(invalid(
                "Invalid video options. Effort applies only to WebM",
            ));
        }
        Ok(())
    }

    pub fn stream(&self, job: &Job<'_>, size: Size, rate: Rational) -> StreamInfo {
        let profile = self.profile;
        let mut params = CodecParameters::video(CodecId::new(profile.codec()));
        params.width = Some(size.width);
        params.height = Some(size.height);
        params.pixel_format = Some(PixelFormat::Yuv420P);
        params.frame_rate = Some(rate);
        let quality = self.quality.unwrap_or(70);
        let options = CodecOptions::new().set("gop", self.gop.unwrap_or(48).to_string());
        params.options = match profile {
            Profile::WebmVp9 => options
                .set("q", (222 - quality * 2).to_string())
                .set("time_base", "1/90000")
                .set("threads", job.threads.to_string())
                // The automatic layout uses one column below 12 superblocks.
                // Two columns let a second worker encode these frames too.
                .set(
                    "tile_columns",
                    if job.threads > 1 && (512..=704).contains(&size.width) {
                        "1"
                    } else {
                        "-1"
                    },
                )
                .set("effort", self.effort.unwrap_or(0).to_string()),
            Profile::Mp4H264 => options
                .set("format", "avcc")
                .set("qp", (44 - quality * 3 / 10).to_string())
                .set("effort", "0"),
            Profile::Mp4H265 => {
                let options = options
                    .set("mode", "inter")
                    .set("qp", (46 - quality * 3 / 10).to_string());
                // The low-delay encoder can parallelize its quadtree pass
                // across tiles. Keep at least four coding units in each row
                // of each tile and avoid extra setup on very small frames.
                if job.threads > 1 && size.width >= 256 && size.width * size.height >= 640 * 360 {
                    options.set("ctb", "32").set("tiles", "2x1")
                } else {
                    options
                }
            }
        };
        StreamInfo {
            index: 0,
            params,
            time_base: CLOCK,
            start_time: Some(0),
            duration: None,
        }
    }
}

pub const CLOCK: TimeBase = TimeBase::new(1, 90_000);

pub struct Encoder {
    codec: Box<dyn Codec>,
    track: u32,
    time_base: TimeBase,
    timestamps: VecDeque<i64>,
    packets: u32,
}

impl Encoder {
    fn new(
        ctx: &RuntimeContext,
        params: &CodecParameters,
        track: u32,
        time_base: TimeBase,
        threads: usize,
    ) -> Result<Self> {
        let mut codec = ctx.codecs.first_encoder(params).map_err(encode_error)?;
        codec.set_execution_context(&ExecutionContext::with_threads(threads));
        Ok(Self {
            codec,
            track,
            time_base,
            timestamps: VecDeque::new(),
            packets: 0,
        })
    }

    pub fn stream(&self) -> StreamInfo {
        StreamInfo {
            index: self.track,
            params: self.codec.output_params().clone(),
            time_base: self.time_base,
            start_time: Some(0),
            duration: None,
        }
    }

    pub fn send(&mut self, job: &Job<'_>, mux: &mut Mux<'_>, frame: Option<&Frame>) -> Result<()> {
        job.check()?;
        if let Some(f) = frame {
            if let Frame::Video(v) = f {
                if self.timestamps.len() >= 32 {
                    return Err(internal("Video encoder stalled"));
                }
                self.timestamps
                    .push_back(v.pts.ok_or_else(|| internal("Missing video timestamp"))?);
            }
            self.codec.send_frame(f).map_err(encode_error)?;
        } else {
            self.codec.flush().map_err(encode_error)?;
        }
        loop {
            job.check()?;
            let mut packet = match self.codec.receive_packet() {
                Ok(packet) => packet,
                Err(Error::NeedMore | Error::Eof) => break,
                Err(e) => return Err(encode_error(e)),
            };
            if packet.flags.corrupt || packet.data.is_empty() || packet.data.len() > 4 * 1024 * 1024
            {
                return Err(internal("Invalid encoded packet"));
            }
            packet.stream_index = self.track;
            if self.time_base == CLOCK {
                let pts = self
                    .timestamps
                    .pop_front()
                    .ok_or_else(|| internal("Extra coded picture"))?;
                // H.26x packet clocks can be tied to the nominal frame rate.
                // These modes emit one picture per input and never reorder.
                packet.time_base = CLOCK;
                packet.pts = Some(pts);
                packet.dts = Some(pts);
                mux.video(job, packet)?;
            } else {
                mux.audio(job, packet)?;
            }
            self.packets += 1;
        }
        if frame.is_none() && (self.packets == 0 || !self.timestamps.is_empty()) {
            return Err(internal("Incomplete encoder drain"));
        }
        Ok(())
    }
}

fn end_ticks(us: i64) -> Result<i64> {
    MICROS
        .rescale_checked(us, CLOCK)
        .ok_or_else(|| internal("Invalid output duration"))
}
