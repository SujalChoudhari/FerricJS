use crate::runtime::*;
use crate::runtime::extras::*;


pub(in crate::runtime::extras) fn get_iterator_direct(r: &Value) -> JsResult<crate::runtime::IteratorRecord> {
    if !r.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Iterator method requires an object")));
    }
    let next = get(r, &Value::text_vec("next".encode_utf16().collect()))?;
    Ok(crate::runtime::IteratorRecord::from_parts(r.clone(), next))
}

pub(in crate::runtime::extras) fn close_on_err(r: &Value) {
    if let Ok(ret) = get(r, &Value::text_vec("return".encode_utf16().collect())) {
        if ret.is_callable() {
            let _ = ret.call_with_receiver(r.clone(), &[]);
        }
    }
}

pub(in crate::runtime::extras) fn iterator_limit(receiver: &Value, limit: Value) -> JsResult<f64> {
    let limit = to_number(&limit).inspect_err(|_| close_on_err(receiver))?;
    if limit.is_nan() || limit.trunc() < 0.0 || (limit.is_finite() && limit > 9_007_199_254_740_991.0) {
        close_on_err(receiver);
        return Err(JsError::Thrown(Value::error("RangeError", "Iterator limit is out of range")));
    }
    Ok(limit.trunc())
}

pub(in crate::runtime::extras) fn iterator_chunk_size(receiver: &Value, size: Value) -> JsResult<usize> {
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

pub(in crate::runtime::extras) fn iterator_prototype_accessor(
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

pub(in crate::runtime::extras) fn call_iterator_callback(
    iter: &mut crate::runtime::IteratorRecord,
    callback: &Value,
    args: &[Value],
) -> JsResult<Value> {
    callback.clone().call(args).inspect_err(|_| {
        let _ = iter.close();
    })
}

pub(in crate::runtime::extras) fn make_async_iterator_prototype() -> Value {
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

pub(in crate::runtime::extras) fn wrapped_iterator(receiver: Value) -> JsResult<(Value, Value)> {
    if let Value::Object(storage) = receiver
        && let Some(record) = &storage.borrow().wrapped_iterator
    {
        return Ok((record.iterator.clone(), record.next_method.clone()));
    }
    Err(JsError::Thrown(Value::error("TypeError", "Expected a wrapped iterator")))
}

pub(in crate::runtime::extras) fn make_wrap_for_valid_iterator_prototype() -> Value {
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


#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime::extras) enum ZipMode {
    Shortest,
    Longest,
    Strict,
}

pub(in crate::runtime::extras) fn zip_options(options: Value) -> JsResult<(ZipMode, Value)> {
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

pub(in crate::runtime::extras) fn close_zip_iterators(iters: &mut [crate::runtime::IteratorRecord]) -> JsResult<()> {
    let mut result = Ok(());
    for iter in iters.iter_mut().rev() {
        result = result.and(iter.close());
    }
    result
}

pub(in crate::runtime::extras) fn collect_zip_inputs(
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

pub(in crate::runtime::extras) fn zip_padding(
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

pub(in crate::runtime::extras) fn zip_row(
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

pub(in crate::runtime::extras) fn iterator_zip(args: &[Value], keyed: bool) -> JsResult<Value> {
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


mod methods;
pub(super) mod transforms;
pub(in crate::runtime::extras) use methods::*;
pub(in crate::runtime::extras) use transforms::*;
