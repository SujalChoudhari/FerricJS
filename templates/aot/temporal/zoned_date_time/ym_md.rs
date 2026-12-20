use crate::runtime::*;
use crate::runtime::temporal::*;
use super::*;

fn get_ym(r: Value) -> JsResult<PlainYearMonth> {
    let Value::Temporal(t) = r else {
        return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainYearMonth")));
    };
    let TemporalKind::PlainYearMonth(ym) = &t.kind else {
        return Err(JsError::Thrown(Value::error("TypeError", "Requires Temporal.PlainYearMonth")));
    };
    Ok(ym.clone())
}

pub(in crate::runtime::temporal) fn make_plain_ym_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG, Value::text_vec("Temporal.PlainYearMonth".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    install_ym_methods_1(&mut proto);
    install_ym_methods_2(&mut proto);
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
        Ok(wrap_temporal(TemporalKind::PlainYearMonth(ym), crate::runtime::temporal::new_target_prototype(&new_target, &PLAIN_YM_INTRINSICS)?))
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

pub(in crate::runtime::temporal) fn make_plain_md_intrinsics() -> (ObjectHandle, Value) {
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
        Ok(wrap_temporal(TemporalKind::PlainMonthDay(md), crate::runtime::temporal::new_target_prototype(&new_target, &PLAIN_MD_INTRINSICS)?))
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


fn install_ym_methods_1(mut proto: &mut ObjectStorage) {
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
}

fn install_ym_methods_2(proto: &mut ObjectStorage) {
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

}
