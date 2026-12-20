use crate::runtime::*;

pub fn vec_get_int(v: &[f64], idx: i64) -> Option<f64> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[cold]
#[inline(never)]
pub fn vec_push_cold(v: &mut Vec<f64>, val: f64) {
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

