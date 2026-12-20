use crate::runtime::*;

use super::*;

pub fn index(key: &[u16]) -> Option<usize> {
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

// Recognize the Number-to-String round trip, including the special "-0" case.
pub fn canonical_numeric_index(key: &[u16]) -> Option<f64> {
    if let Some(index) = index(key) {
        return Some(index as f64);
    }
    let text = String::from_utf16(key).ok()?;
    if text == "-0" {
        return Some(-0.0);
    }
    let number = parse_number(&text);
    (ryu_js::Buffer::new().format(number) == text).then_some(number)
}

pub fn typed_array_index<'a>(target: &'a Value, key: PropKey<'_>) -> Option<(&'a TypedArrayHandle, f64)> {
    match (target, key) {
        (Value::TypedArray(array), PropKey::Text(key)) => Some((array, canonical_numeric_index(key)?)),
        _ => None,
    }
}

pub fn length_key(key: &[u16]) -> bool {
    key == LENGTH_KEY
}

pub fn get(target: &Value, key: &Value) -> JsResult<Value> {
    if let Value::Number(number) = key {
        if let Value::TypedArray(array) = target {
            // A numeric key is always canonical, and Number::toString maps -0 to "0".
            let index = if *number == 0.0 { 0.0 } else { *number };
            return Ok(array.read_element(typed_array::element_index(index)).unwrap_or(Value::Undefined));
        }
        if let Value::Array(array) = target
            && !array.has_indexed_metadata()
            && let Some(index) = numeric_index(*number)
            && let Some(value) = array.own_element(index)
        {
            return Ok(value);
        }
    }
    if let (Value::Array(array), Value::Text(key)) = (target, key)
        && length_key(key)
    {
        return Ok(Value::Number(array.len_int() as f64));
    }
    if let (Value::Object(object) | Value::Error(object), Value::Text(key)) = (target, key) {
        let storage = object.borrow();
        if storage.accessor(key).is_none() && !storage.global_bindings.contains_key(key.as_ref())
            && !storage.mapped_arguments.as_ref().is_some_and(|mapped| mapped.contains_key(key.as_ref()))
            && let Some(value) = storage.get(key)
        {
            return Ok(value.clone());
        }
    }
    get_with_receiver(target, key, target)
}

pub fn get_with_receiver(target: &Value, key: &Value, receiver: &Value) -> JsResult<Value> {
    let key = property_key(key.clone())?;
    get_property_key_with_receiver(target, &key, receiver)
}

pub fn get_property_key_with_receiver(target: &Value, key: &OwnedPropKey, receiver: &Value) -> JsResult<Value> {
    if let Value::Proxy(proxy) = target {
        let key_val = key.clone().into_value();
        let (inner_target, handler, trap) = proxy.trap("get")?;
        if let Some(trap) = trap {
            let res = trap.call_with_receiver(handler, &[inner_target.clone(), key_val, receiver.clone()])?;
            if let Some(target_desc) = own_property_key(&inner_target, key.as_ref())? {
                if !target_desc.configurable {
                    if target_desc.accessor.is_none() && !target_desc.writable && !same_value(&res, &target_desc.value) {
                        return Err(JsError::Thrown(Value::error("TypeError", "Proxy get trap invariant violation")));
                    }
                    if let Some(acc) = &target_desc.accessor && matches!(acc.getter, Value::Undefined) && !matches!(res, Value::Undefined) {
                        return Err(JsError::Thrown(Value::error("TypeError", "Proxy get trap invariant violation")));
                    }
                }
            }
            return Ok(res);
        }
        return get_property_key_with_receiver(&inner_target, key, receiver);
    }
    if matches!(target, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot read a property of null or undefined")));
    }
    if let Some((array, index)) = typed_array_index(target, key.as_ref()) {
        return Ok(array.valid_index(index).and_then(|index| array.read_element(index)).unwrap_or(Value::Undefined));
    }
    let mut property = own_property_key(target, key.as_ref())?;
    if property.is_none() {
        let mut parent = lookup_prototype(target)?;
        while !matches!(parent, Value::Null) {
            if matches!(parent, Value::Proxy(_) | Value::TypedArray(_)) {
                return get_property_key_with_receiver(&parent, key, receiver);
            }
            property = own_property_key(&parent, key.as_ref())?;
            if property.is_some() {
                break;
            }
            parent = lookup_prototype(&parent)?;
        }
    }
    let Some(property) = property else { return Ok(Value::Undefined); };
    match property.accessor {
        Some(accessor) if matches!(accessor.getter, Value::Undefined) => Ok(Value::Undefined),
        Some(accessor) => accessor.getter.call_with_receiver(receiver.clone(), &[]),
        None => Ok(property.value),
    }
}

pub fn lookup_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    lookup_property_key(target, PropKey::Text(key))
}

pub fn lookup_property_key(target: &Value, key: PropKey<'_>) -> JsResult<Option<OwnProperty>> {
    if let Some(property) = own_property_key(target, key)? {
        return Ok(Some(property));
    }
    let mut parent = lookup_prototype(target)?;
    while !matches!(parent, Value::Null) {
        if let Some(property) = own_property_key(&parent, key)? {
            return Ok(Some(property));
        }
        parent = lookup_prototype(&parent)?;
    }
    Ok(None)
}

pub fn lookup_prototype(target: &Value) -> JsResult<Value> {
    get_prototype_of(target.clone())
}


mod define;
mod lookup;
mod set;

pub use define::*;
pub use lookup::*;
pub use set::*;
