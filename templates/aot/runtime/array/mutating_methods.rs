use crate::runtime::*;

fn js_key(name: &str) -> JsText {
    JsText::Owned(Rc::new(name.encode_utf16().collect()))
}

pub fn install_array_mutating_methods(p: &mut ObjectStorage) {
    install_array_shift_unshift(p);
    install_array_splice_copy(p);
    install_array_sort_and_search(p);
    install_array_immutable_and_iter(p);
}

fn install_array_shift_unshift(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("shift"), Value::compiled_function(false, |r, _, _| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        if len == 0 {
            set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number(0.0), true)?;
            return Ok(Value::Undefined);
        }
        let first = get(&o, &Value::Number(0.0))?;
        for k in 1..len {
            let from = Value::Number(k as f64);
            let to = Value::Number((k - 1) as f64);
            if has_property(from.clone(), o.clone())?.truthy() {
                set_property(&o, &to, get(&o, &from)?, true)?;
            } else {
                delete_property(o.clone(), to, true)?;
            }
        }
        delete_property(o.clone(), Value::Number((len - 1) as f64), true)?;
        set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number((len - 1) as f64), true)?;
        Ok(first)
    }).with_builtin_signature("shift", 0));

    p.insert_hidden(js_key("unshift"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let ac = args.len();
        let new_len = checked_array_like_growth(len, ac)? as f64;
        if ac > 0 {
            for k in (0..len).rev() {
                let from = Value::Number(k as f64);
                let to = Value::Number((k + ac) as f64);
                if has_property(from.clone(), o.clone())?.truthy() {
                    set_property(&o, &to, get(&o, &from)?, true)?;
                } else {
                    delete_property(o.clone(), to, true)?;
                }
            }
            for (j, val) in args.iter().enumerate() {
                set_property(&o, &Value::Number(j as f64), val.clone(), true)?;
            }
        }
        set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number(new_len), true)?;
        Ok(Value::Number(new_len))
    }).with_builtin_signature("unshift", 1));

}

fn install_array_splice_copy(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("splice"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let actual_start = if args.is_empty() { 0 } else { rel_index(&args[0], len)? };
        let (insert_items, actual_delete) = if args.is_empty() {
            (&[][..], 0)
        } else if args.len() == 1 {
            (&[][..], len - actual_start)
        } else {
            let dc = to_number(&args[1])?.trunc();
            let dc = if dc.is_nan() || dc <= 0.0 { 0 } else { (dc as usize).min(len - actual_start) };
            (&args[2..], dc)
        };
        let item_count = insert_items.len();
        if (len as u64).saturating_add(item_count as u64).saturating_sub(actual_delete as u64) > 9_007_199_254_740_991 {
            return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
        }
        let removed = array_species_create(&o, actual_delete)?;
        let mut cursor = actual_start as u64;
        while let Some(index) = next_array_iteration_index(&o, cursor, (actual_start + actual_delete) as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                define_data_property_or_throw(&removed, index as usize - actual_start, get(&o, &key)?)?;
            }
        }
        set_property(&removed, &Value::static_text(LENGTH_KEY), Value::Number(actual_delete as f64), true)?;
        if item_count < actual_delete {
            for k in actual_start..(len - actual_delete) {
                let from = Value::Number((k + actual_delete) as f64);
                let to = Value::Number((k + item_count) as f64);
                if has_property(from.clone(), o.clone())?.truthy() {
                    set_property(&o, &to, get(&o, &from)?, true)?;
                } else {
                    delete_property(o.clone(), to, true)?;
                }
            }
            for k in (len - actual_delete + item_count)..len {
                delete_property(o.clone(), Value::Number(k as f64), true)?;
            }
        } else if item_count > actual_delete {
            for k in (actual_start..(len - actual_delete)).rev() {
                let from = Value::Number((k + actual_delete) as f64);
                let to = Value::Number((k + item_count) as f64);
                if has_property(from.clone(), o.clone())?.truthy() {
                    set_property(&o, &to, get(&o, &from)?, true)?;
                } else {
                    delete_property(o.clone(), to, true)?;
                }
            }
        }
        for (j, item) in insert_items.iter().enumerate() {
            set_property(&o, &Value::Number((actual_start + j) as f64), item.clone(), true)?;
        }
        set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number((len - actual_delete + item_count) as f64), true)?;
        Ok(removed)
    }).with_builtin_signature("splice", 2));

    p.insert_hidden(js_key("copyWithin"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let mut to = rel_index(&argument(args, 0), len)? as isize;
        let mut from = rel_index(&argument(args, 1), len)? as isize;
        let fin = match args.get(2) {
            None | Some(Value::Undefined) => len,
            Some(v) => rel_index(v, len)?,
        } as isize;
        let mut count = (fin - from).min(len as isize - to);
        let dir: isize = if from < to && to < from + count {
            from += count - 1;
            to += count - 1;
            -1
        } else {
            1
        };
        while count > 0 {
            let fk = Value::Number(from as f64);
            let tk = Value::Number(to as f64);
            if has_property(fk.clone(), o.clone())?.truthy() {
                set_property(&o, &tk, get(&o, &fk)?, true)?;
            } else {
                delete_property(o.clone(), tk, true)?;
            }
            from += dir;
            to += dir;
            count -= 1;
        }
        Ok(o)
    }).with_builtin_signature("copyWithin", 2));

}

fn install_array_sort_and_search(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("sort"), Value::compiled_function(false, |r, _, args| {
        let comparator = extras::array_sort_comparator(argument(args, 0))?;
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let mut items = Vec::new();
        let mut cursor = 0;
        while let Some(index) = next_array_iteration_index(&o, cursor, len as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                items.push(get(&o, &key)?);
            }
        }
        extras::sort_array_items(&mut items, &comparator)?;
        for (i, v) in items.iter().enumerate() {
            set_property(&o, &Value::Number(i as f64), v.clone(), true)?;
        }
        if matches!(o, Value::Array(_)) && len - items.len() > MAX_DENSE_ARRAY_GAP {
            // Deleting absent own indices from a plain array has no effect.
            for key in collect_own_property_keys(&o, true)? {
                if let Value::Text(text) = &key
                    && index(text).is_some_and(|index| (items.len()..len).contains(&index))
                {
                    delete_property(o.clone(), key, true)?;
                }
            }
        } else {
            for i in items.len()..len {
                delete_property(o.clone(), Value::Number(i as f64), true)?;
            }
        }
        Ok(o)
    }).with_builtin_signature("sort", 1));

    p.insert_hidden(js_key("lastIndexOf"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        if len == 0 { return Ok(Value::Number(-1.0)); }
        let search = argument(args, 0);
        let mut end = match args.get(1) {
            None => len,
            Some(from) => {
                let n = to_number(from)?.trunc();
                if n.is_nan() { 1 }
                else if n < 0.0 { ((len as f64 + n) + 1.0).max(0.0) as usize }
                else { (n as usize).min(len - 1) + 1 }
            }
        };
        while let Some(index) = previous_array_iteration_index(&o, end, len > 1_000_000)? {
            end = index;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() && get(&o, &key)?.equals(&search) {
                return Ok(key);
            }
        }
        Ok(Value::Number(-1.0))
    }).with_builtin_signature("lastIndexOf", 1));

}

fn install_array_immutable_and_iter(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("toReversed"), Value::compiled_function(false, |r, _, _| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let mut out = Vec::with_capacity(len);
        for i in (0..len).rev() {
            out.push(get(&o, &Value::Number(i as f64))?);
        }
        Ok(Value::array(out))
    }).with_builtin_signature("toReversed", 0));

    p.insert_hidden(js_key("toSorted"), Value::compiled_function(false, |r, _, args| {
        let comparator = extras::array_sort_comparator(argument(args, 0))?;
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        check_array_result_length(len)?;
        let mut out = Vec::new();
        for i in 0..len {
            out.push(get(&o, &Value::Number(i as f64))?);
        }
        extras::sort_array_items(&mut out, &comparator)?;
        Ok(Value::array(out))
    }).with_builtin_signature("toSorted", 1));

    p.insert_hidden(js_key("toSpliced"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let actual_start = if args.is_empty() { 0 } else { rel_index(&args[0], len)? };
        let (insert_items, actual_delete) = if args.is_empty() {
            (&[][..], 0)
        } else if args.len() == 1 {
            (&[][..], len - actual_start)
        } else {
            let dc = to_number(&args[1])?.trunc();
            let dc = if dc.is_nan() || dc <= 0.0 { 0 } else { (dc as usize).min(len - actual_start) };
            (&args[2..], dc)
        };
        let new_len = len - actual_delete + insert_items.len();
        if new_len as u64 > 9_007_199_254_740_991 {
            return Err(JsError::Thrown(Value::error("TypeError", "spliced array is too long")));
        }
        check_array_result_length(new_len)?;
        let mut out = Vec::new();
        for i in 0..actual_start { out.push(get(&o, &Value::Number(i as f64))?); }
        out.extend_from_slice(insert_items);
        for i in (actual_start + actual_delete)..len { out.push(get(&o, &Value::Number(i as f64))?); }
        Ok(Value::array(out))
    }).with_builtin_signature("toSpliced", 2));

    p.insert_hidden(js_key("with"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let n = to_number(&argument(args, 0))?.trunc();
        let idx = if n.is_nan() { 0.0 } else if n < 0.0 { len as f64 + n } else { n };
        if idx < 0.0 || idx >= len as f64 {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid index in Array.prototype.with")));
        }
        let idx = idx as usize;
        check_array_result_length(len)?;
        let mut out = Vec::new();
        for i in 0..len {
            out.push(if i == idx { argument(args, 1) } else { get(&o, &Value::Number(i as f64))? });
        }
        Ok(Value::array(out))
    }).with_builtin_signature("with", 2));

    for (name, kind) in [("values", 0u8), ("keys", 1), ("entries", 2)] {
        p.insert_hidden(js_key(name), Value::compiled_function(false, move |r, _, _| {
            let o = object_receiver(r)?;
            if kind == 0 {
                return Ok(make_array_iterator(o));
            }
            let len = array_like_len(&o)?;
            let mut items = Vec::with_capacity(len);
            for i in 0..len {
                if kind == 1 {
                    items.push(Value::Number(i as f64));
                } else {
                    let v = get(&o, &Value::Number(i as f64))?;
                    items.push(Value::array(vec![Value::Number(i as f64), v]));
                }
            }
            Ok(make_array_iterator(Value::array(items)))
        }).with_builtin_signature(name, 0));
    }
}
