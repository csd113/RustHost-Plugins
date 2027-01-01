use crate::{Invalid, Result};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, SecondsFormat};
use serde::Deserialize;
use serde_json::{Value, json};

enum Date {
    Day(NaiveDate),
    Instant(DateTime<FixedOffset>),
}

fn parse(value: &str) -> Result<Date> {
    let error = Invalid("expected YYYY-MM-DD or RFC3339 timestamp");
    if value.len() == 10 {
        let day = NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_error| error)?;
        if day.to_string() != value {
            return Err(error);
        }
        return Ok(Date::Day(day));
    }
    if !matches!(value.as_bytes().get(10), Some(b'T' | b't'))
        || value.ends_with("-00:00")
        || value
            .split_once('.')
            .is_some_and(|(_, s)| s.bytes().take_while(u8::is_ascii_digit).count() > 9)
    {
        return Err(error);
    }
    let time = DateTime::parse_from_rfc3339(value).map_err(|_error| error)?;
    if time.timestamp_subsec_nanos() >= 1_000_000_000 {
        return Err(error);
    }
    Ok(Date::Instant(time))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Format {
    value: String,
    offset_minutes: Option<i32>,
}

pub fn format(
    Format {
        value,
        offset_minutes,
    }: Format,
) -> Result<Value> {
    match parse(&value)? {
        Date::Day(day) if offset_minutes.is_none() => {
            Ok(json!({"date":day.to_string(),"weekday":day.weekday().to_string()}))
        }
        Date::Day(_) => Err(Invalid("calendar dates have no offset")),
        Date::Instant(time) => {
            let offset = offset_minutes
                .unwrap_or_default()
                .checked_mul(60)
                .and_then(FixedOffset::east_opt)
                .ok_or(Invalid("invalid offset"))?;
            let local = time.with_timezone(&offset);
            if !(0..=9999).contains(&local.year()) {
                return Err(Invalid("year outside RFC3339"));
            }
            Ok(
                json!({"timestamp":local.to_rfc3339_opts(SecondsFormat::AutoSi,true),"unix_seconds":local.timestamp()}),
            )
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Difference {
    start: String,
    end: String,
}

pub fn difference(Difference { start, end }: Difference) -> Result<Value> {
    match (parse(&start)?, parse(&end)?) {
        (Date::Day(a), Date::Day(b)) => Ok(json!({"days":(b-a).num_days()})),
        (Date::Instant(a), Date::Instant(b)) => {
            let elapsed = b - a;
            Ok(json!({"seconds":elapsed.num_seconds(),"nanoseconds":elapsed.subsec_nanos()}))
        }
        _ => Err(Invalid("both values must be dates or both timestamps")),
    }
}
