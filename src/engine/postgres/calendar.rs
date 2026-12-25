//! `PostgreSQL` dates and times as ISO 8601, from its binary and its text output.
//!
//! Its years go far past those `chrono` has. The calendar repeats every 400 years, so days are
//! counted here and `chrono` only sees the years 2000 to 2399.

use chrono::{Datelike, Days, NaiveDate, NaiveTime, Timelike};
use tokio_postgres::types::Type;

const DAYS_PER_CYCLE: i64 = 146_097;
const MICROS_PER_DAY: i64 = 86_400_000_000;
const MICROS_PER_SECOND: i64 = 1_000_000;

/// A date is sent as days since 2000-01-01, the rest as microseconds.
pub(super) fn from_binary(ty: &Type, raw: &[u8]) -> Option<String> {
    let (count, infinite) = if *ty == Type::DATE {
        let days = i32::from_be_bytes(raw.try_into().ok()?);
        (i64::from(days), [i32::MIN, i32::MAX].contains(&days))
    } else {
        let micros = i64::from_be_bytes(raw.try_into().ok()?);
        (micros, [i64::MIN, i64::MAX].contains(&micros))
    };
    if infinite {
        return Some(if count < 0 { "-infinity" } else { "infinity" }.to_string());
    }
    to_iso(ty, count)
}

/// `None` for text such as `infinity`, which stays as it is.
pub(super) fn from_text(ty: &Type, text: &str) -> Option<String> {
    let count = match *ty {
        Type::DATE => days(text)?,
        Type::TIME => micros_of_day(text)?,
        Type::TIMESTAMP => micros(text)?,
        _ => micros_utc(text)?,
    };
    to_iso(ty, count)
}

fn to_iso(ty: &Type, count: i64) -> Option<String> {
    let moment =
        || Some(format!("{}T{}", date(count.div_euclid(MICROS_PER_DAY))?, time_of_day(count)?));
    match *ty {
        Type::DATE => date(count),
        Type::TIME if count == MICROS_PER_DAY => Some("24:00:00".to_string()),
        Type::TIME => time_of_day(count),
        Type::TIMESTAMP => moment(),
        _ => Some(moment()? + "+00:00"),
    }
}

/// The year before year 1 is year 0. Years without four digits need a sign.
fn date(days: i64) -> Option<String> {
    let in_cycle = Days::new(days.rem_euclid(DAYS_PER_CYCLE).try_into().ok()?);
    let date = NaiveDate::from_ymd_opt(2000, 1, 1)?.checked_add_days(in_cycle)?;
    let year = i64::from(date.year()) + 400 * days.div_euclid(DAYS_PER_CYCLE);
    let month_and_day = date.format("%m-%d");
    Some(if (0..=9999).contains(&year) {
        format!("{year:04}-{month_and_day}")
    } else {
        format!("{year:+05}-{month_and_day}")
    })
}

fn time_of_day(micros: i64) -> Option<String> {
    let micros = micros.rem_euclid(MICROS_PER_DAY);
    let seconds = (micros / MICROS_PER_SECOND).try_into().ok()?;
    let nanos = (micros % MICROS_PER_SECOND * 1000).try_into().ok()?;
    let time = NaiveTime::from_num_seconds_from_midnight_opt(seconds, nanos)?;
    Some(time.format("%H:%M:%S%.f").to_string())
}

fn days(text: &str) -> Option<i64> {
    let (text, before_christ) = text.strip_suffix(" BC").map_or((text, false), |text| (text, true));
    let mut parts = text.splitn(3, '-');
    let year: i64 = parts.next()?.parse().ok()?;
    let since_2000 = if before_christ { 1 - year } else { year } - 2000;
    let year = i32::try_from(2000 + since_2000.rem_euclid(400)).ok()?;
    let date =
        NaiveDate::from_ymd_opt(year, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?)?;
    let in_cycle = date.signed_duration_since(NaiveDate::from_ymd_opt(2000, 1, 1)?).num_days();
    Some(since_2000.div_euclid(400) * DAYS_PER_CYCLE + in_cycle)
}

fn micros_of_day(text: &str) -> Option<i64> {
    let time = NaiveTime::parse_from_str(text, "%H:%M:%S%.f").ok()?;
    let seconds = i64::from(time.num_seconds_from_midnight());
    Some(seconds * MICROS_PER_SECOND + i64::from(time.nanosecond() / 1000))
}

fn micros(text: &str) -> Option<i64> {
    let (day, rest) = text.split_once(' ')?;
    let (time, day) = match rest.strip_suffix(" BC") {
        Some(time) => (time, days(&format!("{day} BC"))?),
        None => (rest, days(day)?),
    };
    day.checked_mul(MICROS_PER_DAY)?.checked_add(micros_of_day(time)?)
}

/// The offset is `+HH`, `+HH:MM` or `+HH:MM:SS`.
fn micros_utc(text: &str) -> Option<i64> {
    let (moment, era) = text.strip_suffix(" BC").map_or((text, ""), |text| (text, " BC"));
    let (local, offset) = moment.split_at_checked(moment.rfind(['+', '-'])?)?;
    let mut seconds = 0;
    for (part, unit) in offset.get(1..)?.split(':').zip([3600, 60, 1]) {
        seconds += part.parse::<i64>().ok()? * unit;
    }
    let ahead = if offset.starts_with('-') { -seconds } else { seconds };
    micros(&format!("{local}{era}"))?.checked_sub(ahead * MICROS_PER_SECOND)
}
