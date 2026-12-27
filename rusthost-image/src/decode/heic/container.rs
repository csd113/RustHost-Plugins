//! Bound HEIF tables before expanding item locations and associations.

use heic_rs::{
    boxes::{BoxHeader, BoxIter},
    context::Context,
    meta::{iloc::Construction, iref::RefKind},
};
use std::collections::BTreeSet;

use super::bad;
use crate::{
    Result,
    job::{Job, amount, overflow},
    limit,
    read::{at, byte, malformed},
    unsupported,
};

fn locations(b: &BoxHeader<'_>, max: u32) -> Result<()> {
    let (version, _, mut r) = b.full_box("iloc").map_err(bad)?;
    let sizes = r.u8("sizes").map_err(bad)?;
    let more = r.u8("sizes").map_err(bad)?;
    let (offset, len, base) = (sizes >> 4, sizes & 15, more >> 4);
    if version > 2
        || !matches!(len, 4 | 8)
        || !matches!(offset, 0 | 4 | 8)
        || !matches!(base, 0 | 4 | 8)
        || more & 15 != 0
    {
        return Err(unsupported("unsupported HEIF item addressing"));
    }
    let count = if version < 2 {
        u32::from(r.u16("items").map_err(bad)?)
    } else {
        r.u32("items").map_err(bad)?
    };
    if count > max {
        return Err(limit("too many HEIF items"));
    }
    for _ in 0..count {
        r.take(if version < 2 { 2 } else { 4 }, "id").map_err(bad)?;
        if version > 0 && r.u16("construction").map_err(bad)? > 1 {
            return Err(unsupported("derived item addressing is not supported"));
        }
        if r.u16("reference").map_err(bad)? != 0 {
            return Err(unsupported("external HEIF reference"));
        }
        r.take(base.into(), "base").map_err(bad)?;
        if r.u16("extents").map_err(bad)? != 1 {
            return Err(unsupported("expected one bounded extent per HEIF item"));
        }
        r.take(offset.into(), "offset").map_err(bad)?;
        if r.uint(len, "length").map_err(bad)? == 0 {
            return Err(malformed());
        }
    }
    if !r.is_empty() {
        return Err(malformed());
    }
    Ok(())
}

// heic-rs uses the iinf count as a reservation, then walks all children
// and ignores protection indices. Validate the exact unprotected table.
fn items(b: &BoxHeader<'_>, max: u32) -> Result<()> {
    let (version, _, mut r) = b.full_box("iinf").map_err(bad)?;
    let count = match version {
        0 => u32::from(r.u16("entries").map_err(bad)?),
        1 => r.u32("entries").map_err(bad)?,
        _ => return Err(unsupported("unsupported HEIF item table")),
    };
    if count > max {
        return Err(limit("too many HEIF entries"));
    }
    let mut entries = BoxIter::new(r.rest());
    for _ in 0..count {
        let entry = entries.next().ok_or_else(malformed)?.map_err(bad)?;
        let (v, flags, mut fields) = entry.full_box("infe").map_err(bad)?;
        if !entry.is(b"infe") || !matches!(v, 2 | 3) || flags > 1 {
            return Err(unsupported("unsupported HEIF item entry"));
        }
        fields.take(if v == 2 { 2 } else { 4 }, "id").map_err(bad)?;
        if fields.u16("protection").map_err(bad)? != 0 {
            return Err(unsupported("protected HEIF item"));
        }
    }
    if entries.next().is_some() {
        return Err(malformed());
    }
    Ok(())
}

fn references(b: &BoxHeader<'_>, max: u32) -> Result<()> {
    let (version, _, r) = b.full_box("iref").map_err(bad)?;
    let width = match version {
        0 => 2,
        1 => 4,
        _ => return Err(unsupported("unsupported HEIF reference table")),
    };
    let mut remaining = max;
    for child in BoxIter::new(r.rest()) {
        let mut fields = child.map_err(bad)?.reader();
        fields.take(width, "id").map_err(bad)?;
        let count = fields.u16("references").map_err(bad)?;
        if count == 0 || fields.remaining() != width * usize::from(count) {
            return Err(malformed());
        }
        remaining = remaining
            .checked_sub(count.into())
            .ok_or_else(|| limit("too many HEIF references"))?;
    }
    Ok(())
}

fn property_tables(b: &BoxHeader<'_>, max: u32) -> Result<()> {
    let mut found = false;
    let mut entries = 0u32;
    for table in b.children() {
        let table = table.map_err(bad)?;
        match &table.boxtype {
            b"ipco" if !found => {
                found = true;
                for (i, property) in table.children().enumerate() {
                    property.map_err(bad)?;
                    if i >= 4096 {
                        return Err(limit("too many HEIF properties"));
                    }
                }
            }
            b"ipma" => {
                let (version, flags, mut fields) = table.full_box("ipma").map_err(bad)?;
                if version > 1 || flags > 1 {
                    return Err(malformed());
                }
                entries = entries
                    .checked_add(fields.u32("entries").map_err(bad)?)
                    .ok_or_else(overflow)?;
                if entries > max {
                    return Err(limit("too many HEIF associations"));
                }
            }
            _ => return Err(malformed()),
        }
    }
    if !found {
        return Err(malformed());
    }
    Ok(())
}

fn meta(job: &Job<'_>, data: &[u8], max: u32) -> Result<()> {
    let mut seen = BTreeSet::new();
    for child in BoxIter::new(data.get(4..).ok_or_else(malformed)?) {
        job.check()?;
        let b = child.map_err(bad)?;
        if !seen.insert(b.boxtype) {
            return Err(unsupported("repeated HEIF metadata boxes"));
        }
        match &b.boxtype {
            b"iloc" => locations(&b, max)?,
            b"iinf" => items(&b, max)?,
            b"iref" => references(&b, max)?,
            b"iprp" => property_tables(&b, max)?,
            b"hdlr" | b"pitm" | b"idat" | b"free" | b"dinf" => (),
            _ => return Err(unsupported("unsupported HEIF presentation")),
        }
    }
    Ok(())
}

fn boxes(job: &Job<'_>, data: &[u8], max: u32) -> Result<()> {
    let mut found = false;
    for b in BoxIter::new(data) {
        job.check()?;
        let b = b.map_err(bad)?;
        match &b.boxtype {
            b"mdat" => continue,
            b"ftyp" if b.offset == 0 => {
                if !matches!(&at(b.payload, 0)?, b"heic" | b"heix" | b"mif1")
                    || b.payload
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .skip(2)
                        .any(|c| matches!(c, b"hevc" | b"hevx" | b"msf1" | b"avis" | b"avif"))
                {
                    return Err(unsupported("expected an HEVC still image"));
                }
            }
            b"meta" if !found => {
                found = true;
                if byte(b.payload, 0)? != 0 {
                    return Err(malformed());
                }
                job.memory(
                    amount(b.payload.len())?
                        .checked_mul(24)
                        .ok_or_else(overflow)?,
                )?;
                meta(job, b.payload, max)?;
            }
            b"free" | b"skip" => (),
            _ => return Err(unsupported("HEIF sequence or unsupported container")),
        }
        job.metadata(b.payload.len())?;
    }
    if !found {
        return Err(malformed());
    }
    Ok(())
}

// The reader merges ipma entries by ID. Even alpha discovery gathers and
// parses every associated property. Reject repeated indices and conflicting
// singleton properties before any lookup that expands HEVC configuration.
fn associations(job: &Job<'_>, ctx: &Context<'_>, ids: &BTreeSet<u32>) -> Result<()> {
    let props = &ctx.meta.props;
    for (id, list) in &props.assoc {
        job.check()?;
        if !ids.contains(id) || list.len() > props.boxes.len() {
            return Err(malformed());
        }
        let mut indices = BTreeSet::new();
        let mut kinds = BTreeSet::new();
        for &a in list {
            let b = props.resolve(a).ok_or_else(malformed)?;
            if !indices.insert(a.index) {
                return Err(malformed());
            }
            if matches!(
                &b.boxtype,
                b"hvcC" | b"ispe" | b"pixi" | b"irot" | b"imir" | b"clap" | b"pasp" | b"auxC"
            ) && !kinds.insert(b.boxtype)
            {
                return Err(unsupported("conflicting HEIF properties"));
            }
        }
    }
    Ok(())
}

pub fn open<'a>(job: &Job<'_>, data: &'a [u8]) -> Result<Context<'a>> {
    // Reserve space for primary/alpha descriptors, thumbnails and metadata.
    let max = job.limits.max_heic_tiles.saturating_add(16).min(4096);
    boxes(job, data, max)?;
    let ctx = Context::open(data).map_err(bad)?;
    let meta = &ctx.meta;
    if meta.handler != *b"pict"
        || amount(meta.items.len())? > u64::from(max)
        || meta.locations.len() != meta.items.len()
        || meta.refs.len() > meta.items.len()
    {
        return Err(malformed());
    }
    let mut ids = BTreeSet::new();
    let mut total = 0u64;
    for item in &meta.items {
        job.check()?;
        if item.id == 0
            || (item.id == meta.primary && item.hidden)
            || !ids.insert(item.id)
            || meta.props.unknown_essential(item.id).is_some()
        {
            return Err(unsupported(
                "invalid HEIF item or unknown essential property",
            ));
        }
        let loc = meta.location(item.id).ok_or_else(malformed)?;
        let len = loc.total_length().ok_or_else(malformed)?;
        total = total.checked_add(len).ok_or_else(overflow)?;
        if loc.construction == Construction::Item || total > amount(data.len())? {
            return Err(unsupported("invalid HEIF item extents"));
        }
        let bytes = ctx.item_data(item.id).map_err(bad)?;
        if !item.is_hevc() && !item.is_grid() {
            if !matches!(&item.item_type, b"Exif" | b"mime") {
                return Err(unsupported("unsupported HEIF image item"));
            }
            job.metadata(bytes.len())?;
        }
    }
    associations(job, &ctx, &ids)?;
    let mut auxiliary = None;
    let mut links = BTreeSet::new();
    for r in &meta.refs {
        if !ids.contains(&r.from)
            || !links.insert((r.from, r.kind == RefKind::Dimg))
            || r.to.iter().any(|id| !ids.contains(id) || *id == r.from)
        {
            return Err(unsupported("invalid HEIF item references"));
        }
        match r.kind {
            RefKind::Dimg | RefKind::Thmb | RefKind::Cdsc => (),
            RefKind::Auxl if auxiliary.is_none() && r.to == [meta.primary] => {
                auxiliary = Some(r.from);
            }
            _ => return Err(unsupported("unsupported HEIF auxiliary image or gain map")),
        }
    }
    if ctx.alpha_item(meta.primary).map_err(bad)? != auxiliary {
        return Err(unsupported("unsupported HEIF auxiliary image or gain map"));
    }
    if ctx.images() != [meta.primary] {
        return Err(unsupported("multiple HEIF images are not supported"));
    }
    Ok(ctx)
}
