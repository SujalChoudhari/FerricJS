use std::{
    cell::RefCell,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use temporal_rs::{
    Calendar, Duration, Instant, PlainDate, PlainDateTime, PlainMonthDay, PlainTime,
    PlainYearMonth, TemporalError, TimeZone, UtcOffset, ZonedDateTime,
    fields::{CalendarFields, DateTimeFields, ZonedDateTimeFields},
    options::{
        DifferenceSettings, Disambiguation, DisplayCalendar, DisplayOffset, DisplayTimeZone,
        OffsetDisambiguation, Overflow, RelativeTo, RoundingIncrement, RoundingMode,
        RoundingOptions, ToStringRoundingOptions, Unit,
    },
    parsed_intermediates::{ParsedDate, ParsedDateTime, ParsedZonedDateTime},
    parsers::Precision,
    partial::{PartialDate, PartialDateTime, PartialDuration, PartialTime, PartialYearMonth, PartialZonedDateTime},
    provider::{
        CandidateEpochNanoseconds, TransitionDirection, UtcOffsetSeconds,
    },
};
use timezone_provider::{
    CompiledNormalizer, TimeZoneProviderError,
    epoch_nanoseconds::EpochNanoseconds,
    provider::{IsoDateTime, NormalizerAndResolver, ResolvedId, TimeZoneResolver},
};

use super::{
    JsError, JsResult, JsText, ObjectHandle, ObjectStorage, PropertyAttributes,
    SYM_TO_STRING_TAG, Value, argument, get, object_prototype, to_number, to_primitive, to_string,
};

fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

fn map_temporal_err(err: TemporalError) -> JsError {
    let kind = match err.kind() {
        temporal_rs::error::ErrorKind::Type => "TypeError",
        _ => "RangeError",
    };
    let msg = err.into_message().to_string();
    JsError::Thrown(Value::error(kind, msg))
}

#[derive(Clone, Copy, Default)]
pub struct UtcOnlyResolver;

impl TimeZoneResolver for UtcOnlyResolver {
    fn get_id(&self, normalized_identifier: &[u8]) -> Result<ResolvedId, TimeZoneProviderError> {
        let s = std::str::from_utf8(normalized_identifier).unwrap_or("");
        if matches!(s.to_ascii_lowercase().as_str(), "utc" | "etc/utc" | "etc/gmt" | "gmt" | "z") {
            return Ok(ResolvedId(0));
        }
        Err(TimeZoneProviderError::Range("Unknown time zone"))
    }

    fn candidate_nanoseconds_for_local_epoch_nanoseconds(
        &self,
        _identifier: ResolvedId,
        local_datetime: IsoDateTime,
    ) -> Result<CandidateEpochNanoseconds, TimeZoneProviderError> {
        Ok(CandidateEpochNanoseconds::One(
            temporal_rs::provider::EpochNanosecondsAndOffset {
                ns: local_datetime.as_nanoseconds(),
                offset: UtcOffsetSeconds(0),
            },
        ))
    }

    fn transition_nanoseconds_for_utc_epoch_nanoseconds(
        &self,
        _identifier: ResolvedId,
        _epoch_nanoseconds: i128,
    ) -> Result<UtcOffsetSeconds, TimeZoneProviderError> {
        Ok(UtcOffsetSeconds(0))
    }

    fn get_time_zone_transition(
        &self,
        _identifier: ResolvedId,
        _epoch_nanoseconds: i128,
        _direction: TransitionDirection,
    ) -> Result<Option<EpochNanoseconds>, TimeZoneProviderError> {
        Ok(None)
    }
}

fn tz_provider() -> NormalizerAndResolver<CompiledNormalizer, UtcOnlyResolver> {
    NormalizerAndResolver::new(UtcOnlyResolver)
}

#[derive(Clone)]
pub enum TemporalKind {
    Instant(Instant),
    PlainDate(PlainDate),
    PlainTime(PlainTime),
    PlainDateTime(PlainDateTime),
    ZonedDateTime(ZonedDateTime),
    PlainYearMonth(PlainYearMonth),
    PlainMonthDay(PlainMonthDay),
    Duration(Duration),
}

pub struct TemporalData {
    pub kind: TemporalKind,
    pub properties: RefCell<ObjectStorage>,
}

thread_local! {
    static TEMPORAL_OBJ: Value = make_temporal_object();
    static INSTANT_INTRINSICS: (ObjectHandle, Value) = make_instant_intrinsics();
    static PLAIN_DATE_INTRINSICS: (ObjectHandle, Value) = make_plain_date_intrinsics();
    static PLAIN_TIME_INTRINSICS: (ObjectHandle, Value) = make_plain_time_intrinsics();
    static PLAIN_DT_INTRINSICS: (ObjectHandle, Value) = make_plain_dt_intrinsics();
    static ZDT_INTRINSICS: (ObjectHandle, Value) = make_zdt_intrinsics();
    static PLAIN_YM_INTRINSICS: (ObjectHandle, Value) = make_plain_ym_intrinsics();
    static PLAIN_MD_INTRINSICS: (ObjectHandle, Value) = make_plain_md_intrinsics();
    static DURATION_INTRINSICS: (ObjectHandle, Value) = make_duration_intrinsics();
}

pub fn temporal_object() -> Value { TEMPORAL_OBJ.with(Clone::clone) }

pub fn instant_from_epoch_ms(ms: f64) -> JsResult<Value> {
    if !ms.is_finite() {
        return Err(JsError::Thrown(Value::error("RangeError", "Invalid Date")));
    }
    let ns = (ms.trunc() as i128) * 1_000_000;
    let inst = Instant::try_new(ns).map_err(map_temporal_err)?;
    Ok(wrap_temporal(TemporalKind::Instant(inst), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
}

fn wrap_temporal(kind: TemporalKind, proto: Value) -> Value {
    Value::Temporal(Rc::new(TemporalData {
        kind,
        properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
    }))
}

fn new_target_prototype(new_target: &Value, default: &'static std::thread::LocalKey<(ObjectHandle, Value)>) -> JsResult<Value> {
    let proto = get(new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
    Ok(if proto.is_object() {
        proto
    } else {
        default.with(|(proto, _)| Value::Object(proto.clone()))
    })
}

fn install_getter(proto: &mut ObjectStorage, name: &str, f: impl Fn(Value) -> JsResult<Value> + 'static) {
    let getter = Value::compiled_function(false, move |r, _, _| f(r))
        .with_builtin_signature(&format!("get {name}"), 0);
    proto.define_accessor(
        js_text(name),
        super::Accessor { getter, setter: Value::Undefined },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
}

fn str_arg(v: &Value) -> JsResult<String> {
    let u16s = to_string(v.clone())?.primitive_text()?;
    Ok(String::from_utf16_lossy(&u16s))
}

fn string_only_arg(v: &Value) -> JsResult<String> {
    let Value::Text(u16s) = v else {
        return Err(JsError::Thrown(Value::error("TypeError", "Expected a string or Temporal object")));
    };
    Ok(String::from_utf16_lossy(u16s))
}

fn opt_obj(v: &Value) -> JsResult<Option<Value>> {
    if matches!(v, Value::Undefined) {
        Ok(None)
    } else if v.is_object() {
        Ok(Some(v.clone()))
    } else {
        Err(JsError::Thrown(Value::error("TypeError", "Options must be an object")))
    }
}

fn opt_str_prop(obj: &Value, key: &str) -> JsResult<Option<String>> {
    let v = get(obj, &Value::text_vec(key.encode_utf16().collect()))?;
    if matches!(v, Value::Undefined) { Ok(None) } else { Ok(Some(str_arg(&v)?)) }
}

fn parse_disambiguation(opts: &Option<Value>) -> JsResult<Disambiguation> {
    let Some(o) = opts else { return Ok(Disambiguation::Compatible); };
    let Some(s) = opt_str_prop(o, "disambiguation")? else { return Ok(Disambiguation::Compatible); };
    s.parse::<Disambiguation>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid disambiguation option")))
}

fn parse_offset_disambiguation(opts: &Option<Value>, default: OffsetDisambiguation) -> JsResult<OffsetDisambiguation> {
    let Some(o) = opts else { return Ok(default); };
    let Some(s) = opt_str_prop(o, "offset")? else { return Ok(default); };
    s.parse::<OffsetDisambiguation>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid offset option")))
}

fn parse_overflow(opts: &Option<Value>) -> JsResult<Option<Overflow>> {
    let Some(o) = opts else { return Ok(None); };
    let Some(s) = opt_str_prop(o, "overflow")? else { return Ok(None); };
    s.parse::<Overflow>().map(Some).map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid overflow option")))
}

fn parse_rounding_increment(options: &Value) -> JsResult<Option<RoundingIncrement>> {
    let Some(value) = f64_opt_prop(options, "roundingIncrement")? else {
        return Ok(None);
    };
    let increment = value.trunc();
    if !(1.0..=1e9).contains(&increment) {
        return Err(JsError::Thrown(Value::error("RangeError", "Invalid roundingIncrement")));
    }
    RoundingIncrement::try_new(increment as u32).map(Some).map_err(map_temporal_err)
}

fn parse_diff_settings(opts: &Option<Value>) -> JsResult<DifferenceSettings> {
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

fn parse_round_options(arg: &Value, duration: bool) -> JsResult<(RoundingOptions, Option<RelativeTo>)> {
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

fn parse_relative_to(opts: &Option<Value>) -> JsResult<Option<RelativeTo>> {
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

fn wrap_duration(d: Duration) -> Value {
    wrap_temporal(TemporalKind::Duration(d), DURATION_INTRINSICS.with(|(p, _)| Value::Object(p.clone())))
}

fn parse_calendar_display(opts: &Option<Value>) -> JsResult<DisplayCalendar> {
    let Some(o) = opts else { return Ok(DisplayCalendar::Auto); };
    match opt_str_prop(o, "calendarName")? {
        Some(s) => s.parse::<DisplayCalendar>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid calendarName"))),
        None => Ok(DisplayCalendar::Auto),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringOptionsKind {
    Time,
    DateTime,
    ZonedDateTime,
}

fn parse_to_string_options(opts: &Option<Value>, kind: StringOptionsKind) -> JsResult<(ToStringRoundingOptions, DisplayCalendar, DisplayOffset, DisplayTimeZone)> {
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

fn epoch_nanoseconds_arg(v: Value) -> JsResult<i128> {
    let value = super::to_bigint(v)?;
    i128::try_from(&value).map_err(|_| temporal_field_error("epochNanoseconds"))
}

fn i64_from_val(v: &Value) -> JsResult<i64> {
    let n = to_number(v)?;
    if !n.is_finite() { return Err(JsError::Thrown(Value::error("RangeError", "Number must be finite"))); }
    Ok(n.trunc() as i64)
}

fn f64_opt_prop(obj: &Value, key: &str) -> JsResult<Option<f64>> {
    let v = get(obj, &Value::text_vec(key.encode_utf16().collect()))?;
    if matches!(v, Value::Undefined) { Ok(None) } else { Ok(Some(to_number(&v)?)) }
}

fn i64_opt_prop(obj: &Value, key: &str) -> JsResult<Option<i64>> {
    match f64_opt_prop(obj, key)? {
        None => Ok(None),
        Some(n) if !n.is_finite() => Err(JsError::Thrown(Value::error("RangeError", "Temporal field must be finite"))),
        Some(n) => Ok(Some(n.trunc() as i64)),
    }
}

fn parse_tz(v: &Value) -> JsResult<TimeZone> {
    if let Value::Temporal(t) = v && let TemporalKind::ZonedDateTime(z) = &t.kind {
        return Ok(*z.time_zone());
    }
    let Value::Text(u16s) = v else {
        return Err(JsError::Thrown(Value::error("TypeError", "TimeZone must be a string or ZonedDateTime")));
    };
    let s = String::from_utf16_lossy(u16s);
    TimeZone::try_from_str_with_provider(&s, &tz_provider()).map_err(map_temporal_err)
}

fn now_ns() -> i128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128)
}

fn make_now_object() -> Value {
    let obj = Value::object();
    if let Value::Object(s) = &obj {
        let mut s = s.borrow_mut();
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Temporal.Now".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        s.insert_hidden(js_text("timeZoneId"), Value::compiled_function(false, |_, _, _| {
            Ok(Value::text_vec("UTC".encode_utf16().collect()))
        }).with_builtin_signature("timeZoneId", 0));
        s.insert_hidden(js_text("instant"), Value::compiled_function(false, |_, _, _| {
            let inst = Instant::try_new(now_ns()).map_err(map_temporal_err)?;
            Ok(wrap_temporal(TemporalKind::Instant(inst), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("instant", 0));
        s.insert_hidden(js_text("plainDateTimeISO"), Value::compiled_function(false, |_, _, args| {
            let p = tz_provider();
            let tz = if args.is_empty() || matches!(args[0], Value::Undefined) { TimeZone::utc_with_provider(&p) } else { parse_tz(&args[0])? };
            let inst = Instant::try_new(now_ns()).map_err(map_temporal_err)?;
            let pdt = inst.to_zoned_date_time_iso_with_provider(tz, &p).map_err(map_temporal_err)?.to_plain_date_time();
            Ok(wrap_temporal(TemporalKind::PlainDateTime(pdt), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("plainDateTimeISO", 0));
        s.insert_hidden(js_text("plainDateISO"), Value::compiled_function(false, |_, _, args| {
            let p = tz_provider();
            let tz = if args.is_empty() || matches!(args[0], Value::Undefined) { TimeZone::utc_with_provider(&p) } else { parse_tz(&args[0])? };
            let inst = Instant::try_new(now_ns()).map_err(map_temporal_err)?;
            let pd = inst.to_zoned_date_time_iso_with_provider(tz, &p).map_err(map_temporal_err)?.to_plain_date();
            Ok(wrap_temporal(TemporalKind::PlainDate(pd), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("plainDateISO", 0));
        s.insert_hidden(js_text("plainTimeISO"), Value::compiled_function(false, |_, _, args| {
            let p = tz_provider();
            let tz = if args.is_empty() || matches!(args[0], Value::Undefined) { TimeZone::utc_with_provider(&p) } else { parse_tz(&args[0])? };
            let inst = Instant::try_new(now_ns()).map_err(map_temporal_err)?;
            let pt = inst.to_zoned_date_time_iso_with_provider(tz, &p).map_err(map_temporal_err)?.to_plain_time();
            Ok(wrap_temporal(TemporalKind::PlainTime(pt), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("plainTimeISO", 0));
        s.insert_hidden(js_text("zonedDateTimeISO"), Value::compiled_function(false, |_, _, args| {
            let p = tz_provider();
            let tz = if args.is_empty() || matches!(args[0], Value::Undefined) { TimeZone::utc_with_provider(&p) } else { parse_tz(&args[0])? };
            let inst = Instant::try_new(now_ns()).map_err(map_temporal_err)?;
            let zdt = inst.to_zoned_date_time_iso_with_provider(tz, &p).map_err(map_temporal_err)?;
            Ok(wrap_temporal(TemporalKind::ZonedDateTime(zdt), ZDT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("zonedDateTimeISO", 0));
    }
    obj
}

fn make_instant_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.Instant".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_inst = |r: Value| -> JsResult<Instant> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.Instant"))); };
        let TemporalKind::Instant(i) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.Instant"))); };
        Ok(*i)
    };
    install_getter(&mut proto, "epochMilliseconds", move |r| Ok(Value::Number(get_inst(r)?.epoch_milliseconds() as f64)));
    install_getter(&mut proto, "epochNanoseconds", move |r| {
        let ns = get_inst(r)?.epoch_nanoseconds().as_i128();
        Ok(Value::BigInt(Rc::new(ns.to_string().parse().unwrap())))
    });
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let inst = get_inst(r)?;
        let opts = opt_obj(&argument(args, 0))?;
        let (ts, _, _, _) = parse_to_string_options(&opts, StringOptionsKind::Time)?;
        let tz = if let Some(opts) = &opts {
            let value = get(opts, &Value::text_vec("timeZone".encode_utf16().collect()))?;
            if matches!(value, Value::Undefined) { None } else { Some(parse_tz(&value)?) }
        } else {
            None
        };
        let s = inst.to_ixdtf_string_with_provider(tz, ts, &tz_provider()).map_err(map_temporal_err)?;
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_inst(r)?.to_ixdtf_string_with_provider(None, ToStringRoundingOptions::default(), &tz_provider()).map_err(map_temporal_err)?;
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("equals"), Value::compiled_function(false, move |r, _, args| {
        let a = get_inst(r)?;
        let b = to_instant(&argument(args, 0))?;
        Ok(Value::Bool(a == b))
    }).with_builtin_signature("equals", 1));
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, move |r, _, args| {
        let a = get_inst(r)?;
        let d = to_duration(&argument(args, 0))?;
        let next = a.add(&d).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::Instant(next), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("subtract"), Value::compiled_function(false, move |r, _, args| {
        let a = get_inst(r)?;
        let d = to_duration(&argument(args, 0))?;
        let next = a.subtract(&d).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::Instant(next), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("subtract", 1));
    proto.insert_hidden(js_text("until"), Value::compiled_function(false, move |r, _, args| {
        let a = get_inst(r)?;
        let b = to_instant(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        let dur = a.until(&b, ds).map_err(map_temporal_err)?;
        Ok(wrap_duration(dur))
    }).with_builtin_signature("until", 1));
    proto.insert_hidden(js_text("since"), Value::compiled_function(false, move |r, _, args| {
        let a = get_inst(r)?;
        let b = to_instant(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        let dur = a.since(&b, ds).map_err(map_temporal_err)?;
        Ok(wrap_duration(dur))
    }).with_builtin_signature("since", 1));
    proto.insert_hidden(js_text("round"), Value::compiled_function(false, move |r, _, args| {
        let a = get_inst(r)?;
        let (ro, _) = parse_round_options(&argument(args, 0), false)?;
        let next = a.round(ro).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::Instant(next), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("round", 1));
    proto.insert_hidden(js_text("toZonedDateTimeISO"), Value::compiled_function(false, move |r, _, args| {
        let a = get_inst(r)?;
        let tz = parse_tz(&argument(args, 0))?;
        let zdt = a.to_zoned_date_time_iso_with_provider(tz, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::ZonedDateTime(zdt), ZDT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toZonedDateTimeISO", 1));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.Instant cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Temporal.Instant requires 'new'")));
        }
        let ns = epoch_nanoseconds_arg(argument(args, 0))?;
        let inst = Instant::try_new(ns).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::Instant(inst), new_target_prototype(&new_target, &INSTANT_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("Instant", 1);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let inst = to_instant(&argument(args, 0))?;
            Ok(wrap_temporal(TemporalKind::Instant(inst), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("fromEpochMilliseconds"), Value::compiled_function(false, |_, _, args| {
            let ms = to_number(&argument(args, 0))?;
            if !ms.is_finite() || ms.fract() != 0.0 {
                return Err(temporal_field_error("epochMilliseconds"));
            }
            let ms = ms as i64;
            let inst = Instant::from_epoch_milliseconds(ms).map_err(map_temporal_err)?;
            Ok(wrap_temporal(TemporalKind::Instant(inst), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("fromEpochMilliseconds", 1));
        props.insert_hidden(js_text("fromEpochNanoseconds"), Value::compiled_function(false, |_, _, args| {
            let ns = epoch_nanoseconds_arg(argument(args, 0))?;
            let inst = Instant::try_new(ns).map_err(map_temporal_err)?;
            Ok(wrap_temporal(TemporalKind::Instant(inst), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("fromEpochNanoseconds", 1));
        props.insert_hidden(js_text("compare"), Value::compiled_function(false, |_, _, args| {
            let a = to_instant(&argument(args, 0))?;
            let b = to_instant(&argument(args, 1))?;
            Ok(Value::Number(match a.cmp(&b) { std::cmp::Ordering::Less => -1.0, std::cmp::Ordering::Equal => 0.0, std::cmp::Ordering::Greater => 1.0 }))
        }).with_builtin_signature("compare", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn to_instant(v: &Value) -> JsResult<Instant> {
    if let Value::Temporal(t) = v {
        match &t.kind {
            TemporalKind::Instant(i) => return Ok(*i),
            TemporalKind::ZonedDateTime(z) => return Ok(z.to_instant()),
            _ => {}
        }
    }
    let primitive = if v.is_object() { to_primitive(v.clone(), Some("string"))? } else { v.clone() };
    let s = string_only_arg(&primitive)?;
    Instant::from_utf8(s.as_bytes()).map_err(map_temporal_err)
}

fn duration_integer(value: f64, name: &str) -> JsResult<f64> {
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(temporal_field_error(name));
    }
    Ok(value)
}

fn duration_fields(item: &Value) -> JsResult<PartialDuration> {
    let field = |name| -> JsResult<Option<f64>> {
        f64_opt_prop(item, name)?.map(|value| duration_integer(value, name)).transpose()
    };
    Ok(PartialDuration {
        days: field("days")?.map(|n| n as i64),
        hours: field("hours")?.map(|n| n as i64),
        microseconds: field("microseconds")?.map(|n| n as i128),
        milliseconds: field("milliseconds")?.map(|n| n as i64),
        minutes: field("minutes")?.map(|n| n as i64),
        months: field("months")?.map(|n| n as i64),
        nanoseconds: field("nanoseconds")?.map(|n| n as i128),
        seconds: field("seconds")?.map(|n| n as i64),
        weeks: field("weeks")?.map(|n| n as i64),
        years: field("years")?.map(|n| n as i64),
    })

}

fn require_duration_fields(fields: &PartialDuration) -> JsResult<()> {
    if fields.is_empty() {
        return Err(JsError::Thrown(Value::error("TypeError", "No duration fields provided")));
    }
    Ok(())
}

fn to_duration(v: &Value) -> JsResult<Duration> {
    if let Value::Temporal(t) = v && let TemporalKind::Duration(d) = &t.kind { return Ok(*d); }
    if v.is_object() {
        let p = duration_fields(v)?;
        require_duration_fields(&p)?;
        return Duration::from_partial_duration(p).map_err(map_temporal_err);
    }
    let s = string_only_arg(v)?;
    Duration::from_utf8(s.as_bytes()).map_err(map_temporal_err)
}

fn to_plain_date_opts(v: &Value, opts: &Value) -> JsResult<PlainDate> {
    if let Value::Temporal(t) = v {
        let date = match &t.kind {
            TemporalKind::PlainDate(d) => Some(d.clone()),
            TemporalKind::PlainDateTime(d) => Some(d.to_plain_date()),
            TemporalKind::ZonedDateTime(d) => Some(d.to_plain_date()),
            _ => None,
        };
        if let Some(date) = date {
            parse_overflow(&opt_obj(opts)?)?;
            return Ok(date);
        }
    }
    if v.is_object() {
        let calendar = calendar_from_bag(v)?;
        let fields = prepare_date_fields(v, &calendar, true, true)?;
        let overflow = parse_overflow(&opt_obj(opts)?)?;
        let calendar_fields = fields.resolve(true, true, false)?;
        return PlainDate::from_partial(PartialDate { calendar_fields, calendar }, overflow).map_err(map_temporal_err);
    }
    let parsed = ParsedDate::from_utf8(string_only_arg(v)?.as_bytes()).map_err(map_temporal_err)?;
    parse_overflow(&opt_obj(opts)?)?;
    PlainDate::from_parsed(parsed).map_err(map_temporal_err)
}

fn to_plain_date(v: &Value) -> JsResult<PlainDate> {
    to_plain_date_opts(v, &Value::Undefined)
}

fn to_plain_time_opts(v: &Value, opts: &Value) -> JsResult<PlainTime> {
    if let Value::Temporal(t) = v {
        let time = match &t.kind {
            TemporalKind::PlainTime(t) => Some(*t),
            TemporalKind::PlainDateTime(d) => Some(d.to_plain_time()),
            TemporalKind::ZonedDateTime(d) => Some(d.to_plain_time()),
            _ => None,
        };
        if let Some(time) = time {
            parse_overflow(&opt_obj(opts)?)?;
            return Ok(time);
        }
    }
    if v.is_object() {
        let mut time_fields = TimeFields::new(v);
        let time = time_fields.read_partial()?;
        if time.is_empty() {
            return Err(JsError::Thrown(Value::error("TypeError", "At least one Temporal time field is required")));
        }
        let overflow = parse_overflow(&opt_obj(opts)?)?;
        time_fields.validate(overflow)?;
        return PlainTime::from_partial(time, overflow).map_err(map_temporal_err);
    }
    let time = PlainTime::from_utf8(string_only_arg(v)?.as_bytes()).map_err(map_temporal_err)?;
    parse_overflow(&opt_obj(opts)?)?;
    Ok(time)
}

fn to_plain_time(v: &Value) -> JsResult<PlainTime> {
    to_plain_time_opts(v, &Value::Undefined)
}

fn to_plain_dt_opts(v: &Value, opts: &Value) -> JsResult<PlainDateTime> {
    if let Value::Temporal(t) = v {
        if let TemporalKind::PlainDate(d) = &t.kind {
            parse_overflow(&opt_obj(opts)?)?;
            return d.to_plain_date_time(None).map_err(map_temporal_err);
        }
        let date_time = match &t.kind {
            TemporalKind::PlainDateTime(d) => Some(d.clone()),
            TemporalKind::ZonedDateTime(d) => Some(d.to_plain_date_time()),
            _ => None,
        };
        if let Some(date_time) = date_time {
            parse_overflow(&opt_obj(opts)?)?;
            return Ok(date_time);
        }
    }
    if v.is_object() {
        let calendar = calendar_from_bag(v)?;
        let (partial, date, time_fields) = date_time_fields(v, &calendar, DateTimeFieldKind::Plain)?;
        let overflow = parse_overflow(&opt_obj(opts)?)?;
        let calendar_fields = date.resolve(true, true, false)?;
        time_fields.validate(overflow)?;
        let fields = DateTimeFields { calendar_fields, time: partial.fields.time };
        return PlainDateTime::from_partial(PartialDateTime { fields, calendar }, overflow).map_err(map_temporal_err);
    }
    let parsed = ParsedDateTime::from_utf8(string_only_arg(v)?.as_bytes()).map_err(map_temporal_err)?;
    parse_overflow(&opt_obj(opts)?)?;
    PlainDateTime::from_parsed(parsed).map_err(map_temporal_err)
}

fn to_plain_dt(v: &Value) -> JsResult<PlainDateTime> {
    to_plain_dt_opts(v, &Value::Undefined)
}

fn make_plain_date_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.PlainDate".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_pd = |r: Value| -> JsResult<PlainDate> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainDate"))); };
        let TemporalKind::PlainDate(d) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainDate"))); };
        Ok(d.clone())
    };
    install_getter(&mut proto, "calendarId", move |r| Ok(Value::text_vec(get_pd(r)?.calendar().identifier().encode_utf16().collect())));
    install_getter(&mut proto, "era", move |r| {
        Ok(get_pd(r)?.era().map_or(Value::Undefined, |era| Value::text_vec(era.as_str().encode_utf16().collect())))
    });
    install_getter(&mut proto, "eraYear", move |r| {
        Ok(get_pd(r)?.era_year().map_or(Value::Undefined, |year| Value::Number(f64::from(year))))
    });
    install_getter(&mut proto, "year", move |r| Ok(Value::Number(get_pd(r)?.year() as f64)));
    install_getter(&mut proto, "month", move |r| Ok(Value::Number(get_pd(r)?.month() as f64)));
    install_getter(&mut proto, "monthCode", move |r| Ok(Value::text_vec(get_pd(r)?.month_code().as_str().encode_utf16().collect())));
    install_getter(&mut proto, "day", move |r| Ok(Value::Number(get_pd(r)?.day() as f64)));
    install_getter(&mut proto, "dayOfWeek", move |r| Ok(Value::Number(get_pd(r)?.day_of_week() as f64)));
    install_getter(&mut proto, "dayOfYear", move |r| Ok(Value::Number(get_pd(r)?.day_of_year() as f64)));
    install_getter(&mut proto, "weekOfYear", move |r| Ok(get_pd(r)?.week_of_year().map_or(Value::Undefined, |w| Value::Number(w as f64))));
    install_getter(&mut proto, "yearOfWeek", move |r| Ok(get_pd(r)?.year_of_week().map_or(Value::Undefined, |y| Value::Number(y as f64))));
    install_getter(&mut proto, "daysInWeek", move |r| Ok(Value::Number(get_pd(r)?.days_in_week() as f64)));
    install_getter(&mut proto, "daysInMonth", move |r| Ok(Value::Number(get_pd(r)?.days_in_month() as f64)));
    install_getter(&mut proto, "daysInYear", move |r| Ok(Value::Number(get_pd(r)?.days_in_year() as f64)));
    install_getter(&mut proto, "monthsInYear", move |r| Ok(Value::Number(get_pd(r)?.months_in_year() as f64)));
    install_getter(&mut proto, "inLeapYear", move |r| Ok(Value::Bool(get_pd(r)?.in_leap_year())));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let pd = get_pd(r)?;
        let cal = parse_calendar_display(&opt_obj(&argument(args, 0))?)?;
        let s = pd.to_ixdtf_string(cal);
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_pd(r)?.to_ixdtf_string(DisplayCalendar::Auto);
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("equals"), Value::compiled_function(false, move |r, _, args| {
        Ok(Value::Bool(get_pd(r)? == to_plain_date(&argument(args, 0))?))
    }).with_builtin_signature("equals", 1));
    proto.insert_hidden(js_text("with"), Value::compiled_function(false, move |r, _, args| {
        let pd = get_pd(r)?;
        let item = argument(args, 0);
        require_partial_temporal(&item)?;
        let fields = prepare_date_fields(&item, pd.calendar(), true, true)?;
        if fields.is_empty() {
            return Err(JsError::Thrown(Value::error("TypeError", "At least one Temporal field is required")));
        }
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let fields = fields.resolve(false, false, false)?;
        let next = pd.with(fields, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDate(next), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("with", 1));
    proto.insert_hidden(js_text("withCalendar"), Value::compiled_function(false, move |r, _, args| {
        let pd = get_pd(r)?;
        let cal = temporal_calendar(&argument(args, 0))?;
        let next = pd.with_calendar(cal);
        Ok(wrap_temporal(TemporalKind::PlainDate(next), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("withCalendar", 1));
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, move |r, _, args| {
        let pd = get_pd(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = pd.add(&d, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDate(next), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("subtract"), Value::compiled_function(false, move |r, _, args| {
        let pd = get_pd(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = pd.subtract(&d, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDate(next), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("subtract", 1));
    proto.insert_hidden(js_text("until"), Value::compiled_function(false, move |r, _, args| {
        let a = get_pd(r)?;
        let b = to_plain_date(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        let dur = a.until(&b, ds).map_err(map_temporal_err)?;
        Ok(wrap_duration(dur))
    }).with_builtin_signature("until", 1));
    proto.insert_hidden(js_text("since"), Value::compiled_function(false, move |r, _, args| {
        let a = get_pd(r)?;
        let b = to_plain_date(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        let dur = a.since(&b, ds).map_err(map_temporal_err)?;
        Ok(wrap_duration(dur))
    }).with_builtin_signature("since", 1));
    proto.insert_hidden(js_text("toPlainDateTime"), Value::compiled_function(false, move |r, _, args| {
        let pd = get_pd(r)?;
        let t = if args.is_empty() || matches!(args[0], Value::Undefined) { None } else { Some(to_plain_time(&args[0])?) };
        let pdt = pd.to_plain_date_time(t).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDateTime(pdt), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainDateTime", 0));
    proto.insert_hidden(js_text("toPlainYearMonth"), Value::compiled_function(false, move |r, _, _| {
        let ym = get_pd(r)?.to_plain_year_month().map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainYearMonth(ym), PLAIN_YM_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainYearMonth", 0));
    proto.insert_hidden(js_text("toPlainMonthDay"), Value::compiled_function(false, move |r, _, _| {
        let md = get_pd(r)?.to_plain_month_day().map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainMonthDay(md), PLAIN_MD_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainMonthDay", 0));
    proto.insert_hidden(js_text("toZonedDateTime"), Value::compiled_function(false, move |r, _, args| {
        let pd = get_pd(r)?;
        let arg0 = argument(args, 0);
        let (tz, pt) = if arg0.is_object() && !matches!(arg0, Value::Temporal(_)) {
            let tz_v = get(&arg0, &Value::text_vec("timeZone".encode_utf16().collect()))?;
            let tz = parse_tz(&tz_v)?;
            let pt_v = get(&arg0, &Value::text_vec("plainTime".encode_utf16().collect()))?;
            let pt = if matches!(pt_v, Value::Undefined) { None } else { Some(to_plain_time(&pt_v)?) };
            (tz, pt)
        } else {
            (parse_tz(&arg0)?, None)
        };
        let zdt = pd.to_zoned_date_time_with_provider(tz, pt, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::ZonedDateTime(zdt), ZDT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toZonedDateTime", 1));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainDate cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainDate requires 'new'"))); }
        let y = constructor_integer(&argument(args, 0), "year")?;
        let m = constructor_integer(&argument(args, 1), "month")?;
        let d = constructor_integer(&argument(args, 2), "day")?;
        let cal = iso_calendar_arg(&argument(args, 3))?;
        let pd = PlainDate::new_with_overflow(y, m, d, cal, Overflow::Reject).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDate(pd), new_target_prototype(&new_target, &PLAIN_DATE_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("PlainDate", 3);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let pd = to_plain_date_opts(&argument(args, 0), &argument(args, 1))?;
            Ok(wrap_temporal(TemporalKind::PlainDate(pd), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("compare"), Value::compiled_function(false, |_, _, args| {
            let a = to_plain_date(&argument(args, 0))?;
            let b = to_plain_date(&argument(args, 1))?;
            Ok(Value::Number(match a.compare_iso(&b) { std::cmp::Ordering::Less => -1.0, std::cmp::Ordering::Equal => 0.0, std::cmp::Ordering::Greater => 1.0 }))
        }).with_builtin_signature("compare", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_plain_time_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.PlainTime".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_pt = |r: Value| -> JsResult<PlainTime> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainTime"))); };
        let TemporalKind::PlainTime(pt) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainTime"))); };
        Ok(*pt)
    };
    install_getter(&mut proto, "hour", move |r| Ok(Value::Number(get_pt(r)?.hour() as f64)));
    install_getter(&mut proto, "minute", move |r| Ok(Value::Number(get_pt(r)?.minute() as f64)));
    install_getter(&mut proto, "second", move |r| Ok(Value::Number(get_pt(r)?.second() as f64)));
    install_getter(&mut proto, "millisecond", move |r| Ok(Value::Number(get_pt(r)?.millisecond() as f64)));
    install_getter(&mut proto, "microsecond", move |r| Ok(Value::Number(get_pt(r)?.microsecond() as f64)));
    install_getter(&mut proto, "nanosecond", move |r| Ok(Value::Number(get_pt(r)?.nanosecond() as f64)));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let pt = get_pt(r)?;
        let (ts, _, _, _) = parse_to_string_options(&opt_obj(&argument(args, 0))?, StringOptionsKind::Time)?;
        let s = pt.to_ixdtf_string(ts).map_err(map_temporal_err)?;
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_pt(r)?.to_ixdtf_string(ToStringRoundingOptions::default()).map_err(map_temporal_err)?;
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("equals"), Value::compiled_function(false, move |r, _, args| {
        Ok(Value::Bool(get_pt(r)? == to_plain_time(&argument(args, 0))?))
    }).with_builtin_signature("equals", 1));
    proto.insert_hidden(js_text("with"), Value::compiled_function(false, move |r, _, args| {
        let pt = get_pt(r)?;
        let item = argument(args, 0);
        require_partial_temporal(&item)?;
        let mut time_fields = TimeFields::new(&item);
        let p = time_fields.read_partial()?;
        if p.is_empty() {
            return Err(JsError::Thrown(Value::error("TypeError", "At least one Temporal time field is required")));
        }
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        time_fields.validate(overflow)?;
        let next = pt.with(p, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainTime(next), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("with", 1));
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, move |r, _, args| {
        let next = get_pt(r)?.add(&to_duration(&argument(args, 0))?).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainTime(next), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("subtract"), Value::compiled_function(false, move |r, _, args| {
        let next = get_pt(r)?.subtract(&to_duration(&argument(args, 0))?).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainTime(next), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("subtract", 1));
    proto.insert_hidden(js_text("until"), Value::compiled_function(false, move |r, _, args| {
        let a = get_pt(r)?;
        let b = to_plain_time(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.until(&b, ds).map_err(map_temporal_err)?))
    }).with_builtin_signature("until", 1));
    proto.insert_hidden(js_text("since"), Value::compiled_function(false, move |r, _, args| {
        let a = get_pt(r)?;
        let b = to_plain_time(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.since(&b, ds).map_err(map_temporal_err)?))
    }).with_builtin_signature("since", 1));
    proto.insert_hidden(js_text("round"), Value::compiled_function(false, move |r, _, args| {
        let value = get_pt(r)?;
        let (ro, _) = parse_round_options(&argument(args, 0), false)?;
        let next = value.round(ro).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainTime(next), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("round", 1));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainTime cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainTime requires 'new'"))); }
        let arg = |i| {
            let value = argument(args, i);
            if matches!(value, Value::Undefined) { Value::Number(0.0) } else { value }
        };
        let h = constructor_integer(&arg(0), "hour")?;
        let m = constructor_integer(&arg(1), "minute")?;
        let s = constructor_integer(&arg(2), "second")?;
        let ms = constructor_integer(&arg(3), "millisecond")?;
        let us = constructor_integer(&arg(4), "microsecond")?;
        let ns = constructor_integer(&arg(5), "nanosecond")?;
        let pt = PlainTime::new_with_overflow(h, m, s, ms, us, ns, Overflow::Reject).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainTime(pt), new_target_prototype(&new_target, &PLAIN_TIME_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("PlainTime", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let pt = to_plain_time_opts(&argument(args, 0), &argument(args, 1))?;
            Ok(wrap_temporal(TemporalKind::PlainTime(pt), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("compare"), Value::compiled_function(false, |_, _, args| {
            let a = to_plain_time(&argument(args, 0))?;
            let b = to_plain_time(&argument(args, 1))?;
            Ok(Value::Number(match a.cmp(&b) { std::cmp::Ordering::Less => -1.0, std::cmp::Ordering::Equal => 0.0, std::cmp::Ordering::Greater => 1.0 }))
        }).with_builtin_signature("compare", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_plain_dt_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.PlainDateTime".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_pdt = |r: Value| -> JsResult<PlainDateTime> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainDateTime"))); };
        let TemporalKind::PlainDateTime(d) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainDateTime"))); };
        Ok(d.clone())
    };
    install_getter(&mut proto, "calendarId", move |r| Ok(Value::text_vec(get_pdt(r)?.calendar().identifier().encode_utf16().collect())));
    install_getter(&mut proto, "era", move |r| {
        Ok(get_pdt(r)?.era().map_or(Value::Undefined, |era| Value::text_vec(era.as_str().encode_utf16().collect())))
    });
    install_getter(&mut proto, "eraYear", move |r| {
        Ok(get_pdt(r)?.era_year().map_or(Value::Undefined, |year| Value::Number(f64::from(year))))
    });
    install_getter(&mut proto, "year", move |r| Ok(Value::Number(get_pdt(r)?.year() as f64)));
    install_getter(&mut proto, "month", move |r| Ok(Value::Number(get_pdt(r)?.month() as f64)));
    install_getter(&mut proto, "monthCode", move |r| Ok(Value::text_vec(get_pdt(r)?.month_code().as_str().encode_utf16().collect())));
    install_getter(&mut proto, "day", move |r| Ok(Value::Number(get_pdt(r)?.day() as f64)));
    install_getter(&mut proto, "dayOfWeek", move |r| Ok(Value::Number(get_pdt(r)?.day_of_week() as f64)));
    install_getter(&mut proto, "dayOfYear", move |r| Ok(Value::Number(get_pdt(r)?.day_of_year() as f64)));
    install_getter(&mut proto, "weekOfYear", move |r| Ok(get_pdt(r)?.week_of_year().map_or(Value::Undefined, |w| Value::Number(w as f64))));
    install_getter(&mut proto, "yearOfWeek", move |r| Ok(get_pdt(r)?.year_of_week().map_or(Value::Undefined, |y| Value::Number(y as f64))));
    install_getter(&mut proto, "daysInWeek", move |r| Ok(Value::Number(get_pdt(r)?.days_in_week() as f64)));
    install_getter(&mut proto, "daysInMonth", move |r| Ok(Value::Number(get_pdt(r)?.days_in_month() as f64)));
    install_getter(&mut proto, "daysInYear", move |r| Ok(Value::Number(get_pdt(r)?.days_in_year() as f64)));
    install_getter(&mut proto, "monthsInYear", move |r| Ok(Value::Number(get_pdt(r)?.months_in_year() as f64)));
    install_getter(&mut proto, "inLeapYear", move |r| Ok(Value::Bool(get_pdt(r)?.in_leap_year())));
    install_getter(&mut proto, "hour", move |r| Ok(Value::Number(get_pdt(r)?.hour() as f64)));
    install_getter(&mut proto, "minute", move |r| Ok(Value::Number(get_pdt(r)?.minute() as f64)));
    install_getter(&mut proto, "second", move |r| Ok(Value::Number(get_pdt(r)?.second() as f64)));
    install_getter(&mut proto, "millisecond", move |r| Ok(Value::Number(get_pdt(r)?.millisecond() as f64)));
    install_getter(&mut proto, "microsecond", move |r| Ok(Value::Number(get_pdt(r)?.microsecond() as f64)));
    install_getter(&mut proto, "nanosecond", move |r| Ok(Value::Number(get_pdt(r)?.nanosecond() as f64)));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let pdt = get_pdt(r)?;
        let (ts, cal, _, _) = parse_to_string_options(&opt_obj(&argument(args, 0))?, StringOptionsKind::DateTime)?;
        let s = pdt.to_ixdtf_string(ts, cal).map_err(map_temporal_err)?;
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_pdt(r)?.to_ixdtf_string(ToStringRoundingOptions::default(), DisplayCalendar::Auto).map_err(map_temporal_err)?;
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("equals"), Value::compiled_function(false, move |r, _, args| {
        Ok(Value::Bool(get_pdt(r)? == to_plain_dt(&argument(args, 0))?))
    }).with_builtin_signature("equals", 1));
    proto.insert_hidden(js_text("with"), Value::compiled_function(false, move |r, _, args| {
        let pdt = get_pdt(r)?;
        let item = argument(args, 0);
        require_partial_temporal(&item)?;
        let (partial, date, time_fields) = date_time_fields(&item, pdt.calendar(), DateTimeFieldKind::Plain)?;
        if date.is_empty() && partial.fields.time.is_empty() {
            return Err(JsError::Thrown(Value::error("TypeError", "At least one Temporal field is required")));
        }
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let calendar_fields = date.resolve(false, false, false)?;
        time_fields.validate(overflow)?;
        let fields = DateTimeFields { calendar_fields, time: partial.fields.time };
        let next = pdt.with(fields, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDateTime(next), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("with", 1));
    proto.insert_hidden(js_text("withPlainTime"), Value::compiled_function(false, move |r, _, args| {
        let pdt = get_pdt(r)?;
        let t = if args.is_empty() || matches!(args[0], Value::Undefined) { None } else { Some(to_plain_time(&args[0])?) };
        let next = pdt.with_time(t).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDateTime(next), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("withPlainTime", 0));
    proto.insert_hidden(js_text("withCalendar"), Value::compiled_function(false, move |r, _, args| {
        let pdt = get_pdt(r)?;
        let cal = temporal_calendar(&argument(args, 0))?;
        let next = pdt.with_calendar(cal);
        Ok(wrap_temporal(TemporalKind::PlainDateTime(next), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("withCalendar", 1));
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, move |r, _, args| {
        let pdt = get_pdt(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = pdt.add(&d, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDateTime(next), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("subtract"), Value::compiled_function(false, move |r, _, args| {
        let pdt = get_pdt(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = pdt.subtract(&d, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDateTime(next), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("subtract", 1));
    proto.insert_hidden(js_text("until"), Value::compiled_function(false, move |r, _, args| {
        let a = get_pdt(r)?;
        let b = to_plain_dt(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.until(&b, ds).map_err(map_temporal_err)?))
    }).with_builtin_signature("until", 1));
    proto.insert_hidden(js_text("since"), Value::compiled_function(false, move |r, _, args| {
        let a = get_pdt(r)?;
        let b = to_plain_dt(&argument(args, 0))?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.since(&b, ds).map_err(map_temporal_err)?))
    }).with_builtin_signature("since", 1));
    proto.insert_hidden(js_text("round"), Value::compiled_function(false, move |r, _, args| {
        let value = get_pdt(r)?;
        let (ro, _) = parse_round_options(&argument(args, 0), false)?;
        let next = value.round(ro).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDateTime(next), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("round", 1));
    proto.insert_hidden(js_text("toPlainDate"), Value::compiled_function(false, move |r, _, _| {
        let pd = get_pdt(r)?.to_plain_date();
        Ok(wrap_temporal(TemporalKind::PlainDate(pd), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainDate", 0));
    proto.insert_hidden(js_text("toPlainTime"), Value::compiled_function(false, move |r, _, _| {
        let pt = get_pdt(r)?.to_plain_time();
        Ok(wrap_temporal(TemporalKind::PlainTime(pt), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainTime", 0));
    proto.insert_hidden(js_text("toZonedDateTime"), Value::compiled_function(false, move |r, _, args| {
        let pdt = get_pdt(r)?;
        let tz = parse_tz(&argument(args, 0))?;
        let disambiguation = parse_disambiguation(&opt_obj(&argument(args, 1))?)?;
        let zdt = pdt.to_zoned_date_time_with_provider(tz, disambiguation, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::ZonedDateTime(zdt), ZDT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toZonedDateTime", 1));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainDateTime cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainDateTime requires 'new'"))); }
        let arg = |i| {
            let value = argument(args, i);
            if matches!(value, Value::Undefined) { Value::Number(0.0) } else { value }
        };
        let y = constructor_integer(&argument(args, 0), "year")?;
        let m = constructor_integer(&argument(args, 1), "month")?;
        let d = constructor_integer(&argument(args, 2), "day")?;
        let h = constructor_integer(&arg(3), "hour")?;
        let min = constructor_integer(&arg(4), "minute")?;
        let s = constructor_integer(&arg(5), "second")?;
        let ms = constructor_integer(&arg(6), "millisecond")?;
        let us = constructor_integer(&arg(7), "microsecond")?;
        let ns = constructor_integer(&arg(8), "nanosecond")?;
        let cal = iso_calendar_arg(&argument(args, 9))?;
        let pdt = PlainDateTime::new_with_overflow(y, m, d, h, min, s, ms, us, ns, cal, Overflow::Reject).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDateTime(pdt), new_target_prototype(&new_target, &PLAIN_DT_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("PlainDateTime", 3);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let pdt = to_plain_dt_opts(&argument(args, 0), &argument(args, 1))?;
            Ok(wrap_temporal(TemporalKind::PlainDateTime(pdt), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("compare"), Value::compiled_function(false, |_, _, args| {
            let a = to_plain_dt(&argument(args, 0))?;
            let b = to_plain_dt(&argument(args, 1))?;
            Ok(Value::Number(match a.compare_iso(&b) { std::cmp::Ordering::Less => -1.0, std::cmp::Ordering::Equal => 0.0, std::cmp::Ordering::Greater => 1.0 }))
        }).with_builtin_signature("compare", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn temporal_field_error(field: &str) -> JsError {
    JsError::Thrown(Value::error("RangeError", format!("Invalid Temporal field: {field}")))
}

fn constructor_integer<T: TryFrom<i64>>(value: &Value, field: &str) -> JsResult<T> {
    T::try_from(i64_from_val(value)?).map_err(|_| temporal_field_error(field))
}

fn date_field(item: &Value, name: &str) -> JsResult<Option<u8>> {
    i64_opt_prop(item, name)?.map(|value| {
        if value < 1 {
            return Err(temporal_field_error(name));
        }
        Ok(value.min(i64::from(u8::MAX)) as u8)
    }).transpose()
}

fn date_year(item: &Value, name: &str) -> JsResult<Option<i32>> {
    i64_opt_prop(item, name)?.map(|value| {
        i32::try_from(value).map_err(|_| temporal_field_error(name))
    }).transpose()
}

fn temporal_calendar_slot(value: &Value) -> Option<&Calendar> {
    let Value::Temporal(t) = value else { return None; };
    match &t.kind {
        TemporalKind::PlainDate(d) => Some(d.calendar()),
        TemporalKind::PlainDateTime(d) => Some(d.calendar()),
        TemporalKind::ZonedDateTime(d) => Some(d.calendar()),
        TemporalKind::PlainYearMonth(d) => Some(d.calendar()),
        TemporalKind::PlainMonthDay(d) => Some(d.calendar()),
        _ => None,
    }
}

fn temporal_calendar(value: &Value) -> JsResult<Calendar> {
    if let Some(calendar) = temporal_calendar_slot(value) {
        return Ok(calendar.clone());
    }
    string_only_arg(value)?.parse().map_err(map_temporal_err)
}

fn calendar_from_bag(item: &Value) -> JsResult<Calendar> {
    if let Some(calendar) = temporal_calendar_slot(item) {
        return Ok(calendar.clone());
    }
    let calendar = get(item, &Value::text_vec("calendar".encode_utf16().collect()))?;
    if matches!(calendar, Value::Undefined) {
        Ok(Calendar::ISO)
    } else {
        temporal_calendar(&calendar)
    }
}

fn iso_calendar_arg(value: &Value) -> JsResult<Calendar> {
    if matches!(value, Value::Undefined) {
        return Ok(Calendar::ISO);
    }
    Calendar::try_from_utf8(string_only_arg(value)?.as_bytes()).map_err(map_temporal_err)
}

fn require_partial_temporal(item: &Value) -> JsResult<()> {
    if !item.is_object() || temporal_calendar_slot(item).is_some()
        || matches!(item, Value::Temporal(t) if matches!(t.kind, TemporalKind::PlainTime(_)))
    {
        return Err(JsError::Thrown(Value::error("TypeError", "Expected a partial Temporal object")));
    }
    for name in ["calendar", "timeZone"] {
        if !matches!(get(item, &Value::text_vec(name.encode_utf16().collect()))?, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", format!("{name} is not allowed here"))));
        }
    }
    Ok(())
}

fn temporal_string_field(item: &Value, name: &str) -> JsResult<Option<String>> {
    let value = get(item, &Value::text_vec(name.encode_utf16().collect()))?;
    if matches!(value, Value::Undefined) {
        return Ok(None);
    }
    string_only_arg(&to_primitive(value, Some("string"))?).map(Some)
}

fn read_era_fields(item: &Value, calendar: &Calendar, fields: &mut CalendarFields) -> JsResult<()> {
    if calendar != &Calendar::ISO {
        fields.era = opt_str_prop(item, "era")?.map(|era| {
            era.parse().map_err(|_| temporal_field_error("era"))
        }).transpose()?;
        fields.era_year = date_year(item, "eraYear")?;
    }
    Ok(())
}

fn read_month_code(item: &Value) -> JsResult<Option<temporal_rs::MonthCode>> {
    temporal_string_field(item, "monthCode")?.map(|code| {
        code.parse().map_err(|_| temporal_field_error("monthCode"))
    }).transpose()
}

fn require_date_fields(
    fields: &CalendarFields, has_year: bool,
    require_day: bool, require_year: bool,
) -> JsResult<()> {
    let missing = if require_day && fields.day.is_none() {
        "day"
    } else if require_year && !has_year && !(fields.era.is_some() && fields.era_year.is_some()) {
        "year"
    } else if fields.month.is_none() && fields.month_code.is_none() {
        "month or monthCode"
    } else {
        return Ok(());
    };
    Err(JsError::Thrown(Value::error("TypeError", format!("Missing required Temporal field: {missing}"))))
}

struct PreparedDateFields {
    fields: CalendarFields,
    year: Option<f64>,
}

impl PreparedDateFields {
    fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.year.is_none()
    }

    fn resolve(self, require_day: bool, require_year: bool, iso_month_day: bool) -> JsResult<CalendarFields> {
        let Self { mut fields, year } = self;
        if require_day || require_year {
            require_date_fields(&fields, year.is_some(), require_day, require_year)?;
        }
        fields.year = year.map(|year| {
            if !year.is_finite() {
                return Err(temporal_field_error("year"));
            }
            if iso_month_day {
                // ISO month-day uses the supplied year only to determine leap-year status.
                return Ok((year.trunc() % 400.0) as i32);
            }
            i32::try_from(year.trunc() as i64).map_err(|_| temporal_field_error("year"))
        }).transpose()?;
        Ok(fields)
    }
}

fn prepare_date_fields(
    item: &Value, calendar: &Calendar, read_day: bool, read_month: bool,
) -> JsResult<PreparedDateFields> {
    let mut fields = CalendarFields::new();
    if read_day {
        fields.day = date_field(item, "day")?;
    }
    read_era_fields(item, calendar, &mut fields)?;
    if read_month {
        fields.month = date_field(item, "month")?;
        fields.month_code = read_month_code(item)?;
    }
    let year = f64_opt_prop(item, "year")?;
    Ok(PreparedDateFields { fields, year })
}

struct TimeFields<'a> {
    item: &'a Value,
    negative_field: Option<&'static str>,
}

impl<'a> TimeFields<'a> {
    fn new(item: &'a Value) -> Self {
        Self { item, negative_field: None }
    }

    fn read(&mut self, name: &'static str) -> JsResult<Option<u16>> {
        Ok(i64_opt_prop(self.item, name)?.map(|value| {
            if value < 0 && self.negative_field.is_none() {
                self.negative_field = Some(name);
            }
            value.clamp(0, i64::from(u16::MAX)) as u16
        }))
    }

    fn read_u8(&mut self, name: &'static str) -> JsResult<Option<u8>> {
        Ok(self.read(name)?.map(|n| n.min(u16::from(u8::MAX)) as u8))
    }

    fn read_partial(&mut self) -> JsResult<PartialTime> {
        Ok(PartialTime {
            hour: self.read_u8("hour")?,
            microsecond: self.read("microsecond")?,
            millisecond: self.read("millisecond")?,
            minute: self.read_u8("minute")?,
            nanosecond: self.read("nanosecond")?,
            second: self.read_u8("second")?,
        })
    }

    fn validate(&self, overflow: Option<Overflow>) -> JsResult<()> {
        if let Some(field) = self.negative_field && overflow == Some(Overflow::Reject) {
            return Err(temporal_field_error(field));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DateTimeFieldKind {
    Plain,
    Zoned,
    ZonedUpdate,
    RelativeTo,
}

fn date_time_fields<'a>(
    item: &'a Value, calendar: &Calendar, kind: DateTimeFieldKind,
) -> JsResult<(PartialZonedDateTime, PreparedDateFields, TimeFields<'a>)> {
    let mut time_fields = TimeFields::new(item);
    let day = date_field(item, "day")?;
    let mut calendar_fields = CalendarFields { day, ..CalendarFields::new() };
    read_era_fields(item, calendar, &mut calendar_fields)?;
    let hour = time_fields.read_u8("hour")?;
    let microsecond = time_fields.read("microsecond")?;
    let millisecond = time_fields.read("millisecond")?;
    let minute = time_fields.read_u8("minute")?;
    calendar_fields.month = date_field(item, "month")?;
    calendar_fields.month_code = read_month_code(item)?;
    let nanosecond = time_fields.read("nanosecond")?;
    let offset = if kind == DateTimeFieldKind::Plain {
        None
    } else {
        temporal_string_field(item, "offset")?.map(|s| {
            UtcOffset::from_utf8(s.as_bytes()).map_err(map_temporal_err)
        }).transpose()?
    };
    let second = time_fields.read_u8("second")?;
    let timezone = if matches!(kind, DateTimeFieldKind::Zoned | DateTimeFieldKind::RelativeTo) {
        let value = get(item, &Value::text_vec("timeZone".encode_utf16().collect()))?;
        if kind == DateTimeFieldKind::RelativeTo && matches!(value, Value::Undefined) {
            None
        } else {
            Some(parse_tz(&value)?)
        }
    } else {
        None
    };
    let year = f64_opt_prop(item, "year")?;
    let date = PreparedDateFields { fields: calendar_fields, year };
    let fields = ZonedDateTimeFields {
        calendar_fields: CalendarFields::new(),
        time: PartialTime { hour, minute, second, millisecond, microsecond, nanosecond },
        offset,
    };
    Ok((PartialZonedDateTime { fields, timezone, calendar: calendar.clone() }, date, time_fields))
}

fn zoned_options(opts: &Value, default_offset: OffsetDisambiguation) -> JsResult<(Disambiguation, OffsetDisambiguation, Option<Overflow>)> {
    let opts = opt_obj(opts)?;
    Ok((parse_disambiguation(&opts)?, parse_offset_disambiguation(&opts, default_offset)?, parse_overflow(&opts)?))
}

fn to_zoned_date_time(item: &Value, opts: &Value) -> JsResult<ZonedDateTime> {
    if let Value::Temporal(t) = item && let TemporalKind::ZonedDateTime(zdt) = &t.kind {
        zoned_options(opts, OffsetDisambiguation::Reject)?;
        return Ok(zdt.clone());
    }
    let provider = tz_provider();
    if item.is_object() {
        let calendar = calendar_from_bag(item)?;
        let (mut partial, date, time_fields) = date_time_fields(item, &calendar, DateTimeFieldKind::Zoned)?;
        let (disambiguation, offset, overflow) = zoned_options(opts, OffsetDisambiguation::Reject)?;
        partial.fields.calendar_fields = date.resolve(true, true, false)?;
        time_fields.validate(overflow)?;
        return ZonedDateTime::from_partial_with_provider(
            partial, overflow, Some(disambiguation), Some(offset), &provider,
        ).map_err(map_temporal_err);
    }
    let s = string_only_arg(item)?;
    let parsed = ParsedZonedDateTime::from_utf8_with_provider(s.as_bytes(), &provider).map_err(map_temporal_err)?;
    let (disambiguation, offset, _) = zoned_options(opts, OffsetDisambiguation::Reject)?;
    ZonedDateTime::from_parsed_with_provider(parsed, disambiguation, offset, &provider).map_err(map_temporal_err)
}

fn wrap_zoned_date_time(zdt: ZonedDateTime) -> Value {
    wrap_temporal(TemporalKind::ZonedDateTime(zdt), ZDT_INTRINSICS.with(|(p, _)| Value::Object(p.clone())))
}

fn to_year_month(item: &Value, opts: &Value) -> JsResult<PlainYearMonth> {
    if let Value::Temporal(t) = item && let TemporalKind::PlainYearMonth(ym) = &t.kind {
        parse_overflow(&opt_obj(opts)?)?;
        return Ok(ym.clone());
    }
    if item.is_object() {
        let calendar = calendar_from_bag(item)?;
        let fields = prepare_date_fields(item, &calendar, false, true)?;
        let overflow = parse_overflow(&opt_obj(opts)?)?;
        let fields = fields.resolve(false, true, false)?;
        return PlainYearMonth::from_partial(PartialYearMonth { calendar_fields: fields.into(), calendar }, overflow).map_err(map_temporal_err);
    }
    let parsed = ParsedDate::year_month_from_utf8(string_only_arg(item)?.as_bytes()).map_err(map_temporal_err)?;
    parse_overflow(&opt_obj(opts)?)?;
    PlainYearMonth::from_parsed(parsed).map_err(map_temporal_err)
}

fn to_month_day(item: &Value, opts: &Value) -> JsResult<PlainMonthDay> {
    if let Value::Temporal(t) = item && let TemporalKind::PlainMonthDay(md) = &t.kind {
        parse_overflow(&opt_obj(opts)?)?;
        return Ok(md.clone());
    }
    if item.is_object() {
        let calendar = calendar_from_bag(item)?;
        let fields = prepare_date_fields(item, &calendar, true, true)?;
        let overflow = parse_overflow(&opt_obj(opts)?)?;
        let calendar_fields = fields.resolve(true, false, calendar == Calendar::ISO)?;
        return PlainMonthDay::from_partial(PartialDate { calendar_fields, calendar }, overflow).map_err(map_temporal_err);
    }
    let parsed = ParsedDate::month_day_from_utf8(string_only_arg(item)?.as_bytes()).map_err(map_temporal_err)?;
    parse_overflow(&opt_obj(opts)?)?;
    PlainMonthDay::from_parsed(parsed).map_err(map_temporal_err)
}

fn make_zdt_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.ZonedDateTime".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_zdt = |r: Value| -> JsResult<ZonedDateTime> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.ZonedDateTime"))); };
        let TemporalKind::ZonedDateTime(z) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.ZonedDateTime"))); };
        Ok(z.clone())
    };
    install_getter(&mut proto, "calendarId", move |r| Ok(Value::text_vec(get_zdt(r)?.calendar().identifier().encode_utf16().collect())));
    install_getter(&mut proto, "era", move |r| {
        Ok(get_zdt(r)?.era().map_or(Value::Undefined, |era| Value::text_vec(era.as_str().encode_utf16().collect())))
    });
    install_getter(&mut proto, "eraYear", move |r| {
        Ok(get_zdt(r)?.era_year().map_or(Value::Undefined, |year| Value::Number(f64::from(year))))
    });
    install_getter(&mut proto, "timeZoneId", move |r| {
        let id = get_zdt(r)?.time_zone().identifier_with_provider(&tz_provider()).map_err(map_temporal_err)?;
        Ok(Value::text_vec(id.encode_utf16().collect()))
    });
    install_getter(&mut proto, "epochMilliseconds", move |r| Ok(Value::Number(get_zdt(r)?.epoch_milliseconds() as f64)));
    install_getter(&mut proto, "epochNanoseconds", move |r| {
        let ns = get_zdt(r)?.epoch_nanoseconds().as_i128();
        Ok(Value::BigInt(Rc::new(ns.to_string().parse().unwrap())))
    });
    install_getter(&mut proto, "year", move |r| Ok(Value::Number(get_zdt(r)?.year() as f64)));
    install_getter(&mut proto, "month", move |r| Ok(Value::Number(get_zdt(r)?.month() as f64)));
    install_getter(&mut proto, "monthCode", move |r| Ok(Value::text_vec(get_zdt(r)?.month_code().as_str().encode_utf16().collect())));
    install_getter(&mut proto, "day", move |r| Ok(Value::Number(get_zdt(r)?.day() as f64)));
    install_getter(&mut proto, "dayOfWeek", move |r| Ok(Value::Number(get_zdt(r)?.day_of_week() as f64)));
    install_getter(&mut proto, "dayOfYear", move |r| Ok(Value::Number(get_zdt(r)?.day_of_year() as f64)));
    install_getter(&mut proto, "weekOfYear", move |r| Ok(get_zdt(r)?.week_of_year().map_or(Value::Undefined, |w| Value::Number(w as f64))));
    install_getter(&mut proto, "yearOfWeek", move |r| Ok(get_zdt(r)?.year_of_week().map_or(Value::Undefined, |y| Value::Number(y as f64))));
    install_getter(&mut proto, "daysInWeek", move |r| Ok(Value::Number(get_zdt(r)?.days_in_week() as f64)));
    install_getter(&mut proto, "daysInMonth", move |r| Ok(Value::Number(get_zdt(r)?.days_in_month() as f64)));
    install_getter(&mut proto, "daysInYear", move |r| Ok(Value::Number(get_zdt(r)?.days_in_year() as f64)));
    install_getter(&mut proto, "monthsInYear", move |r| Ok(Value::Number(get_zdt(r)?.months_in_year() as f64)));
    install_getter(&mut proto, "inLeapYear", move |r| Ok(Value::Bool(get_zdt(r)?.in_leap_year())));
    install_getter(&mut proto, "hour", move |r| Ok(Value::Number(get_zdt(r)?.hour() as f64)));
    install_getter(&mut proto, "minute", move |r| Ok(Value::Number(get_zdt(r)?.minute() as f64)));
    install_getter(&mut proto, "second", move |r| Ok(Value::Number(get_zdt(r)?.second() as f64)));
    install_getter(&mut proto, "millisecond", move |r| Ok(Value::Number(get_zdt(r)?.millisecond() as f64)));
    install_getter(&mut proto, "microsecond", move |r| Ok(Value::Number(get_zdt(r)?.microsecond() as f64)));
    install_getter(&mut proto, "nanosecond", move |r| Ok(Value::Number(get_zdt(r)?.nanosecond() as f64)));
    install_getter(&mut proto, "offset", move |r| Ok(Value::text_vec(get_zdt(r)?.offset().encode_utf16().collect())));
    install_getter(&mut proto, "offsetNanoseconds", move |r| Ok(Value::Number(get_zdt(r)?.offset_nanoseconds() as f64)));
    install_getter(&mut proto, "hoursInDay", move |r| {
        Ok(Value::Number(get_zdt(r)?.hours_in_day_with_provider(&tz_provider()).map_err(map_temporal_err)?))
    });
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let (ts, cal, offset, tz) = parse_to_string_options(&opt_obj(&argument(args, 0))?, StringOptionsKind::ZonedDateTime)?;
        let s = zdt.to_ixdtf_string_with_provider(offset, tz, cal, ts, &tz_provider()).map_err(map_temporal_err)?;
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_zdt(r)?.to_ixdtf_string_with_provider(DisplayOffset::Auto, DisplayTimeZone::Auto, DisplayCalendar::Auto, ToStringRoundingOptions::default(), &tz_provider()).map_err(map_temporal_err)?;
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("equals"), Value::compiled_function(false, move |r, _, args| {
        let a = get_zdt(r)?;
        let b = to_zoned_date_time(&argument(args, 0), &Value::Undefined)?;
        Ok(Value::Bool(a.equals_with_provider(&b, &tz_provider()).map_err(map_temporal_err)?))
    }).with_builtin_signature("equals", 1));
    proto.insert_hidden(js_text("with"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let item = argument(args, 0);
        require_partial_temporal(&item)?;
        let (mut partial, date, time_fields) = date_time_fields(&item, zdt.calendar(), DateTimeFieldKind::ZonedUpdate)?;
        partial.fields.calendar_fields = date.resolve(false, false, false)?;
        if partial.fields.is_empty() {
            return Err(JsError::Thrown(Value::error("TypeError", "At least one Temporal field is required")));
        }
        let (disambiguation, offset, overflow) = zoned_options(&argument(args, 1), OffsetDisambiguation::Prefer)?;
        time_fields.validate(overflow)?;
        let next = zdt.with_with_provider(partial.fields, Some(disambiguation), Some(offset), overflow, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("with", 1));
    proto.insert_hidden(js_text("withTimeZone"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let tz = parse_tz(&argument(args, 0))?;
        let next = zdt.with_time_zone_with_provider(tz, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("withTimeZone", 1));
    proto.insert_hidden(js_text("withCalendar"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let cal = temporal_calendar(&argument(args, 0))?;
        let next = zdt.with_calendar(cal);
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("withCalendar", 1));
    proto.insert_hidden(js_text("withPlainTime"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let pt = if args.is_empty() || matches!(args[0], Value::Undefined) { None } else { Some(to_plain_time(&args[0])?) };
        let next = zdt.with_plain_time_and_provider(pt, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("withPlainTime", 0));
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = zdt.add_with_provider(&d, overflow, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("subtract"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = zdt.subtract_with_provider(&d, overflow, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("subtract", 1));
    proto.insert_hidden(js_text("until"), Value::compiled_function(false, move |r, _, args| {
        let a = get_zdt(r)?;
        let b = to_zoned_date_time(&argument(args, 0), &Value::Undefined)?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.until_with_provider(&b, ds, &tz_provider()).map_err(map_temporal_err)?))
    }).with_builtin_signature("until", 1));
    proto.insert_hidden(js_text("since"), Value::compiled_function(false, move |r, _, args| {
        let a = get_zdt(r)?;
        let b = to_zoned_date_time(&argument(args, 0), &Value::Undefined)?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.since_with_provider(&b, ds, &tz_provider()).map_err(map_temporal_err)?))
    }).with_builtin_signature("since", 1));
    proto.insert_hidden(js_text("round"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let (ro, _) = parse_round_options(&argument(args, 0), false)?;
        let next = zdt.round_with_provider(ro, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("round", 1));
    proto.insert_hidden(js_text("startOfDay"), Value::compiled_function(false, move |r, _, _| {
        let next = get_zdt(r)?.start_of_day_with_provider(&tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_zoned_date_time(next))
    }).with_builtin_signature("startOfDay", 0));
    proto.insert_hidden(js_text("getTimeZoneTransition"), Value::compiled_function(false, move |r, _, args| {
        let zdt = get_zdt(r)?;
        let arg = argument(args, 0);
        let direction = if let Value::Text(_) = arg {
            string_only_arg(&arg)?
        } else {
            let opts = opt_obj(&arg)?.ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Direction is required")))?;
            opt_str_prop(&opts, "direction")?.ok_or_else(|| JsError::Thrown(Value::error("RangeError", "Direction is required")))?
        };
        let direction = direction.parse::<TransitionDirection>()
            .map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid transition direction")))?;
        let next = zdt.get_time_zone_transition_with_provider(direction, &tz_provider()).map_err(map_temporal_err)?;
        Ok(next.map_or(Value::Null, wrap_zoned_date_time))
    }).with_builtin_signature("getTimeZoneTransition", 1));
    proto.insert_hidden(js_text("toInstant"), Value::compiled_function(false, move |r, _, _| {
        let inst = get_zdt(r)?.to_instant();
        Ok(wrap_temporal(TemporalKind::Instant(inst), INSTANT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toInstant", 0));
    proto.insert_hidden(js_text("toPlainDate"), Value::compiled_function(false, move |r, _, _| {
        let pd = get_zdt(r)?.to_plain_date();
        Ok(wrap_temporal(TemporalKind::PlainDate(pd), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainDate", 0));
    proto.insert_hidden(js_text("toPlainTime"), Value::compiled_function(false, move |r, _, _| {
        let pt = get_zdt(r)?.to_plain_time();
        Ok(wrap_temporal(TemporalKind::PlainTime(pt), PLAIN_TIME_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainTime", 0));
    proto.insert_hidden(js_text("toPlainDateTime"), Value::compiled_function(false, move |r, _, _| {
        let pdt = get_zdt(r)?.to_plain_date_time();
        Ok(wrap_temporal(TemporalKind::PlainDateTime(pdt), PLAIN_DT_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainDateTime", 0));
    proto.insert_hidden(js_text("toPlainYearMonth"), Value::compiled_function(false, move |r, _, _| {
        let ym = get_zdt(r)?.to_plain_date().to_plain_year_month().map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainYearMonth(ym), PLAIN_YM_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainYearMonth", 0));
    proto.insert_hidden(js_text("toPlainMonthDay"), Value::compiled_function(false, move |r, _, _| {
        let md = get_zdt(r)?.to_plain_date().to_plain_month_day().map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainMonthDay(md), PLAIN_MD_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainMonthDay", 0));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.ZonedDateTime cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.ZonedDateTime requires 'new'"))); }
        let ns = epoch_nanoseconds_arg(argument(args, 0))?;
        EpochNanoseconds(ns).check_validity().map_err(|_| temporal_field_error("epochNanoseconds"))?;
        let tz = string_only_arg(&argument(args, 1))?;
        let tz = TimeZone::try_from_identifier_str_with_provider(&tz, &tz_provider()).map_err(map_temporal_err)?;
        let cal = iso_calendar_arg(&argument(args, 2))?;
        let zdt = ZonedDateTime::try_new_with_provider(ns, tz, cal, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::ZonedDateTime(zdt), new_target_prototype(&new_target, &ZDT_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("ZonedDateTime", 2);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let zdt = to_zoned_date_time(&argument(args, 0), &argument(args, 1))?;
            Ok(wrap_zoned_date_time(zdt))
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("compare"), Value::compiled_function(false, |_, _, args| {
            let a = to_zoned_date_time(&argument(args, 0), &Value::Undefined)?;
            let b = to_zoned_date_time(&argument(args, 1), &Value::Undefined)?;
            Ok(Value::Number(match a.epoch_nanoseconds().cmp(&b.epoch_nanoseconds()) {
                std::cmp::Ordering::Less => -1.0,
                std::cmp::Ordering::Equal => 0.0,
                std::cmp::Ordering::Greater => 1.0,
            }))
        }).with_builtin_signature("compare", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_plain_ym_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.PlainYearMonth".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_ym = |r: Value| -> JsResult<PlainYearMonth> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainYearMonth"))); };
        let TemporalKind::PlainYearMonth(ym) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainYearMonth"))); };
        Ok(ym.clone())
    };
    install_getter(&mut proto, "calendarId", move |r| Ok(Value::text_vec(get_ym(r)?.calendar().identifier().encode_utf16().collect())));
    install_getter(&mut proto, "era", move |r| {
        Ok(get_ym(r)?.era().map_or(Value::Undefined, |era| Value::text_vec(era.as_str().encode_utf16().collect())))
    });
    install_getter(&mut proto, "eraYear", move |r| {
        Ok(get_ym(r)?.era_year().map_or(Value::Undefined, |year| Value::Number(f64::from(year))))
    });
    install_getter(&mut proto, "year", move |r| Ok(Value::Number(get_ym(r)?.year() as f64)));
    install_getter(&mut proto, "month", move |r| Ok(Value::Number(get_ym(r)?.month() as f64)));
    install_getter(&mut proto, "monthCode", move |r| Ok(Value::text_vec(get_ym(r)?.month_code().as_str().encode_utf16().collect())));
    install_getter(&mut proto, "daysInMonth", move |r| Ok(Value::Number(get_ym(r)?.days_in_month() as f64)));
    install_getter(&mut proto, "daysInYear", move |r| Ok(Value::Number(get_ym(r)?.days_in_year() as f64)));
    install_getter(&mut proto, "monthsInYear", move |r| Ok(Value::Number(get_ym(r)?.months_in_year() as f64)));
    install_getter(&mut proto, "inLeapYear", move |r| Ok(Value::Bool(get_ym(r)?.in_leap_year())));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let ym = get_ym(r)?;
        let cal = parse_calendar_display(&opt_obj(&argument(args, 0))?)?;
        let s = ym.to_ixdtf_string(cal);
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_ym(r)?.to_ixdtf_string(DisplayCalendar::Auto);
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("equals"), Value::compiled_function(false, move |r, _, args| {
        let a = get_ym(r)?;
        let b = to_year_month(&argument(args, 0), &Value::Undefined)?;
        Ok(Value::Bool(a == b))
    }).with_builtin_signature("equals", 1));
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, move |r, _, args| {
        let ym = get_ym(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?.unwrap_or(Overflow::Constrain);
        let next = ym.add(&d, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainYearMonth(next), PLAIN_YM_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("subtract"), Value::compiled_function(false, move |r, _, args| {
        let ym = get_ym(r)?;
        let d = to_duration(&argument(args, 0))?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?.unwrap_or(Overflow::Constrain);
        let next = ym.subtract(&d, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainYearMonth(next), PLAIN_YM_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("subtract", 1));
    proto.insert_hidden(js_text("until"), Value::compiled_function(false, move |r, _, args| {
        let a = get_ym(r)?;
        let b = to_year_month(&argument(args, 0), &Value::Undefined)?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.until(&b, ds).map_err(map_temporal_err)?))
    }).with_builtin_signature("until", 1));
    proto.insert_hidden(js_text("since"), Value::compiled_function(false, move |r, _, args| {
        let a = get_ym(r)?;
        let b = to_year_month(&argument(args, 0), &Value::Undefined)?;
        let ds = parse_diff_settings(&opt_obj(&argument(args, 1))?)?;
        Ok(wrap_duration(a.since(&b, ds).map_err(map_temporal_err)?))
    }).with_builtin_signature("since", 1));
    proto.insert_hidden(js_text("with"), Value::compiled_function(false, move |r, _, args| {
        let ym = get_ym(r)?;
        let item = argument(args, 0);
        require_partial_temporal(&item)?;
        let fields = prepare_date_fields(&item, ym.calendar(), false, true)?.resolve(false, false, false)?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = ym.with(fields.into(), overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainYearMonth(next), PLAIN_YM_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("with", 1));
    proto.insert_hidden(js_text("toPlainDate"), Value::compiled_function(false, move |r, _, args| {
        let ym = get_ym(r)?;
        let item = argument(args, 0);
        if !item.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "PlainYearMonth.prototype.toPlainDate requires an object")));
        }
        let fields = CalendarFields { day: date_field(&item, "day")?, ..CalendarFields::new() };
        let pd = ym.to_plain_date(Some(fields)).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDate(pd), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainDate", 1));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainYearMonth cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainYearMonth requires 'new'"))); }
        let y = constructor_integer(&argument(args, 0), "year")?;
        let m = constructor_integer(&argument(args, 1), "month")?;
        let cal = iso_calendar_arg(&argument(args, 2))?;
        let reference_day = match argument(args, 3) {
            Value::Undefined => None,
            value => Some(constructor_integer(&value, "referenceISODay")?),
        };
        let ym = PlainYearMonth::new_with_overflow(y, m, reference_day, cal, Overflow::Reject).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainYearMonth(ym), new_target_prototype(&new_target, &PLAIN_YM_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("PlainYearMonth", 2);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let ym = to_year_month(&argument(args, 0), &argument(args, 1))?;
            Ok(wrap_temporal(TemporalKind::PlainYearMonth(ym), PLAIN_YM_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("compare"), Value::compiled_function(false, |_, _, args| {
            let a = to_year_month(&argument(args, 0), &Value::Undefined)?;
            let b = to_year_month(&argument(args, 1), &Value::Undefined)?;
            Ok(Value::Number(match a.compare_iso(&b) { std::cmp::Ordering::Less => -1.0, std::cmp::Ordering::Equal => 0.0, std::cmp::Ordering::Greater => 1.0 }))
        }).with_builtin_signature("compare", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_plain_md_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.PlainMonthDay".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_md = |r: Value| -> JsResult<PlainMonthDay> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainMonthDay"))); };
        let TemporalKind::PlainMonthDay(md) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainMonthDay"))); };
        Ok(md.clone())
    };
    install_getter(&mut proto, "calendarId", move |r| Ok(Value::text_vec(get_md(r)?.calendar().identifier().encode_utf16().collect())));
    install_getter(&mut proto, "monthCode", move |r| Ok(Value::text_vec(get_md(r)?.month_code().as_str().encode_utf16().collect())));
    install_getter(&mut proto, "day", move |r| Ok(Value::Number(get_md(r)?.day() as f64)));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let md = get_md(r)?;
        let cal = parse_calendar_display(&opt_obj(&argument(args, 0))?)?;
        let s = md.to_ixdtf_string(cal);
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_md(r)?.to_ixdtf_string(DisplayCalendar::Auto);
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("equals"), Value::compiled_function(false, move |r, _, args| {
        let a = get_md(r)?;
        let b = to_month_day(&argument(args, 0), &Value::Undefined)?;
        Ok(Value::Bool(a == b))
    }).with_builtin_signature("equals", 1));
    proto.insert_hidden(js_text("with"), Value::compiled_function(false, move |r, _, args| {
        let md = get_md(r)?;
        let item = argument(args, 0);
        require_partial_temporal(&item)?;
        let fields = prepare_date_fields(&item, md.calendar(), true, true)?.resolve(false, false, false)?;
        let overflow = parse_overflow(&opt_obj(&argument(args, 1))?)?;
        let next = md.with(fields, overflow).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainMonthDay(next), PLAIN_MD_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("with", 1));
    proto.insert_hidden(js_text("toPlainDate"), Value::compiled_function(false, move |r, _, args| {
        let md = get_md(r)?;
        let item = argument(args, 0);
        if !item.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "PlainMonthDay.prototype.toPlainDate requires an object")));
        }
        let fields = prepare_date_fields(&item, md.calendar(), false, false)?.resolve(false, false, false)?;
        let pd = md.to_plain_date(Some(fields)).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainDate(pd), PLAIN_DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
    }).with_builtin_signature("toPlainDate", 1));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainMonthDay cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.PlainMonthDay requires 'new'"))); }
        let m = constructor_integer(&argument(args, 0), "month")?;
        let d = constructor_integer(&argument(args, 1), "day")?;
        let cal = iso_calendar_arg(&argument(args, 2))?;
        let reference_year = match argument(args, 3) {
            Value::Undefined => None,
            value => Some(constructor_integer(&value, "referenceISOYear")?),
        };
        let md = PlainMonthDay::new_with_overflow(m, d, cal, Overflow::Reject, reference_year).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::PlainMonthDay(md), new_target_prototype(&new_target, &PLAIN_MD_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("PlainMonthDay", 2);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let md = to_month_day(&argument(args, 0), &argument(args, 1))?;
            Ok(wrap_temporal(TemporalKind::PlainMonthDay(md), PLAIN_MD_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_duration_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.Duration".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let get_dur = |r: Value| -> JsResult<Duration> {
        let Value::Temporal(t) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.Duration"))); };
        let TemporalKind::Duration(d) = &t.kind else { return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.Duration"))); };
        Ok(*d)
    };
    install_getter(&mut proto, "years", move |r| Ok(Value::Number(get_dur(r)?.years() as f64)));
    install_getter(&mut proto, "months", move |r| Ok(Value::Number(get_dur(r)?.months() as f64)));
    install_getter(&mut proto, "weeks", move |r| Ok(Value::Number(get_dur(r)?.weeks() as f64)));
    install_getter(&mut proto, "days", move |r| Ok(Value::Number(get_dur(r)?.days() as f64)));
    install_getter(&mut proto, "hours", move |r| Ok(Value::Number(get_dur(r)?.hours() as f64)));
    install_getter(&mut proto, "minutes", move |r| Ok(Value::Number(get_dur(r)?.minutes() as f64)));
    install_getter(&mut proto, "seconds", move |r| Ok(Value::Number(get_dur(r)?.seconds() as f64)));
    install_getter(&mut proto, "milliseconds", move |r| Ok(Value::Number(get_dur(r)?.milliseconds() as f64)));
    install_getter(&mut proto, "microseconds", move |r| Ok(Value::Number(get_dur(r)?.microseconds() as f64)));
    install_getter(&mut proto, "nanoseconds", move |r| Ok(Value::Number(get_dur(r)?.nanoseconds() as f64)));
    install_getter(&mut proto, "sign", move |r| Ok(Value::Number(get_dur(r)?.sign() as i8 as f64)));
    install_getter(&mut proto, "blank", move |r| Ok(Value::Bool(get_dur(r)?.is_zero())));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, move |r, _, args| {
        let dur = get_dur(r)?;
        let (ts, _, _, _) = parse_to_string_options(&opt_obj(&argument(args, 0))?, StringOptionsKind::Time)?;
        let s = dur.as_temporal_string(ts).map_err(map_temporal_err)?;
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    for name in ["toJSON", "toLocaleString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let s = get_dur(r)?.as_temporal_string(ToStringRoundingOptions::default()).map_err(map_temporal_err)?;
            Ok(Value::text_vec(s.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("negated"), Value::compiled_function(false, move |r, _, _| {
        Ok(wrap_duration(get_dur(r)?.negated()))
    }).with_builtin_signature("negated", 0));
    proto.insert_hidden(js_text("abs"), Value::compiled_function(false, move |r, _, _| {
        Ok(wrap_duration(get_dur(r)?.abs()))
    }).with_builtin_signature("abs", 0));
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, move |r, _, args| {
        let next = get_dur(r)?.add(&to_duration(&argument(args, 0))?).map_err(map_temporal_err)?;
        Ok(wrap_duration(next))
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("subtract"), Value::compiled_function(false, move |r, _, args| {
        let next = get_dur(r)?.subtract(&to_duration(&argument(args, 0))?).map_err(map_temporal_err)?;
        Ok(wrap_duration(next))
    }).with_builtin_signature("subtract", 1));
    proto.insert_hidden(js_text("with"), Value::compiled_function(false, move |r, _, args| {
        let cur = get_dur(r)?;
        let item = argument(args, 0);
        if !item.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Duration.prototype.with requires an object")));
        }
        let fields = duration_fields(&item)?;
        require_duration_fields(&fields)?;
        let p = PartialDuration {
            years: fields.years.or(Some(cur.years())),
            months: fields.months.or(Some(cur.months())),
            weeks: fields.weeks.or(Some(cur.weeks())),
            days: fields.days.or(Some(cur.days())),
            hours: fields.hours.or(Some(cur.hours())),
            minutes: fields.minutes.or(Some(cur.minutes())),
            seconds: fields.seconds.or(Some(cur.seconds())),
            milliseconds: fields.milliseconds.or(Some(cur.milliseconds())),
            microseconds: fields.microseconds.or(Some(cur.microseconds())),
            nanoseconds: fields.nanoseconds.or(Some(cur.nanoseconds())),
        };
        Ok(wrap_duration(Duration::from_partial_duration(p).map_err(map_temporal_err)?))
    }).with_builtin_signature("with", 1));
    proto.insert_hidden(js_text("round"), Value::compiled_function(false, move |r, _, args| {
        let arg0 = argument(args, 0);
        let dur = get_dur(r)?;
        let (ro, rel) = parse_round_options(&arg0, true)?;
        let next = dur.round_with_provider(ro, rel, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_duration(next))
    }).with_builtin_signature("round", 1));
    proto.insert_hidden(js_text("total"), Value::compiled_function(false, move |r, _, args| {
        let dur = get_dur(r)?;
        let arg0 = argument(args, 0);
        let (unit, rel) = if matches!(arg0, Value::Text(_)) {
            (string_only_arg(&arg0)?.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid unit")))?, None)
        } else {
            let Some(o) = opt_obj(&arg0)? else {
                return Err(JsError::Thrown(Value::error("TypeError", "Duration.prototype.total requires options")));
            };
            let rel = parse_relative_to(&Some(o.clone()))?;
            let Some(u) = opt_str_prop(&o, "unit")? else {
                return Err(JsError::Thrown(Value::error("RangeError", "unit option is required")));
            };
            (u.parse::<Unit>().map_err(|_| JsError::Thrown(Value::error("RangeError", "Invalid unit")))?, rel)
        };
        let total = dur.total_with_provider(unit, rel, &tz_provider()).map_err(map_temporal_err)?;
        Ok(Value::Number(total.as_inner()))
    }).with_builtin_signature("total", 1));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Temporal.Duration cannot be converted to a primitive value")))
    }).with_builtin_signature("valueOf", 0));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.Duration requires 'new'"))); }
        let arg = |i, name| -> JsResult<f64> {
            let value = argument(args, i);
            if matches!(value, Value::Undefined) {
                return Ok(0.0);
            }
            duration_integer(to_number(&value)?, name)
        };
        let dur = Duration::new(
            arg(0, "years")? as i64,
            arg(1, "months")? as i64,
            arg(2, "weeks")? as i64,
            arg(3, "days")? as i64,
            arg(4, "hours")? as i64,
            arg(5, "minutes")? as i64,
            arg(6, "seconds")? as i64,
            arg(7, "milliseconds")? as i64,
            arg(8, "microseconds")? as i128,
            arg(9, "nanoseconds")? as i128,
        ).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::Duration(dur), new_target_prototype(&new_target, &DURATION_INTRINSICS)?))
    }).with_self_allocating_constructor().with_builtin_signature("Duration", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let dur = to_duration(&argument(args, 0))?;
            Ok(wrap_temporal(TemporalKind::Duration(dur), DURATION_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("compare"), Value::compiled_function(false, |_, _, args| {
            let one = to_duration(&argument(args, 0))?;
            let two = to_duration(&argument(args, 1))?;
            let relative_to = parse_relative_to(&opt_obj(&argument(args, 2))?)?;
            let ordering = one.compare_with_provider(&two, relative_to, &tz_provider()).map_err(map_temporal_err)?;
            Ok(Value::Number(ordering as i8 as f64))
        }).with_builtin_signature("compare", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_temporal_object() -> Value {
    let obj = Value::object();
    if let Value::Object(s) = &obj {
        let mut s = s.borrow_mut();
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG, Value::text_vec("Temporal".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        s.insert_hidden(js_text("Now"), make_now_object());
        s.insert_hidden(js_text("Instant"), INSTANT_INTRINSICS.with(|(_, c)| c.clone()));
        s.insert_hidden(js_text("PlainDate"), PLAIN_DATE_INTRINSICS.with(|(_, c)| c.clone()));
        s.insert_hidden(js_text("PlainTime"), PLAIN_TIME_INTRINSICS.with(|(_, c)| c.clone()));
        s.insert_hidden(js_text("PlainDateTime"), PLAIN_DT_INTRINSICS.with(|(_, c)| c.clone()));
        s.insert_hidden(js_text("ZonedDateTime"), ZDT_INTRINSICS.with(|(_, c)| c.clone()));
        s.insert_hidden(js_text("PlainYearMonth"), PLAIN_YM_INTRINSICS.with(|(_, c)| c.clone()));
        s.insert_hidden(js_text("PlainMonthDay"), PLAIN_MD_INTRINSICS.with(|(_, c)| c.clone()));
        s.insert_hidden(js_text("Duration"), DURATION_INTRINSICS.with(|(_, c)| c.clone()));
    }
    obj
}
