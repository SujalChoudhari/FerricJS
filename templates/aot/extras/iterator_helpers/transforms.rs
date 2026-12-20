use crate::runtime::*;
use super::super::*;

pub(super) fn install_iter_map_filter(proto: &mut ObjectStorage) {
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

}

pub(super) fn install_iter_take_drop(proto: &mut ObjectStorage) {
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

}

pub(super) fn install_iter_flat_map(proto: &mut ObjectStorage) {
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

}

pub(super) fn install_iter_windowed(proto: &mut ObjectStorage) {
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
}
