use super::*;

pub(super) fn make_map_iterator(map: Rc<RefCell<MapData>>, kind: u8) -> Value {
    let idx = Rc::new(std::cell::Cell::new(0usize));
    let iter = Value::object();
    let next = Value::compiled_function(false, move |_, _, _| {
        let i = idx.get();
        let entries = map.borrow().entries.clone();
        if i >= entries.len() {
            return Ok(iter_result(Value::Undefined, true));
        }
        idx.set(i + 1);
        let (k, v) = &entries[i];
        let out = match kind {
            0 => k.clone(),
            1 => v.clone(),
            _ => Value::array(vec![k.clone(), v.clone()]),
        };
        Ok(iter_result(out, false))
    }).with_builtin_signature("next", 0);
    if let Value::Object(s) = &iter {
        let mut s = s.borrow_mut();
        s.prototype = Some(MAP_ITERATOR_PROTOTYPE.with(Clone::clone));
        s.insert_hidden(js_text("next"), next);
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |r, _, _| Ok(r)),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
    }
    iter
}

pub(super) fn make_set_iterator(set: Rc<RefCell<SetData>>, kind: u8) -> Value {
    let idx = Rc::new(std::cell::Cell::new(0usize));
    let iter = Value::object();
    let next = Value::compiled_function(false, move |_, _, _| {
        let i = idx.get();
        let entries = set.borrow().entries.clone();
        if i >= entries.len() {
            return Ok(iter_result(Value::Undefined, true));
        }
        idx.set(i + 1);
        let v = &entries[i];
        let out = if kind == 2 { Value::array(vec![v.clone(), v.clone()]) } else { v.clone() };
        Ok(iter_result(out, false))
    }).with_builtin_signature("next", 0);
    if let Value::Object(s) = &iter {
        let mut s = s.borrow_mut();
        s.prototype = Some(SET_ITERATOR_PROTOTYPE.with(Clone::clone));
        s.insert_hidden(js_text("next"), next);
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |r, _, _| Ok(r)),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
    }
    iter
}

pub(super) fn make_map_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.define_accessor(
        js_text("size"),
        Accessor {
            getter: Value::compiled_function(false, |r, _, _| {
                let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "get Map.prototype.size requires a Map"))); };
                Ok(Value::Number(m.borrow().entries.len() as f64))
            }),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("get"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.get requires a Map"))); };
        let key = argument(args, 0);
        Ok(m.borrow().entries.iter().find(|(k, _)| same_value_zero(k, &key)).map_or(Value::Undefined, |(_, v)| v.clone()))
    }).with_builtin_signature("get", 1));
    proto.insert_hidden(js_text("set"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.set requires a Map"))); };
        let mut key = argument(args, 0);
        if let Value::Number(n) = key && n == 0.0 { key = Value::Number(0.0); }
        let val = argument(args, 1);
        let mut map = m.borrow_mut();
        if let Some(slot) = map.entries.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
            slot.1 = val;
        } else {
            map.entries.push((key, val));
        }
        drop(map);
        Ok(r)
    }).with_builtin_signature("set", 2));
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.has requires a Map"))); };
        let key = argument(args, 0);
        Ok(Value::Bool(m.borrow().entries.iter().any(|(k, _)| same_value_zero(k, &key))))
    }).with_builtin_signature("has", 1));
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.delete requires a Map"))); };
        let key = argument(args, 0);
        let mut map = m.borrow_mut();
        if let Some(pos) = map.entries.iter().position(|(k, _)| same_value_zero(k, &key)) {
            map.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.insert_hidden(js_text("clear"), Value::compiled_function(false, |r, _, _| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.clear requires a Map"))); };
        m.borrow_mut().entries.clear();
        Ok(Value::Undefined)
    }).with_builtin_signature("clear", 0));
    proto.insert_hidden(js_text("getOrInsert"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.getOrInsert requires a Map"))); };
        let mut key = argument(args, 0);
        if let Value::Number(n) = key && n == 0.0 { key = Value::Number(0.0); }
        let val = argument(args, 1);
        let mut map = m.borrow_mut();
        if let Some((_, existing)) = map.entries.iter().find(|(k, _)| same_value_zero(k, &key)) {
            return Ok(existing.clone());
        }
        map.entries.push((key, val.clone()));
        Ok(val)
    }).with_builtin_signature("getOrInsert", 2));
    proto.insert_hidden(js_text("getOrInsertComputed"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.getOrInsertComputed requires a Map"))); };
        let cb = argument(args, 1);
        if !cb.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "getOrInsertComputed callback must be callable")));
        }
        let mut key = argument(args, 0);
        if let Value::Number(n) = key && n == 0.0 { key = Value::Number(0.0); }
        if let Some((_, existing)) = m.borrow().entries.iter().find(|(k, _)| same_value_zero(k, &key)) {
            return Ok(existing.clone());
        }
        let val = cb.call(&[key.clone()])?;
        let mut map = m.borrow_mut();
        if let Some(slot) = map.entries.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
            slot.1 = val.clone();
        } else {
            map.entries.push((key, val.clone()));
        }
        Ok(val)
    }).with_builtin_signature("getOrInsertComputed", 2));
    install_map_iter_methods(&mut proto);
    build_map_ctor(proto)
}

fn build_map_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor Map requires 'new'")));
        }
        let nt_proto = crate::runtime::get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
        let proto = if nt_proto.is_object() { nt_proto } else { map_prototype() };
        let map = Rc::new(RefCell::new(MapData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
        }));
        gc::register_map(&map);
        let map_val = Value::Map(map.clone());
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = crate::runtime::get(&map_val, &Value::text_vec("set".encode_utf16().collect()))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.set is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(item) = iter.step()? {
                if !item.is_object() {
                    let _ = iter.close();
                    return Err(JsError::Thrown(Value::error("TypeError", "Iterator value is not an entry object")));
                }
                let k = match crate::runtime::get(&item, &Value::Number(0.0)) {
                    Ok(k) => k,
                    Err(e) => { let _ = iter.close(); return Err(e); }
                };
                let v = match crate::runtime::get(&item, &Value::Number(1.0)) {
                    Ok(v) => v,
                    Err(e) => { let _ = iter.close(); return Err(e); }
                };
                if let Err(e) = adder.clone().call_with_receiver(map_val.clone(), &[k, v]) {
                    let _ = iter.close();
                    return Err(e);
                }
            }
        }
        Ok(map_val)
    }).with_builtin_signature("Map", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.symbols.get_or_insert_with(Default::default).define_accessor(
            SYM_SPECIES,
            Accessor {
                getter: Value::compiled_function(false, |r, _, _| Ok(r)).with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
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


fn install_map_iter_methods(proto: &mut ObjectStorage) {
    proto.insert_hidden(js_text("forEach"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.forEach requires a Map"))); };
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "forEach callback is not callable"))); }
        let this_arg = argument(args, 1);
        let entries = m.borrow().entries.clone();
        for (k, v) in entries {
            cb.clone().call_with_receiver(this_arg.clone(), &[v, k, r.clone()])?;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("forEach", 1));
    for (name, kind) in [("keys", 0u8), ("values", 1), ("entries", 2)] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map iterator requires a Map"))); };
            Ok(make_map_iterator(m, kind))
        }).with_builtin_signature(name, 0));
    }
    let entries_fn = proto.get(&"entries".encode_utf16().collect::<Vec<_>>()).unwrap().clone();
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_ITERATOR, entries_fn, PropertyAttributes { writable: true, enumerable: false, configurable: true });
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("Map".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
}
