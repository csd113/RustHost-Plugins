//! On-demand Image jobs. The SDK owns framing, dispatch and process lifetime.

mod animation;
mod api;
mod decode;
mod encode;
mod files;
mod job;
mod read;
mod resize;
mod transform;

use rusthost_plugin::{
    Call, Plugin,
    protocol::{CallError, code},
};

use api::{Convert, Converted, Details, Format, Inspect, Inspected, Output, Thumbnail};
use decode::Header;
use job::Job;
use transform::Transform;

type Result<T> = std::result::Result<T, CallError>;

fn invalid(message: &'static str) -> CallError {
    CallError::new(code::INVALID_ARGUMENTS, message)
}
fn unsupported(message: &'static str) -> CallError {
    CallError::new(code::UNSUPPORTED_INPUT, message)
}
fn limit(message: &'static str) -> CallError {
    CallError::new(code::LIMIT_EXCEEDED, message)
}
fn internal(message: &'static str) -> CallError {
    CallError::new(code::INTERNAL, message)
}

fn main() -> rusthost_plugin::Result<()> {
    Plugin::from_manifest(include_str!("../plugin.toml"))?
        .job("rusthost-image.inspect", inspect)
        .job("rusthost-image.convert", |call, args| {
            convert(call, &args, Operation::Convert)
        })
        .job("rusthost-image.convert-with-exif", |call, args| {
            convert(call, &args, Operation::KeepExif)
        })
        .job("rusthost-image.thumbnail", thumbnail)
        .run()
}

struct Source {
    data: Vec<u8>,
    header: Header,
    work: u64,
}

impl Source {
    fn open(job: &Job<'_>) -> Result<Self> {
        let mut data = files::read(job)?;
        let header = decode::identify(job, &mut data)?;
        job.source_size(header.orientation.size(header.size))?;
        let work = job.decoding(
            header.format,
            header.size,
            header.playback,
            header.extra_pixels,
        )?;
        Ok(Self { data, header, work })
    }

    fn frames(&self, job: &Job<'_>, mut emit: impl FnMut(&[u8], u32) -> Result<()>) -> Result<()> {
        if self.header.format == Format::Gif {
            animation::visit(job, &self.header, &self.data, emit)
        } else if self.header.webp_animation.is_some() {
            decode::webp::visit(job, &self.header, &self.data, emit)
        } else {
            let result = decode::still(job, &self.header, &self.data);
            job.check()?;
            emit(&result?, 0)
        }
    }
}

fn inspect(call: &Call, _args: Inspect) -> Result<Inspected> {
    let job = Job::start(call)?;
    let source = Source::open(&job)?;
    let mut alpha = false;
    source.frames(&job, |pixels, _ms| {
        alpha |= encode::transparent(&job, pixels)?;
        Ok(())
    })?;
    job.check()?;
    let header = source.header;
    Ok(Inspected {
        format: header.format,
        image: Details {
            size: header.orientation.size(header.size),
            bytes: job.source.size,
            alpha,
            playback: header.playback,
        },
    })
}

fn thumbnail(call: &Call, args: Thumbnail) -> Result<Converted> {
    let params = Convert {
        width: Some(args.width),
        height: Some(args.height),
        ..Convert::default()
    };
    convert(call, &params, Operation::Thumbnail)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Convert,
    KeepExif,
    Thumbnail,
}

fn convert(call: &Call, args: &Convert, operation: Operation) -> Result<Converted> {
    let job = Job::start(call)?;
    let mode = args.encoding()?;
    if operation == Operation::KeepExif
        && (!job.limits.allow_exif || !matches!(call.caller().kind.as_str(), "operator" | "app"))
    {
        return Err(CallError::new(
            code::NOT_APPROVED,
            "EXIF retention is disabled",
        ));
    }
    let source = Source::open(&job)?;
    let header = &source.header;
    if header.format == Format::Gif && args.format != Output::Webp {
        return Err(unsupported("GIF input requires WebP output"));
    }
    if header.webp_animation.is_some()
        && (args.format != Output::Webp || operation == Operation::KeepExif)
    {
        return Err(unsupported(
            "animated WebP requires WebP output without EXIF retention",
        ));
    }
    let exif = if operation == Operation::KeepExif {
        Some(
            header
                .exif
                .as_deref()
                .ok_or_else(|| unsupported("no supported EXIF record to retain"))?,
        )
    } else {
        None
    };
    let transform = Transform::new(
        header.size,
        header.orientation,
        args,
        operation == Operation::Thumbnail,
    )?;
    // WebP can carry a single timed frame. Keep its animation container
    // except for an explicit first-frame preview. GIF previews stay animated.
    let animated = if header.webp_animation.is_some() {
        operation != Operation::Thumbnail
    } else {
        header.playback.frames > 1
    };
    let animation = animated.then_some(header.playback);
    job.encoding(
        header,
        transform.output,
        mode,
        source.work,
        animation.map_or(1, |p| p.frames),
    )?;
    let writer = encode::Writer {
        transform,
        mode,
        animation,
        exif,
    };
    writer.write(&job, &source)
}
