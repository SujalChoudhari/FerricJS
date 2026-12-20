use super::*;

pub(super) fn make_now_object() -> Value {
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

pub(super) fn make_instant_intrinsics() -> (ObjectHandle, Value) {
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

    build_instant_ctor(proto)
}

fn build_instant_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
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
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn to_instant(v: &Value) -> JsResult<Instant> {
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

