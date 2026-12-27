//! Separable area reduction and bilinear enlargement. Weight colours by
//! coverage so a transparent neighbour cannot tint a visible edge.

use crate::{
    Result, internal,
    job::{Job, buffer, length, overflow},
    transform::Size,
};

#[derive(Default)]
struct Sum {
    red: u64,
    green: u64,
    blue: u64,
    alpha: u64,
    weight: u64,
}

impl Sum {
    fn add(&mut self, pixel: &[u8], weight: u64) -> Result<()> {
        let &[r, g, b, a] = pixel else {
            return Err(internal("missing sample"));
        };
        // The weights sum to at most 2 * u32::MAX, even for a one-pixel thumbnail.
        let coverage = u64::from(a) * weight;
        self.red += u64::from(r) * coverage;
        self.green += u64::from(g) * coverage;
        self.blue += u64::from(b) * coverage;
        self.alpha += coverage;
        self.weight += weight;
        Ok(())
    }

    fn rgba(&self) -> Result<[u8; 4]> {
        let round = |value: u64, total: u64| {
            u8::try_from((value + total / 2) / total).map_err(|_error| overflow())
        };
        if self.alpha == 0 {
            return Ok([0; 4]);
        }
        Ok([
            round(self.red, self.alpha)?,
            round(self.green, self.alpha)?,
            round(self.blue, self.alpha)?,
            round(self.alpha, self.weight)?,
        ])
    }
}

fn sample(data: &[u8], step: usize, position: u32, from: u32, to: u32) -> Result<[u8; 4]> {
    let mut sum = Sum::default();
    let mut add = |index: u64, weight: u64| {
        let offset = length(index)?.checked_mul(step).ok_or_else(overflow)?;
        let pixel = data
            .get(offset..)
            .and_then(|rest| rest.first_chunk::<4>())
            .ok_or_else(|| internal("incomplete resize row"))?;
        sum.add(pixel, weight)
    };
    let (i, n, m) = (u64::from(position), u64::from(from), u64::from(to));
    if n > m {
        let start = i * n;
        let end = start + n;
        for k in start / m..end.div_ceil(m) {
            add(k, end.min((k + 1) * m) - start.max(k * m))?;
        }
    } else {
        let center = ((2 * i + 1) * n).saturating_sub(m);
        let left = center / (2 * m);
        let weight = center % (2 * m);
        add(left, 2 * m - weight)?;
        add((left + 1).min(n - 1), weight)?;
    }
    sum.rgba()
}

fn pass(job: &Job<'_>, data: &[u8], size: Size, dest: Size) -> Result<Vec<u8>> {
    let mut out = buffer(dest.bytes()?)?;
    let stride = size.stride()?;
    let horizontal = dest.width != size.width;
    for (y, row) in (0..dest.height).zip(out.chunks_exact_mut(dest.stride()?)) {
        job.check()?;
        let start = if horizontal { size.offset(0, y)? } else { 0 };
        let input = data.get(start..).ok_or_else(overflow)?;
        for (x, pixel) in (0..dest.width).zip(row.as_chunks_mut::<4>().0) {
            let value = if horizontal {
                sample(input, 4, x, size.width, dest.width)?
            } else {
                let column = input.get(size.offset(x, 0)?..).ok_or_else(overflow)?;
                sample(column, stride, y, size.height, dest.height)?
            };
            pixel.copy_from_slice(&value);
        }
    }
    Ok(out)
}

pub fn resize(job: &Job<'_>, data: &[u8], size: Size, dest: Size) -> Result<Vec<u8>> {
    if size.width == dest.width || size.height == dest.height {
        return pass(job, data, size, dest);
    }
    // Take the smaller intermediate. In particular, never expand one dimension
    // of a panorama before reducing the other.
    let wide = Size::new(dest.width, size.height)?;
    let tall = Size::new(size.width, dest.height)?;
    let mid = if wide.pixels() < tall.pixels() {
        wide
    } else {
        tall
    };
    let intermediate = pass(job, data, size, mid)?;
    pass(job, &intermediate, mid, dest)
}
