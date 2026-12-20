use crate::runtime::*;
use super::super::*;

pub(in crate::runtime::extras) fn make_iterator_intrinsics() -> (ObjectHandle, Value) {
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
    install_iter_consumers(&mut proto);
    super::transforms::install_iter_map_filter(&mut proto);
    super::transforms::install_iter_take_drop(&mut proto);
    super::transforms::install_iter_flat_map(&mut proto);
    super::transforms::install_iter_windowed(&mut proto);
    install_iter_search_join(&mut proto);
    build_iterator_ctor(proto)
}

fn install_iter_consumers(proto: &mut ObjectStorage) {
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

}

fn install_iter_search_join(proto: &mut ObjectStorage) {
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

}

fn build_iterator_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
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
        install_iter_ctor_from_concat(&mut props);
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

fn install_iter_ctor_from_concat(props: &mut ObjectStorage) {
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
}
