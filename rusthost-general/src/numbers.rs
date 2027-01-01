use crate::{Invalid, Result, limit};
use serde::Deserialize;
use serde_json::{Value, json};

const fn finite(value: f64) -> Result<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Invalid("non-finite result"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calculation {
    op: Operator,
    left: f64,
    right: f64,
}

pub fn calculate(Calculation { op, left, right }: Calculation) -> Result<Value> {
    let value = match op {
        Operator::Add => left + right,
        Operator::Subtract => left - right,
        Operator::Multiply => left * right,
        Operator::Divide | Operator::Remainder if right == 0.0 => {
            return Err(Invalid("zero divisor"));
        }
        Operator::Divide => left / right,
        Operator::Remainder => left % right,
    };
    Ok(json!({"value":finite(value)?}))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Temperature,
    Length,
    Mass,
    Volume,
    Area,
    Pressure,
    Speed,
    Duration,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Unit {
    C,
    F,
    K,
    Mm,
    Cm,
    M,
    Km,
    In,
    Ft,
    Yd,
    Mi,
    Mg,
    G,
    Kg,
    Oz,
    Lb,
    Ml,
    L,
    M3,
    GalUs,
    Cm2,
    M2,
    Km2,
    Ft2,
    Ha,
    Acre,
    Pa,
    Kpa,
    Bar,
    Atm,
    Psi,
    Mps,
    Kph,
    Mph,
    Ms,
    S,
    Min,
    H,
}

impl Unit {
    // SI base (litres for volume) = value * scale + offset.
    const fn factors(&self) -> (Dimension, f64, f64) {
        use Dimension::{Area, Duration, Length, Mass, Pressure, Speed, Temperature, Volume};
        match self {
            Self::C => (Temperature, 1., 273.15),
            Self::F => (Temperature, 5. / 9., 459.67 * 5. / 9.),
            Self::K => (Temperature, 1., 0.),
            Self::Mm => (Length, 0.001, 0.),
            Self::Cm => (Length, 0.01, 0.),
            Self::M => (Length, 1., 0.),
            Self::Km => (Length, 1000., 0.),
            Self::In => (Length, 0.0254, 0.),
            Self::Ft => (Length, 0.3048, 0.),
            Self::Yd => (Length, 0.9144, 0.),
            Self::Mi => (Length, 1609.344, 0.),
            Self::Mg => (Mass, 1e-6, 0.),
            Self::G => (Mass, 0.001, 0.),
            Self::Kg => (Mass, 1., 0.),
            Self::Oz => (Mass, 0.028_349_523_125, 0.),
            Self::Lb => (Mass, 0.453_592_37, 0.),
            Self::Ml => (Volume, 0.001, 0.),
            Self::L => (Volume, 1., 0.),
            Self::M3 => (Volume, 1000., 0.),
            Self::GalUs => (Volume, 3.785_411_784, 0.),
            Self::Cm2 => (Area, 0.0001, 0.),
            Self::M2 => (Area, 1., 0.),
            Self::Km2 => (Area, 1e6, 0.),
            Self::Ft2 => (Area, 0.092_903_04, 0.),
            Self::Ha => (Area, 1e4, 0.),
            Self::Acre => (Area, 4_046.856_422_4, 0.),
            Self::Pa => (Pressure, 1., 0.),
            Self::Kpa => (Pressure, 1000., 0.),
            Self::Bar => (Pressure, 1e5, 0.),
            Self::Atm => (Pressure, 101_325., 0.),
            Self::Psi => (Pressure, 6_894.757_293_168, 0.),
            Self::Mps => (Speed, 1., 0.),
            Self::Kph => (Speed, 1. / 3.6, 0.),
            Self::Mph => (Speed, 0.447_04, 0.),
            Self::Ms => (Duration, 0.001, 0.),
            Self::S => (Duration, 1., 0.),
            Self::Min => (Duration, 60., 0.),
            Self::H => (Duration, 3600., 0.),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conversion {
    value: f64,
    from: Unit,
    to: Unit,
}

pub fn convert(Conversion { value, from, to }: Conversion) -> Result<Value> {
    let (source, scale, offset) = from.factors();
    let (target, divisor, origin) = to.factors();
    if source != target {
        return Err(Invalid("incompatible units"));
    }
    let base = value.mul_add(scale, offset);
    if source == Dimension::Temperature && base < -1e-12 {
        return Err(Invalid("below absolute zero"));
    }
    let converted = if source == Dimension::Temperature {
        (base.max(0.) - origin) / divisor
    } else {
        value * (scale / divisor)
    };
    Ok(json!({"value":finite(converted)?}))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Method {
    #[default]
    Population,
    Sample,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    values: Vec<f64>,
    #[serde(default)]
    method: Method,
    #[serde(default)]
    percentiles: Vec<u8>,
}

// Linear interpolation at rank (n - 1) * p / 100. The size cap bounds the product.
fn percentile(values: &[f64], p: u8) -> Result<f64> {
    if p > 100 {
        return Err(Invalid("percentile outside 0 through 100"));
    }
    let rank = values.len().checked_sub(1).ok_or(Invalid("empty series"))? * usize::from(p);
    let lo = *values.get(rank / 100).ok_or(Invalid("empty series"))?;
    let hi = *values
        .get(rank.div_ceil(100))
        .ok_or(Invalid("invalid percentile rank"))?;
    let fraction = f64::from(u32::try_from(rank % 100).map_err(|_error| crate::Limit)?) / 100.;
    finite((hi - lo).mul_add(fraction, lo))
}

pub fn statistics(
    Series {
        mut values,
        method,
        percentiles,
    }: Series,
) -> Result<Value> {
    limit(values.len() <= 4096 && percentiles.len() <= 101)?;
    let mut count = 0_u32;
    let (mut mean, mut squares, mut sum, mut correction) = (0.0, 0.0, 0.0, 0.0);
    for &value in &values {
        count += 1;
        let delta = value - mean;
        mean += delta / f64::from(count);
        squares = delta.mul_add(value - mean, squares);
        // Compensate for small terms lost when adding differently sized values.
        let next = sum + value;
        correction += if sum.abs() >= value.abs() {
            (sum - next) + value
        } else {
            (value - next) + sum
        };
        sum = next;
    }
    let divisor = count.saturating_sub(u32::from(matches!(method, Method::Sample)));
    if divisor == 0 {
        return Err(Invalid("insufficient observations"));
    }
    let variance = finite(squares / f64::from(divisor))?;
    let total = finite(sum + correction)?;
    values.sort_unstable_by(f64::total_cmp);
    let ranks = percentiles
        .into_iter()
        .map(|p| percentile(&values, p))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "count": count,
        "sum": total,
        "mean": total / f64::from(count),
        "median": percentile(&values, 50)?,
        "min": values.first(),
        "max": values.last(),
        "percentiles": ranks,
        "variance": variance,
        "stddev": variance.sqrt()
    }))
}
