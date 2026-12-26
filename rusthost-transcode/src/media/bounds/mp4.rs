//! Bound all table counts before the library opens the movie. Then verify
//! the demuxer's resolved samples against physical media extents.
use super::{MAX_METADATA, MAX_PACKET, MAX_PACKETS, Reader, extent, number, read, seek, truncated};
use crate::job::{Job, Result, decode_error, limit, read_error, unsupported};
use oxideav_core::{Demuxer, MediaType, StreamInfo};
use oxideav_mp4::{boxes::read_box_header, demux::Mp4Demuxer};
use std::{io::Seek, ops::Range};

#[derive(Default)]
pub(super) struct Layout {
    boxes: u32,
    movie: bool,
    tracks: usize,
    durations: Vec<(u32, u64)>,
    samples: u32,
    data: Vec<Range<u64>>,
}

impl Layout {
    pub(super) fn check(
        &mut self,
        job: &Job<'_>,
        input: &mut Reader,
        end: u64,
        depth: u8,
    ) -> Result<()> {
        let mut timing = None;
        let mut samples = None;
        let mut composition = None;
        let mut edits = false;
        while input.stream_position().map_err(|e| read_error(&e))? < end {
            job.check()?;
            let header = read_box_header(input)
                .map_err(decode_error)?
                .ok_or_else(truncated)?;
            let start = input.stream_position().map_err(|e| read_error(&e))?;
            let size = header.payload_size().ok_or_else(truncated)?;
            let next = extent(start, size, end)?;
            self.boxes += 1;
            if depth > 6 || self.boxes > 4096 || (header.fourcc != *b"mdat" && size > MAX_METADATA)
            {
                return Err(limit("Excessive MP4 metadata"));
            }
            match &header.fourcc {
                b"mdat" if depth == 0 && self.data.len() < 64 => self.data.push(start..next),
                b"mdat" => return Err(unsupported("Invalid MP4 media extents")),
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"edts" => {
                    if &header.fourcc == b"trak" {
                        self.tracks += 1;
                        if self.tracks > 2 {
                            return Err(unsupported("Select a file with at most two tracks"));
                        }
                    }
                    if &header.fourcc == b"moov" {
                        if self.movie || depth != 0 {
                            return Err(truncated());
                        }
                        self.movie = true;
                    }
                    self.check(job, input, next, depth + 1)?;
                }
                b"tkhd" => {
                    let (id, duration) = track_duration(input, size)?;
                    if self.durations.len() >= 2 || self.durations.iter().any(|(t, _)| *t == id) {
                        return Err(truncated());
                    }
                    self.durations.push((id, duration));
                }
                b"moof" | b"mvex" | b"pssh" | b"senc" | b"stz2" => {
                    return Err(unsupported(
                        "Fragmented, protected or compact-table MP4 is unsupported",
                    ));
                }
                b"stsz" | b"stts" | b"ctts" | b"stsc" | b"stco" | b"co64" | b"stss" | b"stsd"
                | b"elst" => {
                    if header.fourcc == *b"elst" && std::mem::replace(&mut edits, true) {
                        return Err(unsupported("Multiple MP4 edit lists"));
                    }
                    let n = sample_table(job, input, header.fourcc, size)?;
                    let previous = match &header.fourcc {
                        b"stsz" => samples.replace(n),
                        b"stts" => timing.replace(n),
                        b"ctts" => composition.replace(n),
                        _ => None,
                    };
                    if previous.is_some() {
                        return Err(truncated());
                    }
                }
                _ => (),
            }
            seek(input, next)?;
        }
        if samples != timing || composition.is_some_and(|n| Some(n) != samples) {
            return Err(unsupported("Conflicting MP4 sample counts"));
        }
        if let Some(count) = samples {
            self.samples = self
                .samples
                .checked_add(count)
                .filter(|&n| n <= MAX_PACKETS)
                .ok_or_else(|| limit("Too many MP4 samples"))?;
        }
        Ok(())
    }
}

// The public demuxer exposes mdhd duration, but not the tkhd duration
// after applying edits. Both versions store the latter in movie ticks.
fn track_duration(input: &mut Reader, size: u64) -> Result<(u32, u64)> {
    let version = number(input)? >> 24;
    match version {
        0 if size >= 84 => {
            let _times = read::<8>(input)?;
        }
        1 if size >= 96 => {
            let _times = read::<16>(input)?;
        }
        _ => return Err(truncated()),
    }
    let id = number(input)?;
    let _reserved = number(input)?;
    let duration = if version == 0 {
        u64::from(number(input)?)
    } else {
        u64::from_be_bytes(read(input)?)
    };
    Ok((id, duration))
}

fn sample_table(job: &Job<'_>, input: &mut Reader, fourcc: [u8; 4], size: u64) -> Result<u32> {
    let kind = &fourcc;
    if size < if kind == b"stsz" { 12 } else { 8 } {
        return Err(truncated());
    }
    let _version_flags = number(input)?;
    let fixed = if kind == b"stsz" { number(input)? } else { 0 };
    let count = number(input)?;
    if count > MAX_PACKETS || (kind == b"stsd" && count != 1) || (kind == b"elst" && count > 1) {
        return Err(unsupported(
            "Excessive MP4 samples, multiple descriptions or complex edits",
        ));
    }
    let (base, step) = match kind {
        b"stsz" => (12, if fixed == 0 { 4 } else { 0 }),
        b"stco" | b"stss" => (8, 4),
        b"stts" | b"ctts" | b"co64" => (8, 8),
        b"stsc" => (8, 12),
        _ => (8, 0),
    };
    if size < u64::from(base + step * count) {
        return Err(truncated());
    }
    let mut expanded = 0_u32;
    if kind == b"stsz" && fixed != 0 {
        check_packet_size(fixed)?;
    } else if kind == b"stsc" {
        let mut last = 0;
        for i in 0..count {
            if i.is_multiple_of(1024) {
                job.check()?;
            }
            let chunk = number(input)?;
            let samples = number(input)?;
            let entry = number(input)?;
            if chunk <= last
                || (i == 0 && chunk != 1)
                || chunk > MAX_PACKETS
                || !(1..=MAX_PACKETS).contains(&samples)
                || entry != 1
            {
                return Err(unsupported("Invalid MP4 sample-to-chunk mapping"));
            }
            last = chunk;
        }
    } else if matches!(kind, b"stsz" | b"stts" | b"ctts") {
        for i in 0..count {
            if i.is_multiple_of(1024) {
                job.check()?;
            }
            let n = number(input)?;
            if kind == b"stsz" {
                check_packet_size(n)?;
            } else {
                if n == 0 || n > MAX_PACKETS - expanded {
                    return Err(limit("Too many MP4 timing entries"));
                }
                expanded += n;
                let _delta = number(input)?;
            }
        }
    }
    if matches!(kind, b"stts" | b"ctts") {
        Ok(expanded)
    } else {
        Ok(count)
    }
}

fn check_packet_size(n: u32) -> Result<()> {
    if n == 0 || !usize::try_from(n).is_ok_and(|n| n <= MAX_PACKET) {
        return Err(limit("Invalid MP4 sample size"));
    }
    Ok(())
}

impl Layout {
    pub(super) fn verify(&self, job: &Job<'_>, mp4: &Mp4Demuxer) -> Result<()> {
        if !self.movie
            || mp4.movie_header().timescale == 0
            || mp4.movie_header().rate != 1 << 16
            || self.samples == 0
            || self.tracks != mp4.streams().len()
            || self.tracks != self.durations.len()
            || self.data.is_empty()
        {
            return Err(truncated());
        }
        let mut spans = Vec::new();
        for track in mp4.streams() {
            job.check()?;
            if mp4.sample_entry_count(track.index) != 1 {
                return Err(unsupported("Expected one clear description per track"));
            }
            let mut timing = Timing::default();
            for (i, sample) in mp4.samples(track.index).into_iter().enumerate() {
                if i.is_multiple_of(1024) {
                    job.check()?;
                }
                check_packet_size(sample.size)?;
                timing.observe(sample.composition_time, sample.duration)?;
                let start = sample.offset;
                let index = self.data.partition_point(|r| r.end <= start);
                let media = self
                    .data
                    .get(index)
                    .filter(|r| r.contains(&start))
                    .ok_or_else(truncated)?;
                let end = extent(start, u64::from(sample.size), media.end)?;
                spans.push((start, end));
            }
            timing.verify(job, mp4, track, &self.durations)?;
        }
        spans.sort_unstable();
        let mut end = 0;
        if u32::try_from(spans.len()) != Ok(self.samples)
            || spans.into_iter().any(|(start, next)| {
                let overlap = start < end;
                end = next;
                overlap
            })
        {
            return Err(unsupported("Overlapping or incomplete MP4 samples"));
        }
        Ok(())
    }
}

// The longest track sets the movie duration. It cannot establish that a
// shorter track is meant to play in full. Never re-encode edited-out media.
#[derive(Default)]
struct Timing {
    first: Option<i64>,
    last: i64,
    end: i64,
    ticks: u64,
}

impl Timing {
    fn observe(&mut self, pts: i64, duration: i64) -> Result<()> {
        if duration <= 0 || pts < 0 {
            return Err(unsupported("Invalid MP4 sample timing"));
        }
        self.first = Some(self.first.map_or(pts, |start| start.min(pts)));
        self.last = self.last.max(pts);
        self.end = self
            .end
            .max(pts.checked_add(duration).ok_or_else(truncated)?);
        self.ticks = self
            .ticks
            .checked_add(u64::try_from(duration).map_err(|_e| truncated())?)
            .ok_or_else(truncated)?;
        Ok(())
    }

    fn verify(
        &self,
        job: &Job<'_>,
        mp4: &Mp4Demuxer,
        track: &StreamInfo,
        durations: &[(u32, u64)],
    ) -> Result<()> {
        let invalid = || unsupported("Disabled MP4 track, unsupported edit or inconsistent timing");
        let header = mp4.track_header(track.index).ok_or_else(truncated)?;
        let (_, duration) = *durations
            .iter()
            .find(|(id, _)| *id == header.track_id)
            .ok_or_else(truncated)?;
        let scale = u64::from(header.media_timescale);
        let movie = u64::from(mp4.movie_header().timescale);
        let start = self.first.ok_or_else(truncated)?;
        if header.flags & 3 != 3
            || scale == 0
            || duration == 0
            || header.media_duration != self.ticks
            || u64::try_from(self.end - start) != Ok(self.ticks)
        {
            return Err(invalid());
        }
        let offset = match mp4.edit_list(track.index) {
            [] => 0,
            [e] if e.media_rate_integer == 1
                && e.media_rate_fraction == 0
                && e.segment_duration == duration =>
            {
                e.media_time
            }
            _ => return Err(invalid()),
        };
        let (play, rate) = if track.params.media_type == MediaType::Audio
            && let Some(gap) = mp4.gapless_timing(track.index)
        {
            // Only the AAC priming and final padding accounted for by our
            // PCM reader may shorten an audio track.
            let rate = u64::from(track.params.sample_rate.ok_or_else(invalid)?);
            if start != 0
                || rate == 0
                || gap.conflict
                || u64::try_from(offset).ok().and_then(|n| n.checked_mul(rate))
                    != Some(gap.priming.checked_mul(scale).ok_or_else(invalid)?)
            {
                return Err(invalid());
            }
            (gap.valid, rate)
        } else {
            if offset != start {
                return Err(invalid());
            }
            (self.ticks, scale)
        };
        if play > rate * u64::from(job.settings.duration_seconds) {
            return Err(limit("Track exceeds max_duration_seconds"));
        }
        // Even a very short final picture must start inside the declared
        // presentation. Rounding to the movie clock cannot excuse a hidden frame.
        if track.params.media_type == MediaType::Video
            && u128::from(u64::try_from(self.last - start).map_err(|_e| invalid())?)
                * u128::from(movie)
                >= u128::from(duration) * u128::from(scale)
        {
            return Err(invalid());
        }
        // Compare in integer units before division. Permit less than one
        // tick of rounding, with a one millisecond ceiling.
        let difference = (u128::from(duration) * u128::from(rate))
            .abs_diff(u128::from(play) * u128::from(movie));
        if difference >= u128::from(rate)
            || difference * 1_000 > u128::from(rate) * u128::from(movie)
        {
            return Err(invalid());
        }
        Ok(())
    }
}
