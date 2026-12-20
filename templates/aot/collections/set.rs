use super::*;

pub(super) fn make_set_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.define_accessor(
        js_text("size"),
        Accessor {
            getter: Value::compiled_function(false, |r, _, _| {
                let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "get Set.prototype.size requires a Set"))); };
                Ok(Value::Number(s.borrow().entries.len() as f64))
            }),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.add requires a Set"))); };
        let mut val = argument(args, 0);
        if let Value::Number(n) = val && n == 0.0 { val = Value::Number(0.0); }
        let mut set = s.borrow_mut();
        if !set.entries.iter().any(|v| same_value_zero(v, &val)) {
            set.entries.push(val);
        }
        drop(set);
        Ok(r)
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.has requires a Set"))); };
        let val = argument(args, 0);
        Ok(Value::Bool(s.borrow().entries.iter().any(|v| same_value_zero(v, &val))))
    }).with_builtin_signature("has", 1));
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.delete requires a Set"))); };
        let val = argument(args, 0);
        let mut set = s.borrow_mut();
        if let Some(pos) = set.entries.iter().position(|v| same_value_zero(v, &val)) {
            set.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.insert_hidden(js_text("clear"), Value::compiled_function(false, |r, _, _| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.clear requires a Set"))); };
        s.borrow_mut().entries.clear();
        Ok(Value::Undefined)
    }).with_builtin_signature("clear", 0));
    proto.insert_hidden(js_text("forEach"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.forEach requires a Set"))); };
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "forEach callback is not callable"))); }
        let this_arg = argument(args, 1);
        let entries = s.borrow().entries.clone();
        for v in entries {
            cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), v, r.clone()])?;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("forEach", 1));
    install_set_core_methods(&mut proto);
    install_set_methods_1(&mut proto);
    install_set_methods_2(&mut proto);
    build_set_ctor(proto)
}

fn build_set_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor Set requires 'new'")));
        }
        let nt_proto = crate::runtime::get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
        let proto = if nt_proto.is_object() { nt_proto } else { set_prototype() };
        let set = Rc::new(RefCell::new(SetData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
        }));
        gc::register_set(&set);
        let set_val = Value::Set(set.clone());
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = crate::runtime::get(&set_val, &Value::text_vec("add".encode_utf16().collect()))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.add is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(v) = iter.step()? {
                if let Err(e) = adder.clone().call_with_receiver(set_val.clone(), &[v]) {
                    let _ = iter.close();
                    return Err(e);
                }
            }
        }
        Ok(set_val)
    }).with_builtin_signature("Set", 0);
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

struct SetRecord {
    set: Value,
    size: f64,
    has: Value,
    keys: Value,
}

fn get_set_record(obj: Value) -> JsResult<SetRecord> {
    if !obj.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Argument must be an object")));
    }
    let raw_size = crate::runtime::get(&obj, &Value::text_vec("size".encode_utf16().collect()))?;
    let num_size = crate::runtime::to_number(&raw_size)?;
    if num_size.is_nan() {
        return Err(JsError::Thrown(Value::error("TypeError", "size is NaN")));
    }
    let size = num_size.trunc();
    if size < 0.0 {
        return Err(JsError::Thrown(Value::error("RangeError", "size cannot be negative")));
    }
    let has = crate::runtime::get(&obj, &Value::text_vec("has".encode_utf16().collect()))?;
    if !has.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "has must be callable")));
    }
    let keys = crate::runtime::get(&obj, &Value::text_vec("keys".encode_utf16().collect()))?;
    if !keys.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "keys must be callable")));
    }
    Ok(SetRecord { set: obj, size, has, keys })
}

fn get_keys_iter(rec: &SetRecord) -> JsResult<crate::runtime::IteratorRecord> {
    let iter = rec.keys.clone().call_with_receiver(rec.set.clone(), &[])?;
    if !iter.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "keys() must return an object")));
    }
    let next = crate::runtime::get(&iter, &Value::text_vec("next".encode_utf16().collect()))?;
    Ok(crate::runtime::IteratorRecord::from_parts(iter, next))
}

fn make_set_from_vec(entries: Vec<Value>) -> Value {
    let set = Rc::new(RefCell::new(SetData {
        entries,
        properties: RefCell::new(ObjectStorage { prototype: Some(set_prototype()), ..ObjectStorage::default() }),
    }));
    gc::register_set(&set);
    Value::Set(set)
}


fn install_set_methods_1(proto: &mut ObjectStorage) {
    proto.insert_hidden(js_text("union"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.union requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let mut iter = get_keys_iter(&rec)?;
        let mut out = s.borrow().entries.clone();
        while let Some(v) = iter.step()? {
            if !out.iter().any(|ev| same_value_zero(ev, &v)) {
                out.push(v);
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("union", 1));

    proto.insert_hidden(js_text("intersection"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.intersection requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let this_entries = s.borrow().entries.clone();
        let mut out = Vec::new();
        if (this_entries.len() as f64) <= rec.size {
            for e in this_entries {
                if rec.has.clone().call_with_receiver(rec.set.clone(), &[e.clone()])?.truthy()
                    && !out.iter().any(|ev| same_value_zero(ev, &e))
                {
                    out.push(e);
                }
            }
        } else {
            let mut iter = get_keys_iter(&rec)?;
            while let Some(v) = iter.step()? {
                if s.borrow().entries.iter().any(|ev| same_value_zero(ev, &v))
                    && !out.iter().any(|ev| same_value_zero(ev, &v))
                {
                    out.push(v);
                }
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("intersection", 1));

    proto.insert_hidden(js_text("difference"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.difference requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let mut out = s.borrow().entries.clone();
        if (out.len() as f64) <= rec.size {
            let mut kept = Vec::new();
            for e in out {
                if !rec.has.clone().call_with_receiver(rec.set.clone(), &[e.clone()])?.truthy() {
                    kept.push(e);
                }
            }
            out = kept;
        } else {
            let mut iter = get_keys_iter(&rec)?;
            while let Some(v) = iter.step()? {
                out.retain(|ev| !same_value_zero(ev, &v));
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("difference", 1));

}

fn install_set_methods_2(proto: &mut ObjectStorage) {
    proto.insert_hidden(js_text("symmetricDifference"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.symmetricDifference requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let mut iter = get_keys_iter(&rec)?;
        let base = s.borrow().entries.clone();
        let mut out = base.clone();
        while let Some(v) = iter.step()? {
            if let Some(pos) = out.iter().position(|ev| same_value_zero(ev, &v)) {
                out.remove(pos);
            } else if !base.iter().any(|ev| same_value_zero(ev, &v)) {
                out.push(v);
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("symmetricDifference", 1));

    proto.insert_hidden(js_text("isSubsetOf"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.isSubsetOf requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let this_entries = s.borrow().entries.clone();
        if (this_entries.len() as f64) > rec.size {
            return Ok(Value::Bool(false));
        }
        for e in this_entries {
            if !rec.has.clone().call_with_receiver(rec.set.clone(), &[e])?.truthy() {
                return Ok(Value::Bool(false));
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("isSubsetOf", 1));

    proto.insert_hidden(js_text("isSupersetOf"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.isSupersetOf requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let len = s.borrow().entries.len() as f64;
        if len < rec.size {
            return Ok(Value::Bool(false));
        }
        let mut iter = get_keys_iter(&rec)?;
        while let Some(v) = iter.step()? {
            if !s.borrow().entries.iter().any(|ev| same_value_zero(ev, &v)) {
                let _ = iter.close();
                return Ok(Value::Bool(false));
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("isSupersetOf", 1));

    proto.insert_hidden(js_text("isDisjointFrom"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.isDisjointFrom requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let this_entries = s.borrow().entries.clone();
        if (this_entries.len() as f64) <= rec.size {
            for e in this_entries {
                if rec.has.clone().call_with_receiver(rec.set.clone(), &[e])?.truthy() {
                    return Ok(Value::Bool(false));
                }
            }
        } else {
            let mut iter = get_keys_iter(&rec)?;
            while let Some(v) = iter.step()? {
                if s.borrow().entries.iter().any(|ev| same_value_zero(ev, &v)) {
                    let _ = iter.close();
                    return Ok(Value::Bool(false));
                }
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("isDisjointFrom", 1));
}

fn install_set_core_methods(proto: &mut ObjectStorage) {
    for (name, kind) in [("keys", 0u8), ("values", 1), ("entries", 2)] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set iterator requires a Set"))); };
            Ok(make_set_iterator(s, kind))
        }).with_builtin_signature(name, 0));
    }
    let values_fn = proto.get(&"values".encode_utf16().collect::<Vec<_>>()).unwrap().clone();
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_ITERATOR, values_fn, PropertyAttributes { writable: true, enumerable: false, configurable: true });
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("Set".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });

}
