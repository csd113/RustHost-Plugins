//! Typed job arguments and results. Cross-field rules supplement the schemas.

use serde::{Deserialize, Serialize};

use crate::{Result, invalid, transform::Size};

pub struct Inspect;

// The only valid argument is an empty object. Reject extra keys without
// reflecting their contents in an SDK deserialization error.
impl<'de> Deserialize<'de> for Inspect {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_map(Self)
    }
}

impl<'de> serde::de::Visitor<'de> for Inspect {
    type Value = Self;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an empty object")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self, A::Error> {
        if map.next_key::<serde::de::IgnoredAny>()?.is_some() {
            return Err(serde::de::Error::custom("inspect takes no options"));
        }
        Ok(Self)
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    #[default]
    Webp,
    Jpeg,
    Png,
}

impl Output {
    pub const fn file(self) -> (&'static str, &'static str) {
        match self {
            Self::Webp => ("image.webp", "image/webp"),
            Self::Jpeg => ("image.jpg", "image/jpeg"),
            Self::Png => ("image.png", "image/png"),
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Convert {
    pub format: Output,
    pub lossless: Option<bool>,
    pub quality: Option<u8>,
    pub background: Option<[u8; 3]>,
    pub crop: Option<Crop>,
    pub rotate: u16,
    pub flip_horizontal: bool,
    pub flip_vertical: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Copy)]
pub enum Encoding {
    Webp {
        quality: Option<u8>,
    },
    Jpeg {
        quality: u8,
        background: Option<[u8; 3]>,
    },
    Png,
}

impl Encoding {
    pub const fn format(self) -> Output {
        match self {
            Self::Webp { quality: _ } => Output::Webp,
            Self::Jpeg {
                quality: _,
                background: _,
            } => Output::Jpeg,
            Self::Png => Output::Png,
        }
    }

    pub const fn lossless(self) -> bool {
        matches!(self, Self::Png | Self::Webp { quality: None })
    }

    pub const fn max_side(self) -> u32 {
        match self {
            Self::Webp { quality: None } => 16_384,
            Self::Webp { quality: Some(_) } => 16_383,
            Self::Jpeg {
                quality: _,
                background: _,
            } => 65_535,
            Self::Png => 2_147_483_647,
        }
    }
}

impl Convert {
    pub fn encoding(&self) -> Result<Encoding> {
        if !matches!(self.rotate, 0 | 90 | 180 | 270) {
            return Err(invalid("rotation must be 0, 90, 180 or 270 degrees"));
        }
        if self.background.is_some() && self.format != Output::Jpeg {
            return Err(invalid("a background applies only to JPEG"));
        }
        if self.lossless.is_some() && self.format != Output::Webp {
            return Err(invalid("lossless selects the WebP mode only"));
        }
        let quality = self.quality.unwrap_or(85);
        if !(1..=100).contains(&quality) {
            return Err(invalid("quality must be between 1 and 100"));
        }
        let mode = match self.format {
            Output::Webp => Encoding::Webp {
                quality: (self.lossless == Some(false)).then_some(quality),
            },
            Output::Jpeg => Encoding::Jpeg {
                quality,
                background: self.background,
            },
            Output::Png => Encoding::Png,
        };
        if mode.lossless() && self.quality.is_some() {
            return Err(invalid("quality needs lossy WebP or JPEG"));
        }
        Ok(mode)
    }
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Bmp,
    Jpeg,
    Png,
    Tiff,
    Webp,
    Gif,
    Heic,
}

impl Format {
    pub fn accepts(self, media: &str) -> bool {
        media == "application/octet-stream"
            || matches!(
                (self, media),
                (Self::Bmp, "image/bmp")
                    | (Self::Jpeg, "image/jpeg")
                    | (Self::Png, "image/png")
                    | (Self::Tiff, "image/tiff")
                    | (Self::Webp, "image/webp")
                    | (Self::Gif, "image/gif")
                    | (Self::Heic, "image/heic" | "image/heif")
            )
    }
}

#[derive(Clone, Copy, Serialize)]
pub struct Playback {
    pub frames: u32,
    pub duration_ms: u64,
    pub play_count: u16,
}

impl Playback {
    pub const STILL: Self = Self {
        frames: 1,
        duration_ms: 0,
        play_count: 1,
    };
}

#[derive(Serialize)]
pub struct Details {
    #[serde(flatten)]
    pub size: Size,
    pub bytes: u64,
    pub alpha: bool,
    #[serde(flatten)]
    pub playback: Playback,
}

#[derive(Serialize)]
pub struct Inspected {
    pub format: Format,
    #[serde(flatten)]
    pub image: Details,
}

#[derive(Serialize)]
pub struct Converted {
    pub format: Output,
    pub lossless: bool,
    pub exif_retained: bool,
    #[serde(flatten)]
    pub image: Details,
}
