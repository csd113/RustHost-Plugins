//! Decoded PCM flows through the same path for waveforms, standalone audio
//! and video soundtracks. Trim at native rate, then resample only for encoding.

use std::fs::File;

use oxideav_audio_filter::sample_convert::{decode_to_f32, encode_from_f32};
use oxideav_core::{
    AudioFrame, Decoder, Error, Frame, Packet, RuntimeContext, SampleFormat, StreamInfo, TimeBase,
};

use crate::{
    job::{Job, Progress, Result, decode_error, limit, unsupported},
    media::{self, Audio, Container, Reader},
};

pub struct Pcm {
    decoder: Box<dyn Decoder>,
    audio: Audio,
    container: Container,
    packets: u32,
    decoded: u32,
    written: u32,
    padding: u32,
}

fn damaged() -> rusthost_plugin::protocol::CallError {
    unsupported("Incomplete, discontinuous or inconsistent audio")
}

impl Pcm {
    pub fn new(
        job: &Job<'_>,
        ctx: &RuntimeContext,
        stream: &StreamInfo,
        audio: Audio,
        container: Container,
    ) -> Result<Self> {
        let decoder = media::decoder(job, ctx, stream)?;
        Ok(Self {
            decoder,
            audio,
            container,
            packets: 0,
            decoded: 0,
            written: 0,
            padding: audio.trim.padding,
        })
    }

    pub fn feed(
        &mut self,
        job: &Job<'_>,
        packet: Option<&Packet>,
        mut accept: impl FnMut(AudioFrame) -> Result<()>,
    ) -> Result<()> {
        job.check()?;
        if let Some(p) = packet {
            if self.packets >= self.audio.packets || p.stream_index != self.audio.track {
                return Err(damaged());
            }
            self.check_clock(p)?;
            self.packets += 1;
            self.decoder.send_packet(p).map_err(decode_error)?;
        } else {
            self.decoder.flush().map_err(decode_error)?;
        }
        loop {
            job.check()?;
            let mut frame = match self.decoder.receive_frame() {
                Ok(Frame::Audio(a)) => a,
                Ok(_) => return Err(damaged()),
                Err(Error::NeedMore | Error::Eof) => break,
                Err(e) => return Err(decode_error(e)),
            };
            if frame.samples == 0
                || frame.samples > self.audio.sample_rate
                || (self.audio.codec == "he-aac" && frame.samples != 2048)
            {
                return Err(damaged());
            }
            let format = self.format()?;
            let skip = self
                .audio
                .trim
                .skip
                .saturating_sub(self.decoded)
                .min(frame.samples);
            self.decoded = self
                .decoded
                .checked_add(frame.samples)
                .ok_or_else(damaged)?;
            if self.decoded > job.max_samples(self.audio.sample_rate) + 16_384 {
                return Err(limit("Decoded audio exceeds max_duration_seconds"));
            }
            let mut count = frame.samples - skip;
            if self.packets == self.audio.packets {
                count = count
                    .checked_sub(std::mem::take(&mut self.padding))
                    .ok_or_else(damaged)?;
            }
            count = count.min(self.audio.samples()?.saturating_sub(self.written));
            if count == 0 {
                continue;
            }
            if format != SampleFormat::S16 {
                let channels =
                    decode_to_f32(&frame, format, self.audio.channels).map_err(decode_error)?;
                if channels.iter().flatten().any(|s| !s.is_finite()) {
                    return Err(damaged());
                }
                frame = encode_from_f32(SampleFormat::S16, self.audio.channels, &frame, &channels)
                    .map_err(decode_error)?;
            }
            crop(&mut frame, self.audio.channels, skip, count, self.written)?;
            self.written += count;
            if self.written > job.max_samples(self.audio.sample_rate) {
                return Err(limit("Audio exceeds max_duration_seconds"));
            }
            accept(frame)?;
        }
        if packet.is_none()
            && (self.packets != self.audio.packets
                || self.written == 0
                || self.padding != 0
                || self.written != self.audio.samples()?
                || self.decoded - self.written > self.audio.trim.skip + 8192)
        {
            return Err(damaged());
        }
        Ok(())
    }

    fn format(&self) -> Result<SampleFormat> {
        // These fixed-layout decoders do not announce output parameters.
        let Some(params) = self.decoder.output_params() else {
            return match self.audio.codec {
                "vorbis" => Ok(SampleFormat::F32P),
                "mp1" | "mp2" | "alac" => Ok(SampleFormat::S16),
                _ => Err(damaged()),
            };
        };
        if params.channels != Some(self.audio.channels)
            || params.sample_rate != Some(self.audio.sample_rate)
        {
            return Err(damaged());
        }
        params.sample_format.ok_or_else(damaged)
    }

    fn check_clock(&self, packet: &Packet) -> Result<()> {
        // Ogg timestamps are page granules, not per-packet start times.
        if !matches!(self.container, Container::Webm | Container::Mp4) {
            return Ok(());
        }
        let rate = self.audio.sample_rate;
        let time = packet
            .pts
            .and_then(|pts| {
                packet
                    .time_base
                    .rescale_checked(pts, TimeBase::from_rate(rate))
            })
            .ok_or_else(damaged)?;
        let expected = i64::from(self.decoded) - i64::from(self.audio.trim.skip);
        let tolerance = if self.container == Container::Webm {
            // The first packet includes codec delay. WebM rounds to milliseconds.
            if self.packets == 0 {
                rate / 50
            } else {
                rate / 500
            }
        } else {
            1
        };
        if time.abs_diff(expected) > u64::from(tolerance) {
            return Err(damaged());
        }
        Ok(())
    }
}

pub fn crop(
    frame: &mut AudioFrame,
    channels: u16,
    skip: u32,
    count: u32,
    start: u32,
) -> Result<()> {
    let [data] = frame.data.as_mut_slice() else {
        return Err(damaged());
    };
    let bytes = |n: u32| {
        usize::try_from(n)
            .ok()
            .and_then(|n| n.checked_mul(2 * usize::from(channels)))
            .ok_or_else(damaged)
    };
    if data.len() != bytes(frame.samples)? || skip > frame.samples || count > frame.samples - skip {
        return Err(damaged());
    }
    if skip > 0 {
        data.copy_within(bytes(skip)?.., 0);
    }
    data.truncate(bytes(count)?);
    frame.pts = Some(i64::from(start));
    frame.samples = count;
    Ok(())
}

pub struct Recording<'a> {
    pub file: &'a File,
    pub context: &'a RuntimeContext,
    pub container: Container,
    pub audio: Audio,
}

impl Recording<'_> {
    pub fn walk(
        &self,
        job: &Job<'_>,
        stage: &'static str,
        mut accept: impl FnMut(AudioFrame) -> Result<()>,
    ) -> Result<u32> {
        let mut reader = Reader::reopen(self.context, self.container, self.file)?;
        let stream = reader
            .demux()
            .streams()
            .iter()
            .find(|s| s.index == self.audio.track)
            .ok_or_else(damaged)?;
        let mut pcm = Pcm::new(job, self.context, stream, self.audio, self.container)?;
        let mut progress = Progress::new(stage);
        while let Some(packet) = reader.next()? {
            job.check()?;
            if packet.stream_index == self.audio.track {
                progress.report(job, pcm.packets, Some(self.audio.packets))?;
                pcm.feed(job, Some(&packet), &mut accept)?;
            }
        }
        pcm.feed(job, None, accept)?;
        Ok(pcm.written)
    }
}
