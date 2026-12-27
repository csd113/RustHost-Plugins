//! Carry only the H.273 playback fields. Profiles, tags and arbitrary
//! metadata from the source never become part of the new stream.

use crate::job::{Result, internal, unsupported};
use oxideav_core::{ColorRange, ColorSignal};
use oxideav_mkv::{
    demux::{ColourRange, MatrixCoefficients, Primaries, TransferCharacteristics},
    mux::MkvVideoColour,
};

pub fn webm(signal: ColorSignal) -> MkvVideoColour {
    let range = match signal.range {
        ColorRange::Full => ColourRange::Full,
        ColorRange::Limited => ColourRange::Broadcast,
        _ => ColourRange::Unspecified,
    };
    MkvVideoColour::default()
        .with_range(range)
        .with_matrix_coefficients(MatrixCoefficients::from_raw(u64::from(
            signal.matrix.code_point(),
        )))
        .with_primaries(Primaries::from_raw(u64::from(
            signal.primaries.code_point(),
        )))
        .with_transfer_characteristics(TransferCharacteristics::from_raw(u64::from(
            signal.transfer.code_point(),
        )))
}

fn invalid() -> rusthost_plugin::protocol::CallError {
    internal("Could not preserve the video color description")
}

// The VP9 encoder fixes the keyframe color_config to limited BT.601. For
// profile 0 the three color-space bits and range bit follow the sync code.
// Changing these fields leaves the 4:2:0 layout and every coded sample intact.
pub fn vp9(packet: &mut [u8], signal: ColorSignal) -> Result<()> {
    let space = match signal.matrix.code_point() {
        2 => 0,
        5 => 1,
        1 => 2,
        6 => 3,
        7 => 4,
        9 => 5,
        _ => return Err(unsupported("Unsupported VP9 color matrix")),
    };
    let [flags, 0x49, 0x83, 0x42, color, ..] = packet else {
        return Err(invalid());
    };
    if *flags & 0xfc != 0x80 {
        return Err(invalid());
    }
    let full = u8::from(signal.range == ColorRange::Full);
    *color = (*color & 15) | (space << 5) | (full << 4);
    oxideav_vp9::parse_uncompressed_header(packet).map_err(|_e| invalid())?;
    Ok(())
}

// The baseline encoder's registry options omit VUI. Re-serialize only our
// output SPS via the codec's writer and verify every other field round-trips.
pub fn avc(data: &mut Vec<u8>, signal: ColorSignal) -> Result<()> {
    use oxideav_h264::{
        avcc::AvcDecoderConfigurationRecord,
        encoder::{
            nal::insert_emulation_prevention,
            sps::{BaselineSpsConfig, build_baseline_sps_rbsp},
        },
        vui::{ColourDescription, VideoSignalType},
    };
    let mut config = AvcDecoderConfigurationRecord::parse(data).map_err(|_e| invalid())?;
    let mut sps = config.parsed_sps().map_err(|_e| invalid())?;
    let mut vui = sps.vui.take().unwrap_or_default();
    vui.video_signal_type = Some(VideoSignalType {
        video_format: 5,
        video_full_range_flag: signal.range == ColorRange::Full,
        colour_description: Some(ColourDescription {
            colour_primaries: signal.primaries.code_point(),
            transfer_characteristics: signal.transfer.code_point(),
            matrix_coefficients: signal.matrix.code_point(),
        }),
    });
    sps.vui = Some(vui);
    sps.vui_parameters_present_flag = true;
    let description = BaselineSpsConfig {
        width_in_mbs: sps.pic_width_in_mbs(),
        height_in_mbs: sps.frame_height_in_mbs(),
        level_idc: sps.level_idc,
        seq_parameter_set_id: sps.seq_parameter_set_id,
        log2_max_frame_num_minus4: sps.log2_max_frame_num_minus4,
        log2_max_poc_lsb_minus4: sps.log2_max_pic_order_cnt_lsb_minus4,
        max_num_ref_frames: sps.max_num_ref_frames,
        frame_cropping: sps.frame_cropping.clone(),
        vui: sps.vui.clone(),
        ..BaselineSpsConfig::default()
    };
    let [unit] = config.sps.as_mut_slice() else {
        return Err(invalid());
    };
    unit.truncate(1);
    unit.extend(insert_emulation_prevention(&build_baseline_sps_rbsp(
        &description,
    )));
    if config.parsed_sps().map_err(|_e| invalid())? != sps {
        return Err(invalid());
    }
    *data = config.to_bytes().map_err(|_e| invalid())?;
    Ok(())
}
