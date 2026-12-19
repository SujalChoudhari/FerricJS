use super::*;

thread_local! {
    pub(super) static NUMBER_FUNCTION: Value = {
        let constructor = primitive_constructor("Number", Value::Number(0.0), |value| {
            let prim = to_primitive(value.clone(), Some("number"))?;
            if let Value::BigInt(n) = &prim {
                use num_bigint::Sign;
                let s = n.to_string();
                return Ok(Value::Number(s.parse::<f64>().unwrap_or_else(|_| {
                    if n.sign() == Sign::Minus { f64::NEG_INFINITY } else { f64::INFINITY }
                })));
            }
            Ok(Value::Number(prim.number()?))
        });
        let Value::Function(function) = &constructor else { unreachable!() };
        let mut properties = function.properties.borrow_mut();
        for (name, number) in [
            ("EPSILON", f64::EPSILON),
            ("MAX_SAFE_INTEGER", 9_007_199_254_740_991.0),
            ("MAX_VALUE", f64::MAX),
            ("MIN_SAFE_INTEGER", -9_007_199_254_740_991.0),
            ("MIN_VALUE", f64::from_bits(1)),
            ("NaN", f64::NAN),
            ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
            ("POSITIVE_INFINITY", f64::INFINITY),
        ] {
            let key = JsText::Owned(Rc::new(name.encode_utf16().collect()));
            properties.define_data(key, Value::Number(number), PropertyAttributes {
                writable: false, enumerable: false, configurable: false,
            });
        }
        let predicates: [(&str, fn(f64) -> bool); 4] = [
            ("isFinite", f64::is_finite),
            ("isInteger", |value| value.is_finite() && value.trunc() == value),
            ("isNaN", f64::is_nan),
            ("isSafeInteger", |value| value.abs() <= 9_007_199_254_740_991.0 && value.trunc() == value),
        ];
        for (name, test) in predicates {
            properties.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| {
                    Ok(Value::Bool(matches!(args.first(), Some(Value::Number(value)) if test(*value))))
                }).with_builtin_signature(name, 1));
        }
        drop(properties);
        constructor
    };
    pub(super) static BOOLEAN_FUNCTION: Value = primitive_constructor("Boolean", Value::Bool(false),
        |value| Ok(Value::Bool(value.truthy())));
    pub(super) static STRING_FUNCTION: Value = {
        let mut constructor = Value::compiled_function(true, |receiver, new_target, args| {
            let value = match args.first() {
                Some(Value::Symbol(id)) if matches!(new_target, Value::Undefined) => {
                    return Ok(Value::text_vec(symbol_descriptive_string(*id)));
                }
                Some(value) => to_string(value.clone())?,
                None => Value::static_text(&[]),
            };
            if !matches!(new_target, Value::Undefined) {
                let Value::Object(object) = &receiver else { unreachable!() };
                object.borrow_mut().boxed_primitive = Some(value);
                return Ok(receiver);
            }
            Ok(value)
        }).with_builtin_signature("String", 1);
        if let Value::Function(function) = &mut constructor {
            Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
            function.ensure_prototype();
            install_string_statics(&mut function.properties.borrow_mut());
            if let Some(Value::Object(prototype)) = function.properties.borrow().get(PROTOTYPE_KEY) {
                let mut prototype = prototype.borrow_mut();
                let default = Value::static_text(&[]);
                install_primitive_methods(&mut prototype, &default);
                prototype.boxed_primitive = Some(default);
                prototype.symbols.get_or_insert_with(Default::default).define_data(
                    SYM_ITERATOR,
                    Value::compiled_function(false, |receiver, _, _| {
                        let s = to_string(require_object_coercible(receiver)?)?;
                        Ok(make_string_iterator(s))
                    }).with_builtin_signature("[Symbol.iterator]", 0),
                    PropertyAttributes { writable: true, enumerable: false, configurable: true },
                );
            }
        }
        constructor
    };
}

pub fn string_function() -> Value {
    STRING_FUNCTION.with(Clone::clone)
}

pub fn number_function() -> Value {
    NUMBER_FUNCTION.with(Clone::clone)
}

pub fn boolean_function() -> Value {
    BOOLEAN_FUNCTION.with(Clone::clone)
}

pub(super) fn primitive_constructor(
    name: &'static str,
    default: Value,
    convert: fn(&Value) -> JsResult<Value>,
) -> Value {
    let fallback = default.clone();
    let mut constructor = Value::compiled_function(true, move |receiver, new_target, args| {
        let value = match args.first() {
            Some(arg) => convert(arg)?,
            None => fallback.clone(),
        };
        if matches!(new_target, Value::Undefined) {
            return Ok(value);
        }
        let Value::Object(object) = &receiver else { unreachable!() };
        object.borrow_mut().boxed_primitive = Some(value);
        Ok(receiver)
    }).with_builtin_signature(name, 1);
    let Value::Function(function) = &mut constructor else { unreachable!() };
    Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
    function.ensure_prototype();
    if let Some(Value::Object(prototype)) = function.properties.borrow().get(PROTOTYPE_KEY) {
        let mut prototype = prototype.borrow_mut();
        install_primitive_methods(&mut prototype, &default);
        prototype.boxed_primitive = Some(default);
    }
    constructor
}

pub(super) fn number_to_radix_string(n: f64, radix: u32) -> String {
    if n.is_nan() { return "NaN".into(); }
    if n == 0.0 { return "0".into(); }
    if n.is_infinite() { return if n.is_sign_negative() { "-Infinity".into() } else { "Infinity".into() }; }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let neg = n < 0.0;
    let abs = n.abs();
    let mut int_part = abs.trunc();
    let mut frac = abs - int_part;
    let mut int_chars = Vec::new();
    let r = radix as f64;
    if int_part == 0.0 {
        int_chars.push(b'0');
    } else {
        while int_part >= 1.0 {
            let rem = (int_part % r) as usize;
            int_chars.push(DIGITS[rem]);
            int_part = (int_part / r).floor();
        }
        int_chars.reverse();
    }
    let mut out = String::new();
    if neg { out.push('-'); }
    out.push_str(std::str::from_utf8(&int_chars).unwrap_or("0"));
    if frac > 0.0 {
        out.push('.');
        for _ in 0..52 {
            if frac <= 0.0 { break; }
            frac *= r;
            let d = frac.floor() as usize;
            out.push(DIGITS[d.min(35)] as char);
            frac -= d as f64;
        }
    }
    out
}

pub(super) fn install_primitive_methods(prototype: &mut ObjectStorage, default: &Value) {
    let primitive_type = std::mem::discriminant(default);
    let numeric = matches!(default, Value::Number(_));
    let value_of = move |receiver: Value| {
        let value = match receiver {
            Value::Object(object) => object.borrow().boxed_primitive.clone(),
            primitive => Some(primitive),
        };
        value.filter(|value| std::mem::discriminant(value) == primitive_type)
            .ok_or_else(|| JsError::Thrown(Value::error("TypeError", "incompatible primitive receiver")))
    };
    prototype.insert_hidden(JsText::Static(VALUE_OF_KEY),
        Value::compiled_function(false, move |receiver, _, _| value_of(receiver))
            .with_builtin_signature("valueOf", 0));
    prototype.insert_hidden(JsText::Static(TOSTRING_KEY),
        Value::compiled_function(false, move |receiver, _, args| {
            let value = value_of(receiver)?;
            if numeric && let Some(radix) = args.first().filter(|arg| !matches!(arg, Value::Undefined)) {
                let radix = to_number(radix)?.trunc();
                if !(2.0..=36.0).contains(&radix) {
                    return Err(JsError::Thrown(Value::error("RangeError", "invalid number radix")));
                }
                let r = radix as u32;
                if r != 10 {
                    let Value::Number(n) = value else { unreachable!() };
                    return Ok(Value::text_vec(number_to_radix_string(n, r).encode_utf16().collect()));
                }
            }
            to_string(value)
        }).with_builtin_signature("toString", u8::from(numeric)));
    if matches!(default, Value::Text(_)) {
        install_extra_string_methods(prototype);
    }
    if numeric {
        let value_of_num = move |receiver: Value| -> JsResult<f64> {
            let v = match receiver {
                Value::Object(object) => object.borrow().boxed_primitive.clone(),
                primitive => Some(primitive),
            };
            match v {
                Some(Value::Number(n)) => Ok(n),
                _ => Err(JsError::Thrown(Value::error("TypeError", "incompatible Number receiver"))),
            }
        };
        prototype.insert_hidden(JsText::Owned(Rc::new("toFixed".encode_utf16().collect())),
            Value::compiled_function(false, move |receiver, _, args| {
                let n = value_of_num(receiver)?;
                let digits = match args.first() {
                    None | Some(Value::Undefined) => 0.0,
                    Some(v) => {
                        let d = to_number(v)?;
                        if d.is_nan() { 0.0 } else { d.trunc() }
                    }
                };
                if !(0.0..=100.0).contains(&digits) {
                    return Err(JsError::Thrown(Value::error("RangeError", "toFixed() digits argument must be between 0 and 100")));
                }
                if !n.is_finite() {
                    return to_string(Value::Number(n));
                }
                let s = if n.abs() >= 1e21 {
                    format!("{n}")
                } else {
                    let res = format!("{:.*}", digits as usize, n);
                    if res == "-0" || res.starts_with("-0.") && n == 0.0 { res.trim_start_matches('-').to_string() } else { res }
                };
                Ok(Value::text_vec(s.encode_utf16().collect()))
            }).with_builtin_signature("toFixed", 1));
        prototype.insert_hidden(JsText::Owned(Rc::new("toExponential".encode_utf16().collect())),
            Value::compiled_function(false, move |receiver, _, args| {
                let n = value_of_num(receiver)?;
                if !n.is_finite() {
                    return to_string(Value::Number(n));
                }
                let s = match args.first() {
                    None | Some(Value::Undefined) => format!("{:e}", n),
                    Some(v) => {
                        let d = to_number(v)?.trunc();
                        if d.is_nan() || !(0.0..=100.0).contains(&d) {
                            return Err(JsError::Thrown(Value::error("RangeError", "toExponential() argument must be between 0 and 100")));
                        }
                        format!("{:.*e}", d as usize, n)
                    }
                };
                let s = if let Some((mant, exp)) = s.split_once('e') {
                    if exp.starts_with('-') { format!("{mant}e{exp}") } else { format!("{mant}e+{exp}") }
                } else { s };
                Ok(Value::text_vec(s.encode_utf16().collect()))
            }).with_builtin_signature("toExponential", 1));
        prototype.insert_hidden(JsText::Owned(Rc::new("toPrecision".encode_utf16().collect())),
            Value::compiled_function(false, move |receiver, _, args| {
                let n = value_of_num(receiver)?;
                let Some(arg) = args.first().filter(|a| !matches!(a, Value::Undefined)) else {
                    return to_string(Value::Number(n));
                };
                let p = to_number(arg)?.trunc();
                if !n.is_finite() {
                    return to_string(Value::Number(n));
                }
                if p.is_nan() || !(1.0..=100.0).contains(&p) {
                    return Err(JsError::Thrown(Value::error("RangeError", "toPrecision() argument must be between 1 and 100")));
                }
                let p = p as usize;
                let s = if n == 0.0 {
                    if p == 1 { "0".to_string() } else { format!("0.{}", "0".repeat(p - 1)) }
                } else {
                    let exp = n.abs().log10().floor() as i32;
                    if exp < -6 || exp >= p as i32 {
                        let raw = format!("{:.*e}", p - 1, n);
                        if let Some((m, e)) = raw.split_once('e') {
                            if e.starts_with('-') { format!("{m}e{e}") } else { format!("{m}e+{e}") }
                        } else { raw }
                    } else {
                        let frac = (p as i32 - 1 - exp).max(0) as usize;
                        format!("{:.*}", frac, n)
                    }
                };
                Ok(Value::text_vec(s.encode_utf16().collect()))
            }).with_builtin_signature("toPrecision", 1));
    }
}


pub(super) fn primitive_prototype(value: &Value) -> Option<Value> {
    let constructor = match value {
        Value::Bool(_) => boolean_function(),
        Value::Number(_) => number_function(),
        Value::BigInt(_) => return Some(BIGINT_INTRINSICS.with(|(prototype, _)| Value::Object(prototype.clone()))),
        Value::Text(_) => string_function(),
        Value::Symbol(_) => return Some(SYMBOL_INTRINSICS.with(|(prototype, _)| Value::Object(prototype.clone()))),
        _ => return None,
    };
    let Value::Function(function) = constructor else { unreachable!() };
    function.properties.borrow().get(PROTOTYPE_KEY).cloned()
}

pub(super) fn prototype_value(value: Value) -> JsResult<Option<Value>> {
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    if value.is_object() {
        return Ok(Some(value));
    }
    Err(JsError::Thrown(Value::error("TypeError", "expected an ordinary object or null prototype")))
}

