//! All coordinates refer to the upright image. Inverse mapping makes a crop,
//! quarter turns and reflections a single pass over the selected pixels.

use serde::Serialize;
use std::borrow::Cow;

use crate::{
    Result,
    api::{Convert, Crop},
    internal, invalid,
    job::{Job, buffer, length, overflow},
    resize, unsupported,
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(unsupported("empty image canvas"));
        }
        Ok(Self { width, height })
    }

    pub fn pixels(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    pub fn cost(self, bytes: u64) -> Result<u64> {
        self.pixels().checked_mul(bytes).ok_or_else(overflow)
    }

    pub fn bytes(self) -> Result<usize> {
        length(self.cost(4)?)
    }

    pub fn stride(self) -> Result<usize> {
        length(u64::from(self.width) * 4)
    }

    pub fn offset(self, x: u32, y: u32) -> Result<usize> {
        if x >= self.width || y >= self.height {
            return Err(internal("invalid pixel position"));
        }
        let pixel = u64::from(y) * u64::from(self.width) + u64::from(x);
        length(pixel.checked_mul(4).ok_or_else(overflow)?)
    }

    const fn swapped(self) -> Self {
        Self {
            width: self.height,
            height: self.width,
        }
    }

    fn resized(self, params: &Convert, fit: bool) -> Result<Self> {
        let scale = |n: u32, to: u32, from: u32| {
            let num = u64::from(n) * u64::from(to) + u64::from(from / 2);
            u32::try_from((num / u64::from(from)).max(1)).map_err(|_error| overflow())
        };
        let (w, h) = (params.width, params.height);
        if w == Some(0) || h == Some(0) {
            return Err(invalid("output dimensions must be positive"));
        }
        match (w, h) {
            (Some(width), Some(height)) if !fit => Ok(Self { width, height }),
            (Some(width), Some(height)) if width >= self.width && height >= self.height => Ok(self),
            (Some(width), Some(height))
                if u64::from(height) * u64::from(self.width)
                    < u64::from(width) * u64::from(self.height) =>
            {
                Ok(Self {
                    width: scale(self.width, height, self.height)?,
                    height,
                })
            }
            (Some(width), _) => Ok(Self {
                width,
                height: scale(self.height, width, self.width)?,
            }),
            (None, Some(height)) => Ok(Self {
                width: scale(self.width, height, self.height)?,
                height,
            }),
            (None, None) => Ok(self),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Upright,
    Mirror,
    Half,
    Vertical,
    Transpose,
    Right,
    Transverse,
    Left,
}

impl Orientation {
    pub fn exif(value: u16) -> Result<Self> {
        match value {
            1 => Ok(Self::Upright),
            2 => Ok(Self::Mirror),
            3 => Ok(Self::Half),
            4 => Ok(Self::Vertical),
            5 => Ok(Self::Transpose),
            6 => Ok(Self::Right),
            7 => Ok(Self::Transverse),
            8 => Ok(Self::Left),
            _ => Err(unsupported("invalid EXIF orientation")),
        }
    }

    pub const fn size(self, original: Size) -> Size {
        match self {
            Self::Transpose | Self::Right | Self::Transverse | Self::Left => original.swapped(),
            Self::Upright | Self::Mirror | Self::Half | Self::Vertical => original,
        }
    }

    // The caller iterates inside self.size(original).
    const fn original(self, size: Size, x: u32, y: u32) -> (u32, u32) {
        let (w, h) = (size.width - 1, size.height - 1);
        match self {
            Self::Upright => (x, y),
            Self::Mirror => (w - x, y),
            Self::Half => (w - x, h - y),
            Self::Vertical => (x, h - y),
            Self::Transpose => (y, x),
            Self::Right => (y, h - x),
            Self::Transverse => (w - y, h - x),
            Self::Left => (w - y, x),
        }
    }
}

pub struct Transform {
    source: Size,
    orientation: Orientation,
    crop: Crop,
    turn: Orientation,
    horizontal: bool,
    vertical: bool,
    pub output: Size,
}

impl Transform {
    pub fn new(
        source: Size,
        orientation: Orientation,
        params: &Convert,
        fit: bool,
    ) -> Result<Self> {
        let upright = orientation.size(source);
        let crop = params.crop.unwrap_or(Crop {
            x: 0,
            y: 0,
            width: upright.width,
            height: upright.height,
        });
        if crop.width == 0
            || crop.height == 0
            || crop
                .x
                .checked_add(crop.width)
                .is_none_or(|x| x > upright.width)
            || crop
                .y
                .checked_add(crop.height)
                .is_none_or(|y| y > upright.height)
        {
            return Err(invalid("crop must be inside the upright image"));
        }
        let turn = match params.rotate {
            0 => Orientation::Upright,
            90 => Orientation::Right,
            180 => Orientation::Half,
            270 => Orientation::Left,
            _ => return Err(invalid("expected a whole quarter turn")),
        };
        let output = turn
            .size(Size::new(crop.width, crop.height)?)
            .resized(params, fit)?;
        Ok(Self {
            source,
            orientation,
            crop,
            turn,
            horizontal: params.flip_horizontal,
            vertical: params.flip_vertical,
            output,
        })
    }

    pub fn apply<'a>(
        &self,
        job: &Job<'_>,
        pixels: &'a [u8],
        stages: bool,
    ) -> Result<Cow<'a, [u8]>> {
        let region = Size::new(self.crop.width, self.crop.height)?;
        let size = self.turn.size(region);
        let image = if region != self.source
            || self.orientation != Orientation::Upright
            || self.turn != Orientation::Upright
            || self.horizontal
            || self.vertical
        {
            if stages {
                job.stage("orienting")?;
            }
            let mut data = buffer(size.bytes()?)?;
            for (row, target) in data.chunks_exact_mut(size.stride()?).enumerate() {
                job.check()?;
                let y = u32::try_from(row).map_err(|_error| overflow())?;
                let y = if self.vertical {
                    size.height - 1 - y
                } else {
                    y
                };
                for (x, pixel) in (0..size.width).zip(target.as_chunks_mut::<4>().0) {
                    let x = if self.horizontal {
                        size.width - 1 - x
                    } else {
                        x
                    };
                    let (x, y) = self.turn.original(region, x, y);
                    let (x, y) =
                        self.orientation
                            .original(self.source, x + self.crop.x, y + self.crop.y);
                    let offset = self.source.offset(x, y)?;
                    pixel.copy_from_slice(
                        pixels
                            .get(offset..offset + 4)
                            .ok_or_else(|| internal("incomplete decoded pixels"))?,
                    );
                }
            }
            Cow::Owned(data)
        } else {
            Cow::Borrowed(pixels)
        };
        if size != self.output {
            if stages {
                job.stage("resizing")?;
            }
            return Ok(Cow::Owned(resize::resize(job, &image, size, self.output)?));
        }
        Ok(image)
    }
}
