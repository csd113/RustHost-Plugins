//! Bound codec setup before creating decoders. Check integrity that some
//! demuxers would otherwise handle by concealing or skipping damaged audio.

use super::{Audio, bad_track};
use crate::job::{Result, decode_error, limit, unsupported};
use oxideav_core::{Packet, bits::BitReaderLsb};

pub(super) fn aac(data: &[u8], channels: u16, rate: u32, mp4: bool) -> Result<&'static str> {
    let (asc, _) = oxideav_aac::asc::AudioSpecificConfig::parse(data).map_err(|_e| bad_track())?;
    if asc.aot != 2
        || asc.ga_body.frame_length.samples() != 1024
        || asc.ga_body.depends_on_core_coder
        || asc.ps_present
        || u16::from(asc.channel_configuration) != channels
    {
        return Err(bad_track());
    }
    match asc.sbr_present {
        true if mp4
            && asc.sample_rate.checked_mul(2) == Some(rate)
            && asc.extension_sample_rate == Some(rate) =>
        {
            Ok("he-aac")
        }
        false if asc.sample_rate == rate => Ok("aac"),
        _ => Err(unsupported("Unsupported AAC timing or extension")),
    }
}

impl Checks {
    pub fn headers(&mut self, codec: &str, data: &[u8], channels: u16, rate: u32) -> Result<u32> {
        let mut decoder_skip = 0;
        let valid = match codec {
            "opus" => {
                let head =
                    oxideav_opus::opus_head::OpusHead::parse(data).map_err(|_e| bad_track())?;
                decoder_skip = u32::from(head.pre_skip);
                let map = &head.mapping;
                self.opus_streams = map.stream_count;
                // A permutation keeps all decoded channels represented. Reject
                // muted, duplicated or unused channels and ambisonic mappings.
                let complete = u16::from(map.stream_count) + u16::from(map.coupled_count)
                    == channels
                    && (0..head.channel_count).all(|i| map.mapping.contains(&i));
                let identity = map.mapping.iter().copied().eq(0..head.channel_count);
                matches!(head.mapping_family, 0 | 1 | 255)
                    && complete
                    && (channels > 2 || identity)
                    && (head.mapping_family != 255 || map.stream_count == 1)
                    && u16::from(head.channel_count) == channels
                    && rate == 48_000
                    && head.pre_skip <= 8192
            }
            "alac" => {
                let decoder =
                    wavegraph_alac::AlacFrameDecoder::try_new(data).map_err(|_e| bad_track())?;
                let spec = decoder.spec();
                self.alac_frames = u32::try_from(decoder.max_frames()).map_err(|_e| bad_track())?;
                spec.rate == rate
                    && spec.channels == usize::from(channels)
                    && (1..=rate).contains(&self.alac_frames)
            }
            "vorbis" => {
                let headers = oxideav_ogg::mux::xiph_unlace(data).ok_or_else(bad_track)?;
                let [id, _, setup] = headers.as_slice() else {
                    return Err(bad_track());
                };
                let info = oxideav_vorbis::identification::parse_identification_header(id)
                    .map_err(|_e| bad_track())?;
                if u16::from(info.audio_channels) != channels || info.audio_sample_rate != rate {
                    return Err(bad_track());
                }
                codebooks(setup)?;
                let config = oxideav_vorbis::setup::parse_setup_header(setup, info.audio_channels)
                    .map_err(|_e| bad_track())?;
                self.vorbis = Some(Vorbis {
                    short: usize::from(info.short_block_samples()),
                    long: usize::from(info.long_block_samples()),
                    config,
                    previous: None,
                });
                true
            }
            _ => true,
        };
        if !valid {
            return Err(unsupported(
                "Unsupported or conflicting audio configuration",
            ));
        }
        Ok(decoder_skip)
    }
}

// Two adjacent Vorbis blocks contribute one quarter of each block's
// samples. Count them from the mode headers even if timestamps are absent
// or a forged final granule underreports the work.
struct Vorbis {
    short: usize,
    long: usize,
    config: oxideav_vorbis::setup::VorbisSetupHeader,
    previous: Option<u32>,
}

impl Vorbis {
    fn samples(&mut self, data: &[u8]) -> Result<u32> {
        let header = oxideav_vorbis::packet::read_packet_header(
            &mut BitReaderLsb::new(data),
            &self.config,
            self.short,
            self.long,
        )
        .map_err(|_e| bad_track())?;
        let n = u32::try_from(header.n).map_err(|_e| bad_track())?;
        Ok(self.previous.replace(n).map_or(0, |prev| (prev + n) / 4))
    }
}

fn codebooks(packet: &[u8]) -> Result<()> {
    // Ordered Vorbis codebooks can represent millions of entries in a
    // handful of bytes. Inspect their dimensions before expanding each one.
    let body = packet.strip_prefix(b"\x05vorbis").ok_or_else(bad_track)?;
    let mut input = BitReaderLsb::new(body);
    let count = input.read_u32(8).map_err(decode_error)? + 1;
    let mut entries = 0_u64;
    let mut values = 0_u64;
    for _ in 0..count {
        let mut prefix = input;
        let _sync = prefix.read_u32(24).map_err(decode_error)?;
        let dims = u64::from(prefix.read_u32(16).map_err(decode_error)?);
        let n = u64::from(prefix.read_u32(24).map_err(decode_error)?);
        entries += n;
        values += dims * n;
        if !(1..=256).contains(&dims) || entries > 262_144 || values > 1_048_576 {
            return Err(limit("Vorbis setup exceeds the codebook budget"));
        }
        oxideav_vorbis::codebook::parse_codebook(&mut input).map_err(|_e| bad_track())?;
    }
    Ok(())
}

#[derive(Default)]
pub struct Checks {
    opus_streams: u8,
    pub(super) pcm_stride: usize,
    alac_frames: u32,
    mp3_history: usize,
    coded: u32,
    vorbis: Option<Vorbis>,
    last_samples: u32,
}

impl Checks {
    pub fn observe(&mut self, audio: &Audio, packet: &Packet) -> Result<()> {
        let n = match audio.codec {
            "mp1" | "mp2" => check_mpeg(audio, &packet.data)?,
            "mp3" => check_mp3(audio, &packet.data, &mut self.mp3_history)?,
            "flac" => {
                let header =
                    oxideav_flac::frame::parse_frame_header(&packet.data).map_err(decode_error)?;
                if packet.duration != Some(i64::from(header.block_size))
                    || packet.pts != Some(i64::from(self.coded))
                    || u16::from(header.channels.channel_count()) != audio.channels
                    || (header.sample_rate != 0 && header.sample_rate != audio.sample_rate)
                    || oxideav_flac::crc::crc16(&packet.data) != 0
                {
                    return Err(unsupported("Damaged or discontinuous FLAC recording"));
                }
                header.block_size
            }
            "opus" => opus_samples(&packet.data, self.opus_streams)?,
            "alac" => {
                let n = super::alac::samples(packet, audio.sample_rate)?;
                if n > self.alac_frames {
                    return Err(bad_track());
                }
                n
            }
            "aac" => 1024,
            "he-aac" => 2048,
            _ if self.pcm_stride != 0 => {
                let bytes = packet.data.len();
                if !bytes.is_multiple_of(self.pcm_stride) {
                    return Err(bad_track());
                }
                u32::try_from(bytes / self.pcm_stride).map_err(|_e| bad_track())?
            }
            "vorbis" => self
                .vorbis
                .as_mut()
                .ok_or_else(bad_track)?
                .samples(&packet.data)?,
            _ => return Err(bad_track()),
        };
        self.last_samples = n;
        self.coded = self.coded.checked_add(n).ok_or_else(bad_track)?;
        Ok(())
    }

    pub fn finish(&self, audio: &mut Audio, job: &crate::job::Job<'_>) -> Result<i64> {
        let trim = &mut audio.trim;

        // The Opus decoder removes pre-skip itself. All other leading
        // delay and final discard padding are applied in the PCM reader.
        let available = self
            .coded
            .checked_sub(trim.decoder_skip + trim.skip + trim.padding)
            .ok_or_else(bad_track)?;
        let valid = *trim.valid.get_or_insert(available);
        let tail = match audio.codec {
            "aac" => 1023,
            // A dual-rate SBR edit can discard a complete 2048-sample
            // access unit in addition to the final partial one.
            "he-aac" | "mp3" => 4095,
            "opus" | "vorbis" => self.last_samples,
            _ => 0,
        };
        if valid == 0 || valid > available || available - valid > tail {
            return Err(unsupported("Conflicting audio sample count or padding"));
        }
        if valid > job.max_samples(audio.sample_rate) {
            return Err(limit("Audio exceeds max_duration_seconds"));
        }
        Ok(i64::from(valid) * 1_000_000 / i64::from(audio.sample_rate))
    }
}

fn check_mp3(audio: &Audio, bytes: &[u8], history: &mut usize) -> Result<u32> {
    let h = oxideav_mp3::frame::parse_header(bytes).map_err(|_e| bad_track())?;
    let offset = if h.crc_protected { 6 } else { 4 };
    let side =
        oxideav_mp3::side_info::parse_side_info(&h, bytes.get(offset..).ok_or_else(bad_track)?)
            .map_err(|_e| bad_track())?;
    if h.frame_len() != Some(bytes.len())
        || h.sample_rate_hz != audio.sample_rate
        || u16::from(h.channel_count()) != audio.channels
        || h.layer != oxideav_mp3::frame::Layer::LayerIII
        || usize::from(side.main_data_begin) > *history
    {
        return Err(unsupported("Incomplete MP3 frame history"));
    }
    let payload = bytes
        .len()
        .checked_sub(offset + side.byte_len())
        .ok_or_else(bad_track)?;
    *history = (*history + payload).min(512);
    Ok(h.samples_per_frame())
}

fn opus_samples(mut data: &[u8], streams: u8) -> Result<u32> {
    let mut duration = None;
    // Appendix B framing applies to all but the last stream. Each must
    // supply the same duration, even when their frame counts differ.
    for remaining in (0..streams).rev() {
        let packet = if remaining == 0 {
            oxideav_opus::OpusPacket::parse(data).map_err(|_e| bad_track())?
        } else {
            let parsed = oxideav_opus::parse_self_delimited(data).map_err(|_e| bad_track())?;
            data = data.get(parsed.consumed..).ok_or_else(bad_track)?;
            parsed.packet
        };
        let frames = u32::try_from(packet.frame_count()).map_err(|_e| bad_track())?;
        let n = frames * u32::from(packet.toc.frame_size_tenths_ms) * 48 / 10;
        if duration.replace(n).is_some_and(|old| old != n) {
            return Err(bad_track());
        }
    }
    duration.ok_or_else(bad_track)
}

fn check_mpeg(audio: &Audio, bytes: &[u8]) -> Result<u32> {
    use oxideav_mp3::frame::{Layer, MpegVersion, parse_header};
    let h = parse_header(bytes).map_err(|_e| bad_track())?;
    if h.version != MpegVersion::Mpeg1
        || !matches!(
            (audio.codec, h.layer),
            ("mp1", Layer::LayerI) | ("mp2", Layer::LayerII)
        )
        || h.frame_len() != Some(bytes.len())
        || h.sample_rate_hz != audio.sample_rate
        || u16::from(h.channel_count()) != audio.channels
    {
        return Err(bad_track());
    }
    // The decoder otherwise conceals CRC failures with silent samples.
    let header = oxideav_mp1::FrameHeader::parse(bytes).map_err(|_e| bad_track())?;
    let (prefix, body) = bytes.split_at_checked(4).ok_or_else(bad_track)?;
    let crc = if h.layer == Layer::LayerI {
        header.verify_crc(prefix, body)
    } else {
        oxideav_mp1::verify_layer2_crc(&header, prefix, body)
    };
    if !matches!(
        crc,
        Some(oxideav_mp1::CrcStatus::Absent | oxideav_mp1::CrcStatus::Ok(_))
    ) {
        return Err(bad_track());
    }
    Ok(h.samples_per_frame())
}
