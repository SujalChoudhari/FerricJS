use super::*;

pub(super) fn get_iterator_direct(r: &Value) -> JsResult<crate::runtime::IteratorRecord> {
    if !r.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Iterator method requires an object")));
    }
    let next = get(r, &Value::text_vec("next".encode_utf16().collect()))?;
    Ok(crate::runtime::IteratorRecord::from_parts(r.clone(), next))
}

pub(super) fn close_on_err(r: &Value) {
    if let Ok(ret) = get(r, &Value::text_vec("return".encode_utf16().collect())) {
        if ret.is_callable() {
            let _ = ret.call_with_receiver(r.clone(), &[]);
        }
    }
}

pub(super) fn iterator_limit(receiver: &Value, limit: Value) -> JsResult<f64> {
    let limit = to_number(&limit).inspect_err(|_| close_on_err(receiver))?;
    if limit.is_nan() || limit.trunc() < 0.0 || (limit.is_finite() && limit > 9_007_199_254_740_991.0) {
        close_on_err(receiver);
        return Err(JsError::Thrown(Value::error("RangeError", "Iterator limit is out of range")));
    }
    Ok(limit.trunc())
}

pub(super) fn iterator_chunk_size(receiver: &Value, size: Value) -> JsResult<usize> {
    let error = match size {
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 => {
            if (1.0..=f64::from(u32::MAX)).contains(&n) {
                return Ok(n as usize);
            }
            JsError::Thrown(Value::error("RangeError", "Iterator chunk size is out of range"))
        }
        _ => iterator_type_error("Iterator chunk size must be an integral number"),
    };
    close_on_err(receiver);
    Err(error)
}

pub(super) fn iterator_prototype_accessor(
    key: Value,
    getter: Value,
    setter_name: &str,
) -> crate::runtime::Accessor {
    crate::runtime::Accessor {
        getter,
        setter: Value::compiled_function(false, move |receiver, _, args| {
            if !receiver.is_object() || crate::runtime::same_value(&receiver, &iterator_prototype()) {
                return Err(iterator_type_error("Invalid Iterator.prototype setter receiver"));
            }
            let owned_key = crate::runtime::property_key(key.clone())?;
            let value = argument(args, 0);
            if crate::runtime::own_property_key(&receiver, owned_key.as_ref())?.is_some() {
                crate::runtime::set_property(&receiver, &key, value, true)?;
            } else {
                crate::runtime::create_data_property_or_throw(&receiver, owned_key, value)?;
            }
            Ok(Value::Undefined)
        }).with_builtin_signature(setter_name, 1),
    }
}

pub(super) fn call_iterator_callback(
    iter: &mut crate::runtime::IteratorRecord,
    callback: &Value,
    args: &[Value],
) -> JsResult<Value> {
    callback.clone().call(args).inspect_err(|_| {
        let _ = iter.close();
    })
}

pub(super) fn make_async_iterator_prototype() -> Value {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    let symbols = proto.symbols.get_or_insert_with(Default::default);
    let attributes = PropertyAttributes { writable: true, enumerable: false, configurable: true };
    symbols.define_data(
        SYM_ASYNC_ITERATOR,
        Value::compiled_function(false, |r, _, _| Ok(r)).with_builtin_signature("[Symbol.asyncIterator]", 0),
        attributes,
    );
    symbols.define_data(
        SYM_ASYNC_DISPOSE,
        Value::compiled_function(false, |r, _, _| {
            Ok(promise::spawn(async move {
                let ret = get(&r, &Value::Text(js_text("return")))?;
                if !matches!(ret, Value::Undefined | Value::Null) {
                    let result = ret.call_with_receiver(r, &[Value::Undefined])?;
                    promise::await_value(result).await?;
                }
                Ok(Value::Undefined)
            }))
        }).with_builtin_signature("[Symbol.asyncDispose]", 0),
        attributes,
    );
    Value::Object(Rc::new(RefCell::new(proto)))
}

pub(super) fn wrapped_iterator(receiver: Value) -> JsResult<(Value, Value)> {
    if let Value::Object(storage) = receiver
        && let Some(record) = &storage.borrow().wrapped_iterator
    {
        return Ok((record.iterator.clone(), record.next_method.clone()));
    }
    Err(JsError::Thrown(Value::error("TypeError", "Expected a wrapped iterator")))
}

pub(super) fn make_wrap_for_valid_iterator_prototype() -> Value {
    let mut proto = ObjectStorage { prototype: Some(iterator_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("next"), Value::compiled_function(false, |r, _, _| {
        let (iterator, next) = wrapped_iterator(r)?;
        next.call_with_receiver(iterator, &[])
    }).with_builtin_signature("next", 0));
    proto.insert_hidden(js_text("return"), Value::compiled_function(false, |r, _, _| {
        let (iterator, _) = wrapped_iterator(r)?;
        let ret = get(&iterator, &Value::Text(js_text("return")))?;
        if matches!(ret, Value::Undefined | Value::Null) {
            return Ok(crate::runtime::iter_result(Value::Undefined, true));
        }
        ret.call_with_receiver(iterator, &[])
    }).with_builtin_signature("return", 0));
    Value::Object(Rc::new(RefCell::new(proto)))
}

pub(super) fn make_iterator_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_ITERATOR,
        Value::compiled_function(false, |r, _, _| Ok(r)).with_builtin_signature("[Symbol.iterator]", 0),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_DISPOSE,
        Value::compiled_function(false, |r, _, _| {
            let ret = get(&r, &Value::text_vec("return".encode_utf16().collect()))?;
            if !matches!(ret, Value::Undefined | Value::Null) {
                let _ = ret.call_with_receiver(r, &[])?;
            }
            Ok(Value::Undefined)
        }).with_builtin_signature("[Symbol.dispose]", 0),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("toArray"), Value::compiled_function(false, |r, _, _| {
        get_iterator_direct(&r)?.step_rest()
    }).with_builtin_signature("toArray", 0));
    proto.insert_hidden(js_text("forEach"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "forEach requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() {
            close_on_err(&r);
            return Err(JsError::Thrown(Value::error("TypeError", "forEach callback must be callable")));
        }
        let mut iter = get_iterator_direct(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            call_iterator_callback(&mut iter, &cb, &[v, Value::Number(idx as f64)])?;
            idx += 1;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("forEach", 1));
    proto.insert_hidden(js_text("some"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "some requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "some predicate must be callable"))); }
        let mut iter = get_iterator_direct(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            if call_iterator_callback(&mut iter, &cb, &[v, Value::Number(idx as f64)])?.truthy() {
                iter.close()?;
                return Ok(Value::Bool(true));
            }
            idx += 1;
        }
        Ok(Value::Bool(false))
    }).with_builtin_signature("some", 1));
    proto.insert_hidden(js_text("every"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "every requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "every predicate must be callable"))); }
        let mut iter = get_iterator_direct(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            if !call_iterator_callback(&mut iter, &cb, &[v, Value::Number(idx as f64)])?.truthy() {
                iter.close()?;
                return Ok(Value::Bool(false));
            }
            idx += 1;
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("every", 1));
    proto.insert_hidden(js_text("find"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "find requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "find predicate must be callable"))); }
        let mut iter = get_iterator_direct(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            if call_iterator_callback(&mut iter, &cb, &[v.clone(), Value::Number(idx as f64)])?.truthy() {
                iter.close()?;
                return Ok(v);
            }
            idx += 1;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("find", 1));
    proto.insert_hidden(js_text("reduce"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "reduce requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "reduce callback must be callable"))); }
        let mut iter = get_iterator_direct(&r)?;
        let mut acc = if args.len() >= 2 { args[1].clone() } else {
            let Some(first) = iter.step()? else {
                return Err(JsError::Thrown(Value::error("TypeError", "Reduce of empty iterator with no initial value")));
            };
            first
        };
        let mut idx = if args.len() >= 2 { 0usize } else { 1usize };
        while let Some(v) = iter.step()? {
            acc = call_iterator_callback(&mut iter, &cb, &[acc, v, Value::Number(idx as f64)])?;
            idx += 1;
        }
        Ok(acc)
    }).with_builtin_signature("reduce", 1));

    proto.insert_hidden(js_text("map"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "map requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "map callback must be callable"))); }
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let idx = Rc::new(Cell::new(0usize));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(crate::runtime::iter_result(Value::Undefined, true)); };
                match it.step()? {
                    Some(v) => {
                        let i = idx.get();
                        idx.set(i + 1);
                        match call_iterator_callback(it, &cb, &[v, Value::Number(i as f64)]) {
                            Ok(mapped) => Ok(crate::runtime::iter_result(mapped, false)),
                            Err(e) => {
                                *guard = None;
                                Err(e)
                            }
                        }
                    }
                    None => {
                        *guard = None;
                        Ok(crate::runtime::iter_result(Value::Undefined, true))
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(crate::runtime::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("map", 1));

    proto.insert_hidden(js_text("filter"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "filter requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "filter predicate must be callable"))); }
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let idx = Rc::new(Cell::new(0usize));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(crate::runtime::iter_result(Value::Undefined, true)); };
                loop {
                    match it.step()? {
                        Some(v) => {
                            let i = idx.get();
                            idx.set(i + 1);
                            match call_iterator_callback(it, &cb, &[v.clone(), Value::Number(i as f64)]) {
                                Ok(keep) => {
                                    if keep.truthy() {
                                        return Ok(crate::runtime::iter_result(v, false));
                                    }
                                }
                                Err(e) => {
                                    *guard = None;
                                    return Err(e);
                                }
                            }
                        }
                        None => {
                            *guard = None;
                            return Ok(crate::runtime::iter_result(Value::Undefined, true));
                        }
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(crate::runtime::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("filter", 1));

    proto.insert_hidden(js_text("take"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "take requires an object"))); }
        let limit = iterator_limit(&r, argument(args, 0))?;
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let remaining = Rc::new(Cell::new(limit));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(crate::runtime::iter_result(Value::Undefined, true)); };
                let rem = remaining.get();
                if rem <= 0.0 {
                    let result = it.close();
                    *guard = None;
                    result?;
                    return Ok(crate::runtime::iter_result(Value::Undefined, true));
                }
                remaining.set(rem - 1.0);
                match it.step()? {
                    Some(v) => Ok(crate::runtime::iter_result(v, false)),
                    None => {
                        *guard = None;
                        Ok(crate::runtime::iter_result(Value::Undefined, true))
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(crate::runtime::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("take", 1));

    proto.insert_hidden(js_text("drop"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "drop requires an object"))); }
        let count = iterator_limit(&r, argument(args, 0))?;
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let remaining = Rc::new(Cell::new(count));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(crate::runtime::iter_result(Value::Undefined, true)); };
                while remaining.get() > 0.0 {
                    remaining.set(remaining.get() - 1.0);
                    if it.step()?.is_none() {
                        *guard = None;
                        return Ok(crate::runtime::iter_result(Value::Undefined, true));
                    }
                }
                match it.step()? {
                    Some(v) => Ok(crate::runtime::iter_result(v, false)),
                    None => {
                        *guard = None;
                        Ok(crate::runtime::iter_result(Value::Undefined, true))
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(crate::runtime::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("drop", 1));

    proto.insert_hidden(js_text("flatMap"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "flatMap requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "flatMap callback must be callable"))); }
        let outer = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let inner: Rc<RefCell<Option<crate::runtime::IteratorRecord>>> = Rc::new(RefCell::new(None));
        let idx = Rc::new(Cell::new(0usize));
        let outer_ret = outer.clone();
        let inner_ret = inner.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut out_guard = outer.borrow_mut();
                let Some(out_it) = out_guard.as_mut() else { return Ok(crate::runtime::iter_result(Value::Undefined, true)); };
                loop {
                    if let Some(in_it) = inner.borrow_mut().as_mut() {
                        match in_it.step() {
                            Ok(Some(v)) => return Ok(crate::runtime::iter_result(v, false)),
                            Ok(None) => {}
                            Err(e) => {
                                let _ = out_it.close();
                                *out_guard = None;
                                return Err(e);
                            }
                        }
                    }
                    *inner.borrow_mut() = None;
                    match out_it.step()? {
                        Some(v) => {
                            let i = idx.get();
                            idx.set(i + 1);
                            let mapped = match cb.clone().call(&[v, Value::Number(i as f64)]) {
                                Ok(m) => m,
                                Err(e) => {
                                    let _ = out_it.close();
                                    *out_guard = None;
                                    return Err(e);
                                }
                            };
                            match get_iterator_flattenable(&mapped, false) {
                                Ok(in_it) => *inner.borrow_mut() = Some(in_it),
                                Err(e) => {
                                    let _ = out_it.close();
                                    *out_guard = None;
                                    return Err(e);
                                }
                            }
                        }
                        None => {
                            *out_guard = None;
                            return Ok(crate::runtime::iter_result(Value::Undefined, true));
                        }
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut in_it) = inner_ret.borrow_mut().take() { let _ = in_it.close(); }
                if let Some(mut out_it) = outer_ret.borrow_mut().take() { out_it.close()?; }
                Ok(crate::runtime::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("flatMap", 1));

    proto.insert_hidden(js_text("chunks"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "chunks requires an object"))); }
        let size = iterator_chunk_size(&r, argument(args, 0))?;
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(crate::runtime::iter_result(Value::Undefined, true)); };
                let mut buf = Vec::new();
                while buf.len() < size {
                    match it.step()? {
                        Some(v) => buf.push(v),
                        None => {
                            *guard = None;
                            break;
                        }
                    }
                }
                if buf.is_empty() {
                    Ok(crate::runtime::iter_result(Value::Undefined, true))
                } else {
                    Ok(crate::runtime::iter_result(Value::array(buf), false))
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(crate::runtime::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("chunks", 1));

    proto.insert_hidden(js_text("windows"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "windows requires an object"))); }
        let size = iterator_chunk_size(&r, argument(args, 0))?;
        let allow_partial = match argument(args, 1) {
            Value::Undefined => false,
            Value::Text(mode) if mode == js_text("only-full") => false,
            Value::Text(mode) if mode == js_text("allow-partial") => true,
            _ => {
                close_on_err(&r);
                return Err(iterator_type_error("Invalid undersized window mode"));
            }
        };
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let win: Rc<RefCell<Vec<Value>>> = Rc::new(RefCell::new(Vec::new()));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(crate::runtime::iter_result(Value::Undefined, true)); };
                let mut w = win.borrow_mut();
                if w.is_empty() {
                    while w.len() < size {
                        match it.step()? {
                            Some(v) => w.push(v),
                            None => {
                                *guard = None;
                                if allow_partial && !w.is_empty() {
                                    return Ok(crate::runtime::iter_result(Value::array(std::mem::take(&mut *w)), false));
                                }
                                return Ok(crate::runtime::iter_result(Value::Undefined, true));
                            }
                        }
                    }
                } else {
                    match it.step()? {
                        Some(v) => {
                            w.remove(0);
                            w.push(v);
                        }
                        None => {
                            *guard = None;
                            return Ok(crate::runtime::iter_result(Value::Undefined, true));
                        }
                    }
                }
                Ok(crate::runtime::iter_result(Value::array(w.clone()), false))
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(crate::runtime::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("windows", 1));
    proto.insert_hidden(js_text("includes"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator.prototype.includes requires an object")));
        }
        let search = argument(args, 0);
        let skipped_arg = argument(args, 1);
        let skipped = if matches!(skipped_arg, Value::Undefined) {
            0.0
        } else if let Value::Number(n) = skipped_arg {
            if n.is_nan() || (n.is_finite() && n.fract() != 0.0) {
                close_on_err(&r);
                return Err(JsError::Thrown(Value::error("TypeError", "skippedElements must be an integer")));
            }
            if n < 0.0 || (n.is_finite() && n > 9007199254740991.0) {
                close_on_err(&r);
                return Err(JsError::Thrown(Value::error("RangeError", "skippedElements out of range")));
            }
            n
        } else {
            close_on_err(&r);
            return Err(JsError::Thrown(Value::error("TypeError", "skippedElements must be a number")));
        };
        let mut it = get_iterator_direct(&r)?;
        let mut remaining = skipped;
        while remaining > 0.0 {
            if it.step()?.is_none() {
                return Ok(Value::Bool(false));
            }
            remaining -= 1.0;
        }
        while let Some(v) = it.step()? {
            let eq = crate::runtime::same_value(&v, &search)
                || (matches!(v, Value::Number(a) if a == 0.0) && matches!(search, Value::Number(b) if b == 0.0));
            if eq {
                it.close()?;
                return Ok(Value::Bool(true));
            }
        }
        Ok(Value::Bool(false))
    }).with_builtin_signature("includes", 1));
    proto.insert_hidden(js_text("join"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator.prototype.join requires an object")));
        }
        let sep_arg = argument(args, 0);
        let sep: Vec<u16> = if matches!(sep_arg, Value::Undefined) {
            ",".encode_utf16().collect()
        } else {
            match crate::runtime::to_string(sep_arg) {
                Ok(Value::Text(t)) => t.as_ref().to_vec(),
                Ok(_) => Vec::new(),
                Err(e) => {
                    close_on_err(&r);
                    return Err(e);
                }
            }
        };
        let mut it = get_iterator_direct(&r)?;
        let mut out: Vec<u16> = Vec::new();
        let mut first = true;
        while let Some(v) = it.step()? {
            if !first {
                out.extend_from_slice(&sep);
            }
            first = false;
            if !matches!(v, Value::Undefined | Value::Null) {
                match crate::runtime::to_string(v) {
                    Ok(Value::Text(t)) => out.extend_from_slice(t.as_ref()),
                    Ok(_) => {}
                    Err(e) => {
                        let _ = it.close();
                        return Err(e);
                    }
                }
            }
        }
        Ok(Value::text_vec(out))
    }).with_builtin_signature("join", 1));

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, _| {
        if matches!(new_target, Value::Undefined) || crate::runtime::same_value(&new_target, &iterator_function()) {
            return Err(iterator_type_error("Iterator requires a derived constructor"));
        }
        crate::runtime::object_create(crate::runtime::new_target_prototype(&new_target, iterator_prototype)?)
    }).with_self_allocating_constructor().with_builtin_signature("Iterator", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let record = get_iterator_flattenable(&argument(args, 0), true)?;
            let iterator_proto = iterator_prototype();
            let mut prototype = crate::runtime::get_prototype_of(record.iterator.clone())?;
            while !matches!(prototype, Value::Null) {
                if crate::runtime::same_value(&prototype, &iterator_proto) {
                    return Ok(record.iterator);
                }
                prototype = crate::runtime::get_prototype_of(prototype)?;
            }

            let wrapper = Value::object();
            if let Value::Object(storage) = &wrapper {
                let mut storage = storage.borrow_mut();
                storage.prototype = Some(WRAP_FOR_VALID_ITERATOR_PROTOTYPE.with(Clone::clone));
                storage.wrapped_iterator = Some(Box::new(record));
            }
            Ok(wrapper)
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("concat"), Value::compiled_function(false, |_, _, args| {
            let mut sources: Vec<(Value, Value)> = Vec::with_capacity(args.len());
            for a in args {
                if !a.is_object() {
                    return Err(JsError::Thrown(Value::error("TypeError", "Iterator.concat arguments must be objects")));
                }
                let method = get(a, &Value::Symbol(SYM_ITERATOR))?;
                if !method.is_callable() {
                    return Err(JsError::Thrown(Value::error("TypeError", "Iterator.concat argument is not iterable")));
                }
                sources.push((a.clone(), method));
            }
            let idx = Rc::new(Cell::new(0usize));
            let active: Rc<RefCell<Option<crate::runtime::IteratorRecord>>> = Rc::new(RefCell::new(None));
            let active_ret = active.clone();
            let idx_ret = idx.clone();
            let sources_len = sources.len();
            make_iterator_helper(
                Box::new(move || {
                    loop {
                        if let Some(it) = active.borrow_mut().as_mut() {
                            if let Some(v) = it.step()? {
                                return Ok(crate::runtime::iter_result(v, false));
                            }
                        }
                        *active.borrow_mut() = None;
                        let i = idx.get();
                        if i >= sources.len() {
                            return Ok(crate::runtime::iter_result(Value::Undefined, true));
                        }
                        idx.set(i + 1);
                        let (obj, method) = &sources[i];
                        *active.borrow_mut() = Some(crate::runtime::get_iterator_from_method(obj, method.clone())?);
                    }
                }),
                Box::new(move || {
                    idx_ret.set(sources_len);
                    if let Some(mut it) = active_ret.borrow_mut().take() {
                        it.close()?;
                    }
                    Ok(crate::runtime::iter_result(Value::Undefined, true))
                }),
            )
        }).with_builtin_signature("concat", 0));
        for (name, keyed) in [("zip", false), ("zipKeyed", true)] {
            props.insert_hidden(js_text(name), Value::compiled_function(false, move |_, _, args| {
                iterator_zip(args, keyed)
            }).with_builtin_signature(name, 1));
        }
    }
    {
        let mut proto = proto_handle.borrow_mut();
        let attrs = PropertyAttributes { writable: false, enumerable: false, configurable: true };
        proto.define_accessor(
            JsText::Static(crate::runtime::CONSTRUCTOR_KEY),
            iterator_prototype_accessor(
                Value::static_text(crate::runtime::CONSTRUCTOR_KEY),
                Value::compiled_function(false, |_, _, _| Ok(iterator_function()))
                    .with_builtin_signature("get constructor", 0),
                "set constructor",
            ),
            attrs,
        );
        proto.symbols.get_or_insert_with(Default::default).define_accessor(
            SYM_TO_STRING_TAG,
            iterator_prototype_accessor(
                Value::Symbol(SYM_TO_STRING_TAG),
                Value::compiled_function(false, |_, _, _| Ok(Value::Text(js_text("Iterator"))))
                    .with_builtin_signature("get [Symbol.toStringTag]", 0),
                "set [Symbol.toStringTag]",
            ),
            attrs,
        );
    }
    (proto_handle, ctor)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ZipMode {
    Shortest,
    Longest,
    Strict,
}

pub(super) fn zip_options(options: Value) -> JsResult<(ZipMode, Value)> {
    if matches!(options, Value::Undefined) {
        return Ok((ZipMode::Shortest, Value::Undefined));
    }
    if !options.is_object() {
        return Err(iterator_type_error("Iterator zip options must be an object"));
    }
    let mode = match get(&options, &Value::Text(js_text("mode")))? {
        Value::Undefined => ZipMode::Shortest,
        Value::Text(name) if name == js_text("shortest") => ZipMode::Shortest,
        Value::Text(name) if name == js_text("longest") => ZipMode::Longest,
        Value::Text(name) if name == js_text("strict") => ZipMode::Strict,
        _ => return Err(iterator_type_error("Invalid iterator zip mode")),
    };
    let padding = if mode == ZipMode::Longest {
        get(&options, &Value::Text(js_text("padding")))?
    } else {
        Value::Undefined
    };
    if !matches!(padding, Value::Undefined) && !padding.is_object() {
        return Err(iterator_type_error("Iterator zip padding must be an object"));
    }
    Ok((mode, padding))
}

pub(super) fn close_zip_iterators(iters: &mut [crate::runtime::IteratorRecord]) -> JsResult<()> {
    let mut result = Ok(());
    for iter in iters.iter_mut().rev() {
        result = result.and(iter.close());
    }
    result
}

pub(super) fn collect_zip_inputs(
    input: &Value,
    keys: Option<&mut Vec<crate::runtime::OwnedPropKey>>,
    iters: &mut Vec<crate::runtime::IteratorRecord>,
) -> JsResult<()> {
    if let Some(keys) = keys {
        for key in crate::runtime::collect_all_own_keys(input)? {
            let owned_key = crate::runtime::property_key(key.clone())?;
            if !crate::runtime::own_property_key(input, owned_key.as_ref())?.is_some_and(|p| p.enumerable) {
                continue;
            }
            let value = get(input, &key)?;
            if !matches!(value, Value::Undefined) {
                iters.push(get_iterator_flattenable(&value, false)?);
                keys.push(owned_key);
            }
        }
    } else {
        let mut outer = get_iterator(input)?;
        while let Some(value) = outer.step()? {
            let inner = get_iterator_flattenable(&value, false).inspect_err(|_| {
                let _ = close_zip_iterators(iters);
                let _ = outer.close();
            })?;
            iters.push(inner);
        }
    }
    Ok(())
}

pub(super) fn zip_padding(
    padding: Value,
    keys: Option<&[crate::runtime::OwnedPropKey]>,
    count: usize,
) -> JsResult<Vec<Value>> {
    if matches!(padding, Value::Undefined) {
        return Ok(vec![Value::Undefined; count]);
    }
    if let Some(keys) = keys {
        return keys.iter().cloned().map(|key| get(&padding, &key.into_value())).collect();
    }
    let mut padding = get_iterator(&padding)?;
    let mut values = Vec::with_capacity(count);
    while values.len() < count {
        match padding.step()? {
            Some(value) => values.push(value),
            None => break,
        }
    }
    padding.close()?;
    values.resize(count, Value::Undefined);
    Ok(values)
}

pub(super) fn zip_row(
    iters: &mut [crate::runtime::IteratorRecord],
    mode: ZipMode,
    padding: &[Value],
) -> JsResult<Option<Vec<Value>>> {
    let mut row = Vec::with_capacity(iters.len());
    let mut yielded = false;
    for i in 0..iters.len() {
        match iters[i].step()? {
            Some(value) => {
                yielded = true;
                row.push(value);
            }
            None => match mode {
                ZipMode::Longest => row.push(padding[i].clone()),
                ZipMode::Shortest => {
                    close_zip_iterators(iters)?;
                    return Ok(None);
                }
                ZipMode::Strict => {
                    if i == 0 {
                        for iter in &mut iters[1..] {
                            iter.skip()?;
                            if !iter.done {
                                return Err(iterator_type_error("Iterator zip inputs have different lengths"));
                            }
                        }
                        return Ok(None);
                    }
                    return Err(iterator_type_error("Iterator zip inputs have different lengths"));
                }
            },
        }
    }
    Ok(yielded.then_some(row))
}

pub(super) fn iterator_zip(args: &[Value], keyed: bool) -> JsResult<Value> {
    let input = argument(args, 0);
    if !input.is_object() {
        return Err(iterator_type_error("Iterator zip input must be an object"));
    }
    let (mode, padding) = zip_options(argument(args, 1))?;
    let mut iters = Vec::new();
    let mut keys = keyed.then(Vec::new);
    collect_zip_inputs(&input, keys.as_mut(), &mut iters).inspect_err(|_| {
        let _ = close_zip_iterators(&mut iters);
    })?;
    let padding = zip_padding(padding, keys.as_deref(), iters.len()).inspect_err(|_| {
        let _ = close_zip_iterators(&mut iters);
    })?;
    let iters = Rc::new(RefCell::new(iters));
    let iters_ret = iters.clone();
    make_iterator_helper(
        Box::new(move || {
            let mut iters = iters.borrow_mut();
            let row = zip_row(&mut iters, mode, &padding).inspect_err(|_| {
                let _ = close_zip_iterators(&mut iters);
            })?;
            let Some(row) = row else {
                return Ok(crate::runtime::iter_result(Value::Undefined, true));
            };
            let result = if let Some(keys) = &keys {
                let object = crate::runtime::object_create(Value::Null)?;
                for (key, value) in keys.iter().cloned().zip(row) {
                    crate::runtime::create_data_property_or_throw(&object, key, value)?;
                }
                object
            } else {
                Value::array(row)
            };
            Ok(crate::runtime::iter_result(result, false))
        }),
        Box::new(move || {
            close_zip_iterators(&mut iters_ret.borrow_mut())?;
            Ok(crate::runtime::iter_result(Value::Undefined, true))
        }),
    )
}

