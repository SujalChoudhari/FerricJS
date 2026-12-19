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

pub(super) fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

pub(super) fn map_temporal_err(err: TemporalError) -> JsError {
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

pub(super) fn tz_provider() -> NormalizerAndResolver<CompiledNormalizer, UtcOnlyResolver> {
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
    pub(super) static TEMPORAL_OBJ: Value = make_temporal_object();
    pub(super) static INSTANT_INTRINSICS: (ObjectHandle, Value) = make_instant_intrinsics();
    pub(super) static PLAIN_DATE_INTRINSICS: (ObjectHandle, Value) = make_plain_date_intrinsics();
    pub(super) static PLAIN_TIME_INTRINSICS: (ObjectHandle, Value) = make_plain_time_intrinsics();
    pub(super) static PLAIN_DT_INTRINSICS: (ObjectHandle, Value) = make_plain_dt_intrinsics();
    pub(super) static ZDT_INTRINSICS: (ObjectHandle, Value) = make_zdt_intrinsics();
    pub(super) static PLAIN_YM_INTRINSICS: (ObjectHandle, Value) = make_plain_ym_intrinsics();
    pub(super) static PLAIN_MD_INTRINSICS: (ObjectHandle, Value) = make_plain_md_intrinsics();
    pub(super) static DURATION_INTRINSICS: (ObjectHandle, Value) = make_duration_intrinsics();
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

pub(super) fn wrap_temporal(kind: TemporalKind, proto: Value) -> Value {
    Value::Temporal(Rc::new(TemporalData {
        kind,
        properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
    }))
}

pub(super) fn new_target_prototype(new_target: &Value, default: &'static std::thread::LocalKey<(ObjectHandle, Value)>) -> JsResult<Value> {
    let proto = get(new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
    Ok(if proto.is_object() {
        proto
    } else {
        default.with(|(proto, _)| Value::Object(proto.clone()))
    })
}

pub(super) fn install_getter(proto: &mut ObjectStorage, name: &str, f: impl Fn(Value) -> JsResult<Value> + 'static) {
    let getter = Value::compiled_function(false, move |r, _, _| f(r))
        .with_builtin_signature(&format!("get {name}"), 0);
    proto.define_accessor(
        js_text(name),
        super::Accessor { getter, setter: Value::Undefined },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
}


mod duration;
mod instant;
mod options;
mod plain_date_time;
mod zoned_date_time;

use duration::*;
use instant::*;
use options::*;
use plain_date_time::*;
use zoned_date_time::*;
