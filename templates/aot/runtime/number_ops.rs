use super::*;

pub(super) fn parse_utf16_int_fast(units: &[u16]) -> Option<f64> {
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

pub(super) fn is_js_whitespace(c: char) -> bool {
    matches!(c,
        '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(super) fn parse_number(input: &str) -> f64 {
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

#[inline(always)]
pub fn vec_get_int(v: &[f64], idx: i64) -> Option<f64> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[cold]
#[inline(never)]
pub(super) fn vec_push_cold(v: &mut Vec<f64>, val: f64) {
    v.push(val);
}

#[inline(always)]
pub fn vec_set_int(v: &mut Vec<f64>, idx: i64, val: f64) -> JsResult<f64> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else if u == v.len() {
        vec_push_cold(v, val);
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_get(v: &[f64], key: f64) -> Option<f64> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_set(v: &mut Vec<f64>, key: f64, val: f64) -> JsResult<f64> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else if idx == v.len() {
        vec_push_cold(v, val);
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_elem_get<T: Copy>(v: &[T], key: f64) -> Option<T> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_elem_get_int<T: Copy>(v: &[T], idx: i64) -> Option<T> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[inline(always)]
pub fn vec_elem_set<T: Copy>(v: &mut Vec<T>, key: f64, val: T) -> JsResult<T> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_elem_set_int<T: Copy>(v: &mut Vec<T>, idx: i64, val: T) -> JsResult<T> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i32_get(v: &[i32], key: f64) -> Option<i32> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_i32_get_int(v: &[i32], idx: i64) -> Option<i32> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[inline(always)]
pub fn vec_i32_set(v: &mut Vec<i32>, key: f64, val: i32) -> JsResult<i32> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i32_set_int(v: &mut Vec<i32>, idx: i64, val: i32) -> JsResult<i32> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i32_bit_op(v: &mut [i32], key: f64, rhs: i32, op: u8) -> JsResult<i32> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    let slot = v.get_mut(idx).ok_or("sparse write on packed numeric array")?;
    let next = match op {
        0 => *slot | rhs,
        1 => *slot ^ rhs,
        _ => *slot & rhs,
    };
    *slot = next;
    Ok(next)
}

#[inline(always)]
pub fn vec_i32_bit_op_int(v: &mut [i32], idx: i64, rhs: i32, op: u8) -> JsResult<i32> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let slot = v
        .get_mut(idx as usize)
        .ok_or("sparse write on packed numeric array")?;
    let next = match op {
        0 => *slot | rhs,
        1 => *slot ^ rhs,
        _ => *slot & rhs,
    };
    *slot = next;
    Ok(next)
}

#[inline(always)]
pub fn vec_i64_get(v: &[i64], key: f64) -> Option<i64> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_i64_get_int(v: &[i64], idx: i64) -> Option<i64> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[inline(always)]
pub fn vec_i64_set(v: &mut Vec<i64>, key: f64, val: i64) -> JsResult<i64> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i64_set_int(v: &mut Vec<i64>, idx: i64, val: i64) -> JsResult<i64> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn floor_div_const(a: f64, b: i64) -> f64 {
    if a >= 0.0 && a < 9_223_372_036_854_775_808.0 {
        let ai = a as i64;
        if (ai as f64) == a {
            return (ai / b) as f64;
        }
    }
    (a / (b as f64)).floor()
}

#[inline(always)]
pub fn vec_bit_op(v: &mut [f64], key: f64, rhs: i32, op: u8) -> JsResult<f64> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    let slot = v.get_mut(idx).ok_or("sparse write on packed numeric array")?;
    let cur = to_i32(*slot);
    let next = match op {
        0 => cur | rhs,
        1 => cur ^ rhs,
        _ => cur & rhs,
    };
    let res = f64::from(next);
    *slot = res;
    Ok(res)
}

#[inline(always)]
pub fn vec_bit_op_int(v: &mut [f64], idx: i64, rhs: i32, op: u8) -> JsResult<f64> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let slot = v
        .get_mut(idx as usize)
        .ok_or("sparse write on packed numeric array")?;
    let cur = to_i32(*slot);
    let next = match op {
        0 => cur | rhs,
        1 => cur ^ rhs,
        _ => cur & rhs,
    };
    let res = f64::from(next);
    *slot = res;
    Ok(res)
}

#[inline(always)]

pub fn bit_op(op: u8, left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        let res = match op {
            0 => bit_and(*a, *b),
            1 => bit_or(*a, *b),
            2 => bit_xor(*a, *b),
            3 => shl(*a, *b),
            4 => shr(*a, *b),
            _ => ushr(*a, *b),
        };
        return Ok(Value::Number(res));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        let res = match op {
            0 => &**a & &**b,
            1 => &**a | &**b,
            2 => &**a ^ &**b,
            3 => {
                let shift: isize = (&**b).try_into().map_err(|_| JsError::Thrown(Value::error("RangeError", "BigInt shift too large")))?;
                if shift >= 0 { &**a << (shift as usize) } else { &**a >> ((-shift) as usize) }
            }
            4 => {
                let shift: isize = (&**b).try_into().map_err(|_| JsError::Thrown(Value::error("RangeError", "BigInt shift too large")))?;
                if shift >= 0 { &**a >> (shift as usize) } else { &**a << ((-shift) as usize) }
            }
            _ => return Err(JsError::Thrown(Value::error("TypeError", "BigInts have no unsigned right shift, use >> instead"))),
        };
        return Ok(Value::BigInt(Rc::new(res)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    let (a, b) = (left.number()?, right.number()?);
    Ok(Value::Number(match op {
        0 => bit_and(a, b),
        1 => bit_or(a, b),
        2 => bit_xor(a, b),
        3 => shl(a, b),
        4 => shr(a, b),
        _ => ushr(a, b),
    }))
}

pub fn unary_neg(value: Value) -> JsResult<Value> {
    let prim = to_primitive(value, Some("number"))?;
    if let Value::BigInt(n) = prim {
        return Ok(Value::BigInt(Rc::new(-&*n)));
    }
    Ok(Value::Number(-prim.number()?))
}

pub fn unary_bitnot(value: Value) -> JsResult<Value> {
    let prim = to_primitive(value, Some("number"))?;
    if let Value::BigInt(n) = prim {
        return Ok(Value::BigInt(Rc::new(!&*n)));
    }
    Ok(Value::Number(f64::from(!(to_i32(prim.number()?)))))
}

