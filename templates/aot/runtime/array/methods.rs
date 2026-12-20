use crate::runtime::*;

pub enum MethodCall {
    Property { receiver: Value, callee: Value },
    Intrinsic { receiver: Value, name: &'static str },
}

impl MethodCall {
    pub fn invoke(self, args: Vec<Value>) -> JsResult<Value> {
        match self {
            Self::Property { receiver, callee } => callee.call_with_receiver(receiver, &args),
            Self::Intrinsic { receiver, name } => method(receiver, name, args),
        }
    }
}

pub fn prepare_method(receiver: Value, name: &'static str) -> JsResult<MethodCall> {
    if let Value::Array(array) = &receiver
        && (array.0.prototype.borrow().is_some()
            || matches!(name, "push" | "pop" | "indexOf" | "includes" | "reverse" | "fill"))
    {
        let callee = get(&receiver, &Value::text_vec(name.encode_utf16().collect()))?;
        return Ok(MethodCall::Property { receiver, callee });
    }
    if let Value::Array(array) = &receiver
        && let Some(callee) = array.named_method(name)
    {
        return Ok(MethodCall::Property { receiver, callee });
    }
    let is_intrinsic = match receiver {
        _ if matches!(name, "toLocaleString" | "__defineGetter__" | "__defineSetter__"
            | "__lookupGetter__" | "__lookupSetter__") => false,
        Value::Array(_) => !matches!(name, "join" | "toString" | "propertyIsEnumerable"),
        _ => false,
    };
    if is_intrinsic {
        if let Value::Array(array) = &receiver
            && let Some(callee) = array.named_method(name)
        {
            return Ok(MethodCall::Property { receiver, callee });
        }
        Ok(MethodCall::Intrinsic { receiver, name })
    } else {
        let callee = get(&receiver, &Value::text_vec(name.encode_utf16().collect()))?;
        Ok(MethodCall::Property { receiver, callee })
    }
}

pub fn method(target: Value, key: &'static str, args: Vec<Value>) -> JsResult<Value> {
    if matches!(target, Value::Array(_)) && matches!(key, "slice" | "splice" | "map" | "filter" | "concat" | "push" | "pop" | "indexOf" | "includes" | "reverse" | "fill") {
        let callee = get(&target, &Value::text_vec(key.encode_utf16().collect()))?;
        return callee.call_with_receiver(target, &args);
    }
    if let Value::Array(array) = &target
        && (array.has_indexed_metadata() || array.0.length_read_only.get() || array.0.non_extensible.get()
            || array.is_sparse())
    {
        return array_property_method(target, key, &args);
    }
    match (target, key, args.as_slice()) {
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
            Ok(Value::Text(text.slice_range(start, end)))
        }
        (Value::Text(text), "charCodeAt", args) => {
            let index = to_number(&argument(&args, 0))?.trunc();
            let index = if index.is_nan() { 0.0 } else { index };
            if index < 0.0 || index >= text.len() as f64 {
                return Ok(Value::Number(f64::NAN));
            }
            Ok(Value::Number(f64::from(text[index as usize])))
        }
        (Value::Text(text), "slice" | "substring", args) => {
            let len = text.len() as isize;
            let clamp_idx = |v: &Value, is_slice: bool| -> JsResult<isize> {
                let n = v.number()?;
                if n.is_nan() {
                    return Ok(0);
                }
                let t = n.trunc() as isize;
                if is_slice && t < 0 {
                    Ok((len + t).max(0))
                } else {
                    Ok(t.clamp(0, len))
                }
            };
            let is_slice = key == "slice";
            let start = match args.first() {
                None | Some(Value::Undefined) => 0,
                Some(v) => clamp_idx(v, is_slice)?,
            };
            let end = match args.get(1) {
                None | Some(Value::Undefined) => len,
                Some(v) => clamp_idx(v, is_slice)?,
            };
            let (a, b) = if !is_slice && start > end {
                (end as usize, start as usize)
            } else if start >= end {
                (0, 0)
            } else {
                (start as usize, end as usize)
            };
            Ok(Value::text(&text[a..b]))
        }
        (Value::Text(text), "indexOf", args) => {
            let sub = match args.first() {
                Some(v) => to_string(v.clone())?.primitive_text()?,
                None => "undefined".encode_utf16().collect(),
            };
            let from = match args.get(1) {
                None | Some(Value::Undefined) => 0usize,
                Some(v) => (to_number(v)?.trunc().max(0.0) as usize).min(text.len()),
            };
            if sub.is_empty() {
                return Ok(Value::Number(from as f64));
            }
            let pos = text[from..]
                .windows(sub.len())
                .position(|w| w == sub.as_slice())
                .map_or(-1.0, |p| (from + p) as f64);
            Ok(Value::Number(pos))
        }
        (Value::Text(text), "startsWith", args) => {
            let search = argument(&args, 0);
            if is_regexp(&search)? {
                return Err(JsError::Thrown(Value::error("TypeError", "String.prototype.startsWith requires a non-RegExp search string")));
            }
            let sub = to_string(search)?.primitive_text()?;
            let position = to_number(&argument(&args, 1))?.trunc();
            let start = position.clamp(0.0, text.len() as f64) as usize;
            Ok(Value::Bool(text[start..].starts_with(&sub)))
        }
        (target, key, args) => method_fallback(target, key, &args),
    }
}

fn method_fallback(target: Value, key: &str, args: &[Value]) -> JsResult<Value> {
    match (target, key, args) {
        (Value::Array(values), "shift", []) => {
            let mut storage = values.0.elements.borrow_mut();
            let first = match &mut *storage {
                ArrayStorage::Packed(nums) => {
                    if nums.is_empty() {
                        Value::Undefined
                    } else {
                        Value::Number(nums.remove(0))
                    }
                }
                ArrayStorage::General(vals) => {
                    if vals.is_empty() {
                        Value::Undefined
                    } else {
                        vals.remove(0)
                    }
                }
            };
            Ok(first.materialize())
        }
        (receiver @ Value::Array(_), key, args) => {
            let callee = get(&Value::Object(ARRAY_PROTOTYPE.with(Clone::clone)), &Value::text_vec(key.encode_utf16().collect()))?;
            callee.call_with_receiver(receiver, &args)
        }
        (receiver @ Value::Text(_), key, args) => {
            let proto = get(&string_function(), &Value::static_text(PROTOTYPE_KEY))?;
            let callee = get(&proto, &Value::text_vec(key.encode_utf16().collect()))?;
            callee.call_with_receiver(receiver, &args)
        }
        _ => Err(format!("unsupported receiver or arguments for {key}").into()),
    }

}

pub fn array_builtin(receiver: Value, method: &str, args: &[Value]) -> JsResult<Value> {
    let target = object_receiver(receiver)?;
    if let Value::Array(values) = &target
        && !values.has_indexed_metadata()
        && !values.is_sparse()
        && !values.0.length_read_only.get()
        && !values.0.non_extensible.get()
        && (method != "push" && matches!(*values.0.elements.borrow(), ArrayStorage::Packed(_))
            || !array_has_indexed_prototype(&target)?)
    {
        match method {
            "push" if values.len_int() as u64 + args.len() as u64 <= u32::MAX as u64 => {
                return Ok(values.push(args));
            }
            "pop" => return Ok(values.pop()),
            "fill" if args.len() <= 1 => {
                let val = args.first().cloned().unwrap_or(Value::Undefined);
                let mut storage = values.0.elements.borrow_mut();
                if let ArrayStorage::Packed(nums) = &mut *storage
                    && let Value::Number(n) = val
                {
                    nums.fill(n);
                } else {
                    storage.generalize().fill(val);
                }
                return Ok(Value::Array(values.clone()));
            }
            "indexOf" if args.len() <= 1 => {
                let target = args.first().cloned().unwrap_or(Value::Undefined);
                let storage = values.0.elements.borrow();
                let found = match &*storage {
                    ArrayStorage::Packed(nums) => match target {
                        Value::Number(n) => nums.iter().position(|x| *x == n),
                        _ => None,
                    },
                    ArrayStorage::General(vals) => vals.iter().position(|v| v.equals(&target)),
                };
                return Ok(Value::Number(found.map_or(-1.0, |i| i as f64)));
            }
            "includes" if args.len() <= 1 => {
                let target = args.first().cloned().unwrap_or(Value::Undefined);
                let storage = values.0.elements.borrow();
                let found = match &*storage {
                    ArrayStorage::Packed(nums) => match target {
                        Value::Number(n) => nums.iter().any(|x| *x == n || (x.is_nan() && n.is_nan())),
                        _ => false,
                    },
                    ArrayStorage::General(vals) => vals.iter().any(|v| {
                        v.equals(&target)
                            || matches!((v, &target), (Value::Hole, Value::Undefined))
                            || matches!((v, &target), (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan())
                    }),
                };
                return Ok(Value::Bool(found));
            }
            "reverse" => {
                let mut storage = values.0.elements.borrow_mut();
                match &mut *storage {
                    ArrayStorage::Packed(nums) => nums.reverse(),
                    ArrayStorage::General(vals) => vals.reverse(),
                }
                return Ok(Value::Array(values.clone()));
            }
            _ => {}
        }
    }
    array_property_method(target, method, args)
}

pub fn array_has_indexed_prototype(target: &Value) -> JsResult<bool> {
    let mut parent = lookup_prototype(target)?;
    while !matches!(parent, Value::Null) {
        let (Value::Object(storage) | Value::Error(storage)) = &parent else {
            return Ok(true);
        };
        {
            let storage = storage.borrow();
            if matches!(storage.boxed_primitive, Some(Value::Text(_)))
                || storage.insertion_order.iter().any(|key| index(key).is_some())
            {
                return Ok(true);
            }
        }
        parent = lookup_prototype(&parent)?;
    }
    Ok(false)
}

pub fn array_property_method(target: Value, method: &str, args: &[Value]) -> JsResult<Value> {
    let length = length_of_array_like(&target)? as i64;
    let number_key = |index: i64| Value::Number(index as f64);
    let has = |index| has_property(number_key(index), target.clone()).map(|value| value.truthy());
    let read = |index| get(&target, &number_key(index));
    let write = |index, value| set_property(&target, &number_key(index), value, true);
    let remove = |index| delete_property(target.clone(), number_key(index), true);
    let resize = |length| set_property(&target, &Value::static_text(LENGTH_KEY), number_key(length), true);
    let relative_index = |value: &Value| -> JsResult<i64> {
        let from = to_number(value)?.trunc() as i64;
        Ok(if from < 0 { length.saturating_add(from).max(0) } else { from.min(length) })
    };
    match method {
        "push" => {
            let next = checked_array_like_growth(length as usize, args.len())?;
            for (offset, value) in args.iter().enumerate() {
                write(length + offset as i64, value.clone())?;
            }
            resize(next as i64)?;
            Ok(number_key(next as i64))
        }
        "pop" | "shift" if length == 0 => {
            resize(0)?;
            Ok(Value::Undefined)
        }
        "pop" => {
            let value = read(length - 1)?;
            remove(length - 1)?;
            resize(length - 1)?;
            Ok(value)
        }
        "shift" => {
            let value = read(0)?;
            for source in 1..length {
                if has(source)? {
                    write(source - 1, read(source)?)?;
                } else {
                    remove(source - 1)?;
                }
            }
            remove(length - 1)?;
            resize(length - 1)?;
            Ok(value)
        }
        "reverse" => {
            for lower in 0..length / 2 {
                let upper = length - lower - 1;
                let lower_value = if has(lower)? { Some(read(lower)?) } else { None };
                let upper_value = if has(upper)? { Some(read(upper)?) } else { None };
                match (lower_value, upper_value) {
                    (Some(lower_value), Some(upper_value)) => {
                        write(lower, upper_value)?;
                        write(upper, lower_value)?;
                    }
                    (None, Some(upper_value)) => {
                        write(lower, upper_value)?;
                        remove(upper)?;
                    }
                    (Some(lower_value), None) => {
                        remove(lower)?;
                        write(upper, lower_value)?;
                    }
                    (None, None) => {}
                }
            }
            Ok(target)
        }
        "fill" => {
            let start = relative_index(&argument(args, 1))?;
            let end = match args.get(2) {
                None | Some(Value::Undefined) => length,
                Some(value) => relative_index(value)?,
            };
            let value = argument(args, 0);
            if let Value::Array(array) = &target
                && !array.has_indexed_metadata()
                && !array.0.non_extensible.get()
                && !array.0.length_read_only.get()
                && !array_has_indexed_prototype(&target)?
            {
                for index in start..end {
                    array.set(index as usize, value.clone())?;
                }
            } else {
                for index in start..end {
                    write(index, value.clone())?;
                }
            }
            Ok(target)
        }
        "indexOf" | "includes" => array_index_of_or_includes(target, method, &args),
        _ => Err(format!("unsupported array method {method}").into()),
    }
}

fn array_index_of_or_includes(target: Value, method: &str, args: &[Value]) -> JsResult<Value> {
    let length = length_of_array_like(&target)? as i64;
    let number_key = |index: i64| Value::Number(index as f64);
    let has = |index| has_property(number_key(index), target.clone()).map(|value| value.truthy());
    let read = |index| get(&target, &number_key(index));
    let relative_index = |value: &Value| -> JsResult<i64> {
        let from = to_number(value)?.trunc() as i64;
        Ok(if from < 0 { length.saturating_add(from).max(0) } else { from.min(length) })
    };
    if length == 0 {
                return Ok(if method == "indexOf" { Value::Number(-1.0) } else { Value::Bool(false) });
            }
            let needle = argument(args, 0);
            let start = relative_index(&argument(args, 1))?;
            let mut cursor = start as u64;
            while let Some(position) = next_array_iteration_index(&target, cursor, length as u64)? {
                if position > cursor && method == "includes" && matches!(needle, Value::Undefined) {
                    return Ok(Value::Bool(true));
                }
                cursor = position + 1;
                let index = position as i64;
                if method == "indexOf" && !has(index)? {
                    continue;
                }
                let item = read(index)?;
                if item.equals(&needle)
                    || method == "includes" && matches!((&item, &needle),
                        (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan())
                {
                    return Ok(if method == "indexOf" { number_key(index) } else { Value::Bool(true) });
                }
            }
            if cursor < length as u64 && method == "includes" && matches!(needle, Value::Undefined) {
                return Ok(Value::Bool(true));
            }
            Ok(if method == "indexOf" { Value::Number(-1.0) } else { Value::Bool(false) })

}
