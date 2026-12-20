use crate::runtime::*;

fn js_key(name: &str) -> JsText {
    JsText::Owned(Rc::new(name.encode_utf16().collect()))
}

pub fn install_extra_array_methods(proto: &ObjectHandle) {
    let mut p = proto.borrow_mut();
    install_array_slice_concat(&mut p);
    install_array_predicates(&mut p);
    install_array_reduce_and_find(&mut p);
    install_array_find_last_and_flat(&mut p);
    install_array_mutating_methods(&mut p);
}

fn install_array_slice_concat(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("at"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let n = to_number(&argument(args, 0))?.trunc();
        let k = if n.is_nan() { 0.0 } else if n < 0.0 { len as f64 + n } else { n };
        if k < 0.0 || k >= len as f64 {
            Ok(Value::Undefined)
        } else {
            get(&o, &Value::Number(k))
        }
    }).with_builtin_signature("at", 1));

    p.insert_hidden(js_key("slice"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let start = rel_index(&argument(args, 0), len)?;
        let end = match args.get(1) {
            None | Some(Value::Undefined) => len,
            Some(value) => rel_index(value, len)?,
        };
        let count = end.saturating_sub(start);
        let out = array_species_create(&o, count)?;
        let mut cursor = start as u64;
        while let Some(index) = next_array_iteration_index(&o, cursor, end as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                define_data_property_or_throw(&out, index as usize - start, get(&o, &key)?)?;
            }
        }
        set_property(&out, &Value::static_text(LENGTH_KEY), Value::Number(count as f64), true)?;
        Ok(out)
    }).with_builtin_signature("slice", 2));

    p.insert_hidden(js_key("concat"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let out = array_species_create(&o, 0)?;
        let mut next = 0usize;
        for item in std::iter::once(&o).chain(args) {
            let spreadable = if item.is_object() {
                let spread = get(item, &Value::Symbol(SYM_IS_CONCAT_SPREADABLE))?;
                if matches!(spread, Value::Undefined) { is_array(item)? } else { spread.truthy() }
            } else { false };
            if spreadable {
                let len = length_of_array_like(item)?;
                if next as u64 + len as u64 > 9_007_199_254_740_991 {
                    return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
                }
                let mut cursor = 0;
                while let Some(index) = next_array_iteration_index(item, cursor, len as u64)? {
                    cursor = index + 1;
                    let key = Value::Number(index as f64);
                    if has_property(key.clone(), item.clone())?.truthy() {
                        define_data_property_or_throw(&out, next + index as usize, get(item, &key)?)?;
                    }
                }
                next += len;
            } else {
                if next as u64 == 9_007_199_254_740_991 {
                    return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
                }
                define_data_property_or_throw(&out, next, item.clone())?;
                next += 1;
            }
        }
        set_property(&out, &Value::static_text(LENGTH_KEY), Value::Number(next as f64), true)?;
        Ok(out)
    }).with_builtin_signature("concat", 1));

}

fn install_array_predicates(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("every"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "every callback must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                if !cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                    return Ok(Value::Bool(false));
                }
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("every", 1));

    p.insert_hidden(js_key("some"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "some callback must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                if cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                    return Ok(Value::Bool(true));
                }
            }
        }
        Ok(Value::Bool(false))
    }).with_builtin_signature("some", 1));

    p.insert_hidden(js_key("filter"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "filter callback must be callable"))); }
        let this_arg = argument(args, 1);
        let out = array_species_create(&o, 0)?;
        let mut next = 0;
        let mut cursor = 0;
        while let Some(index) = next_array_iteration_index(&o, cursor, len as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                if cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), key, o.clone()])?.truthy() {
                    define_data_property_or_throw(&out, next, v)?;
                    next += 1;
                }
            }
        }
        Ok(out)
    }).with_builtin_signature("filter", 1));

}

fn install_array_reduce_and_find(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("reduce"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "reduce callback must be callable"))); }
        let mut k = 0usize;
        let mut acc = if args.len() >= 2 {
            args[1].clone()
        } else {
            let mut found = None;
            while k < len {
                let key = Value::Number(k as f64);
                k += 1;
                if has_property(key.clone(), o.clone())?.truthy() {
                    found = Some(get(&o, &key)?);
                    break;
                }
            }
            found.ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Reduce of empty array with no initial value")))?
        };
        while k < len {
            let key = Value::Number(k as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                acc = cb.clone().call(&[acc, v, key, o.clone()])?;
            }
            k += 1;
        }
        Ok(acc)
    }).with_builtin_signature("reduce", 1));

    p.insert_hidden(js_key("reduceRight"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let mut end = length_of_array_like(&o)?;
        let sparse_scan = end > 1_000_000;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "reduceRight callback must be callable"))); }
        let mut acc = args.get(1).cloned();
        while let Some(index) = previous_array_iteration_index(&o, end, sparse_scan)? {
            end = index;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let value = get(&o, &key)?;
                acc = Some(match acc {
                    Some(acc) => cb.clone().call(&[acc, value, key, o.clone()])?,
                    None => value,
                });
            }
        }
        acc.ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Reduce of empty array with no initial value")))
    }).with_builtin_signature("reduceRight", 1));

    p.insert_hidden(js_key("find"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "find predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), key, o.clone()])?.truthy() {
                return Ok(v);
            }
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("find", 1));

}

fn install_array_find_last_and_flat(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("findIndex"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "findIndex predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                return Ok(Value::Number(i as f64));
            }
        }
        Ok(Value::Number(-1.0))
    }).with_builtin_signature("findIndex", 1));

    p.insert_hidden(js_key("findLast"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "findLast predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in (0..len).rev() {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), key, o.clone()])?.truthy() {
                return Ok(v);
            }
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("findLast", 1));

    p.insert_hidden(js_key("findLastIndex"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "findLastIndex predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in (0..len).rev() {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                return Ok(Value::Number(i as f64));
            }
        }
        Ok(Value::Number(-1.0))
    }).with_builtin_signature("findLastIndex", 1));

    p.insert_hidden(js_key("flat"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let depth = match args.first() {
            None | Some(Value::Undefined) => 1.0,
            Some(v) => to_number(v)?.trunc(),
        };
        let result = array_species_create(&o, 0)?;
        let mut target_index = 0;
        flatten_into_array(&result, &mut target_index, &o, len, depth, None)?;
        Ok(result)
    }).with_builtin_signature("flat", 0));

    p.insert_hidden(js_key("flatMap"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "flatMap callback must be callable"))); }
        let this_arg = argument(args, 1);
        let result = array_species_create(&o, 0)?;
        let mut target_index = 0;
        flatten_into_array(&result, &mut target_index, &o, len, 1.0, Some((&cb, &this_arg)))?;
        Ok(result)
    }).with_builtin_signature("flatMap", 1));

}
