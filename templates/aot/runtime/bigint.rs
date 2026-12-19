use super::*;

thread_local! {
    pub(super) static BIGINT_INTRINSICS: (ObjectHandle, Value) = make_bigint_intrinsics();
}

pub fn bigint_function() -> Value {
    BIGINT_INTRINSICS.with(|(_, constructor)| constructor.clone())
}


pub fn bigint_str(s: &str) -> Value {
    let n = s.parse::<num_bigint::BigInt>().unwrap_or_default();
    Value::BigInt(Rc::new(n))
}

pub(super) fn parse_bigint_str(raw: &str) -> Option<num_bigint::BigInt> {
    let s = raw.trim();
    if s.is_empty() {
        return Some(num_bigint::BigInt::from(0));
    }
    if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return (!rest.is_empty()).then(|| num_bigint::BigInt::parse_bytes(rest.as_bytes(), 16)).flatten();
    }
    if let Some(rest) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        return (!rest.is_empty()).then(|| num_bigint::BigInt::parse_bytes(rest.as_bytes(), 2)).flatten();
    }
    if let Some(rest) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        return (!rest.is_empty()).then(|| num_bigint::BigInt::parse_bytes(rest.as_bytes(), 8)).flatten();
    }
    s.parse::<num_bigint::BigInt>().ok()
}

pub(super) fn to_bigint(value: Value) -> JsResult<num_bigint::BigInt> {
    let prim = to_primitive(value, Some("number"))?;
    match prim {
        Value::BigInt(n) => Ok((*n).clone()),
        Value::Bool(b) => Ok(num_bigint::BigInt::from(u8::from(b))),
        Value::Text(t) => parse_bigint_str(&String::from_utf16_lossy(&t))
            .ok_or_else(|| JsError::Thrown(Value::error("SyntaxError", "Cannot convert string to a BigInt"))),
        _ => Err(JsError::Thrown(Value::error("TypeError", "Cannot convert value to a BigInt"))),
    }
}

pub(super) fn this_bigint_value(value: &Value) -> JsResult<num_bigint::BigInt> {
    match value {
        Value::BigInt(n) => Ok((**n).clone()),
        Value::Object(object) => match &object.borrow().boxed_primitive {
            Some(Value::BigInt(n)) => Ok((**n).clone()),
            _ => Err(JsError::Thrown(Value::error("TypeError", "BigInt.prototype method requires a BigInt"))),
        },
        _ => Err(JsError::Thrown(Value::error("TypeError", "BigInt.prototype method requires a BigInt"))),
    }
}

pub(super) fn to_index(value: &Value) -> JsResult<u64> {
    if matches!(value, Value::Undefined | Value::Hole) {
        return Ok(0);
    }
    let n = to_number(value)?;
    let int = if n.is_nan() || n == 0.0 { 0.0 } else { n.trunc() };
    if int < 0.0 || int > 9_007_199_254_740_991.0 {
        return Err(JsError::Thrown(Value::error("RangeError", "Invalid index")));
    }
    Ok(int as u64)
}

pub(super) fn make_bigint_intrinsics() -> (ObjectHandle, Value) {
    let mut prototype_storage = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    prototype_storage.insert_hidden(
        JsText::Static(TOSTRING_KEY),
        Value::compiled_function(false, |receiver, _, args| {
            let n = this_bigint_value(&receiver)?;
            let radix = match args.first() {
                None | Some(Value::Undefined) => 10u32,
                Some(v) => {
                    let r = to_number(v)?.trunc();
                    if !(2.0..=36.0).contains(&r) {
                        return Err(JsError::Thrown(Value::error("RangeError", "toString() radix must be between 2 and 36")));
                    }
                    r as u32
                }
            };
            Ok(Value::text_vec(n.to_str_radix(radix).encode_utf16().collect()))
        }).with_builtin_signature("toString", 0),
    );
    prototype_storage.insert_hidden(
        JsText::Static(VALUE_OF_KEY),
        Value::compiled_function(false, |receiver, _, _| {
            Ok(Value::BigInt(Rc::new(this_bigint_value(&receiver)?)))
        }).with_builtin_signature("valueOf", 0),
    );
    prototype_storage.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec("BigInt".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let prototype = Rc::new(RefCell::new(prototype_storage));

    let mut constructor = Value::compiled_function(true, |_, new_target, args| {
        if !matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "BigInt is not a constructor")));
        }
        let arg = argument(args, 0);
        let prim = to_primitive(arg, Some("number"))?;
        if let Value::Number(n) = prim {
            if !n.is_finite() || n.trunc() != n {
                return Err(JsError::Thrown(Value::error("RangeError", "The number cannot be converted to a BigInt because it is not an integer")));
            }
            let s = format!("{n:.0}");
            return Ok(Value::BigInt(Rc::new(s.parse::<num_bigint::BigInt>().unwrap_or_default())));
        }
        Ok(Value::BigInt(Rc::new(to_bigint(prim)?)))
    }).with_builtin_signature("BigInt", 1);
    if let Value::Function(function) = &mut constructor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(PROTOTYPE_KEY),
            Value::Object(prototype.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("asIntN".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let bits = to_index(&argument(args, 0))?;
                let n = to_bigint(argument(args, 1))?;
                if bits == 0 {
                    return Ok(Value::BigInt(Rc::new(num_bigint::BigInt::from(0))));
                }
                let modulus = num_bigint::BigInt::from(1u8) << (bits as usize);
                let mut rem = ((&n % &modulus) + &modulus) % &modulus;
                let half = &modulus >> 1usize;
                if rem >= half {
                    rem -= &modulus;
                }
                Ok(Value::BigInt(Rc::new(rem)))
            }).with_builtin_signature("asIntN", 2),
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("asUintN".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let bits = to_index(&argument(args, 0))?;
                let n = to_bigint(argument(args, 1))?;
                if bits == 0 {
                    return Ok(Value::BigInt(Rc::new(num_bigint::BigInt::from(0))));
                }
                let modulus = num_bigint::BigInt::from(1u8) << (bits as usize);
                let rem = ((&n % &modulus) + &modulus) % &modulus;
                Ok(Value::BigInt(Rc::new(rem)))
            }).with_builtin_signature("asUintN", 2),
        );
    }
    prototype.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
    (prototype, constructor)
}

