use super::*;

pub(super) fn duration_integer(value: f64, name: &str) -> JsResult<f64> {
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(temporal_field_error(name));
    }
    Ok(value)
}

pub(super) fn duration_fields(item: &Value) -> JsResult<PartialDuration> {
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

pub(super) fn require_duration_fields(fields: &PartialDuration) -> JsResult<()> {
    if fields.is_empty() {
        return Err(JsError::Thrown(Value::error("TypeError", "No duration fields provided")));
    }
    Ok(())
}

pub(super) fn to_duration(v: &Value) -> JsResult<Duration> {
    if let Value::Temporal(t) = v && let TemporalKind::Duration(d) = &t.kind { return Ok(*d); }
    if v.is_object() {
        let p = duration_fields(v)?;
        require_duration_fields(&p)?;
        return Duration::from_partial_duration(p).map_err(map_temporal_err);
    }
    let s = string_only_arg(v)?;
    Duration::from_utf8(s.as_bytes()).map_err(map_temporal_err)
}

fn get_dur(r: Value) -> JsResult<Duration> {
    let Value::Temporal(t) = r else {
        return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.Duration")));
    };
    let TemporalKind::Duration(d) = &t.kind else {
        return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.Duration")));
    };
    Ok(*d)
}

pub(super) fn make_duration_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.Duration".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    install_duration_methods_1(&mut proto);
    install_duration_methods_2(&mut proto);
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_temporal_object() -> Value {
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

fn install_duration_methods_1(mut proto: &mut ObjectStorage) {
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
}

fn install_duration_methods_2(proto: &mut ObjectStorage) {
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

}
