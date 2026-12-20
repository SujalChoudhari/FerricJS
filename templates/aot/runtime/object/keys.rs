use crate::runtime::*;

pub fn object_keys(target: Value) -> JsResult<Value> {
    own_property_keys(target, false)
}

pub fn own_property_keys(target: Value, include_hidden: bool) -> JsResult<Value> {
    let target = object_receiver(target)?;
    collect_own_property_keys(&target, include_hidden).map(Value::array)
}

pub fn collect_own_property_keys(target: &Value, include_hidden: bool) -> JsResult<Vec<Value>> {
    match target {
        Value::Namespace(exports) => exports.iter().map(|(name, binding)| {
            if !include_hidden {
                binding.get()?;
            }
            Ok(Value::Text(name.clone()))
        }).collect(),
        Value::Object(map) | Value::Error(map) => Ok(map.borrow().keys(include_hidden)),
        Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().keys(include_hidden)),
        Value::DataView(dv) => Ok(dv.properties.borrow().keys(include_hidden)),
        Value::RegExp(re) => Ok(re.properties.borrow().keys(include_hidden)),
        Value::TypedArray(ta) => {
            let mut keys: Vec<_> = (0..ta.len())
                .map(|i| Value::text_vec(i.to_string().encode_utf16().collect()))
                .collect();
            keys.extend(ta.properties.borrow().keys(include_hidden));
            Ok(keys)
        }
        Value::Proxy(_) => {
            let mut keys = Vec::new();
            for key in collect_all_own_keys(target)? {
                if let Value::Text(text) = &key
                    && (include_hidden || own_property(target, text)?.is_some_and(|desc| desc.enumerable))
                {
                    keys.push(key);
                }
            }
            Ok(keys)
        }
        Value::Function(function) => {
            if include_hidden {
                function.ensure_prototype();
            }
            Ok(function.properties.borrow().keys(include_hidden))
        }
        Value::Array(arr) => {
            let storage = arr.0.elements.borrow();
            let indexed = arr.0.indexed.borrow();
            let mut keys: Vec<_> = (0..storage.len())
                .filter(|index| !matches!(&*storage, ArrayStorage::General(values) if matches!(values[*index], Value::Hole)))
                .filter(|index| include_hidden || indexed.as_ref().and_then(|metadata| metadata.get(index))
                    .is_none_or(|property| property.attributes.enumerable))
                .map(|i| Value::text(&i.to_string().encode_utf16().collect::<Vec<_>>()))
                .collect();
            if let Some(sparse) = arr.0.sparse.borrow().as_ref() {
                keys.extend(sparse.values.keys()
                    .filter(|index| include_hidden || indexed.as_ref().and_then(|metadata| metadata.get(index))
                        .is_none_or(|property| property.attributes.enumerable))
                    .map(|index| Value::text_vec(index.to_string().encode_utf16().collect())));
            }
            if include_hidden {
                keys.push(Value::static_text(LENGTH_KEY));
            }
            if let Some(named) = arr.0.named.borrow().as_ref() {
                keys.extend(named.keys(include_hidden));
            }
            Ok(keys)
        }
        Value::Text(text) => Ok((0..text.len())
            .map(|index| Value::text_vec(index.to_string().encode_utf16().collect()))
            .chain(include_hidden.then(|| Value::static_text(LENGTH_KEY)))
            .collect()),
        Value::Map(m) => Ok(m.borrow().properties.borrow().keys(include_hidden)),
        Value::Set(s) => Ok(s.borrow().properties.borrow().keys(include_hidden)),
        Value::WeakMap(m) => Ok(m.borrow().properties.borrow().keys(include_hidden)),
        Value::WeakSet(s) => Ok(s.borrow().properties.borrow().keys(include_hidden)),
        Value::Bool(_) | Value::Number(_) | Value::BigInt(_) | Value::Symbol(_) => Ok(Vec::new()),
        other if let Some(storage) = ordinary_storage(other) => Ok(storage.borrow().keys(include_hidden)),
        _ => Err(JsError::Thrown(Value::error("TypeError", "cannot enumerate null or undefined"))),
    }
}

pub fn collect_own_symbol_keys(target: &Value) -> JsResult<Vec<u64>> {
    match target {
        Value::Object(map) | Value::Error(map) => Ok(map.borrow().symbol_keys(true)),
        Value::Function(function) => Ok(function.properties.borrow().symbol_keys(true)),
        Value::Array(arr) => Ok(arr.0.named.borrow().as_ref().map_or_else(Vec::new, |named| named.symbol_keys(true))),
        Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().symbol_keys(true)),
        Value::TypedArray(ta) => Ok(ta.properties.borrow().symbol_keys(true)),
        Value::DataView(dv) => Ok(dv.properties.borrow().symbol_keys(true)),
        Value::RegExp(re) => Ok(re.properties.borrow().symbol_keys(true)),
        Value::Proxy(_) => Ok(collect_all_own_keys(target)?.into_iter()
            .filter_map(|key| if let Value::Symbol(id) = key { Some(id) } else { None })
            .collect()),
        Value::Namespace(_) => Ok(vec![SYM_TO_STRING_TAG]),
        Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot enumerate null or undefined"))),
        Value::Map(m) => Ok(m.borrow().properties.borrow().symbol_keys(true)),
        Value::Set(s) => Ok(s.borrow().properties.borrow().symbol_keys(true)),
        Value::WeakMap(m) => Ok(m.borrow().properties.borrow().symbol_keys(true)),
        Value::WeakSet(s) => Ok(s.borrow().properties.borrow().symbol_keys(true)),
        _ => Ok(ordinary_storage(target).map_or_else(Vec::new, |storage| storage.borrow().symbol_keys(true))),
    }
}

pub fn collect_all_own_keys(target: &Value) -> JsResult<Vec<Value>> {
    let Value::Proxy(proxy) = target else {
        let mut keys = collect_own_property_keys(target, true)?;
        keys.extend(collect_own_symbol_keys(target)?.into_iter().map(Value::Symbol));
        return Ok(keys);
    };
    let (inner, handler, trap) = proxy.trap("ownKeys")?;
    let Some(trap) = trap else {
        return collect_all_own_keys(&inner);
    };
    let list = trap.call_with_receiver(handler, &[inner.clone()])?;
    let keys = create_list_from_array_like_with(list, |key| {
        if !matches!(key, Value::Text(_) | Value::Symbol(_)) {
            return Err(JsError::Thrown(Value::error("TypeError", "Proxy ownKeys entries must be strings or symbols")));
        }
        property_key(key)
    })?;
    let mut unchecked: std::collections::HashSet<_> = keys.iter().cloned().collect();
    if unchecked.len() != keys.len() {
        return Err(JsError::Thrown(Value::error("TypeError", "Proxy ownKeys trap returned duplicate keys")));
    }

    let extensible = is_extensible(&inner)?;
    let mut missing = false;
    for key in collect_all_own_keys(&inner)? {
        let key = property_key(key)?;
        let desc = own_property_key(&inner, key.as_ref())?;
        if !unchecked.remove(&key) && (!extensible || desc.is_some_and(|desc| !desc.configurable)) {
            missing = true;
        }
    }
    if missing || (!extensible && !unchecked.is_empty()) {
        return Err(proxy_invariant_error("ownKeys"));
    }
    Ok(keys.into_iter().map(OwnedPropKey::into_value).collect())
}

pub fn own_symbol_keys(target: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let symbols = collect_own_symbol_keys(&target)?;
    Ok(Value::array(symbols.into_iter().map(Value::Symbol).collect()))
}

pub fn object_from_entries(items: Value) -> JsResult<Value> {
    let mut iterator = get_iterator(&items)?;
    let object = Value::object();
    while let Some(entry) = iterator.step()? {
        let result = (|| {
            if !entry.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator value is not an entry object")));
            }
            let key = get(&entry, &Value::Number(0.0))?;
            let value = get(&entry, &Value::Number(1.0))?;
            define_literal_property(&object, property_key(key)?, value, false)
        })();
        if let Err(error) = result {
            let _ = iterator.close();
            return Err(error);
        }
    }
    Ok(object)
}

pub fn object_enumerate(target: Value, entries: bool) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let mut result = Vec::new();
    for key in collect_own_property_keys(&target, true)? {
        if own_property(&target, &key.primitive_text()?)?.is_some_and(|property| property.enumerable) {
            let value = get(&target, &key)?;
            result.push(if entries { Value::array(vec![key, value]) } else { value });
        }
    }
    Ok(Value::array(result))
}

pub fn object_assign(args: &[Value]) -> JsResult<Value> {
    let target = object_receiver(argument(args, 0))?;
    for source in args.iter().skip(1) {
        if matches!(source, Value::Null | Value::Undefined) {
            continue;
        }
        let source = object_receiver(source.clone())?;
        for key in collect_all_own_keys(&source)? {
            let prop_key = property_key(key.clone())?;
            if own_property_key(&source, prop_key.as_ref())?.is_some_and(|property| property.enumerable) {
                let value = get(&source, &key)?;
                set_property(&target, &key, value, true)?;
            }
        }
    }
    Ok(target)
}

pub fn define_properties(target: Value, descriptors: Value) -> JsResult<Value> {
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "property target must be an object")));
    }
    let descriptors = object_receiver(descriptors)?;
    let mut updates = Vec::new();
    for key in collect_all_own_keys(&descriptors)? {
        let prop_key = property_key(key.clone())?;
        if own_property_key(&descriptors, prop_key.as_ref())?.is_some_and(|property| property.enumerable) {
            let update = PropertyUpdate::read(get(&descriptors, &key)?)?;
            updates.push((prop_key, update));
        }
    }
    for (key, update) in updates {
        apply_property_update(&target, key, update)?;
    }
    Ok(target)
}

pub fn get_own_property_descriptors(target: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let result = Value::object();
    let Value::Object(storage) = &result else { unreachable!() };
    for key in collect_all_own_keys(&target)? {
        let key = property_key(key)?;
        if let Some(property) = own_property_key(&target, key.as_ref())? {
            match key {
                OwnedPropKey::Text(name) => storage.borrow_mut().insert(name, property.into_object()),
                OwnedPropKey::Symbol(id) =>
                    storage.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, property.into_object()),
            }
        }
    }
    Ok(result)
}
