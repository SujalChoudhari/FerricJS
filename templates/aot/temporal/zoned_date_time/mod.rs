use crate::runtime::*;
use crate::runtime::temporal::*;


pub(in crate::runtime::temporal) fn date_year(item: &Value, name: &str) -> JsResult<Option<i32>> {
    i64_opt_prop(item, name)?.map(|value| {
        i32::try_from(value).map_err(|_| temporal_field_error(name))
    }).transpose()
}

pub(in crate::runtime::temporal) fn temporal_calendar_slot(value: &Value) -> Option<&Calendar> {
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

pub(in crate::runtime::temporal) fn temporal_calendar(value: &Value) -> JsResult<Calendar> {
    if let Some(calendar) = temporal_calendar_slot(value) {
        return Ok(calendar.clone());
    }
    string_only_arg(value)?.parse().map_err(map_temporal_err)
}

pub(in crate::runtime::temporal) fn calendar_from_bag(item: &Value) -> JsResult<Calendar> {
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

pub(in crate::runtime::temporal) fn iso_calendar_arg(value: &Value) -> JsResult<Calendar> {
    if matches!(value, Value::Undefined) {
        return Ok(Calendar::ISO);
    }
    Calendar::try_from_utf8(string_only_arg(value)?.as_bytes()).map_err(map_temporal_err)
}

pub(in crate::runtime::temporal) fn require_partial_temporal(item: &Value) -> JsResult<()> {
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

pub(in crate::runtime::temporal) fn temporal_string_field(item: &Value, name: &str) -> JsResult<Option<String>> {
    let value = get(item, &Value::text_vec(name.encode_utf16().collect()))?;
    if matches!(value, Value::Undefined) {
        return Ok(None);
    }
    string_only_arg(&to_primitive(value, Some("string"))?).map(Some)
}

pub(in crate::runtime::temporal) fn read_era_fields(item: &Value, calendar: &Calendar, fields: &mut CalendarFields) -> JsResult<()> {
    if calendar != &Calendar::ISO {
        fields.era = opt_str_prop(item, "era")?.map(|era| {
            era.parse().map_err(|_| temporal_field_error("era"))
        }).transpose()?;
        fields.era_year = date_year(item, "eraYear")?;
    }
    Ok(())
}

pub(in crate::runtime::temporal) fn read_month_code(item: &Value) -> JsResult<Option<temporal_rs::MonthCode>> {
    temporal_string_field(item, "monthCode")?.map(|code| {
        code.parse().map_err(|_| temporal_field_error("monthCode"))
    }).transpose()
}

pub(in crate::runtime::temporal) fn require_date_fields(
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

pub(in crate::runtime::temporal) struct PreparedDateFields {
    pub(in crate::runtime::temporal) fields: CalendarFields,
    pub(in crate::runtime::temporal) year: Option<f64>,
}

impl PreparedDateFields {
    pub(in crate::runtime::temporal) fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.year.is_none()
    }

    pub(in crate::runtime::temporal) fn resolve(self, require_day: bool, require_year: bool, iso_month_day: bool) -> JsResult<CalendarFields> {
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

pub(in crate::runtime::temporal) fn prepare_date_fields(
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

pub(in crate::runtime::temporal) struct TimeFields<'a> {
    pub(in crate::runtime::temporal) item: &'a Value,
    pub(in crate::runtime::temporal) negative_field: Option<&'static str>,
}

impl<'a> TimeFields<'a> {
    pub(in crate::runtime::temporal) fn new(item: &'a Value) -> Self {
        Self { item, negative_field: None }
    }

    pub(in crate::runtime::temporal) fn read(&mut self, name: &'static str) -> JsResult<Option<u16>> {
        Ok(i64_opt_prop(self.item, name)?.map(|value| {
            if value < 0 && self.negative_field.is_none() {
                self.negative_field = Some(name);
            }
            value.clamp(0, i64::from(u16::MAX)) as u16
        }))
    }

    pub(in crate::runtime::temporal) fn read_u8(&mut self, name: &'static str) -> JsResult<Option<u8>> {
        Ok(self.read(name)?.map(|n| n.min(u16::from(u8::MAX)) as u8))
    }

    pub(in crate::runtime::temporal) fn read_partial(&mut self) -> JsResult<PartialTime> {
        Ok(PartialTime {
            hour: self.read_u8("hour")?,
            microsecond: self.read("microsecond")?,
            millisecond: self.read("millisecond")?,
            minute: self.read_u8("minute")?,
            nanosecond: self.read("nanosecond")?,
            second: self.read_u8("second")?,
        })
    }

    pub(in crate::runtime::temporal) fn validate(&self, overflow: Option<Overflow>) -> JsResult<()> {
        if let Some(field) = self.negative_field && overflow == Some(Overflow::Reject) {
            return Err(temporal_field_error(field));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime::temporal) enum DateTimeFieldKind {
    Plain,
    Zoned,
    ZonedUpdate,
    RelativeTo,
}

pub(in crate::runtime::temporal) fn date_time_fields<'a>(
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

pub(in crate::runtime::temporal) fn zoned_options(opts: &Value, default_offset: OffsetDisambiguation) -> JsResult<(Disambiguation, OffsetDisambiguation, Option<Overflow>)> {
    let opts = opt_obj(opts)?;
    Ok((parse_disambiguation(&opts)?, parse_offset_disambiguation(&opts, default_offset)?, parse_overflow(&opts)?))
}

pub(in crate::runtime::temporal) fn to_zoned_date_time(item: &Value, opts: &Value) -> JsResult<ZonedDateTime> {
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

pub(in crate::runtime::temporal) fn wrap_zoned_date_time(zdt: ZonedDateTime) -> Value {
    wrap_temporal(TemporalKind::ZonedDateTime(zdt), ZDT_INTRINSICS.with(|(p, _)| Value::Object(p.clone())))
}

pub(in crate::runtime::temporal) fn to_year_month(item: &Value, opts: &Value) -> JsResult<PlainYearMonth> {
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

pub(in crate::runtime::temporal) fn to_month_day(item: &Value, opts: &Value) -> JsResult<PlainMonthDay> {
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


mod ym_md;
mod zdt;
pub(in crate::runtime::temporal) use ym_md::*;
pub(in crate::runtime::temporal) use zdt::*;
