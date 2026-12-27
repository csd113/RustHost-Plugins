//! Bound codec setup before creating decoders. Check integrity that some
//! demuxers would otherwise handle by concealing or skipping damaged audio.

use super::{Audio, bad_track};
use crate::job::{Result, decode_error, limit, unsupported};
use oxideav_core::{Packet, bits::BitReaderLsb};

impl Checks {
    pub fn headers(&mut self, codec: &str, data: &[u8], channels: u16, rate: u32) -> Result<u32> {
        let mut decoder_skip = 0;
        let valid = match codec {
            "opus" => {
                let head =
                    oxideav_opus::opus_head::OpusHead::parse(data).map_err(|_e| bad_track())?;
                decoder_skip = u32::from(head.pre_skip);
                head.mapping_family == 0
                    && u16::from(head.channel_count) == channels
                    && rate == 48_000
                    && head.pre_skip <= 8192
            }
            "aac" => {
                let (asc, _) =
                    oxideav_aac::asc::AudioSpecificConfig::parse(data).map_err(|_e| bad_track())?;
                asc.aot == 2
                    && asc.ga_body.frame_length.samples() == 1024
                    && !asc.ga_body.depends_on_core_coder
                    && !asc.sbr_present
                    && !asc.ps_present
                    && u16::from(asc.channel_configuration) == channels
                    && asc.sample_rate == rate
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
    mp3_history: usize,
    coded: u32,
    vorbis: Option<Vorbis>,
    last_samples: u32,
}

impl Checks {
    pub fn observe(&mut self, audio: &Audio, packet: &Packet) -> Result<()> {
        let n = match audio.codec {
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
            "opus" => {
                let opus =
                    oxideav_opus::OpusPacket::parse(&packet.data).map_err(|_e| bad_track())?;
                let frames = u32::try_from(opus.frame_count()).map_err(|_e| bad_track())?;
                // All Opus TOC durations are multiples of 2.5 ms at 48 kHz.
                frames * u32::from(opus.toc.frame_size_tenths_ms) * 48 / 10
            }
            "aac" => 1024,
            "pcm_s16le" => {
                let bytes = u32::try_from(packet.data.len()).map_err(|_e| bad_track())?;
                bytes / (2 * u32::from(audio.channels))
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
            "mp3" => 4095,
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
