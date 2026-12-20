use crate::runtime::*;

pub fn define_property(target: Value, key: Value, descriptor: Value) -> JsResult<Value> {
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "property target must be an object")));
    }
    let key = property_key(key)?;
    let update = PropertyUpdate::read(descriptor)?;
    apply_property_update(&target, key, update)?;
    Ok(target)
}

pub fn define_data_property_or_throw(target: &Value, index: usize, value: Value) -> JsResult<()> {
    if let Value::Array(array) = target
        && index < u32::MAX as usize
        && !array.has_indexed_metadata()
        && !array.0.non_extensible.get()
        && array.can_write_index(index)
    {
        array.set(index, value)?;
        return Ok(());
    }
    create_data_property_or_throw(target, property_key(Value::Number(index as f64))?, value)
}

pub fn create_data_property_or_throw(target: &Value, key: OwnedPropKey, value: Value) -> JsResult<()> {
    apply_property_update(target, key, PropertyUpdate {
        value: Some(value),
        writable: Some(true),
        enumerable: Some(true),
        configurable: Some(true),
        ..Default::default()
    })
}

pub fn apply_property_update(target: &Value, key: OwnedPropKey, update: PropertyUpdate) -> JsResult<()> {
    if !try_apply_property_update(target, key, update)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot define property")));
    }
    Ok(())
}

pub fn has_own(target: Value, key: Value) -> JsResult<Value> {
    let key = property_key(key)?;
    Ok(Value::Bool(owns_prop_key(&target, key.as_ref())?))
}

pub fn has_property(key: Value, mut target: Value) -> JsResult<Value> {
    let key = property_key(key)?;
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "in requires an object")));
    }
    while !matches!(target, Value::Null) {
        if let Value::Proxy(proxy) = &target {
            let key_val = key.clone().into_value();
            let (inner, handler, trap) = proxy.trap("has")?;
            if let Some(trap) = trap {
                let found = trap.call_with_receiver(handler, &[inner.clone(), key_val])?.truthy();
                if !found && property_is_protected(&inner, own_property_key(&inner, key.as_ref())?.as_ref())? {
                    return Err(proxy_invariant_error("has"));
                }
                return Ok(Value::Bool(found));
            }
            target = inner;
            continue;
        }
        if let Some((array, index)) = typed_array_index(&target, key.as_ref()) {
            return Ok(Value::Bool(array.valid_index(index).is_some()));
        }
        let owns = match (&target, key.as_ref()) {
            (Value::Namespace(exports), PropKey::Text(text)) => exports.iter().any(|(name, _)| name.as_ref() == text),
            (Value::Namespace(_), PropKey::Symbol(id)) if id == SYM_TO_STRING_TAG => true,
            _ => owns_prop_key(&target, key.as_ref())?,
        };
        if owns {
            return Ok(Value::Bool(true));
        }
        target = lookup_prototype(&target)?;
    }
    Ok(Value::Bool(false))
}

pub fn to_with_object(value: Value) -> JsResult<Value> {
    Ok(sloppy_receiver(require_object_coercible(value)?))
}

pub fn resolve_with<'a>(key: &Value, objects: &[&'a Value]) -> JsResult<Option<&'a Value>> {
    for &object in objects {
        if !has_property(key.clone(), object.clone())?.truthy() {
            continue;
        }
        let unscopables = get(object, &Value::Symbol(SYM_UNSCOPABLES))?;
        if !unscopables.is_object() || !get(&unscopables, key)?.truthy() {
            return Ok(Some(object));
        }
    }
    Ok(None)
}

pub fn write_with_binding(target: &Value, key: &Value, value: Value, strict: bool) -> JsResult<Value> {
    let still_exists = has_property(key.clone(), target.clone())?.truthy();
    if !still_exists && strict {
        return Err(unbound_global(key));
    }
    set_property(target, key, value, strict)
}

pub fn update_values(value: Value, delta: f64) -> JsResult<(Value, Value)> {
    let numeric = to_numeric(value)?;
    if let Value::BigInt(value) = numeric {
        let new = Value::BigInt(Rc::new(&*value + num_bigint::BigInt::from(delta as i32)));
        Ok((Value::BigInt(value), new))
    } else {
        let old = numeric.number()?;
        Ok((Value::Number(old), Value::Number(old + delta)))
    }
}

pub fn delete_property(target: Value, key: Value, strict: bool) -> JsResult<Value> {
    if matches!(target, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot delete a property of null or undefined")));
    }
    let key = property_key(key)?;
    if let Value::Proxy(proxy) = &target {
        let key_val = key.clone().into_value();
        let (inner, handler, trap) = proxy.trap("deleteProperty")?;
        if let Some(trap) = trap {
            let ok = trap.call_with_receiver(handler, &[inner.clone(), key_val])?.truthy();
            if ok && property_is_protected(&inner, own_property_key(&inner, key.as_ref())?.as_ref())? {
                return Err(proxy_invariant_error("deleteProperty"));
            }
            if !ok && strict {
                return Err(JsError::Thrown(Value::error("TypeError", "Proxy deleteProperty trap returned falsy")));
            }
            return Ok(Value::Bool(ok));
        }
        return delete_property(inner, key_val, strict);
    }
    let deleted = match (&target, key.as_ref()) {
        (Value::Object(object) | Value::Error(object), PropKey::Symbol(id)) => {
            object.borrow_mut().symbols.as_mut().is_none_or(|s| s.delete(id))
        }
        (Value::Function(function), PropKey::Symbol(id)) => {
            function.properties.borrow_mut().symbols.as_mut().is_none_or(|s| s.delete(id))
        }
        (Value::Array(array), PropKey::Symbol(id)) => {
            array.0.named.borrow_mut().as_mut().and_then(|n| n.symbols.as_mut()).is_none_or(|s| s.delete(id))
        }
        (Value::Namespace(_), PropKey::Symbol(id)) if id == SYM_TO_STRING_TAG => false,
        (Value::TypedArray(array), PropKey::Symbol(id)) => {
            array.properties.borrow_mut().symbols.as_mut().is_none_or(|symbols| symbols.delete(id))
        }
        (_, PropKey::Symbol(_)) => true,
        (Value::Object(object) | Value::Error(object), PropKey::Text(key)) => object.borrow_mut().delete(key),
        (Value::Function(function), PropKey::Text(key)) => {
            !(function.constructable && key == PROTOTYPE_KEY)
                && function.properties.borrow_mut().delete(key)
        }
        (Value::Array(_), PropKey::Text(key)) if length_key(key) => false,
        (Value::Array(array), PropKey::Text(key)) => {
            if let Some(index) = index(key) {
                array.delete_index(index)
            } else {
                array.0.named.borrow_mut().as_mut().is_none_or(|named| named.delete(key))
            }
        }
        (Value::TypedArray(array), PropKey::Text(key)) => match canonical_numeric_index(key) {
            Some(index) => array.valid_index(index).is_none(),
            None => array.properties.borrow_mut().delete(key),
        },
        (Value::Text(text), PropKey::Text(key)) => !length_key(key) && !index(key).is_some_and(|index| index < text.len()),
        (Value::Namespace(exports), PropKey::Text(key)) => !exports.iter().any(|(name, _)| name.as_ref() == key),
        _ => true,
    };
    if !deleted && strict {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot delete a non-configurable property")));
    }
    Ok(Value::Bool(deleted))
}

pub fn try_apply_property_update(
    target: &Value,
    key: OwnedPropKey,
    update: PropertyUpdate,
) -> JsResult<bool> {
    if let Value::Proxy(proxy) = target {
        return try_apply_proxy_update(proxy, key, update);
    }
    if let (Value::Array(array), OwnedPropKey::Text(text)) = (target, &key)
        && length_key(text)
    {
        return array.define_length(update);
    }
    if let Some((array, index)) = typed_array_index(target, key.as_ref()) {
        return try_apply_typed_array_update(target, &key, &array, index, update);
    }
    let current = own_property_key(target, key.as_ref())?;
    if current.is_none() && !is_extensible(target)? {
        return Ok(false);
    }
    let next = update.complete(current.as_ref());
    if current.as_ref().is_some_and(|current| !descriptor_compatible(current, &next)) {
        return Ok(false);
    }
    if matches!(target, Value::Namespace(_)) {
        return Ok(current.is_some_and(|property| {
            property.writable == next.writable && same_value(&property.value, &next.value)
        }));
    }
    let attributes = PropertyAttributes {
        writable: next.writable,
        enumerable: next.enumerable,
        configurable: next.configurable,
    };
    try_apply_storage_update(target, key, next, attributes)
}

fn try_apply_proxy_update(
    proxy: &ProxyData,
    key: OwnedPropKey,
    update: PropertyUpdate,
) -> JsResult<bool> {
    let (inner, handler, trap) = proxy.trap("defineProperty")?;
    if let Some(trap) = trap {
        let desc = update.to_object();
        if !trap.call_with_receiver(handler, &[inner.clone(), key.clone().into_value(), desc])?.truthy() {
            return Ok(false);
        }
        let current = own_property_key(&inner, key.as_ref())?;
        let extensible = is_extensible(&inner)?;
        let setting_non_configurable = update.configurable == Some(false);
        let setting_non_writable = update.writable == Some(false);
        let next = update.complete(current.as_ref());
        if !proxy_descriptor_compatible(
            current.as_ref(),
            &next,
            extensible,
            setting_non_configurable,
            setting_non_writable,
        ) {
            return Err(proxy_invariant_error("defineProperty"));
        }
        return Ok(true);
    }
    try_apply_property_update(&inner, key, update)
}

fn try_apply_typed_array_update(
    target: &Value,
    key: &OwnedPropKey,
    array: &TypedArrayHandle,
    index: f64,
    update: PropertyUpdate,
) -> JsResult<bool> {
    let Some(index) = array.valid_index(index) else {
        return Ok(false);
    };
    if array.buffer.immutable {
        return Ok(own_property_key(target, key.as_ref())?.is_some_and(|current| {
            descriptor_compatible(&current, &update.complete(Some(&current)))
        }));
    }
    if update.configurable == Some(false)
        || update.enumerable == Some(false)
        || update.writable == Some(false)
        || update.getter.is_some()
        || update.setter.is_some()
    {
        return Ok(false);
    }
    if let Some(value) = update.value {
        array.write_element(index, &value)?;
    }
    Ok(true)
}

fn try_apply_storage_update(
    target: &Value,
    key: OwnedPropKey,
    next: OwnProperty,
    attributes: PropertyAttributes,
) -> JsResult<bool> {
    match (target, key) {
        (Value::Object(object) | Value::Error(object), OwnedPropKey::Text(key)) => {
            try_apply_object_text_update(object, key, next, attributes)?;
        }
        (Value::Function(function), OwnedPropKey::Symbol(id)) => {
            function.ensure_prototype();
            define_storage_symbol(&mut function.properties.borrow_mut(), id, next, attributes);
        }
        (Value::Array(array), OwnedPropKey::Symbol(id)) => {
            let mut named = array.0.named.borrow_mut();
            let storage = named.get_or_insert_with(Default::default);
            define_storage_symbol(storage, id, next, attributes);
        }
        (Value::Function(function), OwnedPropKey::Text(key)) => {
            function.ensure_prototype();
            define_storage_text(&mut function.properties.borrow_mut(), key, next, attributes);
        }
        (Value::Array(array), OwnedPropKey::Text(key)) if !length_key(&key) => {
            if let Some(index) = index(&key) {
                if !array.can_write_index(index) {
                    return Ok(false);
                }
                array.define_index(index, next, attributes)?;
            } else {
                let mut named = array.0.named.borrow_mut();
                let storage = named.get_or_insert_with(Default::default);
                define_storage_text(storage, key, next, attributes);
            }
        }
        (other, key) => return try_apply_fallback_update(other, key, next, attributes),
    }
    Ok(true)
}

fn define_storage_symbol(
    storage: &mut ObjectStorage,
    id: u64,
    next: OwnProperty,
    attributes: PropertyAttributes,
) {
    let symbols = storage.symbols.get_or_insert_with(Default::default);
    if let Some(accessor) = next.accessor {
        symbols.define_accessor(id, accessor, attributes);
    } else {
        symbols.define_data(id, next.value, attributes);
    }
}

fn define_storage_text(
    storage: &mut ObjectStorage,
    key: JsText,
    next: OwnProperty,
    attributes: PropertyAttributes,
) {
    if let Some(accessor) = next.accessor {
        storage.define_accessor(key, accessor, attributes);
    } else {
        storage.define_data(key, next.value, attributes);
    }
}

fn try_apply_object_text_update(
    object: &ObjectHandle,
    key: JsText,
    next: OwnProperty,
    attributes: PropertyAttributes,
) -> JsResult<()> {
    let mut storage = object.borrow_mut();
    if !storage.boxed_string_key(&key) {
        if let Some(binding) = storage.global_bindings.get(key.as_ref())
            && storage.attributes(&key).writable
        {
            binding.set(next.value.clone(), true)?;
        }
        let mut value = next.value;
        if let Some(mapped) = &mut storage.mapped_arguments {
            if next.accessor.is_none()
                && let Some(binding) = mapped.get(key.as_ref())
            {
                binding.set(value.clone(), true)?;
                if next.writable {
                    value = Value::Undefined;
                }
            }
            if next.accessor.is_some() || !next.writable {
                mapped.remove(key.as_ref());
            }
        }
        if let Some(accessor) = next.accessor {
            storage.define_accessor(key, accessor, attributes);
        } else {
            storage.define_data(key, value, attributes);
        }
    }
    Ok(())
}

fn try_apply_fallback_update(
    other: &Value,
    key: OwnedPropKey,
    next: OwnProperty,
    attributes: PropertyAttributes,
) -> JsResult<bool> {
    let define = |storage: &mut ObjectStorage| match key {
        OwnedPropKey::Symbol(id) => define_storage_symbol(storage, id, next, attributes),
        OwnedPropKey::Text(key) => define_storage_text(storage, key, next, attributes),
    };
    match other {
        Value::Map(map) => define(&mut map.borrow().properties.borrow_mut()),
        Value::Set(set) => define(&mut set.borrow().properties.borrow_mut()),
        Value::WeakMap(map) => define(&mut map.borrow().properties.borrow_mut()),
        Value::WeakSet(set) => define(&mut set.borrow().properties.borrow_mut()),
        other => {
            let Some(storage) = ordinary_storage(other) else {
                return Ok(false);
            };
            define(&mut storage.borrow_mut());
        }
    }
    Ok(true)
}
