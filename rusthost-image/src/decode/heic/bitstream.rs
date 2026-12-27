//! Bound the *uncropped* HEVC picture as well as the visible one reported
//! by heic-rs. Check the SPS prefix through the luma and chroma depths.

use super::bad;
use crate::{
    Result,
    job::{Job, length, overflow},
    read::{at, byte, malformed, take},
    transform::Size,
    unsupported,
};
use heic_rs::{hevc, props::hvcc::HevcConfig};

struct Bits<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32> {
        let bit = (byte(self.bytes, self.pos / 8)? >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Ok(bit.into())
    }

    fn unsigned(&mut self) -> Result<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 16 {
                return Err(malformed());
            }
        }
        let mut value = 1;
        for _ in 0..zeros {
            value = value * 2 + self.bit()?;
        }
        Ok(value - 1)
    }
}

fn coded(sps: &[u8], config: &HevcConfig<'_>) -> Result<Size> {
    let mut prefix = [0u8; 128];
    let mut zeros = 0;
    let mut n = 0;
    for &v in sps.get(2..).ok_or_else(malformed)? {
        if zeros >= 2 && v == 3 {
            zeros = 0;
            continue;
        }
        let Some(slot) = prefix.get_mut(n) else {
            break;
        };
        *slot = v;
        n += 1;
        zeros = if v == 0 { zeros + 1 } else { 0 };
    }
    let bytes = prefix.get(..n).ok_or_else(malformed)?;
    let layers = usize::from((byte(bytes, 0)? >> 1) & 7);
    // Header and general profile_tier_level, then sublayer presence flags.
    let mut bits = Bits { bytes, pos: 104 };
    if layers > 0 {
        let mut skip = 2 * (8 - layers);
        for _ in 0..layers {
            skip += if bits.bit()? != 0 { 88 } else { 0 };
            skip += if bits.bit()? != 0 { 8 } else { 0 };
        }
        bits.pos += skip;
    }
    if bits.unsigned()? > 15 {
        return Err(malformed());
    }
    let chroma = bits.unsigned()?;
    if chroma != u32::from(config.chroma_format) || (chroma == 3 && bits.bit()? != 0) {
        return Err(unsupported("unsupported HEVC chroma arrangement"));
    }
    let size = Size::new(bits.unsigned()?, bits.unsigned()?)?;
    if bits.bit()? != 0 {
        for _ in 0..4 {
            bits.unsigned()?; // conformance window, checked by hevc::probe
        }
    }
    let luma = bits.unsigned()? + 8;
    let chroma = bits.unsigned()? + 8;
    if !matches!(luma, 8 | 10)
        || luma != chroma
        || luma != u32::from(config.bit_depth_luma)
        || chroma != u32::from(config.bit_depth_chroma)
    {
        return Err(unsupported("unsupported HEVC luma or chroma depth"));
    }
    Ok(size)
}

fn kind(nal: &[u8]) -> Result<u8> {
    let [first, second] = at(nal, 0)?;
    if first & 0x81 != 0 || second != 1 {
        return Err(unsupported("unsupported HEVC layer"));
    }
    Ok(first >> 1)
}

pub fn inspect(
    job: &Job<'_>,
    config: &HevcConfig<'_>,
    mut data: &[u8],
) -> Result<(Size, hevc::Info)> {
    if config.configuration_version != 1 {
        return Err(unsupported("unsupported HEVC configuration"));
    }
    let mut plane = None;
    let mut seen = 0_u8;
    for array in &config.arrays {
        if !matches!(array.nal_type, 32..=34) || array.nals.len() != 1 {
            return Err(unsupported("unsupported HEVC parameter sets"));
        }
        let mask = 1 << (array.nal_type - 32);
        let nal = array.nals.first().ok_or_else(malformed)?;
        if seen & mask != 0 || kind(nal)? != array.nal_type {
            return Err(malformed());
        }
        seen |= mask;
        if array.nal_type == 33 {
            plane = Some(coded(nal, config)?);
        }
    }
    let plane = plane.ok_or_else(malformed)?;
    job.source_size(plane)?;
    let info = hevc::probe(&config.parameter_sets()).map_err(bad)?;
    if !matches!(info.bit_depth, 8 | 10)
        || info.bit_depth != config.bit_depth_luma
        || info.width > plane.width
        || info.height > plane.height
    {
        return Err(unsupported("unsupported HEVC depth or dimensions"));
    }
    let mut slices = 0_u64;
    while !data.is_empty() {
        job.check()?;
        let mut len = 0_u64;
        for &v in take(&mut data, usize::from(config.length_size))? {
            len = len
                .checked_mul(256)
                .and_then(|n| n.checked_add(v.into()))
                .ok_or_else(overflow)?;
        }
        let nal = take(&mut data, length(len)?)?;
        // Only slices of one independently decodable intra picture. In-band
        // parameter sets could replace the SPS whose dimensions we checked.
        if !matches!(kind(nal)?, 16..=21) || (byte(nal, 2)? & 128 != 0) != (slices == 0) {
            return Err(unsupported("expected one HEVC still picture"));
        }
        slices += 1;
        if slices > plane.pixels().div_ceil(64) {
            return Err(malformed());
        }
    }
    if slices == 0 {
        return Err(malformed());
    }
    Ok((plane, info))
}
