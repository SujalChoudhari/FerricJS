use crate::runtime::*;
use crate::runtime::temporal::*;
use super::*;

fn get_zdt(r: Value) -> JsResult<ZonedDateTime> {
    let Value::Temporal(t) = r else {
        return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.ZonedDateTime")));
    };
    let TemporalKind::ZonedDateTime(z) = &t.kind else {
        return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.ZonedDateTime")));
    };
    Ok(z.clone())
}

pub(in crate::runtime::temporal) fn make_zdt_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.ZonedDateTime".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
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
    install_zdt_methods_1(&mut proto);
    install_zdt_methods_2(&mut proto);
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) { return Err(JsError::Thrown(Value::error("TypeError", "Temporal.ZonedDateTime requires 'new'"))); }
        let ns = epoch_nanoseconds_arg(argument(args, 0))?;
        EpochNanoseconds(ns).check_validity().map_err(|_| temporal_field_error("epochNanoseconds"))?;
        let tz = string_only_arg(&argument(args, 1))?;
        let tz = TimeZone::try_from_identifier_str_with_provider(&tz, &tz_provider()).map_err(map_temporal_err)?;
        let cal = iso_calendar_arg(&argument(args, 2))?;
        let zdt = ZonedDateTime::try_new_with_provider(ns, tz, cal, &tz_provider()).map_err(map_temporal_err)?;
        Ok(wrap_temporal(TemporalKind::ZonedDateTime(zdt), crate::runtime::temporal::new_target_prototype(&new_target, &ZDT_INTRINSICS)?))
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


fn install_zdt_methods_1(proto: &mut ObjectStorage) {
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
}

fn install_zdt_methods_2(proto: &mut ObjectStorage) {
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

}
