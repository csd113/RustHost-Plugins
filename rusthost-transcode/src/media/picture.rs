//! These decoders do not all enforce `DecoderLimits` themselves. Check the
//! dimensions that actually drive allocation, including in-band headers.

use oxideav_core::{CodecParameters, ColorSignal};
use rusthost_plugin::protocol::CallError;

use crate::job::{Result, unsupported};

type Size = (u32, u32);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Aspect(pub u16, pub u16);

// Both AVC and HEVC use the sample aspect ratio codes in their VUI
// (Annex E, table E-1). Zero means unspecified, 255 carries an explicit pair.
fn aspect(id: u8, extended: Option<(u16, u16)>) -> Result<Option<Aspect>> {
    let (x, y) = match id {
        0 => return Ok(None),
        1 => (1, 1),
        2 => (12, 11),
        3 => (10, 11),
        4 => (16, 11),
        5 => (40, 33),
        6 => (24, 11),
        7 => (20, 11),
        8 => (32, 11),
        9 => (80, 33),
        10 => (18, 11),
        11 => (15, 11),
        12 => (64, 33),
        13 => (160, 99),
        14 => (4, 3),
        15 => (3, 2),
        16 => (2, 1),
        255 => extended
            .filter(|&(w, h)| w > 0 && h > 0)
            .ok_or_else(bad_header)?,
        _ => return Err(bad_header()),
    };
    Ok(Some(Aspect(x, y)))
}

fn bad_header() -> CallError {
    unsupported("Invalid video configuration or a change in coded dimensions")
}

pub enum Headers {
    Avc(u8, Option<Aspect>),
    Hevc(u8, Option<Aspect>),
    Av1(Option<Box<oxideav_av1::SequenceHeader>>),
    Vp8(bool),
    Vp9(Option<oxideav_vp9::ColorConfig>),
}

impl Headers {
    pub fn open(params: &CodecParameters, size: Size) -> Result<Self> {
        let data = &params.extradata;
        match params.codec_id.as_str() {
            "h264" => {
                let config = oxideav_h264::avcc::AvcDecoderConfigurationRecord::parse(data)
                    .map_err(|_e| bad_header())?;
                if config.sps.len() != 1 || !config.sps_ext.is_empty() {
                    return Err(bad_header());
                }
                let sps = config.parsed_sps().map_err(|_e| bad_header())?;
                Ok(Self::Avc(config.length_size, validate_avc(&sps, size)?))
            }
            "h265" => {
                let config = oxideav_h265::parse_hvcc(data).map_err(|_e| bad_header())?;
                let mut found = None;
                for nal in &config.nal_units {
                    if nal.header.nuh_layer_id != 0 {
                        return Err(bad_header());
                    }
                    if nal.header.nal_unit_type == 33 {
                        let ratio = validate_hevc(&nal.rbsp, size)?;
                        if found.replace(ratio).is_some_and(|old| old != ratio) {
                            return Err(bad_header());
                        }
                    }
                }
                Ok(Self::Hevc(
                    u8::try_from(config.length_size).map_err(|_e| bad_header())?,
                    found.ok_or_else(bad_header)?,
                ))
            }
            "vp8" if data.is_empty() => Ok(Self::Vp8(false)),
            "vp9" => Ok(Self::Vp9(None)),
            "av1" => {
                let mut found = None;
                if !data.is_empty() {
                    let config = oxideav_av1::Av1CodecConfig::parse(data).ok_or_else(bad_header)?;
                    check_obus(&config.config_obus, size, &mut found, true)?;
                }
                Ok(Self::Av1(found))
            }
            _ => Err(unsupported("Unsupported video codec")),
        }
    }

    pub(super) const fn aspect(&self) -> Option<Aspect> {
        match self {
            Self::Avc(_, ratio) | Self::Hevc(_, ratio) => *ratio,
            Self::Av1(_) | Self::Vp8(_) | Self::Vp9(_) => None,
        }
    }

    pub fn packet(&mut self, data: &[u8], size: Size) -> Result<()> {
        match self {
            Self::Vp8(started) => {
                let h = oxideav_vp8::Vp8FrameHeader::parse(data).map_err(|_e| bad_header())?;
                let partition =
                    usize::try_from(h.first_partition_size).map_err(|_e| bad_header())?;
                if !h.show_frame
                    || h.version > 3
                    || (!*started && !h.key_frame)
                    || partition == 0
                    || partition + h.header_bytes_consumed > data.len()
                {
                    return Err(bad_header());
                }
                let unscaled = Some(oxideav_vp8::ScaleCode::None);
                if h.key_frame
                    && (h.width.map(u32::from) != Some(size.0)
                        || h.height.map(u32::from) != Some(size.1)
                        || h.horizontal_scale != unscaled
                        || h.vertical_scale != unscaled)
                {
                    return Err(bad_header());
                }
                *started = true;
                Ok(())
            }
            Self::Vp9(color) => check_vp9(data, size, color),
            Self::Av1(seq) => check_obus(data, size, seq, false),
            Self::Avc(length, ratio) => check_nals(data, *length, false, size, *ratio),
            Self::Hevc(length, ratio) => check_nals(data, *length, true, size, *ratio),
        }
    }
}

fn validate_avc(sps: &oxideav_h264::sps::Sps, size: Size) -> Result<Option<Aspect>> {
    if !sps.frame_mbs_only_flag
        || sps.max_num_ref_frames > 16
        || sps.chroma_format_idc != 1
        || sps.bit_depth_luma_minus8 != 0
        || sps.bit_depth_chroma_minus8 != 0
        || sps.pic_width_in_mbs_minus1 >= size.0.div_ceil(16)
        || sps.pic_height_in_map_units_minus1 >= size.1.div_ceil(16)
        || sps.cropped_dimensions() != size
    {
        return Err(bad_header());
    }
    sps.vui
        .as_ref()
        .and_then(|v| v.aspect_ratio.as_ref())
        .map_or(Ok(None), |info| {
            aspect(info.aspect_ratio_idc, info.extended_sar)
        })
}

fn validate_hevc(rbsp: &[u8], (width, height): Size) -> Result<Option<Aspect>> {
    let sps = oxideav_h265::sps::SeqParameterSet::parse(rbsp).map_err(|_e| bad_header())?;
    let crop = &sps.conformance_window;
    let padded = |n, left: u32, right: u32| u64::from(n) + (u64::from(left) + u64::from(right)) * 2;
    if sps.chroma_format_idc != 1
        || sps.sub_layer_ordering_info.iter().any(|o| {
            o.max_dec_pic_buffering_minus1 >= 16
                || o.max_num_reorder_pics > o.max_dec_pic_buffering_minus1
        })
        || sps.bit_depth_luma() != 8
        || sps.bit_depth_chroma() != 8
        || sps.pic_width_in_luma_samples > width.next_multiple_of(64)
        || sps.pic_height_in_luma_samples > height.next_multiple_of(64)
        || u64::from(sps.pic_width_in_luma_samples)
            != padded(width, crop.left_offset, crop.right_offset)
        || u64::from(sps.pic_height_in_luma_samples)
            != padded(height, crop.top_offset, crop.bottom_offset)
    {
        return Err(bad_header());
    }
    match sps
        .vui_parameters
        .filter(|v| v.aspect_ratio_info_present_flag)
    {
        Some(info) => aspect(info.aspect_ratio_idc, info.sar_width.zip(info.sar_height)),
        None => Ok(None),
    }
}

fn check_nals(
    data: &[u8],
    length: u8,
    hevc: bool,
    size: Size,
    ratio: Option<Aspect>,
) -> Result<()> {
    // Both MP4 sample formats use a big-endian length before each unit.
    let units = oxideav_h264::nal::AvccSplitter::new(data, length).map_err(|_e| bad_header())?;
    let mut picture = false;
    for (i, unit) in units.enumerate() {
        let bytes = unit.map_err(|_e| bad_header())?;
        let (&head, body) = bytes.split_first().ok_or_else(bad_header)?;
        if head & 128 != 0 || i >= 2048 {
            return Err(bad_header());
        }
        if hevc {
            if head & 1 != 0 || !body.first().is_some_and(|n| (1..=7).contains(n)) {
                return Err(bad_header());
            }
            match (head >> 1) & 63 {
                33 => {
                    let nal = oxideav_h265::hvcc::nal_unit_from_coded(bytes)
                        .map_err(|_e| bad_header())?;
                    if validate_hevc(&nal.rbsp, size)? != ratio {
                        return Err(bad_header());
                    }
                }
                0..=31 => picture = true,
                _ => (),
            }
        } else {
            match head & 31 {
                7 => {
                    let rbsp = oxideav_h264::nal::rbsp_from_nal_payload(body);
                    let sps = oxideav_h264::sps::Sps::parse(&rbsp).map_err(|_e| bad_header())?;
                    if validate_avc(&sps, size)? != ratio {
                        return Err(bad_header());
                    }
                }
                1 | 5 => picture = true,
                6 | 8..=12 => (),
                _ => return Err(bad_header()),
            }
        }
    }
    if !picture {
        return Err(bad_header());
    }
    Ok(())
}

fn check_obus(
    data: &[u8],
    (width, height): Size,
    seq: &mut Option<Box<oxideav_av1::SequenceHeader>>,
    config: bool,
) -> Result<()> {
    use oxideav_av1::{
        ObuIter, ObuType,
        frame_header::{RefInfo, parse_frame_header_with_refs},
        parse_sequence_header,
    };
    if data.starts_with(b"DKIF") {
        return Err(bad_header());
    }
    // Only constant geometry is supported. A frame that inherits dimensions
    // from a reference can therefore only inherit this validated size.
    let refs = RefInfo {
        valid: [true; 8],
        upscaled_width: [width; 8],
        frame_height: [height; 8],
        render_width: [width; 8],
        render_height: [height; 8],
        ..RefInfo::default()
    };
    let mut pictures = 0;
    let mut shown = 0;
    for (i, item) in ObuIter::new(data).enumerate() {
        let obu = item.map_err(|_e| bad_header())?;
        if i >= 2048 || obu.spatial_id != 0 {
            return Err(bad_header());
        }
        match obu.obu_type {
            ObuType::SequenceHeader => {
                let s = parse_sequence_header(obu.payload).map_err(|_e| bad_header())?;
                if s.seq_profile != 0
                    || s.color_config.bit_depth != 8
                    || s.color_config.mono_chrome
                    || s.max_frame_width_minus_1 != width - 1
                    || s.max_frame_height_minus_1 != height - 1
                    || s.frame_width_bits_minus_1 > 10
                    || s.frame_height_bits_minus_1 > 10
                {
                    return Err(bad_header());
                }
                *seq = Some(Box::new(s));
            }
            ObuType::Frame | ObuType::FrameHeader => {
                pictures += 1;
                if config || pictures > 8 {
                    return Err(bad_header());
                }
                let header = parse_frame_header_with_refs(
                    obu.payload,
                    seq.as_deref().ok_or_else(bad_header)?,
                    &refs,
                )
                .map_err(|_e| bad_header())?;
                if !header.show_existing_frame {
                    let f = header.frame_size.ok_or_else(bad_header)?;
                    if (f.frame_width, f.frame_height) != (width, height)
                        || f.upscaled_width != width
                        || (f.render_width, f.render_height) != (width, height)
                    {
                        return Err(bad_header());
                    }
                }
                if header.show_frame || header.show_existing_frame {
                    shown += 1;
                }
            }
            ObuType::TileList | ObuType::RedundantFrameHeader | ObuType::Reserved(_) => {
                return Err(bad_header());
            }
            _ => (),
        }
    }
    if !config && shown != 1 {
        return Err(bad_header());
    }
    Ok(())
}

fn check_vp9(data: &[u8], size: Size, color: &mut Option<oxideav_vp9::ColorConfig>) -> Result<()> {
    use oxideav_vp9::{RefFrameState, parse_uncompressed_header_with_refs, split_superframe};
    let dimensions = [size; 8];
    let mut shown = 0;
    for unit in split_superframe(data) {
        let refs = color.map(|color_config| RefFrameState {
            ref_dims: &dimensions,
            color_config,
        });
        let header = parse_uncompressed_header_with_refs(unit, refs).map_err(|_e| bad_header())?;
        if header.profile != 0
            || (!header.show_existing_frame
                && ((header.frame_width, header.frame_height) != size
                    || (header.render_width, header.render_height) != size))
        {
            return Err(bad_header());
        }
        if header.show_frame || header.show_existing_frame {
            shown += 1;
        }
        if !header.show_existing_frame {
            *color = Some(header.color_config);
        }
    }
    if shown != 1 {
        return Err(bad_header());
    }
    Ok(())
}

pub fn color(params: &CodecParameters) -> Result<ColorSignal> {
    let opts = &params.options;
    match opts.get("colr_type") {
        Some("nclx") => {
            let code = |key| {
                opts.get(key)
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(bad_header)
            };
            Ok(ColorSignal::from_code_points(
                code("colr_primaries")?,
                code("colr_transfer")?,
                code("colr_matrix")?,
                opts.get("colr_full_range") == Some("1"),
            ))
        }
        None => Ok(params.color_signal),
        Some(_) => Err(unsupported("Unsupported embedded color profile")),
    }
}
