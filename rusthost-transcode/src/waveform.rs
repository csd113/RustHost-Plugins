//! Bin i covers sample frames [ceil(i*N/B), ceil((i+1)*N/B)). Summing
//! squares across channels preserves out-of-phase stereo activity.

use rusthost_plugin::Call;
use serde::{Deserialize, Serialize};

use crate::{
    audio::Recording,
    files,
    job::{Job, Result, invalid, limit, unsupported},
    media,
};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    bins: u32,
    track: Option<u32>,
}

#[derive(Serialize)]
pub struct Envelope {
    track: u32,
    sample_rate: u32,
    samples: u32,
    duration_us: u64,
    bins: u32,
    peak: Vec<f64>,
    rms: Vec<f64>,
}

#[derive(Default)]
struct Level {
    squares: f64,
    peak: f64,
    count: u32,
}

impl Level {
    fn add(&mut self, sample: i16) {
        let value = f64::from(sample) / 32768.0;
        self.peak = self.peak.max(value.abs());
        self.squares = value.mul_add(value, self.squares);
        self.count += 1;
    }
}

pub fn measure(call: &Call, args: Request) -> Result<Envelope> {
    let job = Job::start(call)?;
    if args.bins == 0 {
        return Err(invalid("Request at least one waveform bin"));
    }
    if args.bins > job.settings.waveform_bins {
        return Err(limit("Requested resolution exceeds max_waveform_bins"));
    }
    let file = files::source(&job)?;
    let ctx = media::context();
    let info = media::inspect(&job, &ctx, &file)?;
    let audio = info
        .audio
        .ok_or_else(|| unsupported("The file has no audio track"))?;
    if args.track.is_some_and(|id| id != audio.track)
        || (info.video.is_some() && args.track.is_none())
    {
        return Err(invalid("Select the audio track index returned by probe"));
    }
    let source = Recording {
        file: &file,
        context: &ctx,
        container: info.container,
        audio,
    };
    let samples = audio.samples()?;
    if args.bins > samples {
        return Err(invalid("More bins than sample frames"));
    }
    let bins = usize::try_from(args.bins).map_err(|_e| invalid("Invalid resolution"))?;
    let rate = u64::from(audio.sample_rate);
    let mut envelope = Envelope {
        track: audio.track,
        sample_rate: audio.sample_rate,
        samples,
        duration_us: (u64::from(samples) * 1_000_000 + rate / 2) / rate,
        bins: args.bins,
        peak: Vec::with_capacity(bins),
        rms: Vec::with_capacity(bins),
    };
    let mut level = Level::default();
    let mut position = 0_u64;
    let mut bin = 1_u64;
    let boundary = |i: u64| (i * u64::from(samples)).div_ceil(u64::from(args.bins));
    let mut end = boundary(bin);
    let seen = source.walk(&job, "Measuring waveform", |frame| {
        let [data] = frame.data.as_slice() else {
            return Err(unsupported("Invalid PCM layout"));
        };
        for channels in data.chunks_exact(2 * usize::from(audio.channels)) {
            for &sample in channels.as_chunks::<2>().0 {
                level.add(i16::from_le_bytes(sample));
            }
            position += 1;
            if position == end {
                envelope.peak.push(level.peak);
                envelope
                    .rms
                    .push((level.squares / f64::from(level.count)).sqrt());
                level = Level::default();
                bin += 1;
                end = boundary(bin);
            }
        }
        job.check()
    })?;
    if samples != seen || envelope.peak.len() != bins {
        return Err(unsupported("Recording length changed while measuring"));
    }
    job.check()?;
    Ok(envelope)
}
