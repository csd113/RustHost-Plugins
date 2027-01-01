use std::{
    fs::File,
    io::{BufReader, Seek},
};

use oxideav_core::{Demuxer, Packet, RuntimeContext, StreamInfo, TimeBase};
use oxideav_mkv::demux::MkvDemuxer;
use oxideav_mp3::demuxer::Mp3Demuxer;
use oxideav_mp4::demux::Mp4Demuxer;
use oxideav_ogg::demux::OggDemuxer;

use super::{Container, Trim, bounds::MAX_PACKET, picture::Aspect};
use crate::job::{Result, decode_error, read_error, unsupported};

pub enum Reader {
    Mp4(Box<Mp4Demuxer>),
    Webm(Box<MkvDemuxer>),
    Ogg(Box<OggDemuxer>),
    Mp3(Box<Mp3Demuxer>),
    Other(Box<dyn Demuxer>),
}

impl Reader {
    pub fn open(ctx: &RuntimeContext, format: Container, file: BufReader<File>) -> Result<Self> {
        let file = Box::new(file);
        let codecs = &ctx.codecs;
        Ok(match format {
            Container::Mp4 => {
                let mp4 = oxideav_mp4::demux::open_typed(file, codecs).map_err(decode_error)?;
                Self::Mp4(Box::new(mp4))
            }
            Container::Webm => {
                let mkv = oxideav_mkv::demux::open_typed(file, codecs).map_err(decode_error)?;
                if mkv.ebml_header().doc_type != "webm" {
                    return Err(unsupported("Expected a WebM document"));
                }
                Self::Webm(Box::new(mkv))
            }
            Container::Ogg => {
                let mut ogg =
                    oxideav_ogg::demux::open_concrete(file, codecs).map_err(decode_error)?;
                ogg.set_max_packet_bytes(MAX_PACKET);
                Self::Ogg(Box::new(ogg))
            }
            Container::Mp1 | Container::Mp2 | Container::Mp3 => {
                Self::Mp3(Box::new(Mp3Demuxer::open(file).map_err(decode_error)?))
            }
            _ => Self::Other(
                ctx.containers
                    .open_demuxer(format.name(), file, codecs)
                    .map_err(decode_error)?,
            ),
        })
    }

    pub fn reopen(ctx: &RuntimeContext, format: Container, file: &File) -> Result<Self> {
        let mut input = file.try_clone().map_err(|e| read_error(&e))?;
        input.rewind().map_err(|e| read_error(&e))?;
        Self::open(ctx, format, BufReader::new(input))
    }

    pub fn demux(&mut self) -> &mut dyn Demuxer {
        match self {
            Self::Mp4(m) => m.as_mut(),
            Self::Webm(m) => m.as_mut(),
            Self::Ogg(m) => m.as_mut(),
            Self::Mp3(m) => m.as_mut(),
            Self::Other(m) => m.as_mut(),
        }
    }

    pub fn next(&mut self) -> Result<Option<Packet>> {
        match self.demux().next_packet() {
            Ok(p) if p.flags.corrupt || p.data.is_empty() => Err(unsupported("Damaged packet")),
            Ok(p) if p.data.len() > MAX_PACKET => {
                Err(crate::job::limit("Media packet exceeds 4 MiB"))
            }
            Ok(_) if matches!(self, Self::Mp4(m) if m.sample_description_index_of_last_packet() != Some(1)) => {
                Err(unsupported("Inconsistent MP4 sample description"))
            }
            Ok(p) => Ok(Some(p)),
            Err(oxideav_core::Error::Eof) => Ok(None),
            Err(e) => Err(decode_error(e)),
        }
    }

    pub fn finish(&self, bytes: u64) -> Result<()> {
        let damaged = match self {
            Self::Ogg(m) => {
                m.damage_event_total() != 0
                    || m.oversized_packet_count() != 0
                    || m.link_count() != 1
            }
            Self::Mp3(m) => {
                m.layer_change_offset().is_some()
                    || m.framing_switch_count() != 0
                    || m.first_audio_frame_offset().checked_add(bytes) != Some(m.audio_end_offset())
            }
            Self::Webm(m) => {
                m.incomplete_tail().is_some() || m.crc_status().iter().any(|crc| !crc.is_valid())
            }
            _ => false,
        };
        if damaged {
            return Err(unsupported("Damaged or discontinuous recording"));
        }
        Ok(())
    }

    pub(super) fn display(
        &self,
        track: &StreamInfo,
        width: u32,
        height: u32,
        aspect: Option<Aspect>,
    ) -> Result<(u32, u32, u16)> {
        let (mut w, mut h, rotation) = match self {
            Self::Mp4(mp4) => {
                let r = mp4
                    .track_header(track.index)
                    .ok_or_else(|| unsupported("Missing track header"))?;
                let rotation = (angle(mp4.movie_header().matrix)? + angle(r.matrix)?) % 360;
                let opts = &track.params.options;
                if opts.get("clap_width").is_some() {
                    return Err(unsupported("Clean aperture cropping is unsupported"));
                }
                let pasp = match (opts.get("pasp_h_spacing"), opts.get("pasp_v_spacing")) {
                    (None, None) => None,
                    (Some(x), Some(y)) => Some((spacing(x)?, spacing(y)?)),
                    _ => return Err(invalid_aspect()),
                };
                let w = display_width(width, height, (r.width, r.height), pasp, aspect)?;
                (w, u64::from(height), rotation)
            }
            Self::Webm(webm) => {
                let g = webm
                    .video_geometry(track.index)
                    .ok_or_else(|| unsupported("Missing video geometry"))?;
                if [
                    g.pixel_crop_top(),
                    g.pixel_crop_bottom(),
                    g.pixel_crop_left(),
                    g.pixel_crop_right(),
                ] != [0; 4]
                    || webm.video_projection(track.index).is_some()
                {
                    return Err(unsupported("Cropped or projected WebM is unsupported"));
                }
                (
                    g.display_width().unwrap_or_else(|| u64::from(width)),
                    g.display_height().unwrap_or_else(|| u64::from(height)),
                    0,
                )
            }
            _ => return Err(unsupported("Unsupported video container")),
        };
        if rotation % 180 != 0 {
            std::mem::swap(&mut w, &mut h);
        }
        let dimension = |v| {
            u32::try_from(v)
                .ok()
                .filter(|n| (1..=65_535).contains(n))
                .ok_or_else(|| unsupported("Invalid display size"))
        };
        Ok((dimension(w)?, dimension(h)?, rotation))
    }

    pub fn trim(&self, stream: &StreamInfo, rate: u32) -> Result<Trim> {
        let bad = || unsupported("Conflicting or invalid audio timing");
        let mut trim = Trim::default();
        match self {
            Self::Mp4(m) => {
                if let Some(t) = m.gapless_timing(stream.index) {
                    if t.conflict || t.priming > 8192 || t.remainder > 8192 {
                        return Err(bad());
                    }
                    trim.skip = u32::try_from(t.priming).map_err(|_e| bad())?;
                    trim.valid = Some(u32::try_from(t.valid).map_err(|_e| bad())?);
                } else {
                    // Without an edit list the final AAC access unit can
                    // still end early. Use this track's verified sample
                    // table duration to remove the encoder padding.
                    let h = m.track_header(stream.index).ok_or_else(bad)?;
                    let ticks = i64::try_from(h.media_duration).map_err(|_e| bad())?;
                    let frames = TimeBase::from_rate(h.media_timescale)
                        .rescale_checked(ticks, TimeBase::from_rate(rate))
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(bad)?;
                    trim.valid = Some(frames);
                }
            }
            Self::Mp3(m) => {
                if let Some(delay) = m.encoder_delay_samples() {
                    // LAME's delay excludes the Layer III synthesis filter.
                    trim.skip = delay + 529;
                    trim.valid = Some(
                        m.trimmed_duration_samples()
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or_else(bad)?,
                    );
                }
            }
            Self::Ogg(m) => {
                trim.valid = m
                    .duration_micros()
                    .and_then(|us| {
                        TimeBase::from_rate(1_000_000)
                            .rescale_checked(us, TimeBase::from_rate(rate))
                    })
                    .and_then(|n| u32::try_from(n).ok());
            }
            Self::Other(_) => {
                trim.valid = stream
                    .duration
                    .and_then(|n| {
                        stream
                            .time_base
                            .rescale_checked(n, TimeBase::from_rate(rate))
                    })
                    .and_then(|n| u32::try_from(n).ok());
            }
            Self::Webm(_) => (),
        }
        Ok(trim)
    }

    pub fn padding(&self, rate: u32) -> Result<u32> {
        let Self::Webm(m) = self else { return Ok(0) };
        let ns = m
            .block_group_meta()
            .and_then(oxideav_mkv::demux::BlockGroupMeta::discard_padding)
            .unwrap_or(0);
        TimeBase::from_rate(1_000_000_000)
            .rescale_checked(ns, TimeBase::from_rate(rate))
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n <= 8192)
            .ok_or_else(|| unsupported("Invalid WebM end padding"))
    }
}

// Report clockwise display rotation. A track matrix may also translate the
// rotated image into positive coordinates. Scaling and reflection are distinct.
fn angle(matrix: [i32; 9]) -> Result<u16> {
    const ONE: i32 = 65_536;
    const NEG: i32 = -ONE;
    const W: i32 = 1 << 30;
    match matrix {
        [ONE, 0, 0, 0, ONE, 0, _, _, W] => Ok(0),
        [0, ONE, 0, NEG, 0, 0, _, _, W] => Ok(90),
        [NEG, 0, 0, 0, NEG, 0, _, _, W] => Ok(180),
        [0, NEG, 0, ONE, 0, 0, _, _, W] => Ok(270),
        _ => Err(unsupported(
            "Only right-angle track rotations are supported",
        )),
    }
}

fn invalid_aspect() -> rusthost_plugin::protocol::CallError {
    unsupported("Invalid or conflicting pixel aspect ratio")
}

fn spacing(n: &str) -> Result<u64> {
    n.parse::<u32>()
        .ok()
        .filter(|&v| v > 0)
        .map(u64::from)
        .ok_or_else(invalid_aspect)
}

// tkhd carries presentation dimensions in 16.16 units. Some writers
// leave these at the coded size even when the SPS specifies non-square
// pixels. In that case use the signalled pixel aspect, before rotation.
fn display_width(
    width: u32,
    height: u32,
    track: (u32, u32),
    pasp: Option<(u64, u64)>,
    aspect: Option<Aspect>,
) -> Result<u64> {
    let codec = aspect.map(|Aspect(x, y)| (u64::from(x), u64::from(y)));
    if let Some(((x, y), (a, b))) = pasp.zip(codec)
        && x * b != a * y
    {
        return Err(invalid_aspect());
    }
    let (w, h) = (u64::from(width), u64::from(height));
    let declared = pasp.or(codec).map(|(x, y)| (w * x + y / 2) / y);
    let (tw, th) = (u64::from(track.0), u64::from(track.1));
    if tw == 0 || th == 0 {
        if tw != th {
            return Err(invalid_aspect());
        }
        return Ok(declared.unwrap_or(w));
    }
    let presented = (h * tw + th / 2) / th;
    if let Some(pixels) = declared {
        if presented != w && presented.abs_diff(pixels) > 1 {
            return Err(invalid_aspect());
        }
        return Ok(pixels);
    }
    Ok(presented)
}
