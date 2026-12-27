//! Validate classic TIFF directories before the decoder reads values or
//! allocates strip buffers. EXIF uses the same byte order and field layout.

mod strips;

use std::collections::BTreeMap;
use zune_png::zune_core::{
    bit_depth::BitDepth, bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions,
};
use zune_tiff::TiffDecoder;

use super::Header;
use crate::{
    Result,
    api::Format,
    job::{Job, amount, buffer, length, overflow},
    read::{at, malformed, part},
    transform::{Orientation, Size},
    unsupported,
};

#[derive(Clone, Copy)]
enum Order {
    Little,
    Big,
}

impl Order {
    fn short(self, data: &[u8], offset: usize) -> Result<u16> {
        let b = at(data, offset)?;
        Ok(match self {
            Self::Little => u16::from_le_bytes(b),
            Self::Big => u16::from_be_bytes(b),
        })
    }

    fn long(self, data: &[u8], offset: usize) -> Result<u32> {
        let b = at(data, offset)?;
        Ok(match self {
            Self::Little => u32::from_le_bytes(b),
            Self::Big => u32::from_be_bytes(b),
        })
    }
}

struct Field<'a> {
    bytes: &'a [u8],
    kind: u16,
    count: u32,
    slot: usize,
    order: Order,
}

impl Field<'_> {
    fn value(&self, index: u32) -> Result<u32> {
        if index >= self.count {
            return Err(malformed());
        }
        let i = u64::from(index);
        match self.kind {
            3 => Ok(self.order.short(self.bytes, length(i * 2)?)?.into()),
            4 => self.order.long(self.bytes, length(i * 4)?),
            _ => Err(unsupported("unsupported TIFF field type")),
        }
    }

    fn single(&self) -> Result<u32> {
        if self.count != 1 {
            return Err(malformed());
        }
        self.value(0)
    }
}

struct Directory<'a> {
    fields: BTreeMap<u16, Field<'a>>,
    next: u32,
    overhead: u64,
}

impl<'a> Directory<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        let order = match &at(data, 0)? {
            b"II*\0" => Order::Little,
            b"MM\0*" => Order::Big,
            _ => return Err(malformed()),
        };
        let start = u64::from(order.long(data, 4)?);
        if start < 8 {
            return Err(malformed());
        }
        let count = u64::from(order.short(data, length(start)?)?);
        let entries = part(data, start + 2, count * 12)?;
        let next = order.long(data, length(start + 2 + count * 12)?)?;
        let mut fields = BTreeMap::new();
        let mut overhead = count * 12 + 14;
        for (index, field) in entries.as_chunks::<12>().0.iter().enumerate() {
            let tag = order.short(field, 0)?;
            let kind = order.short(field, 2)?;
            let count = order.long(field, 4)?;
            let width = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => return Err(unsupported("unsupported TIFF field type")),
            };
            let len = u64::from(count) * width;
            let slot = length(start + 10 + amount(index)? * 12)?;
            let bytes = if len <= 4 {
                part(field, 8, len)?
            } else {
                overhead = overhead.checked_add(len).ok_or_else(overflow)?;
                part(data, u64::from(order.long(field, 8)?), len)?
            };
            if fields
                .insert(
                    tag,
                    Field {
                        bytes,
                        kind,
                        count,
                        slot,
                        order,
                    },
                )
                .is_some()
            {
                return Err(unsupported("duplicate TIFF field"));
            }
        }
        Ok(Self {
            fields,
            next,
            overhead,
        })
    }

    fn field(&self, tag: u16) -> Result<&Field<'a>> {
        self.fields.get(&tag).ok_or_else(malformed)
    }

    fn value(&self, tag: u16, default: u32) -> Result<u32> {
        self.fields.get(&tag).map_or(Ok(default), Field::single)
    }

    fn orientation(&self) -> Result<Orientation> {
        let n = self.value(274, 1)?;
        Orientation::exif(u16::try_from(n).map_err(|_error| malformed())?)
    }
}

pub fn normalize_exif(data: &mut [u8]) -> Result<Orientation> {
    let dir = Directory::parse(data)?;
    let orientation = dir.orientation()?;
    if let Some(field) = dir.fields.get(&274) {
        if field.kind != 3 {
            return Err(malformed());
        }
        let one = match field.order {
            Order::Little => [1, 0],
            Order::Big => [0, 1],
        };
        let slot = field.slot;
        data.get_mut(slot..slot + 2)
            .ok_or_else(malformed)?
            .copy_from_slice(&one);
    }
    Ok(orientation)
}

fn strips(
    job: &Job<'_>,
    dir: &Directory<'_>,
    data: &[u8],
    size: Size,
    channels: u32,
) -> Result<()> {
    let rows = dir.value(278, u32::MAX)?.min(size.height);
    if rows == 0 {
        return Err(malformed());
    }
    let count = size.height.div_ceil(rows);
    let offsets = dir.field(273)?;
    let sizes = dir.field(279)?;
    if offsets.count != count || sizes.count != count {
        return Err(malformed());
    }
    job.memory(u64::from(count) * 16)?;
    let mut ranges = Vec::new();
    ranges
        .try_reserve_exact(length(count.into())?)
        .map_err(|_error| overflow())?;
    for i in 0..count {
        job.check()?;
        let start = u64::from(offsets.value(i)?);
        let bytes = u64::from(sizes.value(i)?);
        if bytes == 0 || start < 8 {
            return Err(malformed());
        }
        part(data, start, bytes)?;
        ranges.push((start, start + bytes));
    }
    ranges.sort_unstable();
    if ranges
        .windows(2)
        .any(|pair| matches!(pair,[(_,end),(start,_)] if end>start))
    {
        return Err(unsupported("overlapping TIFF strips"));
    }
    drop(ranges);
    let mut check = strips::Check::new(dir.value(259, 1)?)?;
    for i in 0..count {
        job.check()?;
        let data = part(data, offsets.value(i)?.into(), sizes.value(i)?.into())?;
        let height = rows.min(size.height - i * rows);
        let expected = Size::new(size.width, height)?.cost(channels.into())?;
        check.validate(job, data, expected)?;
    }
    Ok(())
}

pub fn inspect(job: &Job<'_>, data: &[u8]) -> Result<Header> {
    let dir = Directory::parse(data)?;
    job.metadata(length(dir.overhead)?)?;
    if dir.next != 0 || dir.fields.contains_key(&330) {
        return Err(unsupported("multi-page TIFF is not supported"));
    }
    let size = Size::new(dir.field(256)?.single()?, dir.field(257)?.single()?)?;
    job.source_size(size)?;
    let channels = dir.value(277, 1)?;
    let bits = dir.field(258)?;
    if !matches!(
        (dir.field(262)?.single()?, channels),
        (0 | 1, 1 | 2) | (2, 3 | 4)
    ) || dir.value(266, 1)? != 1
        || dir.value(284, 1)? != 1
        || bits.count != channels
        || (0..channels).any(|i| bits.value(i) != Ok(8))
        || matches!(channels, 2 | 4) && dir.value(338, 0)? != 2
        || [322, 323, 324, 325, 529, 532]
            .iter()
            .any(|tag| dir.fields.contains_key(tag))
    {
        return Err(unsupported(
            "expected 8-bit chunky TIFF strips with straight alpha",
        ));
    }
    strips(job, &dir, data, size, channels)?;
    let mut header = Header::new(Format::Tiff, size);
    header.orientation = dir.orientation()?;
    if let Some(profile) = dir.fields.get(&34675) {
        if channels < 3 {
            return Err(unsupported("grayscale TIFF profiles are not supported"));
        }
        header.color.set_icc(profile.bytes)?;
    } else if [301, 318, 319]
        .iter()
        .any(|tag| dir.fields.contains_key(tag))
    {
        return Err(unsupported("unsupported TIFF colour declarations"));
    }
    Ok(header)
}

pub fn decode(data: &[u8], opts: DecoderOptions, size: Size) -> Result<(Vec<u8>, ColorSpace)> {
    let mut decoder = TiffDecoder::new_with_options(ZCursor::new(data), opts);
    decoder.decode_headers().map_err(|_error| malformed())?;
    let bytes = decoder.output_buffer_size().ok_or_else(overflow)?;
    if decoder.num_pages() != 1
        || decoder.depth() != Some(BitDepth::Eight)
        || bytes > size.bytes()?
        || decoder.is_premultiplied()
        || decoder.dimensions() != Some((length(size.width.into())?, length(size.height.into())?))
    {
        return Err(unsupported("unsupported TIFF sample layout"));
    }
    let mut out = buffer(bytes)?;
    decoder
        .decode_into(&mut out)
        .map_err(|_error| malformed())?;
    Ok((out, decoder.colorspace().ok_or_else(malformed)?))
}
