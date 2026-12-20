use crate::runtime::*;

pub fn object_prototype() -> Value {
    OBJECT_INTRINSICS.with(|(prototype, _)| Value::Object(prototype.clone()))
}

pub fn object_function() -> Value {
    OBJECT_INTRINSICS.with(|(_, constructor)| constructor.clone())
}

pub fn make_object_constructor(prototype: &ObjectHandle) -> Value {
    let mut constructor = Value::compiled_function(true, |receiver, new_target, args| {
        let value = args.first().cloned().unwrap_or(Value::Undefined);
        if matches!(value, Value::Undefined | Value::Null) {
            return Ok(if matches!(new_target, Value::Undefined) { Value::object() } else { receiver });
        }
        object_receiver(value)
    }).with_builtin_signature("Object", 1);
    let Value::Function(function) = &mut constructor else { unreachable!() };
    Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
    let mut properties = function.properties.borrow_mut();
    properties.insert_hidden(JsText::Static(PROTOTYPE_KEY), Value::Object(prototype.clone()));
    type ObjectMethod = fn(&[Value]) -> JsResult<Value>;
    let methods: [(&str, u8, ObjectMethod); 23] = [
        ("keys", 1, |args| object_keys(argument(args, 0))),
        ("values", 1, |args| object_enumerate(argument(args, 0), false)),
        ("entries", 1, |args| object_enumerate(argument(args, 0), true)),
        ("fromEntries", 1, |args| object_from_entries(argument(args, 0))),
        ("groupBy", 2, |args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Object.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let obj = object_create(Value::Null)?;
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let raw_key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                let pk = match property_key(raw_key) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                let key_val = pk.clone().into_value();
                let arr = match get(&obj, &key_val)? {
                    Value::Array(a) => a,
                    _ => {
                        let a = ArrayHandle::new(ArrayStorage::General(Vec::new()));
                        define_literal_property(&obj, pk, Value::Array(a.clone()), true)?;
                        a
                    }
                };
                if let ArrayStorage::General(vec) = &mut *arr.0.elements.borrow_mut() {
                    vec.push(item);
                }
                idx += 1;
            }
            Ok(obj)
        }),
        ("assign", 2, object_assign),
        ("defineProperty", 3, |args| define_property(argument(args, 0), argument(args, 1), argument(args, 2))),
        ("defineProperties", 2, |args| define_properties(argument(args, 0), argument(args, 1))),
        ("getOwnPropertyDescriptor", 2, |args| get_own_property_descriptor(argument(args, 0), argument(args, 1))),
        ("getOwnPropertyDescriptors", 1, |args| get_own_property_descriptors(argument(args, 0))),
        ("getOwnPropertyNames", 1, |args| own_property_keys(argument(args, 0), true)),
        ("getOwnPropertySymbols", 1, |args| own_symbol_keys(argument(args, 0))),
        ("getPrototypeOf", 1, |args| get_prototype_of(argument(args, 0))),
        ("setPrototypeOf", 2, |args| set_prototype_of(argument(args, 0), argument(args, 1))),
        ("hasOwn", 2, |args| has_own(argument(args, 0), argument(args, 1))),
        ("is", 2, |args| Ok(Value::Bool(same_value(&argument(args, 0), &argument(args, 1))))),
        ("preventExtensions", 1, |args| prevent_extensions(argument(args, 0))),
        ("isExtensible", 1, |args| is_extensible(&argument(args, 0)).map(Value::Bool)),
        ("seal", 1, |args| set_integrity_level(argument(args, 0), false)),
        ("freeze", 1, |args| set_integrity_level(argument(args, 0), true)),
        ("isSealed", 1, |args| test_integrity_level(argument(args, 0), false).map(Value::Bool)),
        ("isFrozen", 1, |args| test_integrity_level(argument(args, 0), true).map(Value::Bool)),
        ("create", 2, |args| {
            let target = object_create(argument(args, 0))?;
            match argument(args, 1) {
                Value::Undefined => Ok(target),
                descriptors => define_properties(target, descriptors),
            }
        }),
    ];
    for (name, length, method) in methods {
        properties.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| method(args)).with_builtin_signature(name, length));
    }
    drop(properties);
    prototype.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), Value::Function(function.clone()));
    constructor
}

pub fn argument(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or(Value::Undefined)
}

pub fn ordinary_storage(target: &Value) -> Option<&RefCell<ObjectStorage>> {
    match target {
        Value::Object(object) | Value::Error(object) => Some(object),
        Value::Function(function) => Some(&function.properties),
        Value::ArrayBuffer(buf) => Some(&buf.properties),
        Value::TypedArray(ta) => Some(&ta.properties),
        Value::DataView(dv) => Some(&dv.properties),
        Value::RegExp(re) => Some(&re.properties),
        Value::Date(d) => Some(&d.properties),
        Value::Temporal(t) => Some(&t.properties),
        Value::Promise(p) => Some(&p.0.properties),
        Value::WeakRef(wr) => Some(&wr.properties),
        Value::FinalizationRegistry(fr) => Some(&fr.properties),
        _ => None,
    }
}

pub fn is_extensible(target: &Value) -> JsResult<bool> {
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("isExtensible")?;
        if let Some(trap) = trap {
            let result = trap.call_with_receiver(handler, &[inner.clone()])?.truthy();
            if result != is_extensible(&inner)? {
                return Err(proxy_invariant_error("isExtensible"));
            }
            return Ok(result);
        }
        return is_extensible(&inner);
    }
    if let Some(storage) = ordinary_storage(target) {
        return Ok(!storage.borrow().non_extensible);
    }
    Ok(match target {
        Value::Array(array) => !array.0.non_extensible.get(),
        Value::Map(m) => !m.borrow().properties.borrow().non_extensible,
        Value::Set(s) => !s.borrow().properties.borrow().non_extensible,
        Value::WeakMap(m) => !m.borrow().properties.borrow().non_extensible,
        Value::WeakSet(s) => !s.borrow().properties.borrow().non_extensible,
        _ => target.is_object() && !matches!(target, Value::Namespace(_)),
    })
}

pub fn proxy_invariant_error(trap: &str) -> JsError {
    JsError::Thrown(Value::error("TypeError", format!("Proxy {trap} trap invariant violation")))
}

pub fn prevent_extensions(target: Value) -> JsResult<Value> {
    if !try_prevent_extensions(&target)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot prevent extensions")));
    }
    Ok(target)
}

pub fn try_prevent_extensions(target: &Value) -> JsResult<bool> {
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("preventExtensions")?;
        if let Some(trap) = trap {
            if !trap.call_with_receiver(handler, &[inner.clone()])?.truthy() {
                return Ok(false);
            }
            if is_extensible(&inner)? {
                return Err(proxy_invariant_error("preventExtensions"));
            }
            return Ok(true);
        }
        return try_prevent_extensions(&inner);
    }
    if let Value::Function(function) = target {
        function.ensure_prototype();
    }
    if let Some(storage) = ordinary_storage(target) {
        storage.borrow_mut().non_extensible = true;
    } else {
        match target {
            Value::Array(array) => array.0.non_extensible.set(true),
            Value::Map(m) => m.borrow().properties.borrow_mut().non_extensible = true,
            Value::Set(s) => s.borrow().properties.borrow_mut().non_extensible = true,
            Value::WeakMap(m) => m.borrow().properties.borrow_mut().non_extensible = true,
            Value::WeakSet(s) => s.borrow().properties.borrow_mut().non_extensible = true,
            _ => {}
        }
    }
    Ok(true)
}

pub fn set_integrity_level(target: Value, frozen: bool) -> JsResult<Value> {
    if !target.is_object() {
        return Ok(target);
    }
    prevent_extensions(target.clone())?;
    for key in collect_all_own_keys(&target)? {
        let key = property_key(key)?;
        let mut update = PropertyUpdate {
            configurable: Some(false),
            ..Default::default()
        };
        if frozen {
            let Some(property) = own_property_key(&target, key.as_ref())? else { continue };
            if property.accessor.is_none() {
                update.writable = Some(false);
            }
        }
        apply_property_update(&target, key, update)?;
    }
    Ok(target)
}

pub fn test_integrity_level(target: Value, frozen: bool) -> JsResult<bool> {
    if !target.is_object() {
        return Ok(true);
    }
    if is_extensible(&target)? {
        return Ok(false);
    }
    for key in collect_all_own_keys(&target)? {
        let key = property_key(key)?;
        if let Some(property) = own_property_key(&target, key.as_ref())?
            && (property.configurable || frozen && property.writable)
        {
            return Ok(false);
        }
    }
    Ok(true)
}


pub fn object_create(prototype: Value) -> JsResult<Value> {
    Ok(Value::Object(Rc::new(RefCell::new(ObjectStorage {
        prototype: prototype_value(prototype)?,
        ..ObjectStorage::default()
    }))))
}

pub fn get_prototype_of(value: Value) -> JsResult<Value> {
    if let Value::Proxy(proxy) = &value {
        let (inner, handler, trap) = proxy.trap("getPrototypeOf")?;
        if let Some(trap) = trap {
            let proto = trap.call_with_receiver(handler, &[inner.clone()])?;
            if !proto.is_object() && !matches!(proto, Value::Null) {
                return Err(JsError::Thrown(Value::error("TypeError", "Proxy getPrototypeOf trap must return an object or null")));
            }
            if !is_extensible(&inner)? {
                let target_proto = get_prototype_of(inner)?;
                if !same_value(&proto, &target_proto) {
                    return Err(JsError::Thrown(Value::error("TypeError", "Proxy getPrototypeOf trap invariant violation")));
                }
            }
            return Ok(proto);
        }
        return get_prototype_of(inner);
    }
    match value {
        Value::Function(function) => Ok(function.parent.borrow().clone().unwrap_or_else(function_prototype)),
        Value::Array(array) => Ok(array.0.prototype.borrow().clone().unwrap_or_else(array_prototype)),
        Value::Object(object) | Value::Error(object) => Ok(object.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Promise(p) => Ok(p.0.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::TypedArray(ta) => Ok(ta.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::DataView(dv) => Ok(dv.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Map(m) => Ok(m.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Set(s) => Ok(s.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::WeakMap(wm) => Ok(wm.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::WeakSet(ws) => Ok(ws.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::WeakRef(wr) => Ok(wr.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::FinalizationRegistry(fr) => Ok(fr.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::RegExp(re) => Ok(re.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Date(d) => Ok(d.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Temporal(t) => Ok(t.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Namespace(_) => Ok(Value::Null),
        Value::Bool(_) | Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_) => Ok(primitive_prototype(&value).unwrap()),
        Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot get prototype of null or undefined"))),
        _ => Err("prototype lookup for this value is outside the native subset".into()),
    }
}

pub fn set_prototype_of(target: Value, prototype: Value) -> JsResult<Value> {
    if matches!(target, Value::Undefined | Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot set prototype of null or undefined")));
    }
    let prototype = prototype_value(prototype)?;
    if target.is_object() && !try_set_prototype_of(&target, prototype)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot set prototype")));
    }
    Ok(target)
}

pub fn try_set_prototype_of(target: &Value, prototype: Option<Value>) -> JsResult<bool> {
    let requested = prototype.clone().unwrap_or(Value::Null);
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("setPrototypeOf")?;
        if let Some(trap) = trap {
            if !trap.call_with_receiver(handler, &[inner.clone(), requested.clone()])?.truthy() {
                return Ok(false);
            }
            if !is_extensible(&inner)? && !same_value(&requested, &get_prototype_of(inner)?) {
                return Err(proxy_invariant_error("setPrototypeOf"));
            }
            return Ok(true);
        }
        return try_set_prototype_of(&inner, prototype);
    }
    if same_value(&get_prototype_of(target.clone())?, &requested) {
        return Ok(true);
    }
    match target {
        Value::Object(object) | Value::Error(object) => {
            if OBJECT_INTRINSICS.with(|(root, _)| Rc::ptr_eq(object, root)) {
                return Ok(false);
            }
        }
        Value::Array(_) | Value::TypedArray(_) | Value::Function(_) => {}
        _ => return Ok(false),
    }
    if !is_extensible(target)? {
        return Ok(false);
    }
    let mut parent = requested;
    while !matches!(parent, Value::Null | Value::Proxy(_)) {
        if same_value(&parent, target) {
            return Ok(false);
        }
        parent = get_prototype_of(parent)?;
    }
    match target {
        Value::Object(object) | Value::Error(object) => object.borrow_mut().prototype = prototype,
        Value::Function(function) => *function.parent.borrow_mut() = Some(prototype.unwrap_or(Value::Null)),
        Value::Array(array) => *array.0.prototype.borrow_mut() = Some(prototype.unwrap_or(Value::Null)),
        Value::TypedArray(array) => array.properties.borrow_mut().prototype = prototype,
        _ => unreachable!(),
    }
    Ok(true)
}

pub fn instance_of(value: Value, constructor: Value) -> JsResult<Value> {
    if !constructor.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "instanceof requires an object")));
    }
    let method = get(&constructor, &Value::Symbol(SYM_HAS_INSTANCE))?;
    if !matches!(method, Value::Undefined | Value::Null) {
        return method.call_with_receiver(constructor, &[value]).map(|result| Value::Bool(result.truthy()));
    }
    if !constructor.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "instanceof requires a callable object")));
    }
    ordinary_has_instance(&constructor, value)
}

pub fn ordinary_has_instance(constructor: &Value, value: Value) -> JsResult<Value> {
    if !constructor.is_callable() {
        return Ok(Value::Bool(false));
    }
    if let Value::Function(function) = constructor
        && let Some(target) = &function.bound_target
    {
        return instance_of(value, target.clone());
    }
    if !value.is_object() {
        return Ok(Value::Bool(false));
    }
    let prototype = get(constructor, &Value::static_text(PROTOTYPE_KEY))?;
    if !prototype.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "constructor prototype is not an object")));
    }
    let mut current = get_prototype_of(value)?;
    while !matches!(current, Value::Null) {
        if same_value(&current, &prototype) {
            return Ok(Value::Bool(true));
        }
        current = get_prototype_of(current)?;
    }
    Ok(Value::Bool(false))
}

pub fn owns_key(target: &Value, key: &[u16]) -> JsResult<bool> {
    owns_prop_key(target, PropKey::Text(key))
}

pub fn owns_prop_key(target: &Value, key: PropKey<'_>) -> JsResult<bool> {
    match key {
        PropKey::Symbol(id) => match target {
            Value::Object(object) | Value::Error(object) => {
                Ok(object.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some()))
            }
            Value::Function(function) => {
                Ok(function.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some()))
            }
            Value::Array(array) => {
                Ok(array.0.named.borrow().as_ref().and_then(|n| n.symbols.as_ref()).is_some_and(|s| s.get(id).is_some()))
            }
            Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::TypedArray(ta) => Ok(ta.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::DataView(dv) => Ok(dv.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::RegExp(re) => Ok(re.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Map(m) => Ok(m.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Set(st) => Ok(st.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::WeakMap(wm) => Ok(wm.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::WeakSet(ws) => Ok(ws.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Date(d) => Ok(d.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Promise(p) => Ok(p.0.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Temporal(t) => Ok(t.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Proxy(_) => Ok(own_property_key(target, key)?.is_some()),
            Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
            _ => Ok(false),
        },
        PropKey::Text(key) => match target {
            Value::Object(object) | Value::Error(object) => {
                let object = object.borrow();
                Ok(object.global_bindings.contains_key(key) || object.get(key).is_some() || object.boxed_string_key(key))
            }
            Value::Function(function) => {
                Ok((function.constructable && key == PROTOTYPE_KEY)
                    || function.properties.borrow().get(key).is_some())
            }
            Value::Array(array) => {
                if length_key(key) {
                    return Ok(true);
                }
                let Some(index) = index(key) else {
                    return Ok(array.named(key).is_some());
                };
                Ok(array.own_element(index).is_some())
            }
            Value::Text(text) => Ok(length_key(key) || index(key).is_some_and(|index| index < text.len())),
            Value::Namespace(exports) => match exports.iter().find(|(name, _)| name.as_ref() == key) {
                Some((_, binding)) => binding.get().map(|_| true),
                None => Ok(false),
            },
            Value::TypedArray(ta) => {
                if let Some(index) = canonical_numeric_index(key) {
                    return Ok(ta.valid_index(index).is_some());
                }
                Ok(ta.properties.borrow().get(key).is_some())
            }
            Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().get(key).is_some()),
            Value::DataView(dv) => Ok(dv.properties.borrow().get(key).is_some()),
            Value::RegExp(re) => Ok(re.properties.borrow().get(key).is_some()),
            Value::Map(m) => Ok(m.borrow().properties.borrow().get(key).is_some()),
            Value::Set(st) => Ok(st.borrow().properties.borrow().get(key).is_some()),
            Value::WeakMap(wm) => Ok(wm.borrow().properties.borrow().get(key).is_some()),
            Value::WeakSet(ws) => Ok(ws.borrow().properties.borrow().get(key).is_some()),
            Value::Date(d) => Ok(d.properties.borrow().get(key).is_some()),
            Value::Promise(p) => Ok(p.0.properties.borrow().get(key).is_some()),
            Value::Temporal(t) => Ok(t.properties.borrow().get(key).is_some()),
            Value::Proxy(_) => Ok(own_property_key(target, PropKey::Text(key))?.is_some()),
            Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
            Value::Number(_) | Value::Bool(_) | Value::BigInt(_) | Value::Symbol(_) => Ok(false),
            _ => Ok(false),
        },
    }
}

