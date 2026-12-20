use crate::runtime::*;

use super::*;

pub fn concat_text(parts: &[Value]) -> JsResult<Value> {
    let mut text = Vec::with_capacity(parts.len() * 8);
    for part in parts {
        part.primitive_text_into(&mut text)?;
    }
    Ok(Value::text_vec(text))
}

#[inline(always)]
pub fn text_append_parts(target: &mut Value, parts: &[Value]) -> JsResult<()> {
    if let Value::Text(JsText::Owned(rc)) = target
        && let Some(buf) = Rc::get_mut(rc)
    {
        for part in parts {
            part.primitive_text_into(buf)?;
        }
        return Ok(());
    }
    let mut text = target.primitive_text()?;
    for part in parts {
        part.primitive_text_into(&mut text)?;
    }
    *target = Value::text_vec(text);
    Ok(())
}


#[inline]

pub fn str_char_code_at(value: &Value, idx: i64) -> JsResult<f64> {
    match value {
        Value::Text(text) => {
            if idx >= 0
                && let Some(&unit) = text.get(idx as usize)
            {
                Ok(f64::from(unit))
            } else {
                Ok(f64::NAN)
            }
        }
        _ => method(value.clone(), "charCodeAt", vec![Value::Number(idx as f64)])?.number(),
    }
}

#[inline(always)]
pub fn str_len_int(value: &Value) -> JsResult<i64> {
    match value {
        Value::Text(text) => Ok(text.len() as i64),
        _ => Ok(to_i32(get(value, &Value::static_text(&[108, 101, 110, 103, 116, 104]))?.number()?) as i64),
    }
}

#[inline(always)]
pub fn str_trim(value: &Value) -> JsResult<Value> {
    match value {
        Value::Text(text) => {
            let whitespace = |unit: &u16| matches!(*unit, 9..=13 | 32 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028..=0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff);
            let start = text.iter().position(|unit| !whitespace(unit)).unwrap_or(text.len());
            let end = text.iter().rposition(|unit| !whitespace(unit)).map_or(start, |index| index + 1);
            if start == 0 && end == text.len() {
                Ok(value.clone())
            } else {
                Ok(Value::text(&text[start..end]))
            }
        }
        _ => method(value.clone(), "trim", vec![]),
    }
}

#[inline]

pub fn install_string_statics(properties: &mut ObjectStorage) {
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    properties.insert_hidden(js("fromCharCode"), Value::compiled_function(false, |_, _, args| {
        let units = args.iter().map(|arg| Ok(to_u32(to_number(arg)?) as u16))
            .collect::<JsResult<Vec<_>>>()?;
        Ok(Value::text_vec(units))
    }).with_builtin_signature("fromCharCode", 1));

    properties.insert_hidden(js("fromCodePoint"), Value::compiled_function(false, |_, _, args| {
        let mut units = Vec::new();
        for arg in args {
            let point = to_number(arg)?;
            if !(0.0..=0x10FFFF as f64).contains(&point) || point.trunc() != point {
                return Err(JsError::Thrown(Value::error("RangeError", "Invalid code point")));
            }
            let point = point as u32;
            if point <= 0xFFFF {
                units.push(point as u16);
            } else {
                let offset = point - 0x10000;
                units.push(0xD800 | (offset >> 10) as u16);
                units.push(0xDC00 | (offset & 0x3FF) as u16);
            }
        }
        Ok(Value::text_vec(units))
    }).with_builtin_signature("fromCodePoint", 1));

    properties.insert_hidden(js("raw"), Value::compiled_function(false, |_, _, args| {
        let template = to_with_object(argument(args, 0))?;
        let raw = to_with_object(get(&template, &Value::static_text(RAW_KEY))?)?;
        let length = length_of_array_like(&raw)?;
        let mut units = Vec::new();
        for index in 0..length {
            let segment = get(&raw, &Value::Number(index as f64))?;
            units.extend(to_string(segment)?.primitive_text()?);
            if index + 1 < length && let Some(substitution) = args.get(index + 1) {
                units.extend(to_string(substitution.clone())?.primitive_text()?);
            }
        }
        Ok(Value::text_vec(units))
    }).with_builtin_signature("raw", 1));
}

pub fn normalize_utf16(input: &[u16], normalize: impl for<'a> Fn(&'a [u16]) -> std::borrow::Cow<'a, [u16]>) -> Vec<u16> {
    // Unpaired surrogates are preserved and separate normalization runs.
    let mut output = Vec::with_capacity(input.len());
    let mut start = 0;
    let mut index = 0;
    while index < input.len() {
        let unit = input[index];
        if matches!(unit, 0xd800..=0xdbff) && matches!(input.get(index + 1), Some(0xdc00..=0xdfff)) {
            index += 2;
            continue;
        }
        if matches!(unit, 0xd800..=0xdfff) {
            output.extend_from_slice(&normalize(&input[start..index]));
            output.push(unit);
            start = index + 1;
        }
        index += 1;
    }
    output.extend_from_slice(&normalize(&input[start..]));
    output
}

pub fn is_regexp(value: &Value) -> JsResult<bool> {
    if !value.is_object() {
        return Ok(false);
    }
    let matcher = get(value, &Value::Symbol(SYM_MATCH))?;
    Ok(if matches!(matcher, Value::Undefined) {
        matches!(value, Value::RegExp(_))
    } else {
        matcher.truthy()
    })
}

pub fn string_symbol_method(value: &Value, symbol: u64) -> JsResult<Option<Value>> {
    if !value.is_object() {
        return Ok(None);
    }
    let method = get(value, &Value::Symbol(symbol))?;
    if matches!(method, Value::Undefined | Value::Null) {
        return Ok(None);
    }
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "String protocol method is not callable")));
    }
    Ok(Some(method))
}

pub fn append_string_replacement(out: &mut Vec<u16>, replacement: &[u16], input: &[u16], start: usize, end: usize) {
    let mut units = replacement.iter().copied().peekable();
    while let Some(unit) = units.next() {
        if unit != u16::from(b'$') {
            out.push(unit);
            continue;
        }
        match units.peek().copied() {
            Some(0x24) => out.push(unit),
            Some(0x26) => out.extend_from_slice(&input[start..end]),
            Some(0x60) => out.extend_from_slice(&input[..start]),
            Some(0x27) => out.extend_from_slice(&input[end..]),
            _ => {
                out.push(unit);
                continue;
            }
        }
        units.next();
    }
}

pub fn append_case_mapped(result: &mut Vec<u16>, units: &[u16], uppercase: bool) {
    let text = String::from_utf16(units).expect("case mapping receives valid UTF-16");
    let mapped = if uppercase { text.to_uppercase() } else { text.to_lowercase() };
    result.extend(mapped.encode_utf16());
}


mod extra_methods;
pub use extra_methods::*;
