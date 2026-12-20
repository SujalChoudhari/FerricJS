use super::*;

pub(super) fn make_weakmap_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    install_weakmap_methods_1(&mut proto);
    install_weakmap_methods_2(&mut proto);
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor WeakMap requires 'new'")));
        }
        let nt_proto = crate::runtime::get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
        let proto = if nt_proto.is_object() { nt_proto } else { weakmap_prototype() };
        let map = Value::WeakMap(Rc::new(RefCell::new(WeakMapData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
        })));
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = crate::runtime::get(&map, &Value::text_vec("set".encode_utf16().collect()))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "WeakMap set method is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(item) = iter.step()? {
                let result = (|| {
                    if !item.is_object() {
                        return Err(JsError::Thrown(Value::error("TypeError", "Iterator value is not an entry object")));
                    }
                    let key = crate::runtime::get(&item, &Value::Number(0.0))?;
                    let value = crate::runtime::get(&item, &Value::Number(1.0))?;
                    adder.clone().call_with_receiver(map.clone(), &[key, value])
                })();
                if let Err(error) = result {
                    let _ = iter.close();
                    return Err(error);
                }
            }
        }
        Ok(map)
    }).with_self_allocating_constructor().with_builtin_signature("WeakMap", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_weakset_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakSet(ws) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakSet.prototype.add requires a WeakSet"))); };
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let id = target.identity();
        let mut set = ws.borrow_mut();
        set.entries.retain(WeakTarget::is_alive);
        if !set.entries.iter().any(|k| k.identity() == id) {
            set.entries.push(target);
        }
        drop(set);
        Ok(r)
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakSet(ws) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakSet.prototype.has requires a WeakSet"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut set = ws.borrow_mut();
        set.entries.retain(WeakTarget::is_alive);
        Ok(Value::Bool(set.entries.iter().any(|k| k.identity() == id)))
    }).with_builtin_signature("has", 1));
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakSet(ws) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakSet.prototype.delete requires a WeakSet"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut set = ws.borrow_mut();
        set.entries.retain(WeakTarget::is_alive);
        if let Some(pos) = set.entries.iter().position(|k| k.identity() == id) {
            set.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("WeakSet".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    build_weakset_ctor(proto)
}

fn build_weakset_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor WeakSet requires 'new'")));
        }
        let prototype = crate::runtime::new_target_prototype(&new_target, weakset_prototype)?;
        let set = Value::WeakSet(Rc::new(RefCell::new(WeakSetData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() }),
        })));
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = crate::runtime::get(&set, &Value::Text(js_text("add")))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "WeakSet add is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(value) = iter.step()? {
                if let Err(error) = adder.clone().call_with_receiver(set.clone(), &[value]) {
                    let _ = iter.close();
                    return Err(error);
                }
            }
        }
        Ok(set)
    }).with_self_allocating_constructor().with_builtin_signature("WeakSet", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_weakref_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("deref"), Value::compiled_function(false, |r, _, _| {
        let Value::WeakRef(wr) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakRef.prototype.deref requires a WeakRef"))); };
        Ok(wr.target.upgrade().unwrap_or(Value::Undefined))
    }).with_builtin_signature("deref", 0));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("WeakRef".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor WeakRef requires 'new'")));
        }
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let prototype = crate::runtime::new_target_prototype(&new_target, weakref_prototype)?;
        Ok(Value::WeakRef(Rc::new(WeakRefData {
            target,
            properties: RefCell::new(ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() }),
        })))
    }).with_self_allocating_constructor().with_builtin_signature("WeakRef", 1);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_finalization_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("register"), Value::compiled_function(false, |r, _, args| {
        let Value::FinalizationRegistry(reg) = r else { return Err(JsError::Thrown(Value::error("TypeError", "FinalizationRegistry.prototype.register requires a FinalizationRegistry"))); };
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let held_value = argument(args, 1);
        if held_value.equals(&argument(args, 0)) {
            return Err(JsError::Thrown(Value::error("TypeError", "target and holdings must not be same")));
        }
        let token = match args.get(2) {
            None | Some(Value::Undefined) => None,
            Some(v) => Some(WeakTarget::from_value(v)?.identity()),
        };
        reg.entries.borrow_mut().push(FinalizerEntry { target, held_value, unregister_token: token });
        Ok(Value::Undefined)
    }).with_builtin_signature("register", 2));
    proto.insert_hidden(js_text("unregister"), Value::compiled_function(false, |r, _, args| {
        let Value::FinalizationRegistry(reg) = r else { return Err(JsError::Thrown(Value::error("TypeError", "FinalizationRegistry.prototype.unregister requires a FinalizationRegistry"))); };
        let token_id = WeakTarget::from_value(&argument(args, 0))?.identity();
        let mut entries = reg.entries.borrow_mut();
        let before = entries.len();
        entries.retain(|e| e.unregister_token != Some(token_id));
        Ok(Value::Bool(entries.len() != before))
    }).with_builtin_signature("unregister", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("FinalizationRegistry".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    build_finreg_ctor(proto)
}

fn build_finreg_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor FinalizationRegistry requires 'new'")));
        }
        let callback = argument(args, 0);
        if !callback.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "FinalizationRegistry cleanup callback must be callable")));
        }
        let reg = Rc::new(FinalizationRegistryData {
            callback,
            entries: RefCell::new(Vec::new()),
            properties: RefCell::new(ObjectStorage { prototype: Some(finalization_registry_prototype()), ..ObjectStorage::default() }),
        });
        let weak_reg = Rc::downgrade(&reg);
        gc::register_finalizer(Box::new(move || {
            let Some(reg) = weak_reg.upgrade() else { return; };
            let mut entries = reg.entries.borrow_mut();
            let mut dead = Vec::new();
            entries.retain(|e| {
                if e.target.is_alive() {
                    true
                } else {
                    dead.push(e.held_value.clone());
                    false
                }
            });
            drop(entries);
            for held in dead {
                let cb = reg.callback.clone();
                promise::enqueue(move || {
                    let _ = cb.call(&[held]);
                });
            }
        }));
        Ok(Value::FinalizationRegistry(reg))
    }).with_builtin_signature("FinalizationRegistry", 1);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn install_weakmap_methods_1(proto: &mut ObjectStorage) {
    proto.insert_hidden(js_text("get"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.get requires a WeakMap"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Undefined); };
        let id = target.identity();
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        Ok(map.entries.iter().find(|(k, _)| k.identity() == id).map_or(Value::Undefined, |(_, v)| v.clone()))
    }).with_builtin_signature("get", 1));
    proto.insert_hidden(js_text("set"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.set requires a WeakMap"))); };
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let id = target.identity();
        let val = argument(args, 1);
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        if let Some(slot) = map.entries.iter_mut().find(|(k, _)| k.identity() == id) {
            slot.1 = val;
        } else {
            map.entries.push((target, val));
        }
        drop(map);
        Ok(r)
    }).with_builtin_signature("set", 2));
    for (name, computed) in [("getOrInsert", false), ("getOrInsertComputed", true)] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, args| {
            let Value::WeakMap(wm) = r else {
                return Err(JsError::Thrown(Value::error("TypeError", "WeakMap method requires a WeakMap")));
            };
            let value = argument(args, 1);
            if computed && !value.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "getOrInsertComputed callback must be callable")));
            }
            let key = argument(args, 0);
            let target = WeakTarget::from_value(&key)?;
            let id = target.identity();
            {
                let mut map = wm.borrow_mut();
                map.entries.retain(|(k, _)| k.is_alive());
                if let Some((_, existing)) = map.entries.iter().find(|(k, _)| k.identity() == id) {
                    return Ok(existing.clone());
                }
                if !computed {
                    map.entries.push((target, value.clone()));
                    return Ok(value);
                }
            }
            let value = value.call(&[key.clone()])?;
            let mut map = wm.borrow_mut();
            if let Some(slot) = map.entries.iter_mut().find(|(k, _)| k.identity() == id) {
                slot.1 = value.clone();
            } else {
                map.entries.push((target, value.clone()));
            }
            Ok(value)
        }).with_builtin_signature(name, 2));
    }
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.has requires a WeakMap"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        Ok(Value::Bool(map.entries.iter().any(|(k, _)| k.identity() == id)))
    }).with_builtin_signature("has", 1));
}

fn install_weakmap_methods_2(proto: &mut ObjectStorage) {
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.delete requires a WeakMap"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        if let Some(pos) = map.entries.iter().position(|(k, _)| k.identity() == id) {
            map.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("WeakMap".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
}
