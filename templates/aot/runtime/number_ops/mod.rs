use crate::runtime::*;

use super::*;

pub fn parse_utf16_int_fast(units: &[u16]) -> Option<f64> {
    let mut s = 0;
    let mut e = units.len();
    while s < e && matches!(units[s], 9..=13 | 32) {
        s += 1;
    }
    while e > s && matches!(units[e - 1], 9..=13 | 32) {
        e -= 1;
    }
    if s == e {
        return None;
    }
    let mut neg = false;
    if units[s] == b'-' as u16 {
        neg = true;
        s += 1;
    } else if units[s] == b'+' as u16 {
        s += 1;
    }
    let len = e - s;
    if len == 0 || len > 15 {
        return None;
    }
    let mut acc: i64 = 0;
    for &u in &units[s..e] {
        if !(b'0' as u16..=b'9' as u16).contains(&u) {
            return None;
        }
        acc = acc * 10 + i64::from(u - b'0' as u16);
    }
    Some(if neg { -(acc as f64) } else { acc as f64 })
}

pub fn is_js_whitespace(c: char) -> bool {
    matches!(c,
        '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub fn parse_number(input: &str) -> f64 {
    let input = input.trim_matches(is_js_whitespace);
    match input {
        "" => return 0.0,
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (prefixes, radix) in [(["0x", "0X"], 16), (["0o", "0O"], 8), (["0b", "0B"], 2)] {
        if let Some(digits) = prefixes
            .iter()
            .find_map(|prefix| input.strip_prefix(prefix))
        {
            if digits.is_empty() {
                return f64::NAN;
            }
            return digits
                .chars()
                .try_fold(0.0, |value, digit| {
                    digit
                        .to_digit(radix)
                        .map(|digit| value * f64::from(radix) + f64::from(digit))
                })
                .unwrap_or(f64::NAN);
        }
    }
    if !input
        .bytes()
        .all(|byte| byte.is_ascii_digit() || b".+-eE".contains(&byte))
    {
        return f64::NAN;
    }
    input.parse().unwrap_or(f64::NAN)
}

#[inline]
pub fn add(left: Value, right: Value) -> JsResult<Value> {
    let left = to_primitive(left, None)?;
    let right = to_primitive(right, None)?;
    if matches!(left, Value::Text(_)) || matches!(right, Value::Text(_)) {
        let mut text = Vec::with_capacity(24);
        left.primitive_text_into(&mut text)?;
        right.primitive_text_into(&mut text)?;
        return Ok(Value::text(&text));
    }
    let left = numeric_from_primitive(left)?;
    let right = numeric_from_primitive(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        return Ok(Value::BigInt(Rc::new(&**a + &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types, use explicit conversions")));
    }
    Ok(Value::Number(left.number()? + right.number()?))
}

#[inline]
pub fn sub(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a - b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        return Ok(Value::BigInt(Rc::new(&**a - &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? - right.number()?))
}

#[inline]
pub fn mul(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a * b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        return Ok(Value::BigInt(Rc::new(&**a * &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? * right.number()?))
}

#[inline]
pub fn div(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a / b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        if **b == num_bigint::BigInt::from(0) {
            return Err(JsError::Thrown(Value::error("RangeError", "Division by zero")));
        }
        return Ok(Value::BigInt(Rc::new(&**a / &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? / right.number()?))
}

#[inline]
pub fn rem(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a % b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        if **b == num_bigint::BigInt::from(0) {
            return Err(JsError::Thrown(Value::error("RangeError", "Division by zero")));
        }
        return Ok(Value::BigInt(Rc::new(&**a % &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? % right.number()?))
}

#[inline]
pub fn number_pow(base: f64, exponent: f64) -> f64 {
    if exponent == 0.0 {
        1.0
    } else if exponent.is_nan() || base.is_nan() || (base.abs() == 1.0 && exponent.is_infinite()) {
        f64::NAN
    } else {
        base.powf(exponent)
    }
}

#[inline]
pub fn number_round(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let floor = x.floor();
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded.copysign(x)
}

#[inline]
pub fn exp(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(number_pow(*a, *b)));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        if **b < num_bigint::BigInt::from(0) {
            return Err(JsError::Thrown(Value::error("RangeError", "Exponent must be positive")));
        }
        let exp_u32: u32 = (&**b).try_into().map_err(|_| JsError::Thrown(Value::error("RangeError", "BigInt maximum size exceeded")))?;
        return Ok(Value::BigInt(Rc::new(a.pow(exp_u32))));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(number_pow(left.number()?, right.number()?)))
}

#[inline(always)]

pub fn to_i32(n: f64) -> i32 {
    if n >= -2_147_483_648.0 && n <= 2_147_483_647.0 {
        return n as i32;
    }
    if n >= 0.0 && n < 4_294_967_296.0 {
        return (n as u32) as i32;
    }
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    (n.trunc().rem_euclid(4294967296.0) as u32) as i32
}

#[inline(always)]
pub fn to_u32(n: f64) -> u32 {
    to_i32(n) as u32
}

#[inline(always)]
pub fn bit_and(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a) & to_i32(b))
}

#[inline(always)]
pub fn bit_or(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a) | to_i32(b))
}

#[inline(always)]
pub fn bit_xor(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a) ^ to_i32(b))
}

#[inline(always)]
pub fn bit_not(a: f64) -> f64 {
    f64::from(!to_i32(a))
}

#[inline]
pub fn shl(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a).wrapping_shl(to_u32(b) & 31))
}

#[inline]
pub fn shr(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a).wrapping_shr(to_u32(b) & 31))
}

#[inline]
pub fn ushr(a: f64, b: f64) -> f64 {
    f64::from(to_u32(a).wrapping_shr(to_u32(b) & 31))
}

pub fn parse_int_function() -> Value {
    thread_local! {
        static FN: Value = Value::compiled_function(false, |_, _, args| {
            Ok(Value::Number(parse_int(argument(args, 0), args.get(1).cloned())?))
        }).with_builtin_signature("parseInt", 2);
    }
    FN.with(Clone::clone)
}

pub fn parse_int(value: Value, radix: Option<Value>) -> JsResult<f64> {
    let text_u16 = to_string(value)?.primitive_text()?;
    let text = String::from_utf16_lossy(&text_u16);
    let trimmed = text.trim_start();
    let (sign, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (-1.0, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (1.0, r)
    } else {
        (1.0, trimmed)
    };
    let mut rad = match radix {
        None | Some(Value::Undefined) => 0i32,
        Some(v) => to_i32(to_number(&v)?),
    };
    let mut digits = rest;
    if rad == 0 {
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            rad = 16;
            digits = hex;
        } else {
            rad = 10;
        }
    } else if rad == 16 {
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            digits = hex;
        }
    } else if !(2..=36).contains(&rad) {
        return Ok(f64::NAN);
    }
    let rad_u32 = rad as u32;
    let mut acc = 0.0f64;
    let mut any = false;
    for ch in digits.chars() {
        let Some(d) = ch.to_digit(rad_u32) else {
            break;
        };
        any = true;
        acc = acc * f64::from(rad_u32) + f64::from(d);
    }
    if !any {
        Ok(f64::NAN)
    } else {
        Ok(sign * acc)
    }
}


pub fn fmod_fast(a: f64, b: f64) -> f64 {
    if a >= 0.0 && b > 0.0 && a < 9_223_372_036_854_775_808.0 && b < 9_223_372_036_854_775_808.0 {
        let ai = a as i64;
        let bi = b as i64;
        if (ai as f64) == a && (bi as f64) == b {
            return (ai % bi) as f64;
        }
    }
    a % b
}

#[inline(always)]
pub fn fmod_fast_int(a: f64, bi: i64) -> f64 {
    if a >= 0.0 && bi > 0 && a < 9_223_372_036_854_775_808.0 {
        let ai = a as i64;
        if (ai as f64) == a {
            return (ai % bi) as f64;
        }
    }
    a % (bi as f64)
}

#[inline(always)]
pub fn as_i32_int(v: f64) -> Option<i64> {
    if v >= -2_147_483_648.0 && v <= 2_147_483_647.0 {
        let i = v as i64;
        if (i as f64) == v {
            return Some(i);
        }
    }
    None
}

#[inline(always)]
pub fn as_u31_int(v: f64) -> Option<i64> {
    if v >= 0.0 && v <= 2_147_483_647.0 {
        let i = v as i64;
        if (i as f64) == v {
            return Some(i);
        }
    }
    None
}

#[inline(always)]
pub fn as_pos_u31_int(v: f64) -> Option<i64> {
    if v >= 1.0 && v <= 2_147_483_647.0 {
        let i = v as i64;
        if (i as f64) == v {
            return Some(i);
        }
    }
    None
}

mod vec_ops;
pub use vec_ops::*;
