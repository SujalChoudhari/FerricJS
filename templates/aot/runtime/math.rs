use super::*;

thread_local! {
    pub(super) static MATH_OBJECT: Value = make_math_object();
}

pub(super) fn f16_round(value: f64) -> f64 {
    let magnitude = value.abs();
    if !value.is_finite() {
        return value;
    }
    if magnitude >= 65520.0 {
        return f64::INFINITY.copysign(value);
    }
    // Binary16 subnormals use the same spacing as the smallest normal binade.
    let exponent = ((magnitude.to_bits() >> 52) as i32 - 1023).max(-14);
    let spacing = f64::from_bits(((exponent - 10 + 1023) as u64) << 52);
    ((magnitude / spacing).round_ties_even() * spacing).copysign(value)
}

pub(super) fn math_sum_precise(args: &[Value]) -> JsResult<Value> {
    use num_bigint::{BigInt, Sign};

    let input = argument(args, 0);
    if matches!(input, Value::Undefined | Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "Math.sumPrecise requires an iterable")));
    }
    let mut iterator = get_iterator(&input)?;
    // Accumulate exactly in units of the smallest positive binary64 subnormal.
    let mut total = BigInt::default();
    let mut negative_zero = true;
    let mut nan = false;
    let mut positive_infinity = false;
    let mut negative_infinity = false;
    let mut count = 0u64;
    while let Some(value) = iterator.step()? {
        count += 1;
        if count >= 1 << 53 {
            let _ = iterator.close();
            return Err(JsError::Thrown(Value::error("RangeError", "Math.sumPrecise iterable is too long")));
        }
        let Value::Number(number) = value else {
            let _ = iterator.close();
            return Err(JsError::Thrown(Value::error("TypeError", "Math.sumPrecise requires numbers")));
        };
        if !number.is_finite() {
            nan |= number.is_nan();
            positive_infinity |= number == f64::INFINITY;
            negative_infinity |= number == f64::NEG_INFINITY;
        } else if number != 0.0 {
            negative_zero = false;
            let bits = number.abs().to_bits();
            let exponent = (bits >> 52) as usize;
            let fraction = bits & ((1 << 52) - 1);
            let significand = if exponent == 0 { fraction } else { fraction | (1 << 52) };
            let term = BigInt::from(significand) << exponent.saturating_sub(1);
            if number.is_sign_negative() { total -= term; } else { total += term; }
        } else if number.is_sign_positive() {
            negative_zero = false;
        }
    }
    if nan || (positive_infinity && negative_infinity) {
        return Ok(Value::Number(f64::NAN));
    }
    if positive_infinity || negative_infinity {
        return Ok(Value::Number(if positive_infinity { f64::INFINITY } else { f64::NEG_INFINITY }));
    }
    if negative_zero {
        return Ok(Value::Number(-0.0));
    }

    let magnitude = total.magnitude();
    // Sums above this bit length exceed binary64 even before rounding.
    if magnitude.bits() > 2098 {
        return Ok(Value::Number(if total.sign() == Sign::Minus { f64::NEG_INFINITY } else { f64::INFINITY }));
    }
    let shift = magnitude.bits().saturating_sub(53);
    let mut significand = (magnitude >> shift).iter_u64_digits().next().unwrap_or(0);
    if shift > 0 && magnitude.bit(shift - 1)
        && (significand & 1 != 0 || magnitude.trailing_zeros().unwrap() < shift - 1)
    {
        significand += 1;
    }
    // The leading significand bit contributes to the biased exponent, including
    // a carry when rounding moves the sum into the next binade.
    let bits = ((shift << 52) + significand).min(f64::INFINITY.to_bits());
    let sign = if total.sign() == Sign::Minus { 1 << 63 } else { 0 };
    Ok(Value::Number(f64::from_bits(sign | bits)))
}

pub fn math_object() -> Value {
    MATH_OBJECT.with(Clone::clone)
}


pub(super) fn make_math_object() -> Value {
    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut storage = storage.borrow_mut();
        storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Math".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        for (name, val) in [
            ("E", std::f64::consts::E),
            ("LN10", std::f64::consts::LN_10),
            ("LN2", std::f64::consts::LN_2),
            ("LOG2E", std::f64::consts::LOG2_E),
            ("LOG10E", std::f64::consts::LOG10_E),
            ("PI", std::f64::consts::PI),
            ("SQRT1_2", std::f64::consts::FRAC_1_SQRT_2),
            ("SQRT2", std::f64::consts::SQRT_2),
        ] {
            storage.define_data(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::Number(val),
                PropertyAttributes { writable: false, enumerable: false, configurable: false },
            );
        }
        let unary: [(&str, fn(f64) -> f64); 19] = [
            ("abs", f64::abs),
            ("acos", f64::acos),
            ("acosh", f64::acosh),
            ("asin", f64::asin),
            ("asinh", f64::asinh),
            ("atan", f64::atan),
            ("atanh", f64::atanh),
            ("cbrt", f64::cbrt),
            ("ceil", f64::ceil),
            ("cos", f64::cos),
            ("cosh", f64::cosh),
            ("exp", f64::exp),
            ("expm1", f64::exp_m1),
            ("floor", f64::floor),
            ("fround", |x| f64::from(x as f32)),
            ("log", f64::ln),
            ("log1p", f64::ln_1p),
            ("log2", f64::log2),
            ("log10", f64::log10),
        ];
        for (name, f) in unary {
            storage.insert_hidden(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| {
                    Ok(Value::Number(f(to_number(&argument(args, 0))?)))
                }).with_builtin_signature(name, 1),
            );
        }
        let unary2: [(&str, fn(f64) -> f64); 9] = [
            ("round", number_round),
            ("sign", |x| if x.is_nan() || x == 0.0 { x } else { x.signum() }),
            ("sin", f64::sin),
            ("sinh", f64::sinh),
            ("sqrt", f64::sqrt),
            ("tan", f64::tan),
            ("tanh", f64::tanh),
            ("trunc", f64::trunc),
            ("f16round", f16_round),
        ];
        for (name, f) in unary2 {
            storage.insert_hidden(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| {
                    Ok(Value::Number(f(to_number(&argument(args, 0))?)))
                }).with_builtin_signature(name, 1),
            );
        }
        storage.insert_hidden(
            JsText::Owned(Rc::new("random".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, _| {
                thread_local! {
                    static RNG: Cell<u64> = Cell::new({
                        let ns = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos() as u64)
                            .unwrap_or(0x9e3779b97f4a7c15);
                        if ns == 0 { 0x9e3779b97f4a7c15 } else { ns }
                    });
                }
                let val = RNG.with(|cell| {
                    let mut x = cell.get();
                    x ^= x >> 12;
                    x ^= x << 25;
                    x ^= x >> 27;
                    cell.set(x);
                    let r = x.wrapping_mul(0x2545F4914F6CDD1D);
                    ((r >> 11) as f64) * (1.0 / 9007199254740992.0)
                });
                Ok(Value::Number(val))
            }).with_builtin_signature("random", 0),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("sumPrecise".encode_utf16().collect())),
            Value::function(math_sum_precise).with_builtin_signature("sumPrecise", 1),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("max".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let mut res = f64::NEG_INFINITY;
                for arg in args {
                    let n = to_number(arg)?;
                    if n.is_nan() { res = n; }
                    if n > res || (n == 0.0 && res == 0.0 && n.is_sign_positive()) { res = n; }
                }
                Ok(Value::Number(res))
            }).with_builtin_signature("max", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("min".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let mut res = f64::INFINITY;
                for arg in args {
                    let n = to_number(arg)?;
                    if n.is_nan() { res = n; }
                    if n < res || (n == 0.0 && res == 0.0 && n.is_sign_negative()) { res = n; }
                }
                Ok(Value::Number(res))
            }).with_builtin_signature("min", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("pow".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Number(number_pow(to_number(&argument(args, 0))?, to_number(&argument(args, 1))?)))
            }).with_builtin_signature("pow", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("atan2".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Number(to_number(&argument(args, 0))?.atan2(to_number(&argument(args, 1))?)))
            }).with_builtin_signature("atan2", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("imul".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let a = to_i32(to_number(&argument(args, 0))?);
                let b = to_i32(to_number(&argument(args, 1))?);
                Ok(Value::Number(f64::from(a.wrapping_mul(b))))
            }).with_builtin_signature("imul", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("clz32".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Number(f64::from(to_u32(to_number(&argument(args, 0))?).leading_zeros())))
            }).with_builtin_signature("clz32", 1),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("hypot".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let values = args.iter().map(to_number).collect::<JsResult<Vec<_>>>()?;
                let scale = values.iter().fold(0.0f64, |scale, n| scale.max(n.abs()));
                if scale.is_infinite() {
                    return Ok(Value::Number(f64::INFINITY));
                }
                if values.iter().any(|n| n.is_nan()) {
                    return Ok(Value::Number(f64::NAN));
                }
                if scale == 0.0 {
                    return Ok(Value::Number(0.0));
                }
                if let [a, b] = values.as_slice() {
                    return Ok(Value::Number(a.hypot(*b)));
                }
                let mut sum = 0.0;
                let mut correction = 0.0;
                for value in values {
                    let scaled = value / scale;
                    let term = scaled * scaled - correction;
                    let next = sum + term;
                    correction = (next - sum) - term;
                    sum = next;
                }
                Ok(Value::Number(scale * sum.sqrt()))
            }).with_builtin_signature("hypot", 2),
        );
    }
    obj
}

