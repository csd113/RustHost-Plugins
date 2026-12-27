//! Transform supported RGB matrix profiles before discarding colour metadata.

use std::collections::BTreeSet;

use moxcms::{ColorProfile, DataColorSpace, Layout, ParsingOptions};

use crate::{
    Result,
    job::{Job, amount, buffer, overflow},
    read::{at, be32, malformed, part},
    transform::Size,
    unsupported,
};

pub enum Color {
    Srgb,
    DisplayP3,
    Bt709,
    Icc(Vec<u8>),
}

fn bad_profile() -> rusthost_plugin::protocol::CallError {
    unsupported("invalid or unsupported colour profile")
}

impl Color {
    pub fn set_icc(&mut self, data: &[u8]) -> Result<()> {
        if !matches!(self, Self::Srgb)
            || u64::from(be32(data, 0)?) != amount(data.len())?
            || &at(data, 36)? != b"acsp"
        {
            return Err(bad_profile());
        }
        // Limit the tag directory before allocating parser state. Distinct
        // channel tags can refer to the same curve, but a repeated signature
        // can otherwise force repeated expansion and ambiguous interpretation.
        let count = be32(data, 128)?;
        if count > 4096 {
            return Err(bad_profile());
        }
        let tags = part(data, 132, 12 * u64::from(count))?;
        let mut seen = BTreeSet::new();
        for tag in tags.as_chunks::<12>().0 {
            let value = part(data, u64::from(be32(tag, 4)?), u64::from(be32(tag, 8)?))?;
            // Never silently fall back to the matrix of a LUT or HDR profile.
            let name = at(tag, 0)?;
            let [a, b, c, _] = name;
            if !seen.insert(name)
                || matches!(&[a, b, c], b"A2B" | b"B2A" | b"D2B" | b"B2D")
                || matches!(&name, b"vcgt" | b"gamt")
                || (&name == b"cicp"
                    && !matches!(
                        value,
                        [
                            b'c',
                            b'i',
                            b'c',
                            b'p',
                            0,
                            0,
                            0,
                            0,
                            1 | 12,
                            1 | 13,
                            0 | 1,
                            0 | 1
                        ]
                    ))
            {
                return Err(bad_profile());
            }
        }
        *self = Self::Icc(data.to_vec());
        Ok(())
    }

    pub fn normalize(&self, job: &Job<'_>, size: Size, pixels: &mut [u8]) -> Result<()> {
        let profile = match self {
            Self::Srgb => return Ok(()),
            Self::DisplayP3 => ColorProfile::new_display_p3(),
            Self::Bt709 => ColorProfile::new_from_cicp(moxcms::CicpProfile {
                color_primaries: moxcms::CicpColorPrimaries::Bt709,
                transfer_characteristics: moxcms::TransferCharacteristics::Bt709,
                matrix_coefficients: moxcms::MatrixCoefficients::Bt709,
                full_range: true,
            }),
            Self::Icc(data) => {
                let opts = ParsingOptions {
                    max_profile_size: data.len().checked_add(1).ok_or_else(overflow)?,
                    max_allowed_clut_size: 0,
                    max_allowed_trc_size: 65_536,
                };
                ColorProfile::new_from_slice_with_options(data, opts)
                    .map_err(|_error| bad_profile())?
            }
        };
        if profile.pcs != DataColorSpace::Xyz || !profile.is_matrix_shaper() {
            return Err(bad_profile());
        }
        job.stage("converting colour")?;
        let transform = profile
            .create_transform_8bit(
                Layout::Rgba,
                &ColorProfile::new_srgb(),
                Layout::Rgba,
                moxcms::TransformOptions::default(),
            )
            .map_err(|_error| bad_profile())?;
        let mut row = buffer(size.stride()?)?;
        for source in pixels.chunks_exact_mut(row.len()) {
            job.check()?;
            transform
                .transform(source, &mut row)
                .map_err(|_error| malformed())?;
            source.copy_from_slice(&row);
        }
        Ok(())
    }
}
