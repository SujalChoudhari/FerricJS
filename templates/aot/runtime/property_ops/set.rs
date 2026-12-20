use crate::runtime::*;

pub fn set(target: &Value, key: &Value, value: Value) -> JsResult<Value> {
    set_property(target, key, value, false)
}

pub fn property_key(key: Value) -> JsResult<OwnedPropKey> {
    match key {
        Value::Symbol(id) => Ok(OwnedPropKey::Symbol(id)),
        Value::Text(text) => Ok(OwnedPropKey::Text(text)),
        _ if key.is_object() => {
            let primitive = to_primitive(key, Some("string"))?;
            match primitive {
                Value::Symbol(id) => Ok(OwnedPropKey::Symbol(id)),
                _ => Ok(OwnedPropKey::Text(primitive.key_rc()?)),
            }
        }
        _ => Ok(OwnedPropKey::Text(key.key_rc()?)),
    }
}


pub fn set_property(target: &Value, key: &Value, value: Value, strict: bool) -> JsResult<Value> {
    if let (Value::TypedArray(array), Value::Number(number)) = (target, key) {
        if array.buffer.immutable {
            return reject_property_write(value, strict);
        }
        let index = if *number == 0.0 { 0.0 } else { *number };
        array.write_element(typed_array::element_index(index), &value)?;
        return Ok(value);
    }
    set_property_with_receiver(target, key, value, target, strict)
}

pub fn set_property_with_receiver(target: &Value, key: &Value, value: Value, receiver: &Value, strict: bool) -> JsResult<Value> {
    let key = property_key(key.clone())?;
    set_property_key_with_receiver(target, key, value, receiver, strict)
}

pub fn set_typed_array_index(target: &Value, key: PropKey<'_>, value: &Value, receiver: &Value) -> JsResult<Option<bool>> {
    let Some((array, index)) = typed_array_index(target, key) else { return Ok(None); };
    if array.buffer.immutable {
        return Ok(Some(false));
    }
    if same_value(target, receiver) {
        // Even an invalid index coerces the value. Recheck bounds after coercion in write_element.
        array.write_element(typed_array::element_index(index), value)?;
        return Ok(Some(true));
    }
    Ok(array.valid_index(index).is_none().then_some(true))
}

pub fn reflect_set(target: &Value, key: OwnedPropKey, value: Value, receiver: &Value) -> JsResult<Value> {
    if let Value::Proxy(proxy) = target {
        let key_val = key.into_value();
        let (inner, handler, trap) = proxy.trap("set")?;
        if let Some(trap) = trap {
            return Ok(Value::Bool(trap.call_with_receiver(handler, &[inner, key_val, value, receiver.clone()])?.truthy()));
        }
        return reflect_set(&inner, property_key(key_val)?, value, receiver);
    }
    if matches!(target, Value::Namespace(_)) {
        return Ok(Value::Bool(false));
    }
    if let Some(written) = set_typed_array_index(target, key.as_ref(), &value, receiver)? {
        return Ok(Value::Bool(written));
    }
    let property = own_property_key(target, key.as_ref())?;
    if property.is_none() {
        let parent = lookup_prototype(target)?;
        if !matches!(parent, Value::Null) {
            return reflect_set(&parent, key, value, receiver);
        }
    }
    if let Some(property) = property {
        if let Some(accessor) = property.accessor {
            if matches!(accessor.setter, Value::Undefined) {
                return Ok(Value::Bool(false));
            }
            accessor.setter.call_with_receiver(receiver.clone(), &[value])?;
            return Ok(Value::Bool(true));
        }
        if !property.writable {
            return Ok(Value::Bool(false));
        }
    }
    if !receiver.is_object() {
        return Ok(Value::Bool(false));
    }
    let existing = own_property_key(receiver, key.as_ref())?;
    if existing.as_ref().is_some_and(|property| property.accessor.is_some() || !property.writable) {
        return Ok(Value::Bool(false));
    }
    let new_attribute = existing.is_none().then_some(true);
    try_apply_property_update(receiver, key, PropertyUpdate {
        value: Some(value),
        writable: new_attribute,
        enumerable: new_attribute,
        configurable: new_attribute,
        getter: None,
        setter: None,
    }).map(Value::Bool)
}

pub fn set_property_key_with_receiver(target: &Value, key: OwnedPropKey, value: Value, receiver: &Value, strict: bool) -> JsResult<Value> {
    if let Value::Proxy(proxy) = target {
        let key_val = key.clone().into_value();
        let (inner, handler, trap) = proxy.trap("set")?;
        if let Some(trap) = trap {
            let ok = trap.call_with_receiver(handler, &[inner.clone(), key_val, value.clone(), receiver.clone()])?.truthy();
            if ok && let Some(target_desc) = own_property_key(&inner, key.as_ref())? && !target_desc.configurable {
                if target_desc.accessor.is_none() && !target_desc.writable && !same_value(&value, &target_desc.value) {
                    return Err(JsError::Thrown(Value::error("TypeError", "Proxy set trap invariant violation")));
                }
                if let Some(acc) = &target_desc.accessor && matches!(acc.setter, Value::Undefined) {
                    return Err(JsError::Thrown(Value::error("TypeError", "Proxy set trap invariant violation")));
                }
            }
            if !ok && strict {
                return Err(JsError::Thrown(Value::error("TypeError", "Proxy set trap returned falsy")));
            }
            return Ok(value);
        }
        return set_property_key_with_receiver(&inner, key, value, receiver, strict);
    }
    if matches!(target, Value::Namespace(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "module namespace properties are read-only")));
    }
    if let Some(written) = set_typed_array_index(target, key.as_ref(), &value, receiver)? {
        return if written { Ok(value) } else { reject_property_write(value, strict) };
    }
    let property = own_property_key(target, key.as_ref())?;
    if let Some(res) = set_prototype_chain_property(target, &key, &value, receiver, strict, property)? {
        return Ok(res);
    }
    set_own_property_key(target, key, value, receiver, strict)
}

fn set_prototype_chain_property(
    target: &Value,
    key: &OwnedPropKey,
    value: &Value,
    receiver: &Value,
    strict: bool,
    mut property: Option<OwnProperty>,
) -> JsResult<Option<Value>> {
    if property.is_none() {
        let mut parent = lookup_prototype(target)?;
        while !matches!(parent, Value::Null) {
            if matches!(parent, Value::Proxy(_) | Value::TypedArray(_)) {
                return Ok(Some(set_property_key_with_receiver(
                    &parent,
                    key.clone(),
                    value.clone(),
                    receiver,
                    strict,
                )?));
            }
            property = own_property_key(&parent, key.as_ref())?;
            if property.is_some() {
                break;
            }
            parent = lookup_prototype(&parent)?;
        }
    }
    if let Some(property) = property {
        if let Some(accessor) = property.accessor {
            if matches!(accessor.setter, Value::Undefined) {
                return Ok(Some(reject_property_write(value.clone(), strict)?));
            }
            accessor.setter.call_with_receiver(receiver.clone(), &[value.clone()])?;
            return Ok(Some(value.clone()));
        }
        if !property.writable {
            return Ok(Some(reject_property_write(value.clone(), strict)?));
        }
    }
    if !receiver.equals(target) {
        if !receiver.is_object() {
            return Ok(Some(reject_property_write(value.clone(), strict)?));
        }
        let existing = own_property_key(receiver, key.as_ref())?;
        if let Some(ref existing) = existing {
            if existing.accessor.is_some() || !existing.writable {
                return Ok(Some(reject_property_write(value.clone(), strict)?));
            }
        }
        let is_new = existing.is_none();
        if !try_apply_property_update(receiver, key.clone(), PropertyUpdate {
            value: Some(value.clone()),
            writable: is_new.then_some(true),
            enumerable: is_new.then_some(true),
            configurable: is_new.then_some(true),
            getter: None,
            setter: None,
        })? {
            return Ok(Some(reject_property_write(value.clone(), strict)?));
        }
        return Ok(Some(value.clone()));
    }
    if !is_extensible(receiver)? && !owns_prop_key(receiver, key.as_ref())? {
        return Ok(Some(reject_property_addition(value.clone(), strict)?));
    }
    Ok(None)
}

fn set_own_property_key(
    target: &Value,
    key: OwnedPropKey,
    value: Value,
    receiver: &Value,
    strict: bool,
) -> JsResult<Value> {
    match (target, key) {
        (Value::Object(object) | Value::Error(object), OwnedPropKey::Symbol(id)) => {
            object.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::Function(function), OwnedPropKey::Symbol(id)) => {
            function.ensure_prototype();
            function.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::Array(array), OwnedPropKey::Symbol(id)) => {
            array.0.named.borrow_mut().get_or_insert_with(Default::default)
                .symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::Array(array), OwnedPropKey::Text(key)) => {
            if let Some(index) = index(&key) {
                if !array.can_write_index(index) {
                    return reject_property_write(value, strict);
                }
                return array.set(index, value);
            }
            if length_key(&key) {
                if !array.set_length(&value)? {
                    return reject_property_write(value, strict);
                }
            } else {
                array.set_named(key, value.clone());
            }
        }
        (Value::Object(object) | Value::Error(object), OwnedPropKey::Text(key)) => {
            let mut storage = object.borrow_mut();
            if let Some(binding) = storage.global_bindings.get(key.as_ref())
                .or_else(|| storage.mapped_arguments.as_ref()?.get(key.as_ref()))
            {
                binding.set(value.clone(), true)?;
            } else {
                storage.insert(key, value.clone());
            }
        }
        (Value::Function(function), OwnedPropKey::Text(key)) => {
            function.ensure_prototype();
            function.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::TypedArray(ta), OwnedPropKey::Text(key)) => {
            ta.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::Promise(promise), OwnedPropKey::Text(key)) => {
            promise.0.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::Promise(promise), OwnedPropKey::Symbol(id)) => {
            promise.0.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::ArrayBuffer(buf), OwnedPropKey::Text(key)) => {
            buf.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::DataView(dv), OwnedPropKey::Text(key)) => {
            dv.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::RegExp(re), OwnedPropKey::Text(key)) => {
            re.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::RegExp(re), OwnedPropKey::Symbol(id)) => {
            re.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::TypedArray(ta), OwnedPropKey::Symbol(id)) => {
            ta.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::ArrayBuffer(buf), OwnedPropKey::Symbol(id)) => {
            buf.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::DataView(dv), OwnedPropKey::Symbol(id)) => {
            dv.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (target, key) => {
            let is_new = !owns_prop_key(target, key.as_ref())?;
            if !try_apply_property_update(target, key, PropertyUpdate {
                value: Some(value.clone()),
                writable: is_new.then_some(true),
                enumerable: is_new.then_some(true),
                configurable: is_new.then_some(true),
                ..Default::default()
            })? {
                return reject_property_write(value, strict);
            }
        }
    }
    Ok(value)

}

pub fn reject_property_write(value: Value, strict: bool) -> JsResult<Value> {
    if strict {
        Err(JsError::Thrown(Value::error("TypeError", "property is read-only")))
    } else {
        Ok(value)
    }
}

pub fn reject_property_addition(value: Value, strict: bool) -> JsResult<Value> {
    if strict {
        Err(JsError::Thrown(Value::error("TypeError", "cannot add a property to a non-extensible object")))
    } else {
        Ok(value)
    }
}

