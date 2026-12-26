//! Rate conversion happens after priming and padding have been removed.
//! A waveform never passes through a resampler or encoder.

use oxideav_audio_filter::{AudioFilter, AudioStreamParams, Resample};
use oxideav_core::{
    AudioFrame, CodecId, CodecParameters, Frame, RuntimeContext, SampleFormat, TimeBase,
};
use serde::Deserialize;

use super::{Encoder, Mux};
use crate::{
    audio::{Recording, crop},
    files::Output,
    job::{Job, Result, encode_error, internal, invalid, limit},
    media::{Audio, Container},
};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Opus,
    Aac,
    Mp3,
    Flac,
    Wav,
}

impl Format {
    pub const fn target(self) -> (Container, &'static str, &'static str) {
        match self {
            Self::Opus => (Container::Ogg, "audio.opus", "audio/ogg"),
            Self::Aac => (Container::Mp4, "audio.m4a", "audio/mp4"),
            Self::Mp3 => (Container::Mp3, "audio.mp3", "audio/mpeg"),
            Self::Flac => (Container::Flac, "audio.flac", "audio/flac"),
            Self::Wav => (Container::Wav, "audio.wav", "audio/wav"),
        }
    }

    pub const fn codec(self) -> &'static str {
        match self {
            Self::Wav => "pcm_s16le",
            Self::Aac => "aac",
            Self::Opus => "opus",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    pub const fn rate(self, input: u32) -> u32 {
        match self {
            Self::Opus | Self::Mp3 | Self::Aac => 48_000,
            Self::Wav | Self::Flac => input,
        }
    }
}

fn rescaled(count: u32, src: u32, dst: u32) -> Result<u32> {
    TimeBase::from_rate(src)
        .rescale_checked(i64::from(count), TimeBase::from_rate(dst))
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| internal("Invalid resampler timing"))
}

pub fn aac_length(source: Audio) -> Result<u32> {
    rescaled(source.samples()?, source.sample_rate, 48_000)
}

struct Rate {
    params: AudioStreamParams,
    filter: Option<Resample>,
    skip: u32,
    input: u32,
    output: u32,
}

impl Rate {
    fn new(source: Audio, format: Format) -> Result<Self> {
        let params = AudioStreamParams::new(SampleFormat::S16, source.channels, source.sample_rate);
        let dst = format.rate(params.sample_rate);
        let filter = (dst != params.sample_rate)
            .then(|| Resample::new(params.sample_rate, dst))
            .transpose()
            .map_err(encode_error)?;
        let latency = filter.as_ref().map_or(0, |f| f.latency_samples(params));
        let delay = u32::try_from(latency).map_err(|_e| internal("Invalid filter latency"))?;
        Ok(Self {
            params,
            filter,
            skip: rescaled(delay, params.sample_rate, dst)?,
            input: 0,
            output: 0,
        })
    }

    fn process(
        &mut self,
        frame: Option<AudioFrame>,
        mut accept: impl FnMut(AudioFrame) -> Result<()>,
    ) -> Result<()> {
        if let Some(input) = &frame {
            self.input += input.samples;
        }
        let Some(filter) = &mut self.filter else {
            if let Some(input) = frame {
                self.output += input.samples;
                accept(input)?;
            }
            return Ok(());
        };
        let count = rescaled(self.input, self.params.sample_rate, filter.dst_rate())?;
        let blocks = match &frame {
            Some(input) => filter.process(input, self.params),
            None => filter.flush(self.params),
        }
        .map_err(encode_error)?;
        for mut block in blocks {
            let skip = self.skip.min(block.samples);
            self.skip -= skip;
            let keep = (block.samples - skip).min(count.saturating_sub(self.output));
            if keep > 0 {
                crop(&mut block, self.params.channels, skip, keep, self.output)?;
                self.output += keep;
                accept(block)?;
            }
        }
        if frame.is_none() && self.output != count {
            return Err(internal("Incomplete resampler drain"));
        }
        Ok(())
    }
}

pub struct Sound {
    rate: Rate,
    pub encoder: Encoder,
}

impl Sound {
    pub fn new(ctx: &RuntimeContext, audio: Audio, format: Format, track: u32) -> Result<Self> {
        let mut params = CodecParameters::audio(CodecId::new(format.codec()));
        let hz = format.rate(audio.sample_rate);
        params.channels = Some(audio.channels);
        params.sample_format = Some(SampleFormat::S16);
        params.sample_rate = Some(hz);
        if format == Format::Aac {
            params.options.insert("transport", "raw");
            params.bit_rate = Some(96_000 * u64::from(audio.channels));
        } else if format == Format::Opus {
            params.bit_rate = Some(64_000 * u64::from(audio.channels));
        }
        let encoder = Encoder::new(ctx, &params, track, TimeBase::from_rate(hz), 1)?;
        Ok(Self {
            rate: Rate::new(audio, format)?,
            encoder,
        })
    }

    pub fn feed(
        &mut self,
        job: &Job<'_>,
        mux: &mut Mux<'_>,
        frame: Option<AudioFrame>,
    ) -> Result<()> {
        let finish = frame.is_none();
        self.rate.process(frame, |block| {
            self.encoder.send(job, mux, Some(&Frame::Audio(block)))
        })?;
        if finish {
            self.encoder.send(job, mux, None)?;
        }
        Ok(())
    }

    pub const fn samples(&self) -> u32 {
        self.rate.output
    }
}

pub fn mp3(job: &Job<'_>, recording: &Recording<'_>, output: &Output, kbps: u32) -> Result<u32> {
    use oxideav_mp3::{frame::ChannelMode, stream_encoder::Mp3Encoder};
    if !matches!(kbps, 96 | 128 | 160 | 192 | 256 | 320) {
        return Err(invalid("Unsupported MP3 bitrate"));
    }
    let mode = if recording.audio.channels == 1 {
        ChannelMode::SingleChannel
    } else {
        ChannelMode::Stereo
    };
    let mut encoder =
        Mp3Encoder::new(kbps, 48_000, mode).map_err(|_e| invalid("Invalid MP3 settings"))?;
    // The generic MP3 muxer omits the LAME delay and end trim. This encoder
    // writes them but holds encoded frames for the bit reservoir until finish.
    encoder.enable_info_frame();
    let mut rate = Rate::new(recording.audio, Format::Mp3)?;
    let mut buffer = Vec::new();
    let mut pushed = 0_u64;
    let mut send = |frame: AudioFrame| {
        job.check()?;
        pushed += u64::from(frame.samples);
        // 48 kHz MPEG-1 Layer III has 1152 samples and exactly 3*k bytes
        // per frame for k kbit/s. Include codec delay and the Info frame.
        let bytes = ((pushed + 1057).div_ceil(1152) + 1) * 3 * u64::from(kbps);
        if bytes > job.call.max_output_bytes().min(16 * 1024 * 1024) {
            return Err(limit(
                "MP3 exceeds the output or 16 MiB encoder buffer limit",
            ));
        }
        let [data] = frame.data.as_slice() else {
            return Err(internal("Invalid PCM"));
        };
        buffer.clear();
        buffer.extend(
            data.as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(i16::from_le_bytes),
        );
        encoder
            .push_samples(&buffer)
            .map_err(|_e| internal("MP3 encoding failed"))
    };
    recording.walk(job, "Encoding MP3", |frame| {
        rate.process(Some(frame), &mut send)
    })?;
    rate.process(None, send)?;
    job.check()?;
    encoder
        .finish(&mut output.writer()?)
        .map_err(|_e| internal("Could not finalize MP3"))?;
    Ok(rate.output)
}
