//! Check physical extents and allocation-driving counts before opening a
//! demuxer. Lengths in a container are claims, even inside a small file.

use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
};

use oxideav_mkv::{ebml, ids};
mod mp4;

use super::Container;
use crate::job::{Job, Result, decode_error, limit, read_error, unsupported};

pub const MAX_PACKET: usize = 4 * 1024 * 1024;
pub const MAX_PACKETS: u32 = 250_000;
const MAX_METADATA: u64 = 8 * 1024 * 1024;
type Reader = BufReader<File>;

fn truncated() -> rusthost_plugin::protocol::CallError {
    unsupported("Invalid container length or incomplete file")
}

fn read<const N: usize>(input: &mut Reader) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes).map_err(|e| read_error(&e))?;
    Ok(bytes)
}

fn number(input: &mut Reader) -> Result<u32> {
    Ok(u32::from_be_bytes(read(input)?))
}

fn seek(input: &mut Reader, pos: u64) -> Result<()> {
    input
        .seek(SeekFrom::Start(pos))
        .map_err(|e| read_error(&e))?;
    Ok(())
}

fn extent(pos: u64, size: u64, end: u64) -> Result<u64> {
    pos.checked_add(size)
        .filter(|&n| n <= end)
        .ok_or_else(truncated)
}

pub fn inspect(
    job: &Job<'_>,
    ctx: &oxideav_core::RuntimeContext,
    file: &File,
) -> Result<(Container, super::Reader, u64)> {
    let len = file.metadata().map_err(|e| read_error(&e))?.len();
    let mut input = BufReader::new(file.try_clone().map_err(|e| read_error(&e))?);
    seek(&mut input, 0)?;
    let header = read::<12>(&mut input)?;
    seek(&mut input, 0)?;
    let mut movie = mp4::Layout::default();
    let format = match &header {
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => {
            movie.check(job, &mut input, len, 0)?;
            Container::Mp4
        }
        [0x1a, 0x45, 0xdf, 0xa3, ..] => {
            Webm::default().check(job, &mut input, len, 0)?;
            Container::Webm
        }
        [b'R', b'I', b'F', b'F', a, b, c, d, b'W', b'A', b'V', b'E'] => {
            if u64::from(u32::from_le_bytes([*a, *b, *c, *d])) + 8 != len {
                return Err(truncated());
            }
            wav(&mut input, len)?;
            Container::Wav
        }
        [b'f', b'L', b'a', b'C', ..] => {
            flac(&mut input, len)?;
            Container::Flac
        }
        [b'O', b'g', b'g', b'S', ..] => {
            ogg(job, &mut input, len)?;
            Container::Ogg
        }
        [0xff, 0xf0 | 0xf1 | 0xf8 | 0xf9, ..] => {
            adts(job, &mut input, len)?;
            Container::Adts
        }
        [0xff, 0xe0..=0xff, ..] => Container::Mp3,
        [b'I', b'D', b'3', _, _, _, a, b, c, d, ..] => {
            let size = [a, b, c, d].into_iter().try_fold(0_u64, |sum, &part| {
                (part < 128)
                    .then_some(sum * 128 + u64::from(part))
                    .ok_or_else(truncated)
            })?;
            if size > MAX_METADATA || size + 10 >= len {
                return Err(unsupported("Invalid or excessive ID3 data"));
            }
            Container::Mp3
        }
        _ => return Err(unsupported("Unrecognized media container")),
    };
    seek(&mut input, 0)?;
    let reader = super::Reader::open(ctx, format, input)?;
    if let super::Reader::Mp4(m) = &reader {
        movie.verify(job, m)?;
    }
    Ok((format, reader, len))
}

#[derive(Default)]
struct Webm {
    tracks: u8,
    elements: u32,
    metadata: u64,
    segment: bool,
}

impl Webm {
    fn check(&mut self, job: &Job<'_>, input: &mut Reader, end: u64, depth: u8) -> Result<()> {
        while input.stream_position().map_err(|e| read_error(&e))? < end {
            let h = ebml::read_element_header(input).map_err(decode_error)?;
            let start = input.stream_position().map_err(|e| read_error(&e))?;
            let next = extent(start, h.size, end)?;
            self.elements += 1;
            if self.elements % 256 == 1 {
                job.check()?;
            }
            if depth > 6 || self.elements > 2 * MAX_PACKETS {
                return Err(limit("Excessive WebM structure"));
            }
            match h.id {
                ids::ATTACHMENTS | ids::CONTENT_ENCODINGS | ids::CHAPTERS => {
                    return Err(unsupported(
                        "WebM attachments, track encodings and chapters are unsupported",
                    ));
                }
                ids::FLAG_ENABLED => {
                    let bytes = usize::try_from(h.size).map_err(|_e| truncated())?;
                    if ebml::read_uint(input, bytes).map_err(decode_error)? != 1 {
                        return Err(unsupported("Disabled WebM tracks are unsupported"));
                    }
                    continue;
                }
                ids::SIMPLE_BLOCK | ids::BLOCK => {
                    if !(4..=4 * 1024 * 1024).contains(&h.size) {
                        return Err(limit("Invalid WebM block size"));
                    }
                    // The demuxer can deliver invisible blocks as ordinary
                    // packets. Re-encoding those would make them visible.
                    let (track, width) = ebml::read_vint(input, false).map_err(decode_error)?;
                    let used = u64::try_from(width).map_err(|_e| truncated())? + 3;
                    if track == 0 || used >= h.size {
                        return Err(truncated());
                    }
                    let [_, _, flags] = read::<3>(input)?;
                    if flags & 0x08 != 0 {
                        return Err(unsupported("Invisible WebM blocks are unsupported"));
                    }
                    input
                        .seek_relative(i64::try_from(h.size - used).map_err(|_e| truncated())?)
                        .map_err(|e| read_error(&e))?;
                    continue;
                }
                ids::SEGMENT | ids::CLUSTER | ids::BLOCK_GROUP | ids::TRACKS | ids::TRACK_ENTRY => {
                    if h.id == ids::SEGMENT
                        && (depth != 0 || std::mem::replace(&mut self.segment, true))
                    {
                        return Err(unsupported("Expected a single WebM segment"));
                    }
                    if h.id == ids::TRACK_ENTRY {
                        self.tracks += 1;
                        if self.tracks > 2 {
                            return Err(unsupported("Too many WebM tracks"));
                        }
                    }
                    self.check(job, input, next, depth + 1)?;
                    continue;
                }
                _ => {
                    self.metadata += h.size;
                    if self.metadata > MAX_METADATA
                        || (h.id == ids::CODEC_PRIVATE && h.size > 1024 * 1024)
                    {
                        return Err(limit("WebM metadata too large"));
                    }
                }
            }
            input
                .seek_relative(i64::try_from(h.size).map_err(|_e| truncated())?)
                .map_err(|e| read_error(&e))?;
        }
        if depth == 0 && (!self.segment || self.tracks == 0) {
            return Err(truncated());
        }
        Ok(())
    }
}

fn flac(input: &mut Reader, end: u64) -> Result<()> {
    seek(input, 4)?;
    for _ in 0..128 {
        let [tag, a, b, c] = read(input)?;
        let size = u64::from(u32::from_be_bytes([0, a, b, c]));
        let next = extent(
            input.stream_position().map_err(|e| read_error(&e))?,
            size,
            end,
        )?;
        if next > MAX_METADATA {
            break;
        }
        if tag & 128 != 0 {
            return Ok(());
        }
        seek(input, next)?;
    }
    Err(limit("Excessive FLAC metadata"))
}

fn adts(job: &Job<'_>, input: &mut Reader, end: u64) -> Result<()> {
    let mut pos = 0;
    let mut config = None;
    for n in 0..MAX_PACKETS {
        if n % 256 == 0 {
            job.check()?;
        }
        let (header, _) =
            oxideav_aac::adts::AdtsHeader::parse(&read::<9>(input)?).map_err(|_e| truncated())?;
        let shape = (header.sample_rate(), header.channel_configuration);
        if header.payload_len() == 0
            || header.audio_object_type() != 2
            || header.number_of_raw_data_blocks_in_frame != 1
            || !(1..=2).contains(&header.channel_configuration)
            || config.replace(shape).is_some_and(|prev| prev != shape)
        {
            return Err(unsupported("Expected complete AAC-LC frames"));
        }
        pos = extent(pos, u64::from(header.aac_frame_length), end)?;
        if pos == end {
            return Ok(());
        }
        seek(input, pos)?;
    }
    Err(limit("Too many AAC packets"))
}

fn wav(input: &mut Reader, end: u64) -> Result<()> {
    seek(input, 12)?;
    let mut alignment = None;
    let mut data = false;
    let mut pos = 12;
    let mut metadata = 0;
    for _ in 0..256 {
        let tag = read::<4>(input)?;
        let length = u64::from(u32::from_le_bytes(read(input)?));
        let next = extent(pos + 8, length + length % 2, end)?;
        if &tag == b"data" {
            let align = alignment.ok_or_else(truncated)?;
            if data || length == 0 || !length.is_multiple_of(align) {
                return Err(unsupported("Expected complete PCM sample frames"));
            }
            data = true;
        } else {
            metadata += length;
            if metadata > MAX_METADATA {
                return Err(limit("Excessive WAV metadata"));
            }
            if &tag == b"fmt " {
                if alignment.is_some() || !matches!(length, 16 | 18 | 40) {
                    return Err(unsupported("Expected one PCM format description"));
                }
                let encoding = u16::from_le_bytes(read(input)?);
                let channels = u16::from_le_bytes(read(input)?);
                let rate = u32::from_le_bytes(read(input)?);
                let bytes_per_second = u32::from_le_bytes(read(input)?);
                let align = u16::from_le_bytes(read(input)?);
                let bits = u16::from_le_bytes(read(input)?);
                let format = match (encoding, length) {
                    (0xfffe, 40) => {
                        let extra = u16::from_le_bytes(read(input)?);
                        let valid = u16::from_le_bytes(read(input)?);
                        let mask = u32::from_le_bytes(read(input)?);
                        let subtype = u16::from_le_bytes(read(input)?);
                        if extra != 22
                            || valid != bits
                            || !matches!((channels, mask), (_, 0) | (1, 4) | (2, 3))
                            || read::<14>(input)?
                                != [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]
                        {
                            return Err(unsupported("Invalid extensible PCM format"));
                        }
                        subtype
                    }
                    (_, 16) => encoding,
                    (_, 18) if read::<2>(input)? == [0, 0] => encoding,
                    _ => return Err(truncated()),
                };
                if !matches!((format, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64))
                    || !(1..=2).contains(&channels)
                    || align != (bits / 8) * channels
                    || rate.checked_mul(u32::from(align)) != Some(bytes_per_second)
                {
                    return Err(unsupported("Expected interleaved mono or stereo PCM WAV"));
                }
                alignment = Some(u64::from(align));
            }
        }
        if next == end {
            return if data { Ok(()) } else { Err(truncated()) };
        }
        pos = next;
        seek(input, next)?;
    }
    Err(limit("Too many WAV chunks"))
}

fn append(input: &mut Reader, buffer: &mut Vec<u8>, n: usize) -> Result<()> {
    let start = buffer.len();
    buffer.resize(start + n, 0);
    input
        .read_exact(buffer.get_mut(start..).ok_or_else(truncated)?)
        .map_err(|e| read_error(&e))
}

// A page has at most 255 lacing bytes, each describing at most 255 bytes.
// Check CRC and continuation before the demuxer joins the header packets.
fn ogg(job: &Job<'_>, input: &mut Reader, end: u64) -> Result<()> {
    let mut buffer = Vec::with_capacity(27 + 255 * 256);
    let mut serial = None;
    let mut pending = 0;
    let mut granule = 0;
    let mut pos = 0;
    for sequence in 0..MAX_PACKETS {
        job.check()?;
        buffer.clear();
        let header = read::<27>(input)?;
        let segments = usize::from(*header.last().ok_or_else(truncated)?);
        buffer.extend(header);
        append(input, &mut buffer, segments)?;
        let bytes = buffer
            .get(27..)
            .ok_or_else(truncated)?
            .iter()
            .map(|&n| usize::from(n))
            .sum::<usize>();
        append(input, &mut buffer, bytes)?;
        let (page, consumed) = oxideav_ogg::page::Page::parse(&buffer).map_err(decode_error)?;
        if page.seq_no != sequence
            || page.is_first() != (sequence == 0)
            || page.is_continued() != (pending != 0)
            || page.flags & !7 != 0
            || serial
                .replace(page.serial)
                .is_some_and(|s| s != page.serial)
        {
            return Err(unsupported("Expected one continuous Ogg stream"));
        }
        if page.granule_position >= granule {
            granule = page.granule_position;
        } else if page.granule_position != -1
            || page.is_last()
            || page.lacing.iter().any(|&n| n < 255)
        {
            return Err(unsupported("Inconsistent Ogg granule positions"));
        }
        for &n in &page.lacing {
            pending += usize::from(n);
            if pending > MAX_PACKET {
                return Err(limit("Ogg packet too large"));
            }
            if n < 255 {
                pending = 0;
            }
        }
        pos = extent(pos, u64::try_from(consumed).map_err(|_e| truncated())?, end)?;
        if page.is_last() || pos == end {
            return if page.is_last() && pos == end && pending == 0 {
                Ok(())
            } else {
                Err(truncated())
            };
        }
    }
    Err(limit("Too many Ogg pages"))
}
