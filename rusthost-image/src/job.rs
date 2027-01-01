//! Resource checks for the single active call in this process.

use std::cell::Cell;

use rusthost_plugin::{
    Call, Input,
    protocol::{CallError, code},
};
use serde::Deserialize;

use crate::{
    Result,
    api::{Encoding, Format, Playback},
    decode::Header,
    internal, invalid, limit,
    transform::Size,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    max_input_bytes: u64,
    max_output_bytes: u64,
    pub max_width: u32,
    pub max_height: u32,
    max_source_pixels: u64,
    max_destination_pixels: u64,
    pub max_frames: u32,
    max_total_pixels: u64,
    pub max_duration_ms: u64,
    pub max_metadata_bytes: u64,
    pub max_heic_tiles: u32,
    pub max_working_bytes: u64,
    pub allow_exif: bool,
}

pub struct Job<'a> {
    pub call: &'a Call,
    pub limits: Limits,
    pub source: Input,
    metadata: Cell<u64>,
}

impl<'a> Job<'a> {
    pub fn start(call: &'a Call) -> Result<Self> {
        let limits: Limits = call
            .settings()
            .map_err(|_error| internal("invalid Image settings"))?;
        if call.worker_threads() == 0 {
            return Err(limit("one worker is required"));
        }
        let [source]: [Input; 1] = call
            .inputs("source")
            .try_into()
            .map_err(|_inputs| invalid("exactly one source file is required"))?;
        if source.size > limits.max_input_bytes {
            return Err(limit("compressed input is too large"));
        }
        let job = Self {
            call,
            limits,
            source,
            metadata: Cell::new(0),
        };
        job.stage("inspecting")?;
        job.memory(0)?;
        Ok(job)
    }

    pub fn check(&self) -> Result<()> {
        if self.call.remaining().is_zero() {
            return Err(CallError::new(code::TIMED_OUT, "image job timed out"));
        }
        self.call.check_cancelled()
    }

    pub fn stage(&self, name: &str) -> Result<()> {
        self.check()?;
        self.call.progress(name, None);
        Ok(())
    }

    pub fn max_output(&self) -> u64 {
        self.call
            .max_output_bytes()
            .min(self.limits.max_output_bytes)
    }

    pub fn metadata(&self, bytes: usize) -> Result<()> {
        let total = self
            .metadata
            .get()
            .checked_add(amount(bytes)?)
            .ok_or_else(overflow)?;
        if total > self.limits.max_metadata_bytes {
            return Err(limit("metadata budget exceeded"));
        }
        self.metadata.set(total);
        self.memory(0)
    }

    pub fn memory(&self, scratch: u64) -> Result<()> {
        // Encoded input, parser/decoder copy, metadata, normalized profiles and
        // fixed tables. Each phase supplies its simultaneous large allocations.
        let total = self
            .source
            .size
            .checked_mul(2)
            .and_then(|n| n.checked_add(self.metadata.get().saturating_mul(4)))
            .and_then(|n| n.checked_add(8 * 1024 * 1024))
            .and_then(|n| n.checked_add(scratch))
            .ok_or_else(overflow)?;
        if total > self.limits.max_working_bytes {
            return Err(limit("estimated working memory exceeds the job budget"));
        }
        Ok(())
    }

    pub fn source_size(&self, size: Size) -> Result<()> {
        self.dimensions(size, self.limits.max_source_pixels)?;
        self.total(size.pixels())
    }

    fn dimensions(&self, size: Size, max_pixels: u64) -> Result<()> {
        if size.width > self.limits.max_width
            || size.height > self.limits.max_height
            || size.pixels() > max_pixels
        {
            return Err(limit("image dimensions or pixel count exceed the limit"));
        }
        size.bytes()?;
        Ok(())
    }

    pub fn total(&self, pixels: u64) -> Result<()> {
        if pixels > self.limits.max_total_pixels {
            return Err(limit("cumulative pixel budget exceeded"));
        }
        Ok(())
    }

    pub fn decoding(
        &self,
        format: Format,
        size: Size,
        playback: Playback,
        extra: u64,
    ) -> Result<u64> {
        self.source_size(size)?;
        if playback.frames > self.limits.max_frames
            || playback.duration_ms > self.limits.max_duration_ms
        {
            return Err(limit("frame count or duration exceeds the limit"));
        }
        let work = size
            .pixels()
            .checked_mul(u64::from(playback.frames))
            .and_then(|n| n.checked_add(extra))
            .ok_or_else(overflow)?;
        self.total(work)?;
        // Includes conversion to RGBA8. GIF holds a rectangular frame,
        // composited canvas and (for Previous) one saved canvas. HEIC charges
        // the coded planes and tile arrays separately during preflight.
        let per_pixel = match format {
            Format::Gif | Format::Bmp => 12,
            Format::Webp | Format::Tiff | Format::Heic => 24,
            Format::Png | Format::Jpeg => 32,
        };
        self.memory(size.cost(per_pixel)?)?;
        Ok(work)
    }

    pub fn encoding(
        &self,
        source: &Header,
        dest: Size,
        mode: Encoding,
        work: u64,
        frames: u32,
    ) -> Result<()> {
        self.dimensions(dest, self.limits.max_destination_pixels)?;
        if dest.width.max(dest.height) > mode.max_side() {
            return Err(limit("output exceeds the format's dimensions"));
        }
        self.total(
            dest.pixels()
                .checked_mul(u64::from(frames))
                .and_then(|n| n.checked_add(work))
                .ok_or_else(overflow)?,
        )?;
        if let Some(animation) = &source.webp_animation {
            // Decoding the next rectangle overlaps the previous encoded
            // buffer, including when validating the tail of a preview.
            self.memory(
                animation
                    .scratch
                    .checked_add(dest.cost(16)?)
                    .ok_or_else(overflow)?,
            )?;
        }
        // One frame at a time. Allow for the live source, transformed RGBA,
        // optional RGB conversion, backend planes and compressed buffers.
        let bytes = match mode {
            Encoding::Webp { quality: Some(_) } => 56,
            Encoding::Webp { quality: None } | Encoding::Png => 40,
            Encoding::Jpeg {
                quality: _,
                background: _,
            } => 32,
        };
        let retained = source
            .size
            .cost(if source.format == Format::Gif { 12 } else { 4 })?;
        // A small thumbnail can still require a full oriented crop and
        // resize intermediate. The shorter pass has at most max(src, dst)
        // pixels. An animation also keeps the preceding encoded capacity.
        let transforms = source
            .size
            .cost(8)?
            .checked_add(dest.cost(if frames > 1 { 24 } else { 8 })?)
            .ok_or_else(overflow)?;
        self.memory(
            retained
                .checked_add(dest.cost(bytes)?.max(transforms))
                .ok_or_else(overflow)?,
        )
    }
}

pub fn overflow() -> CallError {
    limit("image size cannot be represented safely")
}

pub fn amount(n: usize) -> Result<u64> {
    u64::try_from(n).map_err(|_error| overflow())
}

pub fn length(n: u64) -> Result<usize> {
    usize::try_from(n).map_err(|_error| overflow())
}

pub fn buffer(bytes: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(bytes)
        .map_err(|_error| limit("image buffer unavailable"))?;
    data.resize(bytes, 0);
    Ok(data)
}
