use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use super::{
    JsError, JsResult, JsText, ObjectHandle, ObjectStorage, PropertyAttributes, SYM_TO_PRIMITIVE,
    Value, argument, get, get_iterator, object_prototype, set_property, to_number, to_string,
};

pub struct DateData {
    pub time: Cell<f64>,
    pub properties: RefCell<ObjectStorage>,
}

fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

const MS_PER_DAY: f64 = 86_400_000.0;

fn time_clip(t: f64) -> f64 {
    if !t.is_finite() || t.abs() > 8.64e15 {
        f64::NAN
    } else {
        let r = t.trunc();
        if r == 0.0 { 0.0 } else { r }
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn make_date_utc(args: &[Value]) -> JsResult<f64> {
    let y = to_number(&argument(args, 0))?;
    let m = if args.len() >= 2 { to_number(&args[1])? } else { 0.0 };
    let dt = if args.len() >= 3 { to_number(&args[2])? } else { 1.0 };
    let h = if args.len() >= 4 { to_number(&args[3])? } else { 0.0 };
    let min = if args.len() >= 5 { to_number(&args[4])? } else { 0.0 };
    let s = if args.len() >= 6 { to_number(&args[5])? } else { 0.0 };
    let ms = if args.len() >= 7 { to_number(&args[6])? } else { 0.0 };
    if ![y, m, dt, h, min, s, ms].iter().all(|v| v.is_finite()) {
        return Ok(f64::NAN);
    }
    let mut yr = y.trunc() as i64;
    if (0..=99).contains(&yr) {
        yr += 1900;
    }
    let mo = m.trunc() as i64;
    let adj_y = yr + mo.div_euclid(12);
    let adj_m = mo.rem_euclid(12) + 1;
    let day = days_from_civil(adj_y, adj_m, 1) as f64 + (dt.trunc() - 1.0);
    let t = day * MS_PER_DAY + h.trunc() * 3_600_000.0 + min.trunc() * 60_000.0 + s.trunc() * 1000.0 + ms.trunc();
    Ok(time_clip(t))
}

fn decompose_utc(t: f64) -> Option<(i64, u32, u32, u32, u32, u32, u32, u32)> {
    if !t.is_finite() {
        return None;
    }
    let days = (t / MS_PER_DAY).floor() as i64;
    let rem = (t - (days as f64) * MS_PER_DAY) as i64;
    let (y, m, d) = civil_from_days(days);
    let dow = (days + 4).rem_euclid(7) as u32;
    let ms = (rem % 1000) as u32;
    let sec = ((rem / 1000) % 60) as u32;
    let min = ((rem / 60_000) % 60) as u32;
    let hr = (rem / 3_600_000) as u32;
    Some((y, m, d, dow, hr, min, sec, ms))
}

fn format_iso(t: f64) -> JsResult<String> {
    let Some((y, m, d, _, hr, min, sec, ms)) = decompose_utc(t) else {
        return Err(JsError::Thrown(Value::error("RangeError", "Invalid time value")));
    };
    let y_str = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    Ok(format!("{y_str}-{m:02}-{d:02}T{hr:02}:{min:02}:{sec:02}.{ms:03}Z"))
}

fn parse_date_string(s: &str) -> f64 {
    let s = s.trim();
    // Handle ISO-8601 YYYY-MM-DD(THH:mm:ss(.sss)?(Z|+-HH:mm)?)?
    let (date_part, time_part) = s.split_once('T').unwrap_or((s, ""));
    let parts: Vec<&str> = date_part.split('-').collect();
    if parts.is_empty() || parts.len() > 3 {
        return f64::NAN;
    }
    let Ok(y) = parts[0].parse::<i64>() else { return f64::NAN; };
    let m = if parts.len() >= 2 { parts[1].parse::<i64>().unwrap_or(-1) } else { 1 };
    let d = if parts.len() >= 3 { parts[2].parse::<i64>().unwrap_or(-1) } else { 1 };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return f64::NAN;
    }
    let mut hr = 0.0;
    let mut min = 0.0;
    let mut sec = 0.0;
    let mut ms = 0.0;
    if !time_part.is_empty() {
        let tp = time_part.strip_suffix('Z').unwrap_or(time_part);
        let tparts: Vec<&str> = tp.split(':').collect();
        if tparts.len() >= 2 {
            hr = tparts[0].parse::<f64>().unwrap_or(f64::NAN);
            min = tparts[1].parse::<f64>().unwrap_or(f64::NAN);
            if tparts.len() >= 3 {
                let (sp, msp) = tparts[2].split_once('.').unwrap_or((tparts[2], "0"));
                sec = sp.parse::<f64>().unwrap_or(f64::NAN);
                ms = msp.parse::<f64>().unwrap_or(f64::NAN);
            }
        }
    }
    if ![hr, min, sec, ms].iter().all(|v| v.is_finite()) {
        return f64::NAN;
    }
    let day = days_from_civil(y, m, d) as f64;
    time_clip(day * MS_PER_DAY + hr * 3_600_000.0 + min * 60_000.0 + sec * 1000.0 + ms)
}

thread_local! {
    static DATE_INTRINSICS: (ObjectHandle, Value) = make_date_intrinsics();
    static AGGREGATE_ERROR_CTOR: Value = make_aggregate_error_constructor();
    static SUPPRESSED_ERROR_CTOR: Value = make_suppressed_error_constructor();
}

pub fn date_function() -> Value { DATE_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn date_prototype() -> Value { DATE_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn aggregate_error_constructor() -> Value { AGGREGATE_ERROR_CTOR.with(Clone::clone) }
pub fn suppressed_error_constructor() -> Value { SUPPRESSED_ERROR_CTOR.with(Clone::clone) }

fn this_date_time(receiver: &Value) -> JsResult<f64> {
    let Value::Date(d) = receiver else {
        return Err(JsError::Thrown(Value::error("TypeError", "this is not a Date object")));
    };
    Ok(d.time.get())
}

fn make_date_intrinsics() -> (ObjectHandle, Value) {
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
    proto.insert_hidden(js_text("toJSON"), Value::compiled_function(false, |r, _, _| {
        let t = to_number(&r)?;
        if !t.is_finite() { return Ok(Value::Null); }
        let iso = get(&r, &Value::text_vec("toISOString".encode_utf16().collect()))?;
        iso.call_with_receiver(r, &[])
    }).with_builtin_signature("toJSON", 1));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        let Some((y, m, d, dow, hr, min, sec, _)) = decompose_utc(t) else {
            return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
        };
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let s = format!(
            "{} {} {:02} {:04} {:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)",
            DAYS[dow as usize], MONTHS[(m - 1) as usize], d, y, hr, min, sec
        );
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));
    proto.insert_hidden(js_text("toDateString"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        let Some((y, m, d, dow, _, _, _, _)) = decompose_utc(t) else {
            return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
        };
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let s = format!("{} {} {:02} {:04}", DAYS[dow as usize], MONTHS[(m - 1) as usize], d, y);
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toDateString", 0));
    proto.insert_hidden(js_text("toTimeString"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        let Some((_, _, _, _, hr, min, sec, _)) = decompose_utc(t) else {
            return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
        };
        let s = format!("{:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)", hr, min, sec);
        Ok(Value::text_vec(s.encode_utf16().collect()))
    }).with_builtin_signature("toTimeString", 0));
    proto.insert_hidden(js_text("toUTCString"), Value::compiled_function(false, |r, _, _| {
        let t = this_date_time(&r)?;
        let Some((y, m, d, dow, hr, min, sec, _)) = decompose_utc(t) else {
            return Ok(Value::text_vec("Invalid Date".encode_utf16().collect()));
        };
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let s = format!(
            "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
            DAYS[dow as usize], d, MONTHS[(m - 1) as usize], y, hr, min, sec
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

    fn make_date_from_parts(y: f64, m: f64, dt: f64, h: f64, min: f64, s: f64, ms: f64) -> f64 {
        if ![y, m, dt, h, min, s, ms].iter().all(|v| v.is_finite()) {
            return f64::NAN;
        }
        let yr = y.trunc() as i64;
        let mo = m.trunc() as i64;
        let adj_y = yr + mo.div_euclid(12);
        let adj_m = mo.rem_euclid(12) + 1;
        let day = days_from_civil(adj_y, adj_m, 1) as f64 + (dt.trunc() - 1.0);
        time_clip(day * MS_PER_DAY + h.trunc() * 3_600_000.0 + min.trunc() * 60_000.0 + s.trunc() * 1000.0 + ms.trunc())
    }
    let set_fields = |r: Value, args: &[Value], start_field: usize, allow_invalid: bool| -> JsResult<Value> {
        let Value::Date(d) = r else {
            return Err(JsError::Thrown(Value::error("TypeError", "this is not a Date object")));
        };
        let t = d.time.get();
        let mut parsed = Vec::with_capacity(args.len().max(1));
        parsed.push(to_number(&argument(args, 0))?);
        for a in args.iter().skip(1) {
            parsed.push(to_number(a)?);
        }
        let Some((y, m, dt, _, hr, min, sec, ms)) = decompose_utc(t) else {
            if !allow_invalid {
                d.time.set(f64::NAN);
                return Ok(Value::Number(f64::NAN));
            }
            // setFullYear / setUTCFullYear on NaN uses epoch (1970-01-01 00:00:00.000) for omitted args
            let ny = parsed[0];
            let nm = parsed.get(1).copied().unwrap_or(0.0);
            let ndt = parsed.get(2).copied().unwrap_or(1.0);
            let next = make_date_from_parts(ny, nm, ndt, 0.0, 0.0, 0.0, 0.0);
            d.time.set(next);
            return Ok(Value::Number(next));
        };
        let mut fields = [y as f64, (m - 1) as f64, dt as f64, hr as f64, min as f64, sec as f64, ms as f64];
        for (i, val) in parsed.into_iter().enumerate() {
            if start_field + i < 7 {
                fields[start_field + i] = val;
            }
        }
        let next = make_date_from_parts(fields[0], fields[1], fields[2], fields[3], fields[4], fields[5], fields[6]);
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
            set_fields(r, args, start_field, allow_invalid)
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
                "string" | "default" => super::ordinary_to_primitive(&r, [super::TOSTRING_KEY, super::VALUE_OF_KEY]),
                "number" => super::ordinary_to_primitive(&r, [super::VALUE_OF_KEY, super::TOSTRING_KEY]),
                _ => Err(JsError::Thrown(Value::error("TypeError", "Invalid hint for Date[Symbol.toPrimitive]"))),
            }
        }).with_builtin_signature("[Symbol.toPrimitive]", 1),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Ok(Value::text_vec(format_iso(now_ms()).unwrap_or_else(|_| "Invalid Date".into()).encode_utf16().collect()));
        }
        let t = if args.is_empty() {
            now_ms()
        } else if args.len() == 1 {
            let v = super::to_primitive(args[0].clone(), None)?;
            if let Value::Text(s) = v {
                parse_date_string(&String::from_utf16_lossy(&s))
            } else {
                time_clip(to_number(&v)?)
            }
        } else {
            make_date_utc(args)?
        };
        Ok(Value::Date(Rc::new(DateData {
            time: Cell::new(t),
            properties: RefCell::new(ObjectStorage { prototype: Some(date_prototype()), ..ObjectStorage::default() }),
        })))
    }).with_builtin_signature("Date", 7);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("now"), Value::compiled_function(false, |_, _, _| Ok(Value::Number(now_ms()))).with_builtin_signature("now", 0));
        props.insert_hidden(js_text("UTC"), Value::compiled_function(false, |_, _, args| Ok(Value::Number(make_date_utc(args)?))).with_builtin_signature("UTC", 7));
        props.insert_hidden(js_text("parse"), Value::compiled_function(false, |_, _, args| {
            let s = String::from_utf16_lossy(&to_string(argument(args, 0))?.primitive_text()?);
            Ok(Value::Number(parse_date_string(&s)))
        }).with_builtin_signature("parse", 1));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_aggregate_error_constructor() -> Value {
    let mut ctor = Value::compiled_function(true, |_, _, args| {
        let errors_arg = argument(args, 0);
        let msg = match args.get(1) {
            None | Some(Value::Undefined) => None,
            Some(v) => Some(to_string(v.clone())?),
        };
        let err = super::create_error("AggregateError", msg, None);
        let mut items = Vec::new();
        let mut iter = get_iterator(&errors_arg)?;
        while let Some(v) = iter.step()? {
            items.push(v);
        }
        set_property(&err, &Value::text_vec("errors".encode_utf16().collect()), Value::array(items), false)?;
        Ok(err)
    }).with_builtin_signature("AggregateError", 2);
    if let Value::Function(f) = &mut ctor {
        let err_proto = get(&super::error_constructor("Error"), &Value::static_text(super::PROTOTYPE_KEY)).unwrap_or(Value::Null);
        let proto = super::object_create(err_proto).unwrap_or_else(|_| Value::object());
        if let Value::Object(p) = &proto {
            let mut p = p.borrow_mut();
            p.insert_hidden(JsText::Static(super::NAME_KEY), Value::text_vec("AggregateError".encode_utf16().collect()));
            p.insert_hidden(JsText::Static(super::MESSAGE_KEY), Value::static_text(&[]));
            p.insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), Value::Function(f.clone()));
        }
        f.properties.borrow_mut().define_data(JsText::Static(super::PROTOTYPE_KEY), proto, PropertyAttributes { writable: false, enumerable: false, configurable: false });
    }
    ctor
}

fn make_suppressed_error_constructor() -> Value {
    let mut ctor = Value::compiled_function(true, |_, _, args| {
        let error = argument(args, 0);
        let suppressed = argument(args, 1);
        let msg = match args.get(2) {
            None | Some(Value::Undefined) => None,
            Some(v) => Some(to_string(v.clone())?),
        };
        let err = super::create_error("SuppressedError", msg, None);
        set_property(&err, &Value::text_vec("error".encode_utf16().collect()), error, false)?;
        set_property(&err, &Value::text_vec("suppressed".encode_utf16().collect()), suppressed, false)?;
        Ok(err)
    }).with_builtin_signature("SuppressedError", 3);
    if let Value::Function(f) = &mut ctor {
        let err_proto = get(&super::error_constructor("Error"), &Value::static_text(super::PROTOTYPE_KEY)).unwrap_or(Value::Null);
        let proto = super::object_create(err_proto).unwrap_or_else(|_| Value::object());
        if let Value::Object(p) = &proto {
            let mut p = p.borrow_mut();
            p.insert_hidden(JsText::Static(super::NAME_KEY), Value::text_vec("SuppressedError".encode_utf16().collect()));
            p.insert_hidden(JsText::Static(super::MESSAGE_KEY), Value::static_text(&[]));
            p.insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), Value::Function(f.clone()));
        }
        f.properties.borrow_mut().define_data(JsText::Static(super::PROTOTYPE_KEY), proto, PropertyAttributes { writable: false, enumerable: false, configurable: false });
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
