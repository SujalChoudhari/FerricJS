use super::*;

pub(super) fn date_year(item: &Value, name: &str) -> JsResult<Option<i32>> {
    i64_opt_prop(item, name)?.map(|value| {
        i32::try_from(value).map_err(|_| temporal_field_error(name))
    }).transpose()
}

pub(super) fn temporal_calendar_slot(value: &Value) -> Option<&Calendar> {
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

pub(super) fn temporal_calendar(value: &Value) -> JsResult<Calendar> {
    if let Some(calendar) = temporal_calendar_slot(value) {
        return Ok(calendar.clone());
    }
    string_only_arg(value)?.parse().map_err(map_temporal_err)
}

pub(super) fn calendar_from_bag(item: &Value) -> JsResult<Calendar> {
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

pub(super) fn iso_calendar_arg(value: &Value) -> JsResult<Calendar> {
    if matches!(value, Value::Undefined) {
        return Ok(Calendar::ISO);
    }
    Calendar::try_from_utf8(string_only_arg(value)?.as_bytes()).map_err(map_temporal_err)
}

pub(super) fn require_partial_temporal(item: &Value) -> JsResult<()> {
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

pub(super) fn temporal_string_field(item: &Value, name: &str) -> JsResult<Option<String>> {
    let value = get(item, &Value::text_vec(name.encode_utf16().collect()))?;
    if matches!(value, Value::Undefined) {
        return Ok(None);
    }
    string_only_arg(&to_primitive(value, Some("string"))?).map(Some)
}

pub(super) fn read_era_fields(item: &Value, calendar: &Calendar, fields: &mut CalendarFields) -> JsResult<()> {
    if calendar != &Calendar::ISO {
        fields.era = opt_str_prop(item, "era")?.map(|era| {
            era.parse().map_err(|_| temporal_field_error("era"))
        }).transpose()?;
        fields.era_year = date_year(item, "eraYear")?;
    }
    Ok(())
}

pub(super) fn read_month_code(item: &Value) -> JsResult<Option<temporal_rs::MonthCode>> {
    temporal_string_field(item, "monthCode")?.map(|code| {
        code.parse().map_err(|_| temporal_field_error("monthCode"))
    }).transpose()
}

pub(super) fn require_date_fields(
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

pub(super) struct PreparedDateFields {
    pub(super) fields: CalendarFields,
    pub(super) year: Option<f64>,
}

impl PreparedDateFields {
    pub(super) fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.year.is_none()
    }

    pub(super) fn resolve(self, require_day: bool, require_year: bool, iso_month_day: bool) -> JsResult<CalendarFields> {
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

pub(super) fn prepare_date_fields(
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

pub(super) struct TimeFields<'a> {
    pub(super) item: &'a Value,
    pub(super) negative_field: Option<&'static str>,
}

impl<'a> TimeFields<'a> {
    pub(super) fn new(item: &'a Value) -> Self {
        Self { item, negative_field: None }
    }

    pub(super) fn read(&mut self, name: &'static str) -> JsResult<Option<u16>> {
        Ok(i64_opt_prop(self.item, name)?.map(|value| {
            if value < 0 && self.negative_field.is_none() {
                self.negative_field = Some(name);
            }
            value.clamp(0, i64::from(u16::MAX)) as u16
        }))
    }

    pub(super) fn read_u8(&mut self, name: &'static str) -> JsResult<Option<u8>> {
        Ok(self.read(name)?.map(|n| n.min(u16::from(u8::MAX)) as u8))
    }

    pub(super) fn read_partial(&mut self) -> JsResult<PartialTime> {
        Ok(PartialTime {
            hour: self.read_u8("hour")?,
            microsecond: self.read("microsecond")?,
            millisecond: self.read("millisecond")?,
            minute: self.read_u8("minute")?,
            nanosecond: self.read("nanosecond")?,
            second: self.read_u8("second")?,
        })
    }

    pub(super) fn validate(&self, overflow: Option<Overflow>) -> JsResult<()> {
        if let Some(field) = self.negative_field && overflow == Some(Overflow::Reject) {
            return Err(temporal_field_error(field));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DateTimeFieldKind {
    Plain,
    Zoned,
    ZonedUpdate,
    RelativeTo,
}

pub(super) fn date_time_fields<'a>(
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

pub(super) fn zoned_options(opts: &Value, default_offset: OffsetDisambiguation) -> JsResult<(Disambiguation, OffsetDisambiguation, Option<Overflow>)> {
    let opts = opt_obj(opts)?;
    Ok((parse_disambiguation(&opts)?, parse_offset_disambiguation(&opts, default_offset)?, parse_overflow(&opts)?))
}

pub(super) fn to_zoned_date_time(item: &Value, opts: &Value) -> JsResult<ZonedDateTime> {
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

pub(super) fn wrap_zoned_date_time(zdt: ZonedDateTime) -> Value {
    wrap_temporal(TemporalKind::ZonedDateTime(zdt), ZDT_INTRINSICS.with(|(p, _)| Value::Object(p.clone())))
}

pub(super) fn to_year_month(item: &Value, opts: &Value) -> JsResult<PlainYearMonth> {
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

pub(super) fn to_month_day(item: &Value, opts: &Value) -> JsResult<PlainMonthDay> {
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

pub(super) fn make_zdt_intrinsics() -> (ObjectHandle, Value) {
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_plain_ym_intrinsics() -> (ObjectHandle, Value) {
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_plain_md_intrinsics() -> (ObjectHandle, Value) {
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let md = to_month_day(&argument(args, 0), &argument(args, 1))?;
            Ok(wrap_temporal(TemporalKind::PlainMonthDay(md), PLAIN_MD_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))))
        }).with_builtin_signature("from", 1));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

