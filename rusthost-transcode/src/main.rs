//! File jobs only. The SDK owns the protocol reader and cancellation signalling.

mod audio;
mod convert;
mod encode;
mod files;
mod frame;
mod job;
mod media;
mod video;
mod waveform;

use rusthost_plugin::Plugin;
use serde::{Deserialize, Deserializer, de::Error as _};

// The SDK returns deserialization errors verbatim. Do not echo arbitrary
// caller values, unknown keys, or media data in errors or diagnostics.
struct Args<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Args<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d)
            .map(Self)
            .map_err(|_e| D::Error::custom("Invalid parameters for this Transcode operation"))
    }
}

fn main() -> Result<(), &'static str> {
    // The SDK catches handler panics, after the process hook has run.
    std::panic::set_hook(Box::new(|_| {
        eprintln!("Transcode could not process the media job");
    }));
    run().map_err(|_e| "Transcode requires a compatible RustHost session")
}

fn run() -> rusthost_plugin::Result<()> {
    Plugin::from_manifest(include_str!("../plugin.toml"))?
        .job("rusthost-transcode.probe", |call, Args(args)| {
            media::probe(call, &args)
        })
        .job("rusthost-transcode.video", |call, Args(args)| {
            convert::video(call, args)
        })
        .job("rusthost-transcode.frame", |call, Args(args)| {
            frame::extract(call, args)
        })
        .job("rusthost-transcode.audio", |call, Args(args)| {
            convert::audio(call, args)
        })
        .job("rusthost-transcode.waveform", |call, Args(args)| {
            waveform::measure(call, args)
        })
        .run()
}
