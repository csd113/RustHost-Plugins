//! Decode individual HEVC stills through heic-rs's public codec interface.
//! This permits a cancellation point at each tile, including auxiliary alpha.

mod bitstream;
mod container;

use heic_rs::{
    Nclx, PixelLayout, Transform,
    context::Context,
    hevc::{self, Frame},
    props::ItemProps,
};
use rusthost_plugin::protocol::CallError;

use super::{Header, color::Color};
use crate::{
    Result,
    api::Format,
    job::{Job, amount, overflow},
    limit,
    read::malformed,
    transform::{Orientation, Size},
    unsupported,
};

fn bad(_error: heic_rs::Error) -> CallError {
    unsupported("malformed or unsupported HEIC still image")
}

fn properties<'a>(ctx: &Context<'a>, id: u32) -> Result<ItemProps<'a>> {
    let props = &ctx.meta.props;
    if props
        .find(id, b"irot")
        .is_some_and(|b| !matches!(b.payload, [0..=3]))
        || props
            .find(id, b"imir")
            .is_some_and(|b| !matches!(b.payload, [0..=1]))
    {
        return Err(malformed());
    }
    let p = ctx.props(id).map_err(bad)?;
    if props.find_all(id, b"colr").count()
        != usize::from(p.icc.is_some()) + usize::from(p.nclx.is_some())
    {
        return Err(unsupported("ambiguous HEIF colour declarations"));
    }
    if p.pasp
        .is_some_and(|a| a.h_spacing == 0 || a.h_spacing != a.v_spacing)
    {
        return Err(unsupported("non-square HEIF pixels are not supported"));
    }
    Ok(p)
}

fn dimensions(props: &ItemProps<'_>) -> Result<Size> {
    let ispe = props.ispe.ok_or_else(malformed)?;
    Size::new(ispe.width, ispe.height)
}

fn signal(ctx: &Context<'_>, id: u32) -> Result<Nclx> {
    if let Some(n) = ctx.declared_nclx(id).map_err(bad)? {
        return Ok(n);
    }
    let first = match ctx.grid(id).map_err(bad)? {
        Some((_, ids)) => *ids.first().ok_or_else(malformed)?,
        None => id,
    };
    let config = ctx.props(first).map_err(bad)?.hvcc.ok_or_else(malformed)?;
    Ok(heic_rs::decode::pick_nclx(
        None,
        hevc::video_signal(&config.parameter_sets()).map_err(bad)?,
    ))
}

fn check_depth(props: &ItemProps<'_>, info: hevc::Info) -> Result<()> {
    let channels = if info.chroma == hevc::ChromaFormat::Monochrome {
        1
    } else {
        3
    };
    if props.pixi.as_ref().is_some_and(|p| {
        p.bits_per_channel.len() != channels
            || p.bits_per_channel.iter().any(|&n| n != info.bit_depth)
    }) {
        return Err(unsupported("HEIF channels differ from coded samples"));
    }
    Ok(())
}

#[derive(Default)]
struct Work {
    pictures: u32,
    decoded: u64,
    peak: u64,
}

impl Work {
    fn picture(
        &mut self,
        job: &Job<'_>,
        ctx: &Context<'_>,
        id: u32,
        tile: bool,
    ) -> Result<hevc::Info> {
        job.check()?;
        self.pictures = self.pictures.checked_add(1).ok_or_else(overflow)?;
        if self.pictures > job.limits.max_heic_tiles {
            return Err(limit("HEIC picture limit exceeded"));
        }
        if !ctx
            .meta
            .item(id)
            .is_some_and(heic_rs::meta::iinf::ItemInfo::is_hevc)
        {
            return Err(unsupported("expected HEVC picture data"));
        }
        let p = properties(ctx, id)?;
        if tile && !p.transforms.is_empty() {
            return Err(unsupported("transformed HEIC grid tile"));
        }
        let config = p.hvcc.as_ref().ok_or_else(malformed)?;
        let bytes = ctx.item_data(id).map_err(bad)?;
        let (coded, info) = bitstream::inspect(job, config, &bytes)?;
        check_depth(&p, info)?;
        if p.ispe
            .is_some_and(|v| (v.width, v.height) != (info.width, info.height))
        {
            return Err(unsupported("HEVC size differs from HEIF dimensions"));
        }
        // A decoder may pad to a whole coding tree block on both axes.
        let padded =
            u64::from(coded.width.div_ceil(64)) * u64::from(coded.height.div_ceil(64)) * 4096;
        self.decoded = self.decoded.checked_add(padded).ok_or_else(overflow)?;
        self.peak = self.peak.max(padded);
        job.total(self.decoded)?;
        Ok(info)
    }

    fn plane(&mut self, job: &Job<'_>, ctx: &Context<'_>, id: u32, canvas: Size) -> Result<()> {
        if let Some((grid, tiles)) = ctx.grid(id).map_err(bad)? {
            if (grid.output_width, grid.output_height) != (canvas.width, canvas.height)
                || grid.tile_count() > u64::from(job.limits.max_heic_tiles)
            {
                return Err(limit(
                    "HEIC grid exceeds the declared geometry or picture limit",
                ));
            }
            let mut previous = None;
            let mut colour = None;
            let mut profile = None;
            for tile in tiles {
                let info = self.picture(job, ctx, tile, true)?;
                let props = ctx.props(tile).map_err(bad)?;
                if previous.replace(info).is_some_and(|p| p != info)
                    || colour
                        .replace(signal(ctx, tile)?)
                        .is_some_and(|p| Some(p) != colour)
                    || profile.replace(props.icc).is_some_and(|p| p != props.icc)
                {
                    return Err(unsupported("inconsistent HEIC tiles"));
                }
            }
            let size = previous.ok_or_else(malformed)?;
            check_depth(&properties(ctx, id)?, size)?;
            if grid.columns != canvas.width.div_ceil(size.width)
                || grid.rows != canvas.height.div_ceil(size.height)
            {
                return Err(malformed());
            }
        } else {
            let info = self.picture(job, ctx, id, false)?;
            if (info.width, info.height) != (canvas.width, canvas.height) {
                return Err(malformed());
            }
        }
        Ok(())
    }

    fn admit(&self, job: &Job<'_>, size: Size) -> Result<()> {
        // Retained tile planes (up to 3 x u16), assembled planes and converted
        // pixels, one active decoder with padded scratch, and NAL unescaping.
        let cost = u128::from(self.decoded) * 6
            + u128::from(size.pixels()) * 20
            + u128::from(self.peak) * 24
            + u128::from(job.source.size) * 4;
        job.memory(u64::try_from(cost).map_err(|_error| overflow())?)
    }
}

pub fn inspect(job: &Job<'_>, data: &[u8]) -> Result<Header> {
    let ctx = container::open(job, data)?;
    let id = ctx.meta.primary;
    let p = properties(&ctx, id)?;
    let canvas = dimensions(&p)?;
    job.source_size(canvas)?;
    let mut work = Work::default();
    work.plane(job, &ctx, id, canvas)?;
    if let Some(alpha) = ctx.alpha_item(id).map_err(bad)? {
        let aux = properties(&ctx, alpha)?;
        if dimensions(&aux)? != canvas
            || (!aux.transforms.is_empty() && aux.transforms != p.transforms)
        {
            return Err(unsupported(
                "HEIC alpha geometry does not match the primary image",
            ));
        }
        work.plane(job, &ctx, alpha, canvas)?;
    }
    work.admit(job, canvas)?;
    let (w, h) = heic_rs::transform::transformed_size(canvas.width, canvas.height, &p.transforms)
        .map_err(bad)?;
    let mut header = Header::new(Format::Heic, Size::new(w, h)?);
    header.extra_pixels = work.decoded;
    if let Some(exif) = ctx.exif(id).map_err(bad)? {
        header.exif(exif)?;
        if p.transforms
            .iter()
            .any(|t| matches!(t, Transform::Rotate(_) | Transform::Mirror(_)))
        {
            header.orientation = Orientation::Upright;
        }
    }
    let n = signal(&ctx, id)?;
    if !matches!(n.matrix_code, 0 | 1 | 2 | 5 | 6) || !matches!(n.transfer, 1 | 2 | 13) {
        return Err(unsupported(
            "unsupported HEIC colour matrix or HDR transfer",
        ));
    }
    if let Some(icc) = ctx.declared_icc(id).map_err(bad)? {
        header.color.set_icc(icc)?;
    } else {
        header.color = match (n.primaries, n.transfer) {
            (1 | 2, 2 | 13) => Color::Srgb,
            (1, 1) => Color::Bt709,
            (12, 13) => Color::DisplayP3,
            _ => return Err(unsupported("unsupported HEIC colour primaries")),
        };
    }
    Ok(header)
}

fn decode_picture(job: &Job<'_>, ctx: &Context<'_>, id: u32) -> Result<Frame> {
    job.check()?;
    let p = ctx.props(id).map_err(bad)?;
    let config = p.hvcc.ok_or_else(malformed)?;
    let data = ctx.item_data(id).map_err(bad)?;
    let nals = config.split_nals(&data).map_err(bad)?;
    let frame = hevc::decode_still(&config.parameter_sets(), &nals).map_err(bad)?;
    frame.validate().map_err(bad)?;
    job.check()?;
    Ok(frame)
}

fn decode_plane(job: &Job<'_>, ctx: &Context<'_>, id: u32, canvas: Size) -> Result<Frame> {
    let Some((grid, tiles)) = ctx.grid(id).map_err(bad)? else {
        return decode_picture(job, ctx, id);
    };
    let mut parts = Vec::new();
    parts
        .try_reserve_exact(tiles.len())
        .map_err(|_error| overflow())?;
    let count = u32::try_from(amount(tiles.len())?).map_err(|_error| overflow())?;
    let name = if id == ctx.meta.primary {
        "decoding tiles"
    } else {
        "decoding alpha tiles"
    };
    for (i, tile) in (1..=count).zip(tiles) {
        parts.push(decode_picture(job, ctx, tile)?);
        if i % count.div_ceil(100) == 0 || i == count {
            job.call
                .progress(name, Some(f64::from(i) / f64::from(count)));
        }
    }
    heic_rs::grid::compose(&grid, &parts, canvas.pixels()).map_err(bad)
}

pub fn decode(job: &Job<'_>, data: &[u8], size: Size) -> Result<Vec<u8>> {
    let ctx = Context::open(data).map_err(bad)?;
    let id = ctx.meta.primary;
    let props = ctx.props(id).map_err(bad)?;
    let canvas = dimensions(&props)?;
    let main = decode_plane(job, &ctx, id, canvas)?;
    let alpha = ctx
        .alpha_item(id)
        .map_err(bad)?
        .map(|i| decode_plane(job, &ctx, i, canvas))
        .transpose()?;
    let image = heic_rs::color::convert(
        &main,
        alpha.as_ref(),
        signal(&ctx, id)?,
        PixelLayout::Rgba8,
        canvas.pixels(),
        Some(1),
    )
    .map_err(bad)?;
    job.check()?;
    let image = heic_rs::transform::apply_all(image, &props.transforms).map_err(bad)?;
    if (image.width, image.height) != (size.width, size.height) {
        return Err(malformed());
    }
    Ok(image.data)
}
