use std::{cell::{Cell, RefCell}, cmp::Ordering, rc::Rc};

use super::{
    JsError, JsResult, JsText, ObjectHandle, ObjectStorage, PropertyAttributes,
    SYM_ASYNC_DISPOSE, SYM_ASYNC_ITERATOR, SYM_DISPOSE, SYM_ITERATOR, SYM_TO_STRING_TAG, Value,
    argument, get, get_iterator, object_prototype, promise, to_number,
};

fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

pub(super) fn array_sort_comparator(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Undefined) || value.is_callable() {
        Ok(value)
    } else {
        Err(JsError::Thrown(Value::error("TypeError", "sort comparator must be callable")))
    }
}

fn compare_array_items(a: &Value, b: &Value, comparator: &Value) -> JsResult<Ordering> {
    match (a, b) {
        (Value::Undefined, Value::Undefined) => Ok(Ordering::Equal),
        (Value::Undefined, _) => Ok(Ordering::Greater),
        (_, Value::Undefined) => Ok(Ordering::Less),
        _ if matches!(comparator, Value::Undefined) => {
            let Value::Text(a) = super::to_string(a.clone())? else { unreachable!() };
            let Value::Text(b) = super::to_string(b.clone())? else { unreachable!() };
            Ok((*a).cmp(&*b))
        }
        _ => {
            let result = to_number(&comparator.clone().call(&[a.clone(), b.clone()])?)?;
            Ok(result.partial_cmp(&0.0).unwrap_or(Ordering::Equal))
        }
    }
}

pub(super) fn sort_array_items(items: &mut [Value], comparator: &Value) -> JsResult<()> {
    // Merge stably and propagate exceptions immediately. JS comparators can
    // also be inconsistent, so the merge must work without a total order.
    fn merge_sort(items: &mut [Value], scratch: &mut [Value], comparator: &Value) -> JsResult<()> {
        if items.len() < 2 {
            return Ok(());
        }
        let mid = items.len() / 2;
        let (left, right) = items.split_at_mut(mid);
        merge_sort(left, &mut scratch[..mid], comparator)?;
        merge_sort(right, &mut scratch[mid..], comparator)?;
        let mut left = left.iter().peekable();
        let mut right = right.iter().peekable();
        for slot in scratch.iter_mut() {
            let take_right = match (left.peek(), right.peek()) {
                (Some(a), Some(b)) => compare_array_items(a, b, comparator)? == Ordering::Greater,
                (None, _) => true,
                (_, None) => false,
            };
            *slot = if take_right { right.next() } else { left.next() }.unwrap().clone();
        }
        items.clone_from_slice(scratch);
        Ok(())
    }

    let mut scratch = vec![Value::Undefined; items.len()];
    merge_sort(items, &mut scratch, comparator)
}

fn make_iterator_helper(
    next_fn: Box<dyn FnMut() -> JsResult<Value>>,
    ret_fn: Box<dyn FnMut() -> JsResult<Value>>,
) -> JsResult<Value> {
    let helper = super::object_create(iterator_prototype())?;
    let next_cell = Rc::new(RefCell::new(next_fn));
    let ret_cell = Rc::new(RefCell::new(ret_fn));
    let active = Rc::new(Cell::new(false));
    let active_ret = active.clone();
    let finished = Rc::new(Cell::new(false));
    let finished_ret = finished.clone();
    if let Value::Object(s) = &helper {
        let mut s = s.borrow_mut();
        s.insert_hidden(js_text("next"), Value::compiled_function(false, move |_, _, _| {
            if active.replace(true) {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator helper is already running")));
            }
            let res = if finished.get() {
                Ok(super::iter_result(Value::Undefined, true))
            } else {
                (next_cell.borrow_mut())()
            };
            if res.is_err() {
                finished.set(true);
            }
            active.set(false);
            res
        }).with_builtin_signature("next", 0));
        s.insert_hidden(js_text("return"), Value::compiled_function(false, move |_, _, _| {
            if active_ret.replace(true) {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator helper is already running")));
            }
            let res = if finished_ret.replace(true) {
                Ok(super::iter_result(Value::Undefined, true))
            } else {
                (ret_cell.borrow_mut())()
            };
            active_ret.set(false);
            res
        }).with_builtin_signature("return", 0));
    }
    Ok(helper)
}

fn get_iterator_flattenable(obj: &Value, allow_strings: bool) -> JsResult<super::IteratorRecord> {
    if !(obj.is_object() || allow_strings && matches!(obj, Value::Text(_))) {
        return Err(JsError::Thrown(Value::error("TypeError", "value is not an object")));
    }
    let method = get(obj, &Value::Symbol(SYM_ITERATOR))?;
    if matches!(method, Value::Undefined | Value::Null) {
        return get_iterator_direct(obj);
    }
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.iterator is not callable")));
    }
    let it = method.call_with_receiver(obj.clone(), &[])?;
    if !it.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.iterator must return an object")));
    }
    get_iterator_direct(&it)
}

thread_local! {
    static ATOMICS_OBJECT: Value = make_atomics_object();
    static ASYNC_ITERATOR_PROTOTYPE: Value = make_async_iterator_prototype();
    static WRAP_FOR_VALID_ITERATOR_PROTOTYPE: Value = make_wrap_for_valid_iterator_prototype();
    static ITERATOR_INTRINSICS: (ObjectHandle, Value) = make_iterator_intrinsics();
    static DISPOSABLE_STACK_INTRINSICS: (ObjectHandle, Value) = make_disposable_stack_intrinsics(false);
    static ASYNC_DISPOSABLE_STACK_INTRINSICS: (ObjectHandle, Value) = make_disposable_stack_intrinsics(true);
}

pub fn atomics_object() -> Value { ATOMICS_OBJECT.with(Clone::clone) }
pub fn iterator_function() -> Value { ITERATOR_INTRINSICS.with(|(_, c)| c.clone()) }
pub(super) fn tagged_iterator_prototype(tag: &str) -> Value {
    let mut storage = ObjectStorage { prototype: Some(iterator_prototype()), ..Default::default() };
    storage.set_to_string_tag(tag);
    Value::Object(Rc::new(RefCell::new(storage)))
}

pub fn iterator_prototype() -> Value { ITERATOR_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn async_iterator_prototype() -> Value { ASYNC_ITERATOR_PROTOTYPE.with(Clone::clone) }
pub fn disposable_stack_function() -> Value { DISPOSABLE_STACK_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn async_disposable_stack_function() -> Value { ASYNC_DISPOSABLE_STACK_INTRINSICS.with(|(_, c)| c.clone()) }

fn validate_atomic_access(args: &[Value]) -> JsResult<(super::TypedArrayHandle, usize)> {
    let Value::TypedArray(ta) = argument(args, 0) else {
        return Err(JsError::Thrown(Value::error("TypeError", "Atomics requires an integer TypedArray")));
    };
    let idx = super::to_index(&argument(args, 1))? as usize;
    if idx >= ta.len() {
        return Err(JsError::Thrown(Value::error("RangeError", "Atomics index out of bounds")));
    }
    Ok((ta, idx))
}

fn make_atomics_object() -> Value {
    let obj = Value::object();
    if let Value::Object(s) = &obj {
        let mut s = s.borrow_mut();
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Atomics".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        s.insert_hidden(js_text("load"), Value::compiled_function(false, |_, _, args| {
            let (ta, idx) = validate_atomic_access(args)?;
            Ok(ta.read_element(idx).unwrap_or(Value::Undefined))
        }).with_builtin_signature("load", 2));
        s.insert_hidden(js_text("store"), Value::compiled_function(false, |_, _, args| {
            let (ta, idx) = validate_atomic_access(args)?;
            let val = argument(args, 2);
            ta.write_element(idx, &val)?;
            Ok(ta.read_element(idx).unwrap_or(val))
        }).with_builtin_signature("store", 3));
        s.insert_hidden(js_text("exchange"), Value::compiled_function(false, |_, _, args| {
            let (ta, idx) = validate_atomic_access(args)?;
            let old = ta.read_element(idx).unwrap_or(Value::Undefined);
            ta.write_element(idx, &argument(args, 2))?;
            Ok(old)
        }).with_builtin_signature("exchange", 3));
        s.insert_hidden(js_text("compareExchange"), Value::compiled_function(false, |_, _, args| {
            let (ta, idx) = validate_atomic_access(args)?;
            let old = ta.read_element(idx).unwrap_or(Value::Undefined);
            if old.equals(&argument(args, 2)) {
                ta.write_element(idx, &argument(args, 3))?;
            }
            Ok(old)
        }).with_builtin_signature("compareExchange", 4));
        for (name, op) in [("add", 0u8), ("sub", 1), ("and", 2), ("or", 3), ("xor", 4)] {
            s.insert_hidden(js_text(name), Value::compiled_function(false, move |_, _, args| {
                let (ta, idx) = validate_atomic_access(args)?;
                let old = ta.read_element(idx).unwrap_or(Value::Number(0.0));
                let rhs = argument(args, 2);
                let next = if ta.kind.is_bigint() {
                    let a = super::to_bigint(old.clone())?;
                    let b = super::to_bigint(rhs)?;
                    let r = match op { 0 => a + b, 1 => a - b, 2 => a & b, 3 => a | b, _ => a ^ b };
                    Value::BigInt(Rc::new(r))
                } else {
                    let a = super::to_i32(to_number(&old)?);
                    let b = super::to_i32(to_number(&rhs)?);
                    let r = match op { 0 => a.wrapping_add(b), 1 => a.wrapping_sub(b), 2 => a & b, 3 => a | b, _ => a ^ b };
                    Value::Number(f64::from(r))
                };
                ta.write_element(idx, &next)?;
                Ok(old)
            }).with_builtin_signature(name, 3));
        }
        s.insert_hidden(js_text("isLockFree"), Value::compiled_function(false, |_, _, args| {
            let size = to_number(&argument(args, 0))?;
            Ok(Value::Bool(matches!(size as i64, 1 | 2 | 4 | 8)))
        }).with_builtin_signature("isLockFree", 1));
        s.insert_hidden(js_text("wait"), Value::compiled_function(false, |_, _, _| {
            Ok(Value::text_vec("not-equal".encode_utf16().collect()))
        }).with_builtin_signature("wait", 4));
        s.insert_hidden(js_text("notify"), Value::compiled_function(false, |_, _, _| {
            Ok(Value::Number(0.0))
        }).with_builtin_signature("notify", 3));
        s.insert_hidden(js_text("pause"), Value::compiled_function(false, |_, _, _| Ok(Value::Undefined)).with_builtin_signature("pause", 0));
    }
    obj
}

fn get_iterator_direct(r: &Value) -> JsResult<super::IteratorRecord> {
    if !r.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Iterator method requires an object")));
    }
    let next = get(r, &Value::text_vec("next".encode_utf16().collect()))?;
    Ok(super::IteratorRecord::from_parts(r.clone(), next))
}

fn close_on_err(r: &Value) {
    if let Ok(ret) = get(r, &Value::text_vec("return".encode_utf16().collect())) {
        if ret.is_callable() {
            let _ = ret.call_with_receiver(r.clone(), &[]);
        }
    }
}

fn iterator_limit(receiver: &Value, limit: Value) -> JsResult<f64> {
    let limit = to_number(&limit).inspect_err(|_| close_on_err(receiver))?;
    if limit.is_nan() || limit < 0.0 {
        close_on_err(receiver);
        return Err(JsError::Thrown(Value::error("RangeError", "Iterator limit must be non-negative")));
    }
    Ok(limit.trunc())
}

fn call_iterator_callback(
    iter: &mut super::IteratorRecord,
    callback: &Value,
    args: &[Value],
) -> JsResult<Value> {
    callback.clone().call(args).inspect_err(|_| {
        let _ = iter.close();
    })
}

fn make_async_iterator_prototype() -> Value {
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

fn wrapped_iterator(receiver: Value) -> JsResult<(Value, Value)> {
    if let Value::Object(storage) = receiver
        && let Some(record) = &storage.borrow().wrapped_iterator
    {
        return Ok((record.iterator.clone(), record.next_method.clone()));
    }
    Err(JsError::Thrown(Value::error("TypeError", "Expected a wrapped iterator")))
}

fn make_wrap_for_valid_iterator_prototype() -> Value {
    let mut proto = ObjectStorage { prototype: Some(iterator_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("next"), Value::compiled_function(false, |r, _, _| {
        let (iterator, next) = wrapped_iterator(r)?;
        next.call_with_receiver(iterator, &[])
    }).with_builtin_signature("next", 0));
    proto.insert_hidden(js_text("return"), Value::compiled_function(false, |r, _, _| {
        let (iterator, _) = wrapped_iterator(r)?;
        let ret = get(&iterator, &Value::Text(js_text("return")))?;
        if matches!(ret, Value::Undefined | Value::Null) {
            return Ok(super::iter_result(Value::Undefined, true));
        }
        ret.call_with_receiver(iterator, &[])
    }).with_builtin_signature("return", 0));
    Value::Object(Rc::new(RefCell::new(proto)))
}

fn make_iterator_intrinsics() -> (ObjectHandle, Value) {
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
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec("Iterator".encode_utf16().collect()),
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
                let Some(it) = guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
                match it.step()? {
                    Some(v) => {
                        let i = idx.get();
                        idx.set(i + 1);
                        match call_iterator_callback(it, &cb, &[v, Value::Number(i as f64)]) {
                            Ok(mapped) => Ok(super::iter_result(mapped, false)),
                            Err(e) => {
                                *guard = None;
                                Err(e)
                            }
                        }
                    }
                    None => {
                        *guard = None;
                        Ok(super::iter_result(Value::Undefined, true))
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(super::iter_result(Value::Undefined, true))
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
                let Some(it) = guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
                loop {
                    match it.step()? {
                        Some(v) => {
                            let i = idx.get();
                            idx.set(i + 1);
                            match call_iterator_callback(it, &cb, &[v.clone(), Value::Number(i as f64)]) {
                                Ok(keep) => {
                                    if keep.truthy() {
                                        return Ok(super::iter_result(v, false));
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
                            return Ok(super::iter_result(Value::Undefined, true));
                        }
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(super::iter_result(Value::Undefined, true))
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
                let Some(it) = guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
                let rem = remaining.get();
                if rem <= 0.0 {
                    let result = it.close();
                    *guard = None;
                    result?;
                    return Ok(super::iter_result(Value::Undefined, true));
                }
                remaining.set(rem - 1.0);
                match it.step()? {
                    Some(v) => Ok(super::iter_result(v, false)),
                    None => {
                        *guard = None;
                        Ok(super::iter_result(Value::Undefined, true))
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(super::iter_result(Value::Undefined, true))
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
                let Some(it) = guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
                while remaining.get() > 0.0 {
                    remaining.set(remaining.get() - 1.0);
                    if it.step()?.is_none() {
                        *guard = None;
                        return Ok(super::iter_result(Value::Undefined, true));
                    }
                }
                match it.step()? {
                    Some(v) => Ok(super::iter_result(v, false)),
                    None => {
                        *guard = None;
                        Ok(super::iter_result(Value::Undefined, true))
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(super::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("drop", 1));

    proto.insert_hidden(js_text("flatMap"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "flatMap requires an object"))); }
        let cb = argument(args, 0);
        if !cb.is_callable() { close_on_err(&r); return Err(JsError::Thrown(Value::error("TypeError", "flatMap callback must be callable"))); }
        let outer = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let inner: Rc<RefCell<Option<super::IteratorRecord>>> = Rc::new(RefCell::new(None));
        let idx = Rc::new(Cell::new(0usize));
        let outer_ret = outer.clone();
        let inner_ret = inner.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut out_guard = outer.borrow_mut();
                let Some(out_it) = out_guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
                loop {
                    if let Some(in_it) = inner.borrow_mut().as_mut() {
                        match in_it.step() {
                            Ok(Some(v)) => return Ok(super::iter_result(v, false)),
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
                            return Ok(super::iter_result(Value::Undefined, true));
                        }
                    }
                }
            }),
            Box::new(move || {
                if let Some(mut in_it) = inner_ret.borrow_mut().take() { let _ = in_it.close(); }
                if let Some(mut out_it) = outer_ret.borrow_mut().take() { out_it.close()?; }
                Ok(super::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("flatMap", 1));

    proto.insert_hidden(js_text("chunks"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "chunks requires an object"))); }
        let Value::Number(n) = argument(args, 0) else {
            close_on_err(&r);
            return Err(JsError::Thrown(Value::error("TypeError", "chunks size must be a number")));
        };
        if n.is_nan() || n < 1.0 || n.is_infinite() || n.fract() != 0.0 || n > 4294967295.0 {
            close_on_err(&r);
            return Err(JsError::Thrown(Value::error("RangeError", "chunks size must be a positive integer")));
        }
        let size = n as usize;
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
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
                    Ok(super::iter_result(Value::Undefined, true))
                } else {
                    Ok(super::iter_result(Value::array(buf), false))
                }
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(super::iter_result(Value::Undefined, true))
            }),
        )
    }).with_builtin_signature("chunks", 1));

    proto.insert_hidden(js_text("windows"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() { return Err(JsError::Thrown(Value::error("TypeError", "windows requires an object"))); }
        let Value::Number(n) = argument(args, 0) else {
            close_on_err(&r);
            return Err(JsError::Thrown(Value::error("TypeError", "windows size must be a number")));
        };
        if n.is_nan() || n < 1.0 || n.is_infinite() || n.fract() != 0.0 || n > 4294967295.0 {
            close_on_err(&r);
            return Err(JsError::Thrown(Value::error("RangeError", "windows size must be a positive integer")));
        }
        let size = n as usize;
        let iter = Rc::new(RefCell::new(Some(get_iterator_direct(&r)?)));
        let win: Rc<RefCell<Vec<Value>>> = Rc::new(RefCell::new(Vec::new()));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
                let mut w = win.borrow_mut();
                if w.is_empty() {
                    while w.len() < size {
                        match it.step()? {
                            Some(v) => w.push(v),
                            None => {
                                *guard = None;
                                return Ok(super::iter_result(Value::Undefined, true));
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
                            return Ok(super::iter_result(Value::Undefined, true));
                        }
                    }
                }
                Ok(super::iter_result(Value::array(w.clone()), false))
            }),
            Box::new(move || {
                if let Some(mut it) = iter_ret.borrow_mut().take() { it.close()?; }
                Ok(super::iter_result(Value::Undefined, true))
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
            if n < 0.0 || !n.is_finite() || n > 9007199254740991.0 {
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
            let eq = super::same_value(&v, &search)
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
            match super::to_string(sep_arg) {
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
                match super::to_string(v) {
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
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec("Iterator".encode_utf16().collect()),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |receiver, new_target, _| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor Iterator requires 'new'")));
        }
        if let Value::Function(nt) = &new_target {
            if let Some(p) = nt.properties.borrow().get(super::PROTOTYPE_KEY) {
                if let Value::Object(obj) = p && Rc::ptr_eq(obj, &ITERATOR_INTRINSICS.with(|(h, _)| h.clone())) {
                    return Err(JsError::Thrown(Value::error("TypeError", "Abstract class Iterator not directly constructable")));
                }
            }
        }
        Ok(receiver)
    }).with_builtin_signature("Iterator", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |_, _, args| {
            let record = get_iterator_flattenable(&argument(args, 0), true)?;
            let iterator_proto = iterator_prototype();
            let mut prototype = super::get_prototype_of(record.iterator.clone())?;
            while !matches!(prototype, Value::Null) {
                if super::same_value(&prototype, &iterator_proto) {
                    return Ok(record.iterator);
                }
                prototype = super::get_prototype_of(prototype)?;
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
            let active: Rc<RefCell<Option<super::IteratorRecord>>> = Rc::new(RefCell::new(None));
            let active_ret = active.clone();
            let idx_ret = idx.clone();
            let sources_len = sources.len();
            make_iterator_helper(
                Box::new(move || {
                    loop {
                        if let Some(it) = active.borrow_mut().as_mut() {
                            if let Some(v) = it.step()? {
                                return Ok(super::iter_result(v, false));
                            }
                        }
                        *active.borrow_mut() = None;
                        let i = idx.get();
                        if i >= sources.len() {
                            return Ok(super::iter_result(Value::Undefined, true));
                        }
                        idx.set(i + 1);
                        let (obj, method) = &sources[i];
                        let it_obj = method.clone().call_with_receiver(obj.clone(), &[])?;
                        if !it_obj.is_object() {
                            return Err(JsError::Thrown(Value::error("TypeError", "Symbol.iterator must return an object")));
                        }
                        let next_m = get(&it_obj, &Value::text_vec("next".encode_utf16().collect()))?;
                        *active.borrow_mut() = Some(super::IteratorRecord::from_parts(it_obj, next_m));
                    }
                }),
                Box::new(move || {
                    idx_ret.set(sources_len);
                    if let Some(mut it) = active_ret.borrow_mut().take() {
                        it.close()?;
                    }
                    Ok(super::iter_result(Value::Undefined, true))
                }),
            )
        }).with_builtin_signature("concat", 0));
        props.insert_hidden(js_text("zip"), Value::compiled_function(false, |_, _, args| {
            let mut outer = get_iterator(&argument(args, 0))?;
            let mut iters = Vec::new();
            while let Some(item) = outer.step()? {
                match get_iterator(&item) {
                    Ok(it) => iters.push(Some(it)),
                    Err(e) => {
                        for mut it in iters.into_iter().flatten() { let _ = it.close(); }
                        let _ = outer.close();
                        return Err(e);
                    }
                }
            }
            let iters = Rc::new(RefCell::new(iters));
            let iters_ret = iters.clone();
            make_iterator_helper(
                Box::new(move || {
                    let mut list = iters.borrow_mut();
                    if list.is_empty() {
                        return Ok(super::iter_result(Value::Undefined, true));
                    }
                    let mut row = Vec::with_capacity(list.len());
                    for slot in list.iter_mut() {
                        let Some(it) = slot.as_mut() else {
                            return Ok(super::iter_result(Value::Undefined, true));
                        };
                        match it.step()? {
                            Some(v) => row.push(v),
                            None => {
                                *slot = None;
                                for s in list.iter_mut() {
                                    if let Some(mut rem) = s.take() { let _ = rem.close(); }
                                }
                                return Ok(super::iter_result(Value::Undefined, true));
                            }
                        }
                    }
                    Ok(super::iter_result(Value::array(row), false))
                }),
                Box::new(move || {
                    for s in iters_ret.borrow_mut().iter_mut() {
                        if let Some(mut it) = s.take() { let _ = it.close(); }
                    }
                    Ok(super::iter_result(Value::Undefined, true))
                }),
            )
        }).with_builtin_signature("zip", 1));
        props.insert_hidden(js_text("zipKeyed"), Value::compiled_function(false, |_, _, args| {
            let iterables = argument(args, 0);
            if !iterables.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator.zipKeyed requires an object")));
            }
            let opts = argument(args, 1);
            if !matches!(opts, Value::Undefined) && !opts.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator.zipKeyed options must be an object")));
            }
            let mut raw_keys = Vec::new();
            if let Value::Object(h) = &iterables {
                let b = h.borrow();
                raw_keys.extend(b.keys(false));
                for sym_id in b.symbol_keys(false) {
                    raw_keys.push(Value::Symbol(sym_id));
                }
            }
            let mut entries: Vec<(Value, Option<super::IteratorRecord>)> = Vec::new();
            for k in raw_keys {
                let v = match get(&iterables, &k) {
                    Ok(v) => v,
                    Err(e) => {
                        for (_, it) in entries {
                            if let Some(mut it) = it { let _ = it.close(); }
                        }
                        return Err(e);
                    }
                };
                if matches!(v, Value::Undefined) {
                    continue;
                }
                match get_iterator(&v) {
                    Ok(it) => entries.push((k, Some(it))),
                    Err(e) => {
                        for (_, it) in entries {
                            if let Some(mut it) = it { let _ = it.close(); }
                        }
                        return Err(e);
                    }
                }
            }
            let entries = Rc::new(RefCell::new(entries));
            let entries_ret = entries.clone();
            make_iterator_helper(
                Box::new(move || {
                    let mut list = entries.borrow_mut();
                    if list.is_empty() {
                        return Ok(super::iter_result(Value::Undefined, true));
                    }
                    let obj = Value::object();
                    if let Value::Object(h) = &obj {
                        h.borrow_mut().prototype = None;
                    }
                    for i in 0..list.len() {
                        let key = list[i].0.clone();
                        let val = {
                            let Some(it) = list[i].1.as_mut() else {
                                return Ok(super::iter_result(Value::Undefined, true));
                            };
                            match it.step() {
                                Ok(Some(v)) => v,
                                Ok(None) => {
                                    list[i].1 = None;
                                    for (_, slot) in list.iter_mut() {
                                        if let Some(mut rem) = slot.take() { let _ = rem.close(); }
                                    }
                                    return Ok(super::iter_result(Value::Undefined, true));
                                }
                                Err(e) => {
                                    list[i].1 = None;
                                    for (_, slot) in list.iter_mut() {
                                        if let Some(mut rem) = slot.take() { let _ = rem.close(); }
                                    }
                                    return Err(e);
                                }
                            }
                        };
                        super::set_property(&obj, &key, val, true)?;
                    }
                    Ok(super::iter_result(obj, false))
                }),
                Box::new(move || {
                    for (_, slot) in entries_ret.borrow_mut().iter_mut() {
                        if let Some(mut it) = slot.take() { let _ = it.close(); }
                    }
                    Ok(super::iter_result(Value::Undefined, true))
                }),
            )
        }).with_builtin_signature("zipKeyed", 1));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

type DisposableResources = Rc<RefCell<Vec<Option<DisposableResource>>>>;

pub(super) struct DisposableStackState {
    async_mode: bool,
    disposed: bool,
    resources: DisposableResources,
}

struct DisposableResource {
    receiver: Value,
    method: Value,
    argument: Option<Value>,
    sync_fallback: bool,
}

impl DisposableResource {
    fn call(self) -> JsResult<Value> {
        self.method.call_with_receiver(self.receiver, self.argument.as_slice())
    }
}

impl DisposableStackState {
    pub(super) fn trace_gc(&self, out: &mut Vec<usize>) {
        for resource in self.resources.borrow().iter().flatten() {
            resource.receiver.trace_gc(out);
            resource.method.trace_gc(out);
            if let Some(argument) = &resource.argument {
                argument.trace_gc(out);
            }
        }
    }
}

fn disposable_stack_prototype(async_mode: bool) -> Value {
    let intrinsics = if async_mode { &ASYNC_DISPOSABLE_STACK_INTRINSICS } else { &DISPOSABLE_STACK_INTRINSICS };
    intrinsics.with(|(proto, _)| Value::Object(proto.clone()))
}

fn new_disposable_stack(prototype: Value, async_mode: bool, resources: DisposableResources) -> Value {
    let object = Rc::new(RefCell::new(ObjectStorage {
        prototype: Some(prototype),
        disposable_stack: Some(Box::new(DisposableStackState { async_mode, disposed: false, resources })),
        ..ObjectStorage::default()
    }));
    super::gc::register_object(&object);
    Value::Object(object)
}

fn stack_state(storage: &mut ObjectStorage, async_mode: bool) -> JsResult<&mut DisposableStackState> {
    storage.disposable_stack.as_deref_mut()
        .filter(|state| state.async_mode == async_mode)
        .ok_or_else(invalid_stack_receiver)
}

fn invalid_stack_receiver() -> JsError {
    JsError::Thrown(Value::error("TypeError", "Incompatible disposable stack receiver"))
}

fn stack_receiver(receiver: Value) -> JsResult<ObjectHandle> {
    match receiver {
        Value::Object(object) => Ok(object),
        _ => Err(invalid_stack_receiver()),
    }
}

fn pending_stack(state: &mut DisposableStackState) -> JsResult<&mut DisposableStackState> {
    if state.disposed {
        return Err(JsError::Thrown(Value::error("ReferenceError", "Disposable stack already disposed")));
    }
    Ok(state)
}

fn disposable_method_error() -> JsError {
    JsError::Thrown(Value::error("TypeError", "Disposal method must be callable"))
}

fn take_disposable_resources(receiver: Value, async_mode: bool, moving: bool) -> JsResult<DisposableResources> {
    let object = stack_receiver(receiver)?;
    let mut storage = object.borrow_mut();
    let state = stack_state(&mut storage, async_mode)?;
    if moving {
        pending_stack(state)?;
    } else if state.disposed {
        return Ok(DisposableResources::default());
    }
    state.disposed = true;
    Ok(std::mem::take(&mut state.resources))
}

fn stack_disposal_error(previous: Option<JsError>, error: JsError) -> JsError {
    let Some(previous) = previous else { return error };
    let reason = |error| match error {
        JsError::Thrown(value) => value,
        JsError::Runtime(message) => Value::error("Error", message),
    };
    let suppressed = super::create_error("SuppressedError", None, None);
    if let Value::Error(object) = &suppressed {
        let mut object = object.borrow_mut();
        object.insert_hidden(js_text("error"), reason(error));
        object.insert_hidden(js_text("suppressed"), reason(previous));
    }
    JsError::Thrown(suppressed)
}

async fn dispose_stack_async(receiver: Value) -> JsResult<Value> {
    let resources = take_disposable_resources(receiver, true, false)?;
    let resources = std::mem::take(&mut *resources.borrow_mut());
    let mut pending = None;
    let mut needs_await = false;
    let mut has_awaited = false;
    for resource in resources.into_iter().rev() {
        let Some(resource) = resource else {
            needs_await = true;
            continue;
        };
        let result = if resource.sync_fallback {
            let promise = promise::PromiseHandle::default();
            promise.finish(resource.call().map(|_| Value::Undefined));
            Ok(Value::Promise(promise))
        } else {
            resource.call()
        };
        let result = match result {
            Ok(value) => {
                has_awaited = true;
                promise::await_value(value).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            pending = Some(stack_disposal_error(pending, error));
        }
    }
    if needs_await && !has_awaited {
        promise::await_value(Value::Undefined).await?;
    }
    pending.map_or(Ok(Value::Undefined), Err)
}

fn make_disposable_stack_intrinsics(async_mode: bool) -> (ObjectHandle, Value) {
    let name = if async_mode { "AsyncDisposableStack" } else { "DisposableStack" };
    let sym = if async_mode { SYM_ASYNC_DISPOSE } else { SYM_DISPOSE };
    let dispose_name = if async_mode { "disposeAsync" } else { "dispose" };
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.define_accessor(
        js_text("disposed"),
        super::Accessor {
            getter: Value::compiled_function(false, move |receiver, _, _| {
                let object = stack_receiver(receiver)?;
                let disposed = stack_state(&mut object.borrow_mut(), async_mode)?.disposed;
                Ok(Value::Bool(disposed))
            }).with_builtin_signature("get disposed", 0),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("use"), Value::compiled_function(false, move |receiver, _, args| {
        let object = stack_receiver(receiver)?;
        // The property lookup can move the capability to another stack.
        let resources = pending_stack(stack_state(&mut object.borrow_mut(), async_mode)?)?.resources.clone();
        let value = argument(args, 0);
        let resource = if matches!(value, Value::Undefined | Value::Null) {
            if !async_mode {
                return Ok(value);
            }
            None
        } else {
            if !value.is_object() {
                return Err(disposable_method_error());
            }
            let mut method = get(&value, &Value::Symbol(sym))?;
            let sync_fallback = async_mode && matches!(method, Value::Undefined | Value::Null);
            if sync_fallback {
                method = get(&value, &Value::Symbol(SYM_DISPOSE))?;
            }
            if !method.is_callable() {
                return Err(disposable_method_error());
            }
            Some(DisposableResource { receiver: value.clone(), method, argument: None, sync_fallback })
        };
        resources.borrow_mut().push(resource);
        Ok(value)
    }).with_builtin_signature("use", 1));
    for (method_name, length) in [("adopt", 2), ("defer", 1)] {
        proto.insert_hidden(js_text(method_name), Value::compiled_function(false, move |receiver, _, args| {
            let object = stack_receiver(receiver)?;
            let mut storage = object.borrow_mut();
            let state = pending_stack(stack_state(&mut storage, async_mode)?)?;
            let method = argument(args, usize::from(length - 1));
            if !method.is_callable() {
                return Err(disposable_method_error());
            }
            let adopted = (length == 2).then(|| argument(args, 0));
            state.resources.borrow_mut().push(Some(DisposableResource {
                receiver: Value::Undefined,
                method,
                argument: adopted.clone(),
                sync_fallback: false,
            }));
            Ok(adopted.unwrap_or(Value::Undefined))
        }).with_builtin_signature(method_name, length));
    }
    proto.insert_hidden(js_text("move"), Value::compiled_function(false, move |receiver, _, _| {
        let resources = take_disposable_resources(receiver, async_mode, true)?;
        Ok(new_disposable_stack(disposable_stack_prototype(async_mode), async_mode, resources))
    }).with_builtin_signature("move", 0));
    let dispose = Value::compiled_function(false, move |receiver, _, _| {
        if async_mode {
            return Ok(promise::spawn(dispose_stack_async(receiver)));
        }
        let resources = take_disposable_resources(receiver, false, false)?;
        let resources = std::mem::take(&mut *resources.borrow_mut());
        let mut pending = None;
        for resource in resources.into_iter().rev().flatten() {
            if let Err(error) = resource.call() {
                pending = Some(stack_disposal_error(pending, error));
            }
        }
        pending.map_or(Ok(Value::Undefined), Err)
    }).with_builtin_signature(dispose_name, 0);
    proto.insert_hidden(js_text(dispose_name), dispose.clone());
    let symbols = proto.symbols.get_or_insert_with(Default::default);
    symbols.define_data(sym, dispose, PropertyAttributes { writable: true, enumerable: false, configurable: true });
    symbols.define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec(name.encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, move |_, new_target, _| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {name} requires 'new'"))));
        }
        let prototype = super::new_target_prototype(&new_target, || disposable_stack_prototype(async_mode))?;
        Ok(new_disposable_stack(prototype, async_mode, DisposableResources::default()))
    }).with_self_allocating_constructor().with_builtin_signature(name, 0);
    if let Value::Function(f) = &mut ctor {
        f.properties.borrow_mut().define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub struct UsingScope {
    items: Vec<(Value, Value, bool)>,
    disposed: bool,
}

impl UsingScope {
    pub fn new() -> Self {
        Self { items: Vec::new(), disposed: false }
    }

    pub fn push(&mut self, val: Value, is_async: bool) -> JsResult<Value> {
        if !matches!(val, Value::Undefined | Value::Null) {
            let method = if is_async {
                let m = get(&val, &Value::Symbol(SYM_ASYNC_DISPOSE))?;
                if matches!(m, Value::Undefined | Value::Null) {
                    get(&val, &Value::Symbol(SYM_DISPOSE))?
                } else {
                    m
                }
            } else {
                get(&val, &Value::Symbol(SYM_DISPOSE))?
            };
            if !method.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Resource is not disposable")));
            }
            self.items.push((val.clone(), method, is_async));
        }
        Ok(val)
    }

    pub fn dispose(&mut self) -> JsResult<()> {
        if self.disposed {
            return Ok(());
        }
        self.disposed = true;
        let mut pending_err: Option<JsError> = None;
        for (recv, method, _) in self.items.drain(..).rev() {
            let res = method.call_with_receiver(recv, &[]).map(|_| ());
            if let Err(err) = res {
                pending_err = Some(match pending_err {
                    None => err,
                    Some(prev) => {
                        let e_val = match err { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let p_val = match prev { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let sup = super::date::suppressed_error_constructor().construct(&[e_val, p_val, Value::text_vec("An error was suppressed during disposal".encode_utf16().collect())])?;
                        JsError::Thrown(sup)
                    }
                });
            }
        }
        match pending_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub async fn dispose_async(&mut self) -> JsResult<()> {
        if self.disposed {
            return Ok(());
        }
        self.disposed = true;
        let mut pending_err: Option<JsError> = None;
        let items: Vec<_> = self.items.drain(..).rev().collect();
        for (recv, method, is_async) in items {
            let res = method.call_with_receiver(recv, &[]);
            let res = match res {
                Ok(v) if is_async && matches!(v, Value::Promise(_)) => super::promise::await_value(v).await.map(|_| ()),
                Ok(_) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(err) = res {
                pending_err = Some(match pending_err {
                    None => err,
                    Some(prev) => {
                        let e_val = match err { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let p_val = match prev { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let sup = super::date::suppressed_error_constructor().construct(&[e_val, p_val, Value::text_vec("An error was suppressed during disposal".encode_utf16().collect())])?;
                        JsError::Thrown(sup)
                    }
                });
            }
        }
        match pending_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Drop for UsingScope {
    fn drop(&mut self) {
        if !self.disposed {
            let _ = self.dispose();
        }
    }
}
