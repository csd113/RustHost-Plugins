//! The HEVC encoder emits Annex B. An hvc1 sample uses length-prefixed
//! units and a separate hvcC record. Only handle our single-layer encoder.

use crate::job::{Result, internal};
use oxideav_core::Packet;
use oxideav_h265::{NalIter, parse_hvcc, sps::SeqParameterSet};

fn bad_record() -> rusthost_plugin::protocol::CallError {
    internal("Invalid or changing HEVC encoder configuration")
}

pub fn pack(packet: &mut Packet, config: &mut Vec<u8>) -> Result<()> {
    let mut header = Vec::new();
    let mut arrays = Vec::new();
    let mut payload = Vec::with_capacity(packet.data.len());
    let mut next = 32;
    for item in NalIter::new(&packet.data) {
        let nal = item.map_err(|_e| bad_record())?;
        let kind = nal.header.nal_unit_type;
        if nal.header.nuh_layer_id != 0 {
            return Err(bad_record());
        }
        let bytes = [kind << 1, nal.header.temporal_id + 1];
        let len = nal.escaped.len() + 2;
        if (32..=34).contains(&kind) {
            if kind != next {
                return Err(bad_record());
            }
            next += 1;
            if kind == 33 {
                let sps = SeqParameterSet::parse(&nal.rbsp).map_err(|_e| bad_record())?;
                // ISO/IEC 14496-15 HEVCDecoderConfigurationRecord. Copy the
                // general profile, tier, compatibility, constraints and level.
                header.push(1);
                header.extend_from_slice(nal.rbsp.get(1..13).ok_or_else(bad_record)?);
                let layers = sps.max_sub_layers_minus1 + 1;
                let nested = u8::from(sps.temporal_id_nesting_flag);
                header.extend([
                    0xf0,
                    0,
                    0xfc,
                    0xfc | sps.chroma_format_idc,
                    0xf8 | sps.bit_depth_luma_minus8,
                    0xf8 | sps.bit_depth_chroma_minus8,
                    0,
                    0,
                    (layers << 3) | (nested << 2) | 3,
                    3,
                ]);
            }
            arrays.extend([0x80 | kind, 0, 1]);
            arrays.extend(u16::try_from(len).map_err(|_e| bad_record())?.to_be_bytes());
            arrays.extend(bytes);
            arrays.extend(nal.escaped);
        } else {
            payload.extend(u32::try_from(len).map_err(|_e| bad_record())?.to_be_bytes());
            payload.extend(bytes);
            payload.extend(nal.escaped);
        }
    }
    if !arrays.is_empty() {
        header.extend(arrays);
        parse_hvcc(&header).map_err(|_e| bad_record())?;
        if next != 35 || (!config.is_empty() && *config != header) {
            return Err(bad_record());
        }
        *config = header;
    }
    if config.is_empty() || payload.is_empty() {
        return Err(bad_record());
    }
    packet.data = payload;
    Ok(())
}
