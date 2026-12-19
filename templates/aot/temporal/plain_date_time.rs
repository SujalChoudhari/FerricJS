use super::*;

pub(super) fn to_plain_date_opts(v: &Value, opts: &Value) -> JsResult<PlainDate> {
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

pub(super) fn to_plain_date(v: &Value) -> JsResult<PlainDate> {
    to_plain_date_opts(v, &Value::Undefined)
}

pub(super) fn to_plain_time_opts(v: &Value, opts: &Value) -> JsResult<PlainTime> {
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

pub(super) fn to_plain_time(v: &Value) -> JsResult<PlainTime> {
    to_plain_time_opts(v, &Value::Undefined)
}

pub(super) fn to_plain_dt_opts(v: &Value, opts: &Value) -> JsResult<PlainDateTime> {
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

pub(super) fn to_plain_dt(v: &Value) -> JsResult<PlainDateTime> {
    to_plain_dt_opts(v, &Value::Undefined)
}

pub(super) fn make_plain_date_intrinsics() -> (ObjectHandle, Value) {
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_plain_time_intrinsics() -> (ObjectHandle, Value) {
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_plain_dt_intrinsics() -> (ObjectHandle, Value) {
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn temporal_field_error(field: &str) -> JsError {
    JsError::Thrown(Value::error("RangeError", format!("Invalid Temporal field: {field}")))
}

pub(super) fn constructor_integer<T: TryFrom<i64>>(value: &Value, field: &str) -> JsResult<T> {
    T::try_from(i64_from_val(value)?).map_err(|_| temporal_field_error(field))
}

pub(super) fn date_field(item: &Value, name: &str) -> JsResult<Option<u8>> {
    i64_opt_prop(item, name)?.map(|value| {
        if value < 1 {
            return Err(temporal_field_error(name));
        }
        Ok(value.min(i64::from(u8::MAX)) as u8)
    }).transpose()
}

