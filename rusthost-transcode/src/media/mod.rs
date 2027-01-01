//! One bounded packet walk powers inspection, progress denominators, trimming
//! and final verification. A conversion reopens the same read-only descriptor.

mod alac;
mod bounds;
mod picture;
mod reader;
mod recording;

use oxideav_core::{
    ColorSignal, Decoder, DecoderLimits, ExecutionContext, MediaType, Packet, RuntimeContext,
    StreamInfo, TimeBase,
};
use rusthost_plugin::Call;
use serde::Serialize;
use std::fs::File;

use crate::{
    files,
    job::{Job, Result, decode_error, limit, unsupported},
};
use picture::Headers;
pub use reader::Reader;

pub const MICROS: TimeBase = TimeBase::new(1, 1_000_000);

pub fn context() -> RuntimeContext {
    let mut ctx = RuntimeContext::new();
    oxideav_mp4::register(&mut ctx);
    oxideav_mkv::register(&mut ctx);
    oxideav_h264::register(&mut ctx);
    oxideav_h265::register(&mut ctx);
    oxideav_av1::register(&mut ctx);
    oxideav_vp8::register(&mut ctx);
    oxideav_vp9::register(&mut ctx);
    oxideav_aac::register(&mut ctx);
    oxideav_opus::register(&mut ctx);
    oxideav_vorbis::register(&mut ctx);
    oxideav_ogg::register(&mut ctx);
    oxideav_mp3::register(&mut ctx);
    oxideav_flac::register(&mut ctx);
    oxideav_basic::pcm::register(&mut ctx.codecs);
    oxideav_basic::wav::register(&mut ctx.containers);
    ctx
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    Webm,
    Mp4,
    Ogg,
    Mp1,
    Mp2,
    Mp3,
    Flac,
    Wav,
    Adts,
}

impl Container {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Webm => "webm",
            Self::Mp4 => "mp4",
            Self::Ogg => "ogg",
            Self::Mp1 => "mp1",
            Self::Mp2 => "mp2",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
            Self::Wav => "wav",
            Self::Adts => "adts",
        }
    }
}

pub type Probe = serde_json::Map<String, serde_json::Value>;

#[derive(Serialize)]
pub struct Media {
    pub container: Container,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_us: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<Video>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
}

#[derive(Clone, Copy, Serialize)]
pub struct Video {
    pub track: u32,
    pub codec: &'static str,
    pub width: u32,
    pub height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub rotation: u16,
    pub frames: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<f64>,
    #[serde(skip)]
    pub end_us: i64,
    #[serde(skip)]
    pub time_base: TimeBase,
    #[serde(skip)]
    pub color: ColorSignal,
}

#[derive(Clone, Copy, Serialize)]
pub struct Audio {
    pub track: u32,
    pub codec: &'static str,
    pub sample_rate: u32,
    pub channels: u16,
    #[serde(skip)]
    pub trim: Trim,
    #[serde(skip)]
    pub packets: u32,
}

#[derive(Default, Clone, Copy)]
pub struct Trim {
    pub decoder_skip: u32,
    pub skip: u32,
    pub valid: Option<u32>,
    pub padding: u32,
}

pub fn probe(call: &Call, args: &Probe) -> Result<Media> {
    if !args.is_empty() {
        return Err(crate::job::invalid("Probe takes no arguments"));
    }
    let job = Job::start(call)?;
    let source = files::source(&job)?;
    let ctx = context();
    let info = inspect(&job, &ctx, &source)?;
    job.check()?;
    Ok(info)
}

pub fn decoder(
    job: &Job<'_>,
    ctx: &RuntimeContext,
    stream: &StreamInfo,
) -> Result<Box<dyn Decoder>> {
    match stream.params.codec_id.as_str() {
        "alac" => return alac::decoder(&stream.params),
        // The MPEG-1 decoder handles both layers, with one interleaved
        // S16 frame per packet. Its registry entry only advertises Layer I.
        "mp1" | "mp2" => {
            return Ok(Box::new(oxideav_mp1::Mp1Decoder::new(
                stream.params.codec_id.clone(),
            )));
        }
        _ => (),
    }
    let mut params = stream.params.clone();
    params.limits = DecoderLimits::default()
        .with_max_pixels_per_frame(u64::from(job.settings.pixels))
        .with_max_alloc_bytes_per_frame(32 * 1024 * 1024)
        .with_max_decoded_audio_seconds_per_packet(1);
    let mut decoder = ctx.codecs.first_decoder(&params).map_err(decode_error)?;
    decoder.set_execution_context(&ExecutionContext::serial());
    Ok(decoder)
}

pub fn inspect(job: &Job<'_>, ctx: &RuntimeContext, file: &File) -> Result<Media> {
    let (container, mut reader, bytes) = bounds::inspect(job, ctx, file)?;
    let duration_us = reader.demux().duration_micros().filter(|&n| n > 0);
    if duration_us.is_some_and(|n| n > job.max_us() + 100_000) {
        return Err(limit("Media exceeds max_duration_seconds"));
    }
    let mut info = Media {
        container,
        bytes,
        duration_us,
        video: None,
        audio: None,
    };
    let count = reader.demux().streams().len();
    if !(1..=2).contains(&count) {
        return Err(unsupported("Expected one or two media tracks"));
    }
    let mut headers = None;
    let mut sound = recording::Checks::default();
    for i in 0..count {
        let stream = reader
            .demux()
            .streams()
            .get(i)
            .ok_or_else(bad_track)?
            .clone();
        if usize::try_from(stream.index) != Ok(i)
            || !stream.time_base.is_valid()
            || stream.time_base.num() <= 0
            || stream.time_base.den() <= 0
            || stream.params.extradata.len() > 1024 * 1024
        {
            return Err(bad_track());
        }
        match stream.params.media_type {
            MediaType::Video if info.video.is_none() => {
                let (video, config) = Video::new(job, &reader, &stream, container)?;
                headers = Some(config);
                info.video = Some(video);
            }
            MediaType::Audio if info.audio.is_none() => {
                info.audio = Some(Audio::new(job, &reader, &stream, container, &mut sound)?);
            }
            _ => return Err(bad_track()),
        }
    }
    scan(job, &mut reader, &mut info, headers.as_mut(), sound)?;
    // The MP3 demuxer handles all three layers. Report the actual one.
    match info.audio.map(|a| a.codec) {
        Some("mp1") => info.container = Container::Mp1,
        Some("mp2") => info.container = Container::Mp2,
        _ => (),
    }
    Ok(info)
}

fn bad_track() -> rusthost_plugin::protocol::CallError {
    unsupported("Invalid track or unsupported combination of streams")
}

impl Video {
    fn new(
        job: &Job<'_>,
        reader: &Reader,
        stream: &StreamInfo,
        container: Container,
    ) -> Result<(Self, Headers)> {
        let p = &stream.params;
        let codec = match (container, p.codec_id.as_str()) {
            (Container::Mp4, "h264") => "h264",
            (Container::Mp4, "h265") => "h265",
            (Container::Webm, "vp8") => "vp8",
            (Container::Webm, "vp9") => "vp9",
            (Container::Webm, "av1") => "av1",
            _ => return Err(unsupported("Unsupported video track")),
        };
        let width = p.width.ok_or_else(bad_track)?;
        let height = p.height.ok_or_else(bad_track)?;
        if [width, height]
            .iter()
            .any(|&n| !(16..=2048).contains(&n) || n % 2 != 0)
            || width * height > job.settings.pixels
        {
            return Err(limit(
                "Expected even video dimensions from 16 to 2048 within max_pixels",
            ));
        }
        let frame_rate = p.frame_rate.map(|r| r.as_f64());
        if frame_rate.is_some_and(|f| !f.is_finite() || f <= 0.0 || f > 120.01) {
            return Err(unsupported("Invalid or excessive video frame rate"));
        }
        let headers = Headers::open(p, (width, height))?;
        let (display_width, display_height, rotation) =
            reader.display(stream, width, height, headers.aspect())?;
        Ok((
            Self {
                track: stream.index,
                codec,
                width,
                height,
                display_width,
                display_height,
                rotation,
                frames: 0,
                frame_rate,
                end_us: 0,
                time_base: stream.time_base,
                color: picture::color(p)?,
            },
            headers,
        ))
    }

    fn observe(&mut self, job: &Job<'_>, packet: &Packet) -> Result<()> {
        let pts = packet
            .pts
            .and_then(|p| packet.time_base.rescale_checked(p, MICROS))
            .ok_or_else(bad_track)?;
        if pts < 0 || (self.frames == 0 && (!packet.flags.keyframe || pts != 0)) {
            return Err(unsupported(
                "Expected video starting at a keyframe at time zero",
            ));
        }
        self.frames += 1;
        if self.frames > 108_000 || pts >= job.max_us() {
            return Err(limit("Video exceeds the frame or duration budget"));
        }
        let duration = packet
            .duration
            .and_then(|d| packet.time_base.rescale_checked(d, MICROS))
            .unwrap_or(0);
        if !(0..=job.max_us()).contains(&duration) {
            return Err(bad_track());
        }
        self.end_us = self.end_us.max(pts + duration);
        Ok(())
    }
}

impl Audio {
    pub fn waveform_only(self) -> bool {
        self.channels > 2
            || !matches!(
                self.codec,
                "aac" | "opus" | "vorbis" | "flac" | "mp3" | "pcm_s16le"
            )
    }

    // During inspection a container may lack a sample total. A completed
    // packet walk must establish one before any decoder can emit PCM.
    pub fn samples(self) -> Result<u32> {
        self.trim.valid.ok_or_else(bad_track)
    }

    fn new(
        job: &Job<'_>,
        reader: &Reader,
        stream: &StreamInfo,
        container: Container,
        sound: &mut recording::Checks,
    ) -> Result<Self> {
        let p = &stream.params;
        let sample_rate = p.sample_rate.ok_or_else(bad_track)?;
        let channels = p.channels.ok_or_else(bad_track)?;
        let codec = match (container, p.codec_id.as_str()) {
            (Container::Mp4 | Container::Adts, "aac") => recording::aac(
                &p.extradata,
                channels,
                sample_rate,
                container == Container::Mp4,
            )?,
            (Container::Webm | Container::Ogg, "opus") => "opus",
            (Container::Webm | Container::Ogg, "vorbis") => "vorbis",
            (Container::Flac, "flac") => "flac",
            (Container::Mp4, "alac") => "alac",
            (Container::Mp3, "mp1") => "mp1",
            (Container::Mp3, "mp2") => "mp2",
            (Container::Mp3, "mp3") => "mp3",
            (Container::Wav, _) => {
                use oxideav_core::SampleFormat;
                let format = oxideav_basic::pcm::native_sample_format_for(&p.codec_id)
                    .ok_or_else(bad_track)?;
                sound.pcm_stride = format.bytes_per_sample() * usize::from(channels);
                match format {
                    SampleFormat::U8 => "pcm_u8",
                    SampleFormat::S16 => "pcm_s16le",
                    SampleFormat::S24 => "pcm_s24le",
                    SampleFormat::S32 => "pcm_s32le",
                    SampleFormat::F32 => "pcm_f32le",
                    SampleFormat::F64 => "pcm_f64le",
                    _ => return Err(bad_track()),
                }
            }
            _ => return Err(unsupported("Unsupported audio track")),
        };
        let max_channels = if codec == "opus" { 8 } else { 2 };
        if !(1..=max_channels).contains(&channels)
            || !matches!(
                sample_rate,
                8000 | 12000 | 16000 | 22050 | 24000 | 32000 | 44100 | 48000
            )
        {
            return Err(unsupported("Unsupported sample rate or channel layout"));
        }
        let decoder_skip = sound.headers(codec, &p.extradata, channels, sample_rate)?;
        let mut trim = reader.trim(stream, sample_rate)?;
        trim.decoder_skip = decoder_skip;
        if trim
            .valid
            .is_some_and(|n| n == 0 || n > job.max_samples(sample_rate))
        {
            return Err(limit("Audio length outside duration budget"));
        }
        Ok(Self {
            track: stream.index,
            codec,
            sample_rate,
            channels,
            trim,
            packets: 0,
        })
    }
}

fn scan(
    job: &Job<'_>,
    reader: &mut Reader,
    info: &mut Media,
    mut headers: Option<&mut Headers>,
    mut sound: recording::Checks,
) -> Result<()> {
    let mut bytes = 0_u64;
    let mut packets = 0;
    while let Some(packet) = reader.next()? {
        job.check()?;
        packets += 1;
        bytes += u64::try_from(packet.data.len()).map_err(|_e| bad_track())?;
        if packets > bounds::MAX_PACKETS || bytes > info.bytes {
            return Err(limit("Excessive or overlapping media packets"));
        }
        if let Some(v) = info
            .video
            .as_mut()
            .filter(|v| v.track == packet.stream_index)
        {
            v.observe(job, &packet)?;
            headers
                .as_deref_mut()
                .ok_or_else(bad_track)?
                .packet(&packet.data, (v.width, v.height))?;
        } else if let Some(a) = info
            .audio
            .as_mut()
            .filter(|a| a.track == packet.stream_index)
        {
            if a.trim.padding != 0 {
                return Err(unsupported("Only final audio padding is supported"));
            }
            sound.observe(a, &packet)?;
            a.packets += 1;
            a.trim.padding = reader.padding(a.sample_rate)?;
        } else {
            return Err(bad_track());
        }
    }
    reader.finish(bytes)?;
    if info.video.is_some_and(|v| v.frames == 0 || v.end_us == 0)
        || info.audio.is_some_and(|a| a.packets == 0)
    {
        return Err(unsupported("An advertised track has no complete samples"));
    }
    let audio_end = match info.audio.as_mut() {
        Some(a) => sound.finish(a, job)?,
        None => 0,
    };
    let video_end = info.video.map_or(0, |v| v.end_us);
    if video_end > job.max_us() + 1_000 {
        return Err(limit("Video exceeds max_duration_seconds"));
    }
    let measured = audio_end.max(video_end);
    if let Some(declared) = info.duration_us {
        // Movie clocks round to ticks. WebM's segment also counts codec
        // delay, unlike the duration of the decoded presentation.
        let tolerance = match info.container {
            Container::Webm => 25_000,
            Container::Mp4 => 2_000,
            _ => u64::MAX,
        };
        if declared.abs_diff(measured) > tolerance {
            return Err(unsupported("Container duration disagrees with its tracks"));
        }
    }
    info.duration_us = Some(measured);
    Ok(())
}
