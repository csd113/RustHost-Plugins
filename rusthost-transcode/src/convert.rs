use std::fs::File;

use oxideav_core::{Frame, Packet, Rational, RuntimeContext};
use rusthost_plugin::Call;
use serde::Deserialize;

use crate::{
    audio::{Pcm, Recording},
    encode::{
        CLOCK, Encoder, Mux, VideoRequest,
        sound::{self, Format, Sound},
    },
    files::{self, Output},
    job::{Job, Progress, Result, internal, invalid, unsupported},
    media::{self, Audio, Container, Media, Reader, Video},
    video::{Size, VideoDecoder},
};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioRequest {
    format: Format,
    bitrate_kbps: Option<u32>,
}

fn missing() -> rusthost_plugin::protocol::CallError {
    unsupported("Missing or inconsistent media track")
}

fn verify_audio(input: Audio, output: Option<Audio>, format: Format, samples: u32) -> Result<()> {
    if !output.is_some_and(|a| {
        a.channels == input.channels
            && a.codec == format.codec()
            && a.sample_rate == format.rate(input.sample_rate)
            && a.trim.valid == Some(samples)
    }) {
        return Err(internal("Completed audio failed stream validation"));
    }
    Ok(())
}

pub fn audio(call: &Call, args: AudioRequest) -> Result<Media> {
    let job = Job::start(call)?;
    let format = args.format;
    if format != Format::Mp3 && args.bitrate_kbps.is_some() {
        return Err(invalid("bitrate_kbps applies only to MP3"));
    }
    let ctx = media::context();
    let file = files::source(&job)?;
    let info = media::inspect(&job, &ctx, &file)?;
    if info.video.is_some() {
        return Err(unsupported(
            "Audio conversion expects a standalone recording",
        ));
    }
    let source = info.audio.ok_or_else(missing)?;
    if source.waveform_only() {
        return Err(unsupported("This recording supports waveforms only"));
    }
    let recording = Recording {
        file: &file,
        context: &ctx,
        container: info.container,
        audio: source,
    };
    let (container, name, mime) = format.target();
    let mut output = Output::create(&job, name, mime)?;
    let samples = if format == Format::Mp3 {
        sound::mp3(&job, &recording, &output, args.bitrate_kbps.unwrap_or(128))?
    } else {
        let length = match format {
            Format::Aac => Some(sound::aac_length(source)?),
            Format::Flac => Some(source.samples()?),
            _ => None,
        };
        let mut sound = Sound::new(&ctx, source, format, 0)?;
        let mut mux = Mux::new(
            &ctx,
            &output,
            container,
            vec![sound.encoder.stream()],
            None,
            length,
        )?;
        recording.walk(&job, "Encoding audio", |frame| {
            sound.feed(&job, &mut mux, Some(frame))
        })?;
        sound.feed(&job, &mut mux, None)?;
        mux.finish(&job)?;
        sound.samples()
    };
    let result = verify(&job, &ctx, &mut output, container)?;
    if result.video.is_some() {
        return Err(internal("Unexpected video in audio output"));
    }
    verify_audio(source, result.audio, format, samples)?;
    output.publish(&job)?;
    Ok(result)
}

fn verify(
    job: &Job<'_>,
    ctx: &RuntimeContext,
    output: &mut Output,
    container: Container,
) -> Result<Media> {
    job.check()?;
    job.call.progress("Checking completed file", None);
    let result = media::inspect(job, ctx, output.file())?;
    if result.container != container || result.bytes > job.call.max_output_bytes() {
        return Err(internal("Completed file failed container validation"));
    }
    Ok(result)
}

pub fn video(call: &Call, args: VideoRequest) -> Result<Media> {
    let job = Job::start(call)?;
    args.validate()?;
    let file = files::source(&job)?;
    let ctx = media::context();
    let info = media::inspect(&job, &ctx, &file)?;
    let source = info
        .video
        .ok_or_else(|| unsupported("A video track is required"))?;
    let sound = info.audio.filter(|_| !args.video_only);
    if sound.is_some_and(Audio::waveform_only) {
        return Err(unsupported(
            "Cannot convert this soundtrack without losing audio information",
        ));
    }
    let size = Size::fit(source, args.max_width, args.max_height)?;
    let (container, name, mime) = args.profile.target();
    let mut output = Output::create(&job, name, mime)?;
    let input = Movie {
        file: &file,
        ctx: &ctx,
        container: info.container,
        source,
        sound,
    };
    let samples = input.convert(&job, &args, size, &output)?;
    let result = verify(&job, &ctx, &mut output, container)?;
    if !result.video.is_some_and(|v| {
        v.codec == args.profile.codec()
            && v.frames == source.frames
            && v.width == size.width
            && v.height == size.height
            && v.rotation == 0
            && v.end_us.abs_diff(source.end_us) <= 2_000
    }) || sound.is_some() != result.audio.is_some()
    {
        return Err(internal("Completed video failed stream validation"));
    }
    if let Some(audio) = sound {
        verify_audio(audio, result.audio, args.profile.audio(), samples)?;
    }
    output.publish(&job)?;
    Ok(result)
}

struct Movie<'a> {
    file: &'a File,
    ctx: &'a RuntimeContext,
    container: Container,
    source: Video,
    sound: Option<Audio>,
}

impl Movie<'_> {
    fn convert(
        &self,
        job: &Job<'_>,
        args: &VideoRequest,
        size: Size,
        output: &Output,
    ) -> Result<u32> {
        let format = args.profile.audio();
        let length = if format == Format::Aac {
            self.sound.map(sound::aac_length).transpose()?
        } else {
            None
        };
        let mut reader = Reader::reopen(self.ctx, self.container, self.file)?;
        let streams = reader.demux().streams();
        let track = |index| {
            streams
                .iter()
                .find(|s| s.index == index)
                .ok_or_else(missing)
        };
        let video = track(self.source.track)?;
        let rate = video.params.frame_rate.unwrap_or_else(|| {
            Rational::new(
                i64::from(self.source.frames) * 1_000_000,
                self.source.end_us,
            )
            .reduced()
        });
        let mut decoder = VideoDecoder::new(job, self.ctx, video, self.source, size)?;
        let mut encoder = None;
        let mut out = vec![args.stream(job, size, rate)];
        let mut sound = if let Some(a) = self.sound {
            let encoding = Sound::new(self.ctx, a, format, 1)?;
            out.push(encoding.encoder.stream());
            Some((
                a.track,
                Pcm::new(job, self.ctx, track(a.track)?, a, self.container)?,
                encoding,
            ))
        } else {
            None
        };
        let mut mux = Mux::new(
            self.ctx,
            output,
            args.profile.target().0,
            out,
            Some(self.source),
            length,
        )?;
        let mut progress = Progress::new("Encoding video");
        while let Some(packet) = reader.next()? {
            job.check()?;
            if packet.stream_index == self.source.track {
                self.pictures(job, &mut decoder, &mut encoder, &mut mux, Some(&packet))?;
                progress.report(job, decoder.frames, Some(self.source.frames))?;
            } else if let Some((id, pcm, sink)) = &mut sound {
                if *id != packet.stream_index {
                    return Err(missing());
                }
                pcm.feed(job, Some(&packet), |frame| {
                    sink.feed(job, &mut mux, Some(frame))
                })?;
            }
        }
        self.pictures(job, &mut decoder, &mut encoder, &mut mux, None)?;
        encoder.ok_or_else(missing)?.send(job, &mut mux, None)?;
        let samples = if let Some((_, mut pcm, mut sink)) = sound {
            pcm.feed(job, None, |frame| sink.feed(job, &mut mux, Some(frame)))?;
            sink.feed(job, &mut mux, None)?;
            sink.samples()
        } else {
            0
        };
        job.call.progress("Finalizing video", None);
        mux.finish(job)?;
        Ok(samples)
    }

    fn pictures(
        &self,
        job: &Job<'_>,
        decoder: &mut VideoDecoder,
        encoder: &mut Option<Encoder>,
        mux: &mut Mux<'_>,
        packet: Option<&Packet>,
    ) -> Result<()> {
        decoder.feed(job, packet, |mut frame, signal| {
            let encoder = match encoder {
                Some(active) => {
                    mux.check_color(signal)?;
                    active
                }
                None => encoder.insert(mux.video_encoder(job, signal)?),
            };
            let pts = frame
                .pts
                .and_then(|n| self.source.time_base.rescale_checked(n, CLOCK))
                .ok_or_else(missing)?;
            frame.pts = Some(pts);
            encoder.send(job, mux, Some(&Frame::Video(frame)))
        })
    }
}
