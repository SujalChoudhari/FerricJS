use std::{cell::{Cell, RefCell}, rc::Rc};

use super::{
    JsError, JsResult, JsText, ObjectHandle, ObjectStorage, PropertyAttributes,
    SYM_ASYNC_DISPOSE, SYM_DISPOSE, SYM_ITERATOR, SYM_TO_STRING_TAG, Value,
    argument, get, get_iterator, object_prototype, promise, to_number,
};

fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

fn make_iterator_helper(
    next_fn: Box<dyn FnMut() -> JsResult<Value>>,
    ret_fn: Box<dyn FnMut() -> JsResult<Value>>,
) -> JsResult<Value> {
    let helper = super::object_create(iterator_prototype())?;
    let next_cell = Rc::new(RefCell::new(next_fn));
    let ret_cell = Rc::new(RefCell::new(ret_fn));
    if let Value::Object(s) = &helper {
        let mut s = s.borrow_mut();
        s.insert_hidden(js_text("next"), Value::compiled_function(false, move |_, _, _| {
            (next_cell.borrow_mut())()
        }));
        s.insert_hidden(js_text("return"), Value::compiled_function(false, move |_, _, _| {
            (ret_cell.borrow_mut())()
        }));
    }
    Ok(helper)
}

thread_local! {
    static ATOMICS_OBJECT: Value = make_atomics_object();
    static ITERATOR_INTRINSICS: (ObjectHandle, Value) = make_iterator_intrinsics();
    static DISPOSABLE_STACK_INTRINSICS: (ObjectHandle, Value) = make_disposable_stack_intrinsics(false);
    static ASYNC_DISPOSABLE_STACK_INTRINSICS: (ObjectHandle, Value) = make_disposable_stack_intrinsics(true);
}

pub fn atomics_object() -> Value { ATOMICS_OBJECT.with(Clone::clone) }
pub fn iterator_function() -> Value { ITERATOR_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn iterator_prototype() -> Value { ITERATOR_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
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

fn make_iterator_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_ITERATOR,
        Value::compiled_function(false, |r, _, _| Ok(r)),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec("Iterator".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("toArray"), Value::compiled_function(false, |r, _, _| {
        let mut iter = get_iterator(&r)?;
        let mut out = Vec::new();
        while let Some(v) = iter.step()? { out.push(v); }
        Ok(Value::array(out))
    }).with_builtin_signature("toArray", 0));
    proto.insert_hidden(js_text("forEach"), Value::compiled_function(false, |r, _, args| {
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "forEach callback must be callable"))); }
        let mut iter = get_iterator(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            if let Err(e) = cb.clone().call(&[v, Value::Number(idx as f64)]) {
                let _ = iter.close();
                return Err(e);
            }
            idx += 1;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("forEach", 1));
    proto.insert_hidden(js_text("some"), Value::compiled_function(false, |r, _, args| {
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "some predicate must be callable"))); }
        let mut iter = get_iterator(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            if cb.clone().call(&[v, Value::Number(idx as f64)])?.truthy() {
                iter.close()?;
                return Ok(Value::Bool(true));
            }
            idx += 1;
        }
        Ok(Value::Bool(false))
    }).with_builtin_signature("some", 1));
    proto.insert_hidden(js_text("every"), Value::compiled_function(false, |r, _, args| {
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "every predicate must be callable"))); }
        let mut iter = get_iterator(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            if !cb.clone().call(&[v, Value::Number(idx as f64)])?.truthy() {
                iter.close()?;
                return Ok(Value::Bool(false));
            }
            idx += 1;
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("every", 1));
    proto.insert_hidden(js_text("find"), Value::compiled_function(false, |r, _, args| {
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "find predicate must be callable"))); }
        let mut iter = get_iterator(&r)?;
        let mut idx = 0usize;
        while let Some(v) = iter.step()? {
            if cb.clone().call(&[v.clone(), Value::Number(idx as f64)])?.truthy() {
                iter.close()?;
                return Ok(v);
            }
            idx += 1;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("find", 1));
    proto.insert_hidden(js_text("reduce"), Value::compiled_function(false, |r, _, args| {
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "reduce callback must be callable"))); }
        let mut iter = get_iterator(&r)?;
        let mut acc = if args.len() >= 2 { args[1].clone() } else {
            let Some(first) = iter.step()? else {
                return Err(JsError::Thrown(Value::error("TypeError", "Reduce of empty iterator with no initial value")));
            };
            first
        };
        let mut idx = if args.len() >= 2 { 0usize } else { 1usize };
        while let Some(v) = iter.step()? {
            acc = cb.clone().call(&[acc, v, Value::Number(idx as f64)])?;
            idx += 1;
        }
        Ok(acc)
    }).with_builtin_signature("reduce", 1));

    proto.insert_hidden(js_text("map"), Value::compiled_function(false, |r, _, args| {
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "map callback must be callable"))); }
        let iter = Rc::new(RefCell::new(Some(get_iterator(&r)?)));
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
                        match cb.clone().call(&[v, Value::Number(i as f64)]) {
                            Ok(mapped) => Ok(super::iter_result(mapped, false)),
                            Err(e) => {
                                let _ = it.close();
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
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "filter predicate must be callable"))); }
        let iter = Rc::new(RefCell::new(Some(get_iterator(&r)?)));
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
                            match cb.clone().call(&[v.clone(), Value::Number(i as f64)]) {
                                Ok(keep) => {
                                    if keep.truthy() {
                                        return Ok(super::iter_result(v, false));
                                    }
                                }
                                Err(e) => {
                                    let _ = it.close();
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
        let n = to_number(&argument(args, 0))?;
        if n.is_nan() || n < 0.0 {
            return Err(JsError::Thrown(Value::error("RangeError", "take limit must be non-negative")));
        }
        let limit = if n.is_infinite() { f64::INFINITY } else { n.trunc() };
        let iter = Rc::new(RefCell::new(Some(get_iterator(&r)?)));
        let remaining = Rc::new(Cell::new(limit));
        let iter_ret = iter.clone();
        make_iterator_helper(
            Box::new(move || {
                let mut guard = iter.borrow_mut();
                let Some(it) = guard.as_mut() else { return Ok(super::iter_result(Value::Undefined, true)); };
                let rem = remaining.get();
                if rem <= 0.0 {
                    let _ = it.close();
                    *guard = None;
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
        let n = to_number(&argument(args, 0))?;
        if n.is_nan() || n < 0.0 {
            return Err(JsError::Thrown(Value::error("RangeError", "drop count must be non-negative")));
        }
        let count = if n.is_infinite() { f64::INFINITY } else { n.trunc() };
        let iter = Rc::new(RefCell::new(Some(get_iterator(&r)?)));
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
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "flatMap callback must be callable"))); }
        let outer = Rc::new(RefCell::new(Some(get_iterator(&r)?)));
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
                            match get_iterator(&mapped) {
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
            let obj = argument(args, 0);
            let iter_fn = get(&obj, &Value::Symbol(SYM_ITERATOR))?;
            let iter = if iter_fn.is_callable() {
                iter_fn.call_with_receiver(obj, &[])?
            } else {
                obj
            };
            let wrap = super::object_create(iterator_prototype())?;
            let next_fn = get(&iter, &Value::text_vec("next".encode_utf16().collect()))?;
            if let Value::Object(s) = &wrap {
                let iter_for_next = iter.clone();
                s.borrow_mut().insert_hidden(js_text("next"), Value::compiled_function(false, move |_, _, a| {
                    next_fn.clone().call_with_receiver(iter_for_next.clone(), a)
                }));
                s.borrow_mut().insert_hidden(js_text("return"), Value::compiled_function(false, move |_, _, a| {
                    let ret = get(&iter, &Value::text_vec("return".encode_utf16().collect()))?;
                    if ret.is_callable() {
                        ret.call_with_receiver(iter.clone(), a)
                    } else {
                        Ok(super::iter_result(Value::Undefined, true))
                    }
                }));
            }
            Ok(wrap)
        }).with_builtin_signature("from", 1));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_disposable_stack_intrinsics(async_mode: bool) -> (ObjectHandle, Value) {
    let name = if async_mode { "AsyncDisposableStack" } else { "DisposableStack" };
    let sym = if async_mode { SYM_ASYNC_DISPOSE } else { SYM_DISPOSE };
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec(name.encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, move |_, new_target, _| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {name} requires 'new'"))));
        }
        let stack: Rc<RefCell<Vec<(Value, Option<Value>)>>> = Rc::new(RefCell::new(Vec::new()));
        let disposed = Rc::new(Cell::new(false));
        let obj = Value::object();
        if let Value::Object(s) = &obj {
            let mut s = s.borrow_mut();
            let st1 = stack.clone();
            let d1 = disposed.clone();
            s.insert_hidden(js_text("use"), Value::compiled_function(false, move |_, _, args| {
                if d1.get() { return Err(JsError::Thrown(Value::error("ReferenceError", "DisposableStack already disposed"))); }
                let val = argument(args, 0);
                if !matches!(val, Value::Undefined | Value::Null) {
                    let method = get(&val, &Value::Symbol(sym))?;
                    if !method.is_callable() {
                        return Err(JsError::Thrown(Value::error("TypeError", "Resource is not disposable")));
                    }
                    st1.borrow_mut().push((val.clone(), Some(method)));
                }
                Ok(val)
            }));
            let st2 = stack.clone();
            let d2 = disposed.clone();
            s.insert_hidden(js_text("defer"), Value::compiled_function(false, move |_, _, args| {
                if d2.get() { return Err(JsError::Thrown(Value::error("ReferenceError", "DisposableStack already disposed"))); }
                let cb = argument(args, 0);
                if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "defer callback must be callable"))); }
                st2.borrow_mut().push((Value::Undefined, Some(cb)));
                Ok(Value::Undefined)
            }));
            let st3 = stack.clone();
            let d3 = disposed.clone();
            let dispose_fn = Value::compiled_function(false, move |_, _, _| {
                if d3.replace(true) {
                    return Ok(if async_mode { promise::resolved(Value::Undefined) } else { Value::Undefined });
                }
                let items: Vec<_> = st3.borrow_mut().drain(..).rev().collect();
                for (recv, method) in items {
                    if let Some(m) = method {
                        m.call_with_receiver(recv, &[])?;
                    }
                }
                Ok(if async_mode { promise::resolved(Value::Undefined) } else { Value::Undefined })
            });
            s.insert_hidden(js_text(if async_mode { "disposeAsync" } else { "dispose" }), dispose_fn.clone());
            s.symbols.get_or_insert_with(Default::default).define_data(sym, dispose_fn, PropertyAttributes { writable: true, enumerable: false, configurable: true });
        }
        Ok(obj)
    }).with_builtin_signature(name, 0);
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
