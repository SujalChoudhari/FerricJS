use super::*;

pub fn make_date_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("getTime"), Value::compiled_function(false, |r, _, _| Ok(Value::Number(this_date_time(&r)?))).with_builtin_signature("getTime", 0));
    proto.insert_hidden(js_text("valueOf"), Value::compiled_function(false, |r, _, _| Ok(Value::Number(this_date_time(&r)?))).with_builtin_signature("valueOf", 0));
    proto.insert_hidden(js_text("setTime"), Value::compiled_function(false, |r, _, args| {
        let Value::Date(d) = r else { return Err(JsError::Thrown(Value::error("TypeError", "this is not a Date object"))); };
        let t = time_clip(to_number(&argument(args, 0))?);
        d.time.set(t);
        Ok(Value::Number(t))
    }).with_builtin_signature("setTime", 1));
    proto.insert_hidden(js_text("toISOString"), Value::compiled_function(false, |r, _, _| {
        Ok(Value::text_vec(format_iso(this_date_time(&r)?)?.encode_utf16().collect()))
    }).with_builtin_signature("toISOString", 0));
    proto.insert_hidden(js_text("toTemporalInstant"), Value::compiled_function(false, |r, _, _| {
        crate::runtime::temporal::instant_from_epoch_ms(this_date_time(&r)?)
    }).with_builtin_signature("toTemporalInstant", 0));
    proto.insert_hidden(js_text("toJSON"), Value::compiled_function(false, |r, _, _| {
        let r = crate::runtime::object_receiver(r)?;
        if matches!(crate::runtime::to_primitive(r.clone(), Some("number"))?, Value::Number(n) if !n.is_finite()) {
            return Ok(Value::Null);
        }
        let iso = get(&r, &Value::text_vec("toISOString".encode_utf16().collect()))?;
        iso.call_with_receiver(r, &[])
    }).with_builtin_signature("toJSON", 1));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, |r, _, _| {
        Ok(Value::text_vec(format_local_date_time(this_date_time(&r)?).encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    proto.insert_hidden(js_text("toDateString"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        let Some((y, m, d, dow, _, _, _, _)) = decompose_utc(t) else {
            return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
        };
        let s = format!("{} {} {d:02} {}", DAYS[dow as usize], MONTHS[(m - 1) as usize], display_year(y));
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toDateString", 0));
    proto.insert_hidden(js_text("toTimeString"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        let Some((_, _, _, _, hr, min, sec, _)) = decompose_utc(t) else {
            return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
        };
        let s = format!("{:02}:{:02}:{:02} GMT+0000 {UTC_ZONE_NAME}", hr, min, sec);
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toTimeString", 0));
    proto.insert_hidden(js_text("toUTCString"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        let Some((y, m, d, dow, hr, min, sec, _)) = decompose_utc(t) else {
            return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
        };
        let s = format!(
            "{}, {d:02} {} {} {hr:02}:{min:02}:{sec:02} GMT",
            DAYS[dow as usize], MONTHS[(m - 1) as usize], display_year(y)
        );
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toUTCString", 0));
    for name in ["toLocaleString", "toLocaleDateString", "toLocaleTimeString"] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, |r, _, _| {
            let t = this_date_time(&r)?;
            if !t.is_finite() {
                return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
            }
            Ok(Value::text_vec(format_iso(t)?.encode_utf16().collect()))
        }).with_builtin_signature(name, 0));
    }
    install_date_getters_setters(&mut proto);
    build_date_ctor(proto)
}

fn build_date_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Ok(Value::text_vec(format_local_date_time(now_ms()).encode_utf16().collect()));
        }
        let t = if args.is_empty() {
            now_ms()
        } else if args.len() == 1 {
            match &args[0] {
                Value::Date(date) => date.time.get(),
                value => match crate::runtime::to_primitive(value.clone(), None)? {
                    Value::Text(s) => parse_date_string(&String::from_utf16_lossy(&s)),
                    value => time_clip(to_number(&value)?),
                },
            }
        } else {
            make_date_utc(args)?
        };
        Ok(Value::Date(Rc::new(DateData {
            time: Cell::new(t),
            properties: RefCell::new(ObjectStorage {
                prototype: Some(crate::runtime::new_target_prototype(&new_target, date_prototype)?),
                ..ObjectStorage::default()
            }),
        })))
    }).with_self_allocating_constructor().with_builtin_signature("Date", 7);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("now"), Value::compiled_function(false, |_, _, _| Ok(Value::Number(now_ms()))).with_builtin_signature("now", 0));
        props.insert_hidden(js_text("UTC"), Value::compiled_function(false, |_, _, args| Ok(Value::Number(make_date_utc(args)?))).with_builtin_signature("UTC", 7));
        props.insert_hidden(js_text("parse"), Value::compiled_function(false, |_, _, args| {
            let s = String::from_utf16_lossy(&to_string(argument(args, 0))?.primitive_text()?);
            Ok(Value::Number(parse_date_string(&s)))
        }).with_builtin_signature("parse", 1));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub fn make_aggregate_error_constructor() -> Value {
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        let prototype = if matches!(new_target, Value::Undefined) {
            crate::runtime::error_prototype("AggregateError")
        } else {
            crate::runtime::new_target_prototype(&new_target, || crate::runtime::error_prototype("AggregateError"))?
        };
        let errors_arg = argument(args, 0);
        let msg = match args.get(1) {
            None | Some(Value::Undefined) => None,
            Some(v) => Some(to_string(v.clone())?),
        };
        let err = crate::runtime::create_error_with_prototype("AggregateError", prototype, msg, None);
        let mut items = Vec::new();
        let mut iter = get_iterator(&errors_arg)?;
        while let Some(v) = iter.step()? {
            items.push(v);
        }
        set_property(&err, &Value::text_vec("errors".encode_utf16().collect()), Value::array(items), false)?;
        Ok(err)
    }).with_self_allocating_constructor().with_builtin_signature("AggregateError", 2);
    if let Value::Function(f) = &mut ctor {
        let err_proto = get(&crate::runtime::error_constructor("Error"), &Value::static_text(crate::runtime::PROTOTYPE_KEY)).unwrap_or(Value::Null);
        let proto = crate::runtime::object_create(err_proto).unwrap_or_else(|_| Value::object());
        if let Value::Object(p) = &proto {
            let mut p = p.borrow_mut();
            p.insert_hidden(JsText::Static(crate::runtime::NAME_KEY), Value::text_vec("AggregateError".encode_utf16().collect()));
            p.insert_hidden(JsText::Static(crate::runtime::MESSAGE_KEY), Value::static_text(&[]));
            p.insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), Value::Function(f.clone()));
        }
        f.properties.borrow_mut().define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), proto, PropertyAttributes { writable: false, enumerable: false, configurable: false });
    }
    ctor
}

pub fn make_suppressed_error_constructor() -> Value {
    let mut ctor = Value::compiled_function(true, |_, _, args| {
        let error = argument(args, 0);
        let suppressed = argument(args, 1);
        let msg = match args.get(2) {
            None | Some(Value::Undefined) => None,
            Some(v) => Some(to_string(v.clone())?),
        };
        let err = crate::runtime::create_error("SuppressedError", msg, None);
        set_property(&err, &Value::text_vec("error".encode_utf16().collect()), error, false)?;
        set_property(&err, &Value::text_vec("suppressed".encode_utf16().collect()), suppressed, false)?;
        Ok(err)
    }).with_builtin_signature("SuppressedError", 3);
    if let Value::Function(f) = &mut ctor {
        let err_proto = get(&crate::runtime::error_constructor("Error"), &Value::static_text(crate::runtime::PROTOTYPE_KEY)).unwrap_or(Value::Null);
        let proto = crate::runtime::object_create(err_proto).unwrap_or_else(|_| Value::object());
        if let Value::Object(p) = &proto {
            let mut p = p.borrow_mut();
            p.insert_hidden(JsText::Static(crate::runtime::NAME_KEY), Value::text_vec("SuppressedError".encode_utf16().collect()));
            p.insert_hidden(JsText::Static(crate::runtime::MESSAGE_KEY), Value::static_text(&[]));
            p.insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), Value::Function(f.clone()));
        }
        f.properties.borrow_mut().define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), proto, PropertyAttributes { writable: false, enumerable: false, configurable: false });
    }
    ctor
}

pub fn global_is_nan(args: &[Value]) -> JsResult<Value> {
    Ok(Value::Bool(to_number(&argument(args, 0))?.is_nan()))
}

pub fn global_is_finite(args: &[Value]) -> JsResult<Value> {
    Ok(Value::Bool(to_number(&argument(args, 0))?.is_finite()))
}

pub fn global_parse_float(args: &[Value]) -> JsResult<Value> {
    let s = String::from_utf16_lossy(&to_string(argument(args, 0))?.primitive_text()?);
    let trimmed = s.trim_start();
    if trimmed.starts_with("Infinity") || trimmed.starts_with("+Infinity") {
        return Ok(Value::Number(f64::INFINITY));
    }
    if trimmed.starts_with("-Infinity") {
        return Ok(Value::Number(f64::NEG_INFINITY));
    }
    let mut end = 0usize;
    let bytes = trimmed.as_bytes();
    if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
        end += 1;
    }
    let mut has_digits = false;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        has_digits = true;
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            has_digits = true;
            end += 1;
        }
    }
    if has_digits && end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let save = end;
        end += 1;
        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
            end += 1;
        }
        let exp_start = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == exp_start {
            end = save;
        }
    }
    if !has_digits {
        return Ok(Value::Number(f64::NAN));
    }
    Ok(Value::Number(trimmed[..end].parse::<f64>().unwrap_or(f64::NAN)))
}

pub fn encode_uri_impl(s: &str, component: bool) -> JsResult<String> {
    let unescaped = if component {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()".as_slice()
    } else {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'();/?:@&=+$,#".as_slice()
    };
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii() && unescaped.contains(&(ch as u8)) {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for b in ch.encode_utf8(&mut buf).as_bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    Ok(out)
}

pub fn decode_uri_impl(s: &str) -> JsResult<String> {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            if i + 2 >= raw.len() {
                return Err(JsError::Thrown(Value::error("URIError", "URI malformed")));
            }
            let hex = std::str::from_utf8(&raw[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| JsError::Thrown(Value::error("URIError", "URI malformed")))?;
            bytes.push(hex);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).map_err(|_| JsError::Thrown(Value::error("URIError", "URI malformed")))
}

fn install_date_getters_setters(proto: &mut ObjectStorage) {
    proto.insert_hidden(js_text("getTimezoneOffset"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        Ok(Value::Number(if t.is_nan() { f64::NAN } else { 0.0 }))
    }).with_builtin_signature("getTimezoneOffset", 0));

    let getters: [(&str, fn(i64, u32, u32, u32, u32, u32, u32, u32) -> f64); 14] = [
        ("getUTCFullYear", |y, _, _, _, _, _, _, _| y as f64),
        ("getUTCMonth", |_, m, _, _, _, _, _, _| f64::from(m - 1)),
        ("getUTCDate", |_, _, d, _, _, _, _, _| f64::from(d)),
        ("getUTCDay", |_, _, _, dow, _, _, _, _| f64::from(dow)),
        ("getUTCHours", |_, _, _, _, hr, _, _, _| f64::from(hr)),
        ("getUTCMinutes", |_, _, _, _, _, min, _, _| f64::from(min)),
        ("getUTCSeconds", |_, _, _, _, _, _, sec, _| f64::from(sec)),
        ("getUTCMilliseconds", |_, _, _, _, _, _, _, ms| f64::from(ms)),
        ("getFullYear", |y, _, _, _, _, _, _, _| y as f64),
        ("getMonth", |_, m, _, _, _, _, _, _| f64::from(m - 1)),
        ("getDate", |_, _, d, _, _, _, _, _| f64::from(d)),
        ("getDay", |_, _, _, dow, _, _, _, _| f64::from(dow)),
        ("getHours", |_, _, _, _, hr, _, _, _| f64::from(hr)),
        ("getMinutes", |_, _, _, _, _, min, _, _| f64::from(min)),
    ];
    for (name, f) in getters {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let Some((y, m, d, dow, hr, min, sec, ms)) = decompose_utc(this_date_time(&r)?) else {
                return Ok(Value::Number(f64::NAN));
            };
            Ok(Value::Number(f(y, m, d, dow, hr, min, sec, ms)))
        }).with_builtin_signature(name, 0));
    }
    proto.insert_hidden(js_text("getSeconds"), Value::compiled_function(false, |r, _, _| {
        Ok(Value::Number(decompose_utc(this_date_time(&r)?).map_or(f64::NAN, |x| f64::from(x.6))))
    }).with_builtin_signature("getSeconds", 0));
    proto.insert_hidden(js_text("getMilliseconds"), Value::compiled_function(false, |r, _, _| {
        Ok(Value::Number(decompose_utc(this_date_time(&r)?).map_or(f64::NAN, |x| f64::from(x.7))))
    }).with_builtin_signature("getMilliseconds", 0));

    let set_fields = |r: Value, args: &[Value], start_field: usize, len: u8, allow_invalid: bool| -> JsResult<Value> {
        let Value::Date(d) = r else {
            return Err(JsError::Thrown(Value::error("TypeError", "this is not a Date object")));
        };
        let t = d.time.get();
        let mut parsed = [0.0; 4];
        parsed[0] = to_number(&argument(args, 0))?;
        let count = args.len().clamp(1, usize::from(len));
        for (i, arg) in args.iter().enumerate().take(count).skip(1) {
            parsed[i] = to_number(arg)?;
        }

        let t = if allow_invalid && t.is_nan() { 0.0 } else { t };
        let Some((y, m, dt, _, hr, min, sec, ms)) = decompose_utc(t) else {
            return Ok(Value::Number(f64::NAN));
        };
        let mut fields = [y as f64, (m - 1) as f64, dt as f64, hr as f64, min as f64, sec as f64, ms as f64];
        fields[start_field..start_field + count].copy_from_slice(&parsed[..count]);
        let next = make_date_from_parts(fields);
        d.time.set(next);
        Ok(Value::Number(next))
    };
    for (name, start_field, len, allow_invalid) in [
        ("setMilliseconds", 6usize, 1u8, false), ("setUTCMilliseconds", 6, 1, false),
        ("setSeconds", 5, 2, false), ("setUTCSeconds", 5, 2, false),
        ("setMinutes", 4, 3, false), ("setUTCMinutes", 4, 3, false),
        ("setHours", 3, 4, false), ("setUTCHours", 3, 4, false),
        ("setDate", 2, 1, false), ("setUTCDate", 2, 1, false),
        ("setMonth", 1, 2, false), ("setUTCMonth", 1, 2, false),
        ("setFullYear", 0, 3, true), ("setUTCFullYear", 0, 3, true),
    ] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, args| {
            set_fields(r, args, start_field, len, allow_invalid)
        }).with_builtin_signature(name, len));
    }

    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_PRIMITIVE,
        Value::compiled_function(false, |r, _, args| {
            if !r.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Date[Symbol.toPrimitive] requires an object")));
            }
            let Value::Text(hint_u16) = argument(args, 0) else {
                return Err(JsError::Thrown(Value::error("TypeError", "Invalid hint for Date[Symbol.toPrimitive]")));
            };
            let hint = String::from_utf16_lossy(&hint_u16);
            match hint.as_str() {
                "string" | "default" => crate::runtime::ordinary_to_primitive(&r, [crate::runtime::TOSTRING_KEY, crate::runtime::VALUE_OF_KEY]),
                "number" => crate::runtime::ordinary_to_primitive(&r, [crate::runtime::VALUE_OF_KEY, crate::runtime::TOSTRING_KEY]),
                _ => Err(JsError::Thrown(Value::error("TypeError", "Invalid hint for Date[Symbol.toPrimitive]"))),
            }
        }).with_builtin_signature("[Symbol.toPrimitive]", 1),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );

}
