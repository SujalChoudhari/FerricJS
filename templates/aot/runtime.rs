// Runtime operations called by generated Rust. Control flow and calls are compiled.
#![allow(dead_code)]

use std::{
    cell::RefCell,
    collections::HashMap,
    io::{self, Read},
    rc::Rc,
};

pub type JsResult<T> = Result<T, String>;

#[derive(Clone)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Text(Rc<[u16]>),
    Array(ArrayHandle),
    Object(Rc<RefCell<HashMap<Vec<u16>, Value>>>),
}

impl Value {
    pub fn text(text: &[u16]) -> Self {
        Self::Text(Rc::from(text))
    }

    pub fn array(items: Vec<Self>) -> Self {
        Self::Array(ArrayHandle::new(ArrayStorage::General(items)))
    }

    pub fn array_handle(self) -> JsResult<ArrayHandle> {
        match self {
            Self::Array(array) => Ok(array),
            _ => Err("expected array".into()),
        }
    }

    pub fn object() -> Self {
        Self::Object(Rc::default())
    }

    pub fn truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::Text(value) => !value.is_empty(),
            _ => true,
        }
    }

    fn primitive_text(&self) -> JsResult<Vec<u16>> {
        let text = match self {
            Self::Undefined => "undefined".to_owned(),
            Self::Null => "null".to_owned(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) => ryu_js::Buffer::new().format(*value).to_owned(),
            Self::Text(value) => return Ok(value.to_vec()),
            _ => return Err("object-to-primitive conversion is outside the native subset".into()),
        };
        Ok(text.encode_utf16().collect())
    }

    pub fn number(&self) -> JsResult<f64> {
        Ok(match self {
            Self::Number(value) => *value,
            Self::Undefined => f64::NAN,
            Self::Null => 0.0,
            Self::Bool(value) => u8::from(*value).into(),
            Self::Text(value) => parse_number(&String::from_utf16_lossy(value)),
            _ => return Err("object-to-number conversion is outside the native subset".into()),
        })
    }

    pub fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(&a.0, &b.0),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

fn parse_number(input: &str) -> f64 {
    let input = input.trim_matches(|c| {
        matches!(c,
        '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
    });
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

pub fn add(left: Value, right: Value) -> JsResult<Value> {
    if matches!(left, Value::Text(_)) || matches!(right, Value::Text(_)) {
        let mut text = left.primitive_text()?;
        text.extend(right.primitive_text()?);
        return Ok(Value::text(&text));
    }
    Ok(Value::Number(left.number()? + right.number()?))
}

pub fn compare(
    left: Value,
    right: Value,
    predicate: impl FnOnce(std::cmp::Ordering) -> bool,
) -> JsResult<Value> {
    let ordering = match (&left, &right) {
        (Value::Text(left), Value::Text(right)) => Some(left.cmp(right)),
        _ => left.number()?.partial_cmp(&right.number()?),
    };
    Ok(Value::Bool(ordering.is_some_and(predicate)))
}

fn index(key: &[u16]) -> Option<usize> {
    if key.len() > 10 || key.is_empty() || key.len() > 1 && key[0] == u16::from(b'0') {
        return None;
    }
    let mut index = 0u32;
    for unit in key {
        let digit = unit
            .checked_sub(u16::from(b'0'))
            .filter(|digit| *digit <= 9)?;
        index = index.checked_mul(10)?.checked_add(u32::from(digit))?;
    }
    (index < u32::MAX).then_some(index as usize)
}

fn length_key(key: &[u16]) -> bool {
    key.iter().copied().eq("length".encode_utf16())
}

#[derive(Clone)]
pub struct ArrayHandle(Rc<RefCell<ArrayStorage>>);

enum ArrayStorage {
    Packed(Vec<f64>),
    General(Vec<Value>),
}

impl ArrayStorage {
    fn len(&self) -> usize {
        match self {
            Self::Packed(values) => values.len(),
            Self::General(values) => values.len(),
        }
    }

    fn generalize(&mut self) -> &mut Vec<Value> {
        if let Self::Packed(values) = self {
            let elements = std::mem::take(values)
                .into_iter()
                .map(Value::Number)
                .collect();
            *self = Self::General(elements);
        }
        let Self::General(values) = self else {
            unreachable!()
        };
        values
    }
}

fn numeric_index(number: f64) -> Option<usize> {
    (number >= 0.0 && number < f64::from(u32::MAX) && number.fract() == 0.0)
        .then_some(number as usize)
}

impl ArrayHandle {
    fn new(storage: ArrayStorage) -> Self {
        Self(Rc::new(RefCell::new(storage)))
    }

    pub fn packed(values: Vec<f64>) -> Self {
        Self::new(ArrayStorage::Packed(values))
    }

    pub fn len(&self) -> f64 {
        self.0.borrow().len() as f64
    }

    fn at(&self, index: usize) -> Value {
        match &*self.0.borrow() {
            ArrayStorage::Packed(values) => values.get(index).copied().map(Value::Number),
            ArrayStorage::General(values) => values.get(index).cloned(),
        }
        .unwrap_or(Value::Undefined)
    }

    pub fn get_numeric(&self, key: f64) -> Value {
        numeric_index(key).map_or(Value::Undefined, |index| self.at(index))
    }

    pub fn set_numeric(&self, key: f64, value: Value) -> JsResult<Value> {
        self.set(
            numeric_index(key).ok_or("array assignment requires an index")?,
            value,
        )
    }

    fn set(&self, index: usize, value: Value) -> JsResult<Value> {
        let mut storage = self.0.borrow_mut();
        if let ArrayStorage::Packed(values) = &mut *storage
            && let Value::Number(number) = value
            && index <= values.len()
        {
            if index == values.len() {
                values.push(number);
            } else {
                values[index] = number;
            }
            return Ok(Value::Number(number));
        }
        let values = storage.generalize();
        if index >= values.len() {
            let additional = index + 1 - values.len();
            values
                .try_reserve(additional)
                .map_err(|error| error.to_string())?;
            values.resize(index + 1, Value::Undefined);
        }
        values[index] = value.clone();
        Ok(value)
    }

    pub fn push_number(&self, number: f64) -> Value {
        let mut storage = self.0.borrow_mut();
        match &mut *storage {
            ArrayStorage::Packed(values) => values.push(number),
            ArrayStorage::General(values) => values.push(Value::Number(number)),
        }
        Value::Number(storage.len() as f64)
    }

    fn push(&self, args: &[Value]) -> Value {
        let mut storage = self.0.borrow_mut();
        if let ArrayStorage::Packed(values) = &mut *storage
            && args.iter().all(|arg| matches!(arg, Value::Number(_)))
        {
            values.extend(args.iter().filter_map(|arg| match arg {
                Value::Number(number) => Some(*number),
                _ => None,
            }));
        } else {
            storage.generalize().extend_from_slice(args);
        }
        Value::Number(storage.len() as f64)
    }

    fn pop(&self) -> Value {
        match &mut *self.0.borrow_mut() {
            ArrayStorage::Packed(values) => values.pop().map(Value::Number),
            ArrayStorage::General(values) => values.pop(),
        }
        .unwrap_or(Value::Undefined)
    }
}

pub fn get(target: Value, key: Value) -> JsResult<Value> {
    if let Value::Array(values) = &target
        && let Value::Number(key) = key
    {
        return Ok(values.get_numeric(key));
    }
    let key = key.primitive_text()?;
    match target {
        Value::Array(values) => {
            if length_key(&key) {
                return Ok(Value::Number(values.len()));
            }
            Ok(index(&key).map_or(Value::Undefined, |index| values.at(index)))
        }
        Value::Text(text) => {
            if length_key(&key) {
                return Ok(Value::Number(text.len() as f64));
            }
            Ok(index(&key)
                .and_then(|index| text.get(index))
                .map_or(Value::Undefined, |unit| Value::text(&[*unit])))
        }
        Value::Object(values) => Ok(values
            .borrow()
            .get(&key)
            .cloned()
            .unwrap_or(Value::Undefined)),
        _ => Err("property read requires an array, string, or object".into()),
    }
}

pub fn set(target: Value, key: Value, value: Value) -> JsResult<Value> {
    match target {
        Value::Array(values) => {
            if let Value::Number(key) = key {
                return values.set_numeric(key, value);
            }
            let index =
                index(&key.primitive_text()?).ok_or("array assignment requires an index")?;
            return values.set(index, value);
        }
        Value::Object(values) => {
            let key = key.primitive_text()?;
            if key.iter().copied().eq("__proto__".encode_utf16()) {
                return Err("prototype mutation is outside the native subset".into());
            }
            values.borrow_mut().insert(key, value.clone());
        }
        _ => return Err("property assignment requires an array or object".into()),
    }
    Ok(value)
}

pub fn method(target: Value, key: &'static str, args: Vec<Value>) -> JsResult<Value> {
    match (target, key, args.as_slice()) {
        (Value::Array(values), "push", args) => Ok(values.push(args)),
        (Value::Array(values), "pop", []) => Ok(values.pop()),
        (Value::Text(text), "trim", []) => {
            let whitespace = |unit: &u16| matches!(*unit, 9..=13 | 32 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028..=0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff);
            let start = text
                .iter()
                .position(|unit| !whitespace(unit))
                .unwrap_or(text.len());
            let end = text
                .iter()
                .rposition(|unit| !whitespace(unit))
                .map_or(start, |index| index + 1);
            Ok(Value::text(&text[start..end]))
        }
        (Value::Text(text), "split", [Value::Text(separator)]) => {
            if separator.is_empty() {
                return Ok(Value::array(
                    text.iter().map(|unit| Value::text(&[*unit])).collect(),
                ));
            }
            let mut rest = &text[..];
            let mut parts = Vec::new();
            while let Some(index) = rest
                .windows(separator.len())
                .position(|window| window == &separator[..])
            {
                parts.push(Value::text(&rest[..index]));
                rest = &rest[index + separator.len()..];
            }
            parts.push(Value::text(rest));
            Ok(Value::array(parts))
        }
        _ => Err(format!("unsupported receiver or arguments for {key}")),
    }
}

pub fn read_text() -> JsResult<Value> {
    let mut input = String::new();
    match std::env::args_os().nth(1) {
        Some(path) if path != "-" => {
            input = std::fs::read_to_string(path).map_err(|error| error.to_string())?
        }
        _ => {
            io::stdin()
                .read_to_string(&mut input)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(Value::text(&input.encode_utf16().collect::<Vec<_>>()))
}

pub fn log(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Number(number) if number == 0.0 && number.is_sign_negative()) {
        println!("-0");
    } else {
        println!("{}", String::from_utf16_lossy(&value.primitive_text()?));
    }
    Ok(Value::Undefined)
}

pub fn error_text(value: Value) -> String {
    value
        .primitive_text()
        .map(|text| String::from_utf16_lossy(&text))
        .unwrap_or_else(|reason| reason)
}

pub fn monotonic_millis() -> Value {
    use std::{sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    Value::Number(START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0)
}
