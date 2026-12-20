use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use super::{
    JsError, JsResult, JsText, ObjectHandle, ObjectStorage, PropertyAttributes, SYM_TO_PRIMITIVE,
    Value, argument, get, get_iterator, object_prototype, set_property, to_number, to_string,
};

pub struct DateData {
    pub time: Cell<f64>,
    pub properties: RefCell<ObjectStorage>,
}

pub fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

pub const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
pub const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

pub const UTC_ZONE_NAME: &str = "(Coordinated Universal Time)";
pub const MS_PER_DAY: f64 = 86_400_000.0;

pub fn time_clip(t: f64) -> f64 {
    if !t.is_finite() || t.abs() > 8.64e15 {
        f64::NAN
    } else {
        let r = t.trunc();
        if r == 0.0 { 0.0 } else { r }
    }
}

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn make_date_from_parts(parts: [f64; 7]) -> f64 {
    if !parts.iter().all(|v| v.is_finite()) {
        return f64::NAN;
    }
    let [year, month, date, hour, minute, second, millisecond] = parts.map(f64::trunc);
    let year = year + (month / 12.0).floor();
    // Keep the civil calendar calculation within its integer arithmetic range.
    if year.abs() >= (i64::MAX / 366) as f64 {
        return f64::NAN;
    }
    let month = month.rem_euclid(12.0) as i64 + 1;
    let day = days_from_civil(year as i64, month, 1) as f64 + date - 1.0;
    let time = hour * 3_600_000.0 + minute * 60_000.0 + second * 1000.0 + millisecond;
    time_clip(day * MS_PER_DAY + time)
}

pub fn make_date_utc(args: &[Value]) -> JsResult<f64> {
    let mut parts = [to_number(&argument(args, 0))?, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (part, arg) in parts[1..].iter_mut().zip(args.iter().skip(1)) {
        *part = to_number(arg)?;
    }
    let year = parts[0].trunc();
    if (0.0..=99.0).contains(&year) {
        parts[0] = 1900.0 + year;
    }
    Ok(make_date_from_parts(parts))
}

pub fn decompose_utc(t: f64) -> Option<(i64, u32, u32, u32, u32, u32, u32, u32)> {
    if !t.is_finite() {
        return None;
    }
    let days = (t / MS_PER_DAY).floor() as i64;
    let rem = (t - (days as f64) * MS_PER_DAY) as i64;
    let (y, m, d) = civil_from_days(days);
    let dow = (days + 4).rem_euclid(7) as u32;
    let ms = (rem % 1000) as u32;
    let sec = ((rem / 1000) % 60) as u32;
    let min = ((rem / 60_000) % 60) as u32;
    let hr = (rem / 3_600_000) as u32;
    Some((y, m, d, dow, hr, min, sec, ms))
}

pub fn format_iso(t: f64) -> JsResult<String> {
    let Some((y, m, d, _, hr, min, sec, ms)) = decompose_utc(t) else {
        return Err(JsError::Thrown(Value::error("RangeError", "Invalid time value")));
    };
    let y_str = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    Ok(format!("{y_str}-{m:02}-{d:02}T{hr:02}:{min:02}:{sec:02}.{ms:03}Z"))
}

pub fn parse_date_string(s: &str) -> f64 {
    let s = s.trim();
    parse_iso_date(s).or_else(|| parse_formatted_date(s)).unwrap_or(f64::NAN)
}

pub fn display_year(year: i64) -> String {
    if year < 0 { format!("-{:04}", -year) } else { format!("{year:04}") }
}

pub fn format_local_date_time(t: f64) -> String {
    let Some((y, m, d, dow, hr, min, sec, _)) = decompose_utc(t) else {
        return "Invalid Date".into();
    };
    format!(
        "{} {} {d:02} {} {hr:02}:{min:02}:{sec:02} GMT+0000 {UTC_ZONE_NAME}",
        DAYS[dow as usize], MONTHS[(m - 1) as usize], display_year(y)
    )
}

pub fn parse_formatted_date(s: &str) -> Option<f64> {
    let (s, local) = s.strip_suffix(UTC_ZONE_NAME).map_or((s, false), |s| (s, true));
    let mut fields = s.split_ascii_whitespace();
    let weekday = fields.next()?;
    let first = fields.next()?;
    let second = fields.next()?;
    let year = fields.next()?.parse::<i64>().ok()?;
    if year.abs_diff(0) > 999_999 || !DAYS.contains(&weekday.trim_end_matches(',')) {
        return None;
    }
    let (month, day, zone) = if local && !weekday.ends_with(',') {
        (first, second, "GMT+0000")
    } else if !local && weekday.ends_with(',') {
        (second, first, "GMT")
    } else {
        return None;
    };
    let month = MONTHS.iter().position(|&name| name == month)? as i64 + 1;
    let day = day.parse::<i64>().ok()?;
    if !(1..=31).contains(&day) {
        return None;
    }
    let clock = fields.next()?;
    if fields.next()? != zone || fields.next().is_some() {
        return None;
    }
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{year:+07}")
    };
    parse_iso_date(&format!("{year}-{month:02}-{day:02}T{clock}Z"))
}

pub fn parse_iso_date(s: &str) -> Option<f64> {
    fn digits(s: &str, width: usize) -> Option<i64> {
        if s.len() != width || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }

    let (date, time) = s.split_once('T').map_or((s, None), |(date, time)| (date, Some(time)));
    let (date, sign, year_width) = match date.as_bytes().first() {
        Some(b'+') => (&date[1..], 1, 6),
        Some(b'-') => (&date[1..], -1, 6),
        _ => (date, 1, 4),
    };
    let mut fields = date.split('-');
    let year = digits(fields.next()?, year_width)? * sign;
    let month = digits(fields.next().unwrap_or("01"), 2)?;
    let day = digits(fields.next().unwrap_or("01"), 2)?;
    if (year == 0 && sign == -1) || !(1..=12).contains(&month)
        || !(1..=31).contains(&day) || fields.next().is_some()
    {
        return None;
    }
    let date_ms = days_from_civil(year, month, day) as f64 * MS_PER_DAY;
    let Some(time) = time else {
        return Some(time_clip(date_ms));
    };

    let (clock, offset_minutes) = if let Some(clock) = time.strip_suffix('Z') {
        (clock, 0)
    } else if let Some(index) = time.find(['+', '-']) {
        let (offset_hour, offset_minute) = time[index + 1..].split_once(':')?;
        let offset_hour = digits(offset_hour, 2)?;
        let offset_minute = digits(offset_minute, 2)?;
        if offset_hour > 23 || offset_minute > 59 {
            return None;
        }
        let sign = if time.as_bytes()[index] == b'-' { -1 } else { 1 };
        (&time[..index], sign * (offset_hour * 60 + offset_minute))
    } else {
        (time, 0)
    };

    let mut fields = clock.splitn(3, ':');
    let hour = digits(fields.next()?, 2)?;
    let minute = digits(fields.next()?, 2)?;
    let (second, millisecond) = match fields.next() {
        Some(field) => match field.split_once('.') {
            Some((second, fraction)) => (digits(second, 2)?, digits(fraction, 3)?),
            None => (digits(field, 2)?, 0),
        },
        None => (0, 0),
    };
    if hour > 24 || minute > 59 || second > 59
        || (hour == 24 && (minute != 0 || second != 0 || millisecond != 0))
    {
        return None;
    }
    let time_ms = ((hour * 60 + minute - offset_minutes) * 60 + second) * 1000 + millisecond;
    Some(time_clip(date_ms + time_ms as f64))
}

thread_local! {
    static DATE_INTRINSICS: (ObjectHandle, Value) = make_date_intrinsics();
    static AGGREGATE_ERROR_CTOR: Value = make_aggregate_error_constructor();
    static SUPPRESSED_ERROR_CTOR: Value = make_suppressed_error_constructor();
}

pub fn date_function() -> Value { DATE_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn date_prototype() -> Value { DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn aggregate_error_constructor() -> Value { AGGREGATE_ERROR_CTOR.with(Clone::clone) }
pub fn suppressed_error_constructor() -> Value { SUPPRESSED_ERROR_CTOR.with(Clone::clone) }

pub fn this_date_time(receiver: &Value) -> JsResult<f64> {
    let Value::Date(d) = receiver else {
        return Err(JsError::Thrown(Value::error("TypeError", "this is not a Date object")));
    };
    Ok(d.time.get())
}


mod intrinsics;
pub use intrinsics::*;
