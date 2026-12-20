use crate::runtime::*;

pub fn new_target_prototype(new_target: &Value, default: impl FnOnce() -> Value) -> JsResult<Value> {
    let prototype = get(new_target, &Value::static_text(PROTOTYPE_KEY))?;
    Ok(if prototype.is_object() { prototype } else { default() })
}


pub fn object_receiver(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot convert null or undefined to an object")));
    }
    Ok(sloppy_receiver(value))
}

pub fn sloppy_receiver(value: Value) -> Value {
    match value {
        Value::Undefined | Value::Null => global_this(),
        Value::Bool(_) | Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_) => {
            let prototype = primitive_prototype(&value);
            Value::Object(Rc::new(RefCell::new(ObjectStorage {
                prototype,
                boxed_primitive: Some(value),
                ..ObjectStorage::default()
            })))
        }
        _ => value,
    }
}

#[inline]

pub fn compare(
    left: &Value,
    right: &Value,
    predicate: impl FnOnce(std::cmp::Ordering) -> bool,
) -> JsResult<Value> {
    let ordering = match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.partial_cmp(b),
        (Value::Text(left), Value::Text(right)) => Some(left.cmp(right)),
        (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
        (Value::BigInt(a), Value::Number(b)) => compare_bigint_f64(a, *b),
        (Value::Number(a), Value::BigInt(b)) => compare_bigint_f64(b, *a).map(|o| o.reverse()),
        _ => {
            let l = to_primitive(left.clone(), Some("number"))?;
            let r = to_primitive(right.clone(), Some("number"))?;
            match (&l, &r) {
                (Value::Text(a), Value::Text(b)) => Some(a.cmp(b)),
                (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
                (Value::BigInt(a), _) => compare_bigint_f64(a, r.number()?),
                (_, Value::BigInt(b)) => compare_bigint_f64(b, l.number()?).map(|o| o.reverse()),
                _ => l.number()?.partial_cmp(&r.number()?),
            }
        }
    };
    Ok(Value::Bool(ordering.is_some_and(predicate)))
}

pub fn compare_bigint_f64(a: &num_bigint::BigInt, b: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if b.is_nan() {
        return None;
    }
    if b == f64::INFINITY {
        return Some(Ordering::Less);
    }
    if b == f64::NEG_INFINITY {
        return Some(Ordering::Greater);
    }
    let truncated = b.trunc();
    let b_int = num_bigint::BigInt::from(truncated as i128);
    // For very large finite f64 beyond i128::MAX/MIN:
    let cmp_int = if truncated.abs() >= 1.7e38 {
        if truncated.is_sign_positive() { Ordering::Less } else { Ordering::Greater }
    } else {
        a.cmp(&b_int)
    };
    if cmp_int != Ordering::Equal {
        return Some(cmp_int);
    }
    let frac = b - truncated;
    if frac > 0.0 {
        Some(Ordering::Less)
    } else if frac < 0.0 {
        Some(Ordering::Greater)
    } else {
        Some(Ordering::Equal)
    }
}


pub fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) =>
            left.to_bits() == right.to_bits() || left.is_nan() && right.is_nan(),
        _ => left.equals(right),
    }
}

pub fn loose_equal(left: &Value, right: &Value) -> JsResult<bool> {
    if std::mem::discriminant(left) == std::mem::discriminant(right) {
        return Ok(left.equals(right));
    }
    match (left, right) {
        (Value::Undefined | Value::Hole, Value::Null | Value::Undefined | Value::Hole)
        | (Value::Null, Value::Undefined | Value::Hole) => Ok(true),
        (Value::Number(number), text @ Value::Text(_))
        | (text @ Value::Text(_), Value::Number(number)) => Ok(*number == text.number()?),
        (Value::BigInt(a), Value::Number(b)) | (Value::Number(b), Value::BigInt(a)) => {
            Ok(compare_bigint_f64(a, *b) == Some(std::cmp::Ordering::Equal))
        }
        (Value::BigInt(a), Value::Text(t)) | (Value::Text(t), Value::BigInt(a)) => {
            Ok(parse_bigint_str(&String::from_utf16_lossy(t)).is_some_and(|b| **a == b))
        }
        (Value::Bool(value), right) => loose_equal(&Value::Number(f64::from(u8::from(*value))), right),
        (left, Value::Bool(value)) => loose_equal(left, &Value::Number(f64::from(u8::from(*value)))),
        (object, primitive @ (Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_))) if object.is_object() =>
            loose_equal(&to_primitive(object.clone(), None)?, primitive),
        (primitive @ (Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_)), object) if object.is_object() =>
            loose_equal(primitive, &to_primitive(object.clone(), None)?),
        _ => Ok(false),
    }
}


pub fn numeric_from_primitive(value: Value) -> JsResult<Value> {
    match value {
        Value::BigInt(_) | Value::Number(_) => Ok(value),
        _ => Ok(Value::Number(value.number()?)),
    }
}

pub fn to_numeric(value: Value) -> JsResult<Value> {
    numeric_from_primitive(to_primitive(value, Some("number"))?)
}

#[inline]
pub fn to_number(value: &Value) -> JsResult<f64> {
    value.number()
}

pub fn to_primitive(value: Value, hint: Option<&str>) -> JsResult<Value> {
    if !value.is_object() {
        return Ok(value);
    }
    let exotic = get(&value, &Value::Symbol(SYM_TO_PRIMITIVE))?;
    if !matches!(exotic, Value::Undefined | Value::Null) {
        if !exotic.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "Symbol.toPrimitive is not callable")));
        }
        let hint_str = hint.unwrap_or("default");
        let result = exotic.call_with_receiver(value, &[Value::text_vec(hint_str.encode_utf16().collect())])?;
        if result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Symbol.toPrimitive must return a primitive")));
        }
        return Ok(result);
    }
    let methods = if hint == Some("string") {
        [TOSTRING_KEY, VALUE_OF_KEY]
    } else {
        [VALUE_OF_KEY, TOSTRING_KEY]
    };
    ordinary_to_primitive(&value, methods)
}

pub fn ordinary_to_primitive(value: &Value, methods: [&'static [u16]; 2]) -> JsResult<Value> {
    for key in methods {
        let method = get(value, &Value::static_text(key))?;
        if method.is_callable() {
            let result = method.call_with_receiver(value.clone(), &[])?;
            if !result.is_object() {
                return Ok(result);
            }
        }
    }
    Err(JsError::Thrown(Value::error("TypeError", "cannot convert object to a primitive")))
}

pub fn to_string(value: Value) -> JsResult<Value> {
    if value.is_object() {
        return Ok(Value::text_vec(
            to_primitive(value, Some("string"))?.primitive_text()?,
        ));
    }
    Ok(Value::text_vec(value.primitive_text()?))
}
