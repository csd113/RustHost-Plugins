//! Hold one video packet for its exact presentation duration. Interleave
//! audio and video by their own clocks with explicit count and byte caps.

use oxideav_core::{ColorSignal, Muxer, Packet, RuntimeContext, StreamInfo, WriteSeek};
use oxideav_mkv::mux::{BlockGroupOptions, MkvMuxer, MkvTrackTiming};
use oxideav_mp4::{Mp4MuxerOptions, TrackGapless};
use std::collections::VecDeque;

use super::{CLOCK, Encoder, end_ticks, hevc};
use crate::{
    files::Output,
    job::{Job, Result, encode_error, internal, limit, unsupported},
    media::{Container, Video},
};

enum Writer {
    Webm(Box<MkvMuxer>),
    Other(Box<dyn Muxer>),
}

impl Writer {
    fn write(&mut self, packet: &Packet) -> Result<()> {
        match self {
            Self::Webm(m)
                if packet.stream_index == 1 && packet.duration.is_some_and(|d| d < 960) =>
            {
                let n = packet.duration.filter(|&n| n > 0).ok_or_else(incomplete)?;
                let padding = (960 - n) * 1_000_000_000 / 48_000;
                m.write_packet_with_block_group(
                    packet,
                    &BlockGroupOptions::default().with_discard_padding(Some(padding)),
                )
            }
            Self::Webm(m) => m.write_packet(packet),
            Self::Other(m) => m.write_packet(packet),
        }
        .map_err(encode_error)
    }

    fn close(self) -> Result<()> {
        match self {
            Self::Webm(mut m) => m.write_trailer(),
            Self::Other(mut m) => m.write_trailer(),
        }
        .map_err(encode_error)
    }
}

pub struct Mux<'a> {
    ctx: &'a RuntimeContext,
    container: Container,
    streams: Vec<StreamInfo>,
    source: Option<Video>,
    samples: Option<u32>,
    color: Option<ColorSignal>,
    file: Option<Box<dyn WriteSeek>>,
    writer: Option<Writer>,
    video: VecDeque<Packet>,
    audio: VecDeque<Packet>,
    bytes: usize,
}

fn incomplete() -> rusthost_plugin::protocol::CallError {
    internal("Missing or inconsistent encoded media")
}

impl<'a> Mux<'a> {
    pub fn new(
        ctx: &'a RuntimeContext,
        output: &Output,
        container: Container,
        streams: Vec<StreamInfo>,
        source: Option<Video>,
        samples: Option<u32>,
    ) -> Result<Self> {
        Ok(Self {
            ctx,
            container,
            streams,
            source,
            samples,
            file: Some(output.writer()?),
            writer: None,
            color: None,
            video: VecDeque::new(),
            audio: VecDeque::new(),
            bytes: 0,
        })
    }

    fn open(&mut self) -> Result<Writer> {
        let file = self.file.take().ok_or_else(incomplete)?;
        let streams = &mut self.streams;
        let mut writer = match self.container {
            Container::Webm => {
                let mut m = MkvMuxer::new_webm(file, streams).map_err(encode_error)?;
                // Packet timestamps already include the encoder's start offset.
                m.set_timestamps_as_written(true);
                if let Some(signal) = self.color.filter(|s| !s.is_unspecified()) {
                    m.set_video_colour(0, super::color::webm(signal))
                        .map_err(encode_error)?;
                }
                if let Some(fps) = self.source.and_then(|v| v.frame_rate) {
                    let timing = MkvTrackTiming::from_frame_rate(fps).map_err(encode_error)?;
                    m.set_track_timing(0, timing).map_err(encode_error)?;
                }
                m.with_duration_finalization().map_err(encode_error)?;
                m.write_header().map_err(encode_error)?;
                return Ok(Writer::Webm(Box::new(m)));
            }
            Container::Mp4 => {
                let mut options = Mp4MuxerOptions::default();
                if let Some(samples) = self.samples {
                    let valid = u64::from(samples);
                    let padding = valid.next_multiple_of(1024) - valid;
                    let track =
                        TrackGapless::new(usize::from(self.source.is_some()), 1024, padding)
                            .with_valid(Some(valid))
                            .with_write_itunsmpb(false);
                    options = options.with_track_gapless(vec![track]);
                }
                oxideav_mp4::muxer::open_with_options(file, streams, options)
            }
            Container::Flac => {
                use oxideav_flac::{
                    container::{FlacMuxerOptions, open_muxer_with_options},
                    metadata::{MetadataBlock, MetadataChain},
                };
                let params = &mut streams.first_mut().ok_or_else(incomplete)?.params;
                let (mut chain, _) =
                    MetadataChain::parse(&params.extradata).map_err(encode_error)?;
                let Some(MetadataBlock::StreamInfo(info)) = chain.blocks.first_mut() else {
                    return Err(incomplete());
                };
                info.total_samples = u64::from(self.samples.ok_or_else(incomplete)?);
                params.extradata = chain.write().map_err(encode_error)?;
                // Seeking remains possible without buffering the entire file
                // to generate an optional seek table.
                open_muxer_with_options(file, streams, FlacMuxerOptions::no_seektable())
            }
            other => self.ctx.containers.open_muxer(other.name(), file, streams),
        }
        .map_err(encode_error)?;
        writer.write_header().map_err(encode_error)?;
        Ok(Writer::Other(writer))
    }

    // Inter-frame HEVC fixes its VUI at construction. Start encoding only
    // when the first decoded picture supplies the full playback description.
    pub fn video_encoder(&mut self, job: &Job<'_>, signal: ColorSignal) -> Result<Encoder> {
        let stream = self.streams.first_mut().ok_or_else(incomplete)?;
        stream.params.color_signal = signal;
        let encoder = Encoder::new(self.ctx, &stream.params, 0, CLOCK, job.threads)?;
        *stream = encoder.stream();
        if stream.params.codec_id.as_str() == "h264" && !signal.is_unspecified() {
            super::color::avc(&mut stream.params.extradata, signal)?;
        }
        self.color = Some(signal);
        Ok(encoder)
    }

    pub fn check_color(&self, signal: ColorSignal) -> Result<()> {
        if self.color != Some(signal) {
            return Err(unsupported("Changing color description"));
        }
        Ok(())
    }

    pub(super) fn video(&mut self, job: &Job<'_>, mut packet: Packet) -> Result<()> {
        let params = &mut self.streams.first_mut().ok_or_else(incomplete)?.params;
        if params.codec_id.as_str() == "h265" {
            hevc::pack(&mut packet, &mut params.extradata)?;
        } else if packet.flags.keyframe && params.codec_id.as_str() == "vp9" {
            super::color::vp9(&mut packet.data, self.color.ok_or_else(incomplete)?)?;
        }
        if let Some(last) = self.video.back_mut() {
            duration(last, packet.pts.ok_or_else(incomplete)?)?;
        }
        self.bytes += packet.data.len();
        self.video.push_back(packet);
        self.drain(job, false)
    }

    pub(super) fn audio(&mut self, job: &Job<'_>, packet: Packet) -> Result<()> {
        self.bytes += packet.data.len();
        self.audio.push_back(packet);
        self.drain(job, false)
    }

    fn drain(&mut self, job: &Job<'_>, finish: bool) -> Result<()> {
        if self.video.len() + self.audio.len() > 256 || self.bytes > 16 * 1024 * 1024 {
            return Err(limit(
                "Tracks too far apart to interleave within the packet budget",
            ));
        }
        loop {
            job.check()?;
            let video = self
                .video
                .front()
                .filter(|_| self.video.len() >= 2 || finish);
            let audio = self.audio.front();
            let queue = match (video, audio) {
                (Some(v), Some(a)) => {
                    let t = |p: &Packet| {
                        p.pts
                            .map(|n| p.time_base.seconds_of(n))
                            .ok_or_else(incomplete)
                    };
                    if t(v)? <= t(a)? {
                        &mut self.video
                    } else {
                        &mut self.audio
                    }
                }
                (Some(_), None) if finish || self.streams.len() == 1 => &mut self.video,
                (None, Some(_)) if finish || self.source.is_none() => &mut self.audio,
                _ => return Ok(()),
            };
            let packet = queue.pop_front().ok_or_else(incomplete)?;
            self.bytes -= packet.data.len();
            // HEVC hvcC becomes available with the first encoded picture.
            if self.writer.is_none() {
                self.writer = Some(self.open()?);
            }
            self.writer
                .as_mut()
                .ok_or_else(incomplete)?
                .write(&packet)?;
        }
    }

    pub fn finish(mut self, job: &Job<'_>) -> Result<()> {
        if let Some(v) = self.source {
            duration(
                self.video.back_mut().ok_or_else(incomplete)?,
                end_ticks(v.end_us)?,
            )?;
        }
        self.drain(job, true)?;
        self.writer.ok_or_else(incomplete)?.close()?;
        job.check()
    }
}

fn duration(packet: &mut Packet, end: i64) -> Result<()> {
    let length = end
        .checked_sub(packet.pts.ok_or_else(incomplete)?)
        .filter(|&n| n > 0)
        .ok_or_else(|| unsupported("Video timestamps cannot be represented in the output"))?;
    packet.duration = Some(length);
    Ok(())
}
