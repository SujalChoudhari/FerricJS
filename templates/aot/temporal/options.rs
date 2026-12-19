use super::*;

pub(super) fn str_arg(v: &Value) -> JsResult<String> {
    let u16s = to_string(v.clone())?.primitive_text()?;
    Ok(String::from_utf16_lossy(&u16s))
}

pub(super) fn string_only_arg(v: &Value) -> JsResult<String> {
    let Value::Text(u16s) = v else {
        return Err(JsError::Thrown(Value::error("TypeError", "Expected a string or Temporal object")));
    };
    Ok(String::from_utf16_lossy(u16s))
}

pub(super) fn opt_obj(v: &Value) -> JsResult<Option<Value>> {
    if matches!(v, Value::Undefined) {
        Ok(None)
    } else if v.is_object() {
        Ok(Some(v.clone()))
    } else {
        Err(JsError::Thrown(Value::error("TypeError", "Options must be an object")))
    }
}

pub(super) fn opt_str_prop(obj: &Value, key: &str) -> JsResult<Option<String>> {
    let v = get(obj, &Value::text_vec(key.encode_utf16().collect()))?;
    if matches!(v, Value::Undefined) { Ok(None) } else { Ok(Some(str_arg(&v)?)) }
}

pub(super) fn parse_disambiguation(opts: &Option<Value>) -> JsResult<Disambiguation> {
    let Some(o) = opts else { return Ok(Disambiguation::Compatible); };
    let Some(s) = opt_str_prop(o, "disambiguation")? else { return Ok(Disambiguation::Compatible); };
    s.parse::<Disambiguation>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid disambiguation option")))
}

pub(super) fn parse_offset_disambiguation(opts: &Option<Value>, default: OffsetDisambiguation) -> JsResult<OffsetDisambiguation> {
    let Some(o) = opts else { return Ok(default); };
    let Some(s) = opt_str_prop(o, "offset")? else { return Ok(default); };
    s.parse::<OffsetDisambiguation>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid offset option")))
}

pub(super) fn parse_overflow(opts: &Option<Value>) -> JsResult<Option<Overflow>> {
    let Some(o) = opts else { return Ok(None); };
    let Some(s) = opt_str_prop(o, "overflow")? else { return Ok(None); };
    s.parse::<Overflow>().map(Some).map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid overflow option")))
}

pub(super) fn parse_rounding_increment(options: &Value) -> JsResult<Option<RoundingIncrement>> {
    let Some(value) = f64_opt_prop(options, "roundingIncrement")? else {
        return Ok(None);
    };
    let increment = value.trunc();
    if !(1.0..=1e9).contains(&increment) {
        return Err(JsError::Thrown(Value::error("RangeError", "Invalid roundingIncrement")));
    }
    RoundingIncrement::try_new(increment as u32).map(Some).map_err(map_temporal_err)
}

pub(super) fn parse_diff_settings(opts: &Option<Value>) -> JsResult<DifferenceSettings> {
    let Some(o) = opts else { return Ok(DifferenceSettings::default()); };
    let mut ds = DifferenceSettings::default();
    if let Some(s) = opt_str_prop(o, "largestUnit")? {
        ds.largest_unit = Some(s.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid largestUnit")))?);
    }
    ds.increment = parse_rounding_increment(o)?;
    if let Some(s) = opt_str_prop(o, "roundingMode")? {
        ds.rounding_mode = Some(s.parse::<RoundingMode>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid roundingMode")))?);
    }
    if let Some(s) = opt_str_prop(o, "smallestUnit")? {
        ds.smallest_unit = Some(s.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid smallestUnit")))?);
    }
    Ok(ds)
}

pub(super) fn parse_round_options(arg: &Value, duration: bool) -> JsResult<(RoundingOptions, Option<RelativeTo>)> {
    if matches!(arg, Value::Text(_)) {
        let s = string_only_arg(arg)?;
        let mut ro = RoundingOptions::default();
        ro.smallest_unit = Some(s.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid smallestUnit")))?);
        return Ok((ro, None));
    }
    let Some(o) = opt_obj(arg)? else {
        return Err(JsError::Thrown(Value::error("TypeError", "round requires options")));
    };
    let mut ro = RoundingOptions::default();
    // Duration.round distinguishes an omitted largestUnit from an explicit "auto".
    ro.largest_unit = None;
    if duration && let Some(s) = opt_str_prop(&o, "largestUnit")? {
        ro.largest_unit = Some(s.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid largestUnit")))?);
    }
    let relative_to = if duration { parse_relative_to(&Some(o.clone()))? } else { None };
    ro.increment = parse_rounding_increment(&o)?;
    if let Some(s) = opt_str_prop(&o, "roundingMode")? {
        ro.rounding_mode = Some(s.parse::<RoundingMode>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid roundingMode")))?);
    }
    if let Some(s) = opt_str_prop(&o, "smallestUnit")? {
        ro.smallest_unit = Some(s.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid smallestUnit")))?);
    }
    Ok((ro, relative_to))
}

pub(super) fn parse_relative_to(opts: &Option<Value>) -> JsResult<Option<RelativeTo>> {
    let Some(o) = opts else { return Ok(None); };
    let v = get(o, &Value::text_vec("relativeTo".encode_utf16().collect()))?;
    if matches!(v, Value::Undefined) { return Ok(None); }
    if let Value::Temporal(t) = &v {
        match &t.kind {
            TemporalKind::PlainDate(pd) => return Ok(Some(RelativeTo::PlainDate(pd.clone()))),
            TemporalKind::ZonedDateTime(zdt) => return Ok(Some(RelativeTo::ZonedDateTime(zdt.clone()))),
            TemporalKind::PlainDateTime(pdt) => return Ok(Some(RelativeTo::PlainDate(pdt.to_plain_date()))),
            _ => return Err(JsError::Thrown(Value::error("TypeError", "Invalid relativeTo Temporal type"))),
        }
    }
    if v.is_object() {
        let calendar = calendar_from_bag(&v)?;
        let (mut partial, date, _) = date_time_fields(&v, &calendar, DateTimeFieldKind::RelativeTo)?;
        let calendar_fields = date.resolve(true, true, false)?;
        if partial.timezone.is_some() {
            partial.fields.calendar_fields = calendar_fields;
            return ZonedDateTime::from_partial_with_provider(
                partial, Some(Overflow::Constrain), Some(Disambiguation::Compatible),
                Some(OffsetDisambiguation::Reject), &tz_provider(),
            ).map(RelativeTo::ZonedDateTime).map(Some).map_err(map_temporal_err);
        }
        return PlainDate::from_partial(PartialDate { calendar_fields, calendar }, None)
            .map(RelativeTo::PlainDate).map(Some).map_err(map_temporal_err);
    }
    let s = string_only_arg(&v)?;
    Ok(Some(RelativeTo::try_from_str_with_provider(&s, &tz_provider()).map_err(map_temporal_err)?))
}

pub(super) fn wrap_duration(d: Duration) -> Value {
    wrap_temporal(TemporalKind::Duration(d), DURATION_INTRINSICS.with(|(p, _)| Value::Object(p.clone())))
}

pub(super) fn parse_calendar_display(opts: &Option<Value>) -> JsResult<DisplayCalendar> {
    let Some(o) = opts else { return Ok(DisplayCalendar::Auto); };
    match opt_str_prop(o, "calendarName")? {
        Some(s) => s.parse::<DisplayCalendar>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid calendarName"))),
        None => Ok(DisplayCalendar::Auto),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StringOptionsKind {
    Time,
    DateTime,
    ZonedDateTime,
}

pub(super) fn parse_to_string_options(opts: &Option<Value>, kind: StringOptionsKind) -> JsResult<(ToStringRoundingOptions, DisplayCalendar, DisplayOffset, DisplayTimeZone)> {
    let Some(o) = opts else {
        return Ok((ToStringRoundingOptions::default(), DisplayCalendar::Auto, DisplayOffset::Auto, DisplayTimeZone::Auto));
    };
    let cal = if kind == StringOptionsKind::Time { DisplayCalendar::Auto } else { parse_calendar_display(opts)? };
    let mut ts = ToStringRoundingOptions::default();
    let fsd = get(o, &Value::text_vec("fractionalSecondDigits".encode_utf16().collect()))?;
    if !matches!(fsd, Value::Undefined) {
        if let Value::Number(n) = fsd {
            if n.is_nan() || n < 0.0 || n >= 10.0 {
                return Err(JsError::Thrown(Value::error("RangeError", "Invalid fractionalSecondDigits")));
            }
            ts.precision = Precision::Digit(n.floor() as u8);
        } else {
            let s = str_arg(&fsd)?;
            if s != "auto" {
                return Err(JsError::Thrown(Value::error("RangeError", "Invalid fractionalSecondDigits")));
            }
            ts.precision = Precision::Auto;
        }
    }
    let offset = if kind == StringOptionsKind::ZonedDateTime {
        match opt_str_prop(o, "offset")? {
            Some(s) => s.parse::<DisplayOffset>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid offset option")))?,
            None => DisplayOffset::Auto,
        }
    } else {
        DisplayOffset::Auto
    };
    if let Some(s) = opt_str_prop(o, "roundingMode")? {
        ts.rounding_mode = Some(s.parse::<RoundingMode>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid roundingMode")))?);
    }
    if let Some(s) = opt_str_prop(o, "smallestUnit")? {
        ts.smallest_unit = Some(s.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid smallestUnit")))?);
    }
    let tz = if kind == StringOptionsKind::ZonedDateTime {
        match opt_str_prop(o, "timeZoneName")? {
            Some(s) => s.parse::<DisplayTimeZone>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid timeZoneName")))?,
            None => DisplayTimeZone::Auto,
        }
    } else {
        DisplayTimeZone::Auto
    };
    Ok((ts, cal, offset, tz))
}

pub(super) fn epoch_nanoseconds_arg(v: Value) -> JsResult<i128> {
    let value = crate::runtime::to_bigint(v)?;
    i128::try_from(&value).map_err(|_| temporal_field_error("epochNanoseconds"))
}

pub(super) fn i64_from_val(v: &Value) -> JsResult<i64> {
    let n = to_number(v)?;
    if !n.is_finite() { return Err(JsError::Thrown(Value::error("RangeError", "Number must be finite"))); }
    Ok(n.trunc() as i64)
}

pub(super) fn f64_opt_prop(obj: &Value, key: &str) -> JsResult<Option<f64>> {
    let v = get(obj, &Value::text_vec(key.encode_utf16().collect()))?;
    if matches!(v, Value::Undefined) { Ok(None) } else { Ok(Some(to_number(&v)?)) }
}

pub(super) fn i64_opt_prop(obj: &Value, key: &str) -> JsResult<Option<i64>> {
    match f64_opt_prop(obj, key)? {
        None => Ok(None),
        Some(n) if !n.is_finite() => Err(JsError::Thrown(Value::error("RangeError", "Temporal field must be finite"))),
        Some(n) => Ok(Some(n.trunc() as i64)),
    }
}

pub(super) fn parse_tz(v: &Value) -> JsResult<TimeZone> {
    if let Value::Temporal(t) = v && let TemporalKind::ZonedDateTime(z) = &t.kind {
        return Ok(*z.time_zone());
    }
    let Value::Text(u16s) = v else {
        return Err(JsError::Thrown(Value::error("TypeError", "TimeZone must be a string or ZonedDateTime")));
    };
    let s = String::from_utf16_lossy(u16s);
    TimeZone::try_from_str_with_provider(&s, &tz_provider()).map_err(map_temporal_err)
}

pub(super) fn now_ns() -> i128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128)
}

