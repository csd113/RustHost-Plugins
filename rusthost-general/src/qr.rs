use crate::{Invalid, Result, limit};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use qrcode::{Color, EcLevel, QrCode, render::svg};
use serde::Deserialize;
use serde_json::{Value, json};
use zune_png::{
    PngEncoder,
    zune_core::{bit_depth::BitDepth, colorspace::ColorSpace, options::EncoderOptions},
};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Svg,
    Png,
}

#[derive(Default, Deserialize)]
enum Level {
    L,
    #[default]
    M,
    Q,
    H,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generate {
    text: String,
    format: Format,
    #[serde(default)]
    level: Level,
    scale: Option<u32>,
}

pub fn generate(
    Generate {
        text,
        format,
        level,
        scale,
    }: Generate,
) -> Result<Value> {
    let scale = scale.unwrap_or(4);
    limit((1..=8).contains(&scale) && (1..=1024).contains(&text.len()))?;
    let correction = match level {
        Level::L => EcLevel::L,
        Level::M => EcLevel::M,
        Level::Q => EcLevel::Q,
        Level::H => EcLevel::H,
    };
    let code = QrCode::with_error_correction_level(text.as_bytes(), correction)
        .map_err(|_error| Invalid("QR capacity exceeded"))?;
    match format {
        Format::Svg => Ok(
            json!({"svg":code.render::<svg::Color>().quiet_zone(true).module_dimensions(scale,scale).build()}),
        ),
        Format::Png => Ok(json!({"base64":BASE64_STANDARD.encode(png(code,scale)?)})),
    }
}

fn png(code: QrCode, scale: u32) -> Result<Vec<u8>> {
    let modules = code.width();
    let scale = usize::try_from(scale).map_err(|_error| crate::Limit)?;
    let side = (modules + 8) * scale;
    let mut pixels = vec![255; side * side];
    let colors = code.into_colors();
    for (y, row) in pixels
        .chunks_exact_mut(side)
        .skip(4 * scale)
        .take(modules * scale)
        .enumerate()
    {
        for (x, pixel) in row
            .iter_mut()
            .skip(4 * scale)
            .take(modules * scale)
            .enumerate()
        {
            if colors.get(y / scale * modules + x / scale) == Some(&Color::Dark) {
                *pixel = 0;
            }
        }
    }
    let mut output = Vec::new();
    let options = EncoderOptions::new(side, side, ColorSpace::Luma, BitDepth::Eight);
    PngEncoder::new(&pixels, options)
        .encode(&mut output)
        .map_err(|_encoding| Invalid("PNG encoding"))?;
    Ok(output)
}
