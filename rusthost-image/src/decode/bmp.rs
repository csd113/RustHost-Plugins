use super::Header;
use crate::{
    Result,
    api::Format,
    job::{Job, amount, length, overflow},
    read::{le16, le32, malformed},
    transform::Size,
    unsupported,
};

pub fn inspect(job: &Job<'_>, data: &[u8]) -> Result<Header> {
    let dib = le32(data, 14)?;
    let depth = le16(data, 28)?;
    let compression = le32(data, 30)?;
    let width = le32(data, 18)?;
    let height = le32(data, 22)?;
    if !matches!(dib, 40 | 108 | 124)
        || !matches!(depth, 24 | 32)
        || width > 0x7fff_ffff
        || height > 0x7fff_ffff
        || le16(data, 26)? != 1
    {
        return Err(unsupported("expected a bottom-up 24 or 32 bit BMP"));
    }
    if dib >= 108 && !matches!(le32(data, 70)?, 0x7352_4742 | 0x5769_6e20) {
        return Err(unsupported("unsupported BMP colour space"));
    }
    // BI_RGB has a reserved byte, not an alpha channel. With bitfields
    // require the conventional BGRA byte order with an explicit alpha mask.
    if compression != 0
        && !(compression == 3
            && depth == 32
            && dib >= 108
            && le32(data, 54)? == 0x00ff_0000
            && le32(data, 58)? == 0xff00
            && le32(data, 62)? == 0xff
            && le32(data, 66)? == 0xff00_0000)
    {
        return Err(unsupported("unsupported BMP compression or channel masks"));
    }
    let size = Size::new(width, height)?;
    job.source_size(size)?;
    let start = u64::from(le32(data, 10)?);
    let stride = (u64::from(width) * u64::from(depth)).div_ceil(32) * 4;
    let bytes = stride.checked_mul(u64::from(height)).ok_or_else(overflow)?;
    if start < 14 + u64::from(dib)
        || u64::from(le32(data, 2)?) != amount(data.len())?
        || start.checked_add(bytes) != Some(amount(data.len())?)
    {
        return Err(malformed());
    }
    job.metadata(length(start - 14 - u64::from(dib))?)?;
    Ok(Header::new(Format::Bmp, size))
}
