use crate::runtime::*;

pub fn array_new(args: Vec<Value>) -> JsResult<Value> {
    if let [Value::Number(n)] = args.as_slice() {
        let length = array_length_number(&Value::Number(*n))?;
        let array = ArrayHandle::packed(Vec::new());
        array.resize(length)?;
        return Ok(Value::Array(array));
    }
    Ok(Value::array(args))
}


#[derive(Clone, Copy)]
pub enum ArrayIterationKind {
    Value,
    Key,
    Entry,
}

pub fn make_array_iterator(target: Value) -> Value {
    make_array_iterator_with_kind(target, ArrayIterationKind::Value)
}

pub fn make_array_iterator_with_kind(target: Value, kind: ArrayIterationKind) -> Value {
    let index = Cell::new(Some(0));
    let iter = Value::object();
    let next_fn = Value::compiled_function(false, move |_, _, _| {
        let Some(idx) = index.get() else { return Ok(iter_result(Value::Undefined, true)); };
        let len = match &target {
            Value::TypedArray(array) => array.validate()?,
            _ => length_of_array_like(&target)?,
        };
        if idx >= len {
            index.set(None);
            return Ok(iter_result(Value::Undefined, true));
        }
        index.set(Some(idx + 1));
        let key = Value::Number(idx as f64);
        let value = match kind {
            ArrayIterationKind::Key => key,
            ArrayIterationKind::Value => get(&target, &key)?,
            ArrayIterationKind::Entry => Value::array(vec![key.clone(), get(&target, &key)?]),
        };
        Ok(iter_result(value, false))
    }).with_builtin_signature("next", 0);
    thread_local! {
        static ARRAY_ITERATOR_PROTOTYPE: Value =
            extras::tagged_iterator_prototype("Array Iterator");
    }
    if let Value::Object(storage) = &iter {
        let mut s = storage.borrow_mut();
        s.prototype = Some(ARRAY_ITERATOR_PROTOTYPE.with(|p| p.clone()));
        s.insert_hidden(
            JsText::Owned(Rc::new("next".encode_utf16().collect())),
            next_fn,
        );
    }
    iter
}


pub fn array_function() -> Value {
    ARRAY_CONSTRUCTOR.with(Clone::clone)
}


pub fn is_array(value: &Value) -> JsResult<bool> {
    match value {
        Value::Array(_) => Ok(true),
        Value::Proxy(proxy) => is_array(&proxy.parts()?.0),
        _ => Ok(false),
    }
}

pub fn array_species_create(original: &Value, length: usize) -> JsResult<Value> {
    let length = Value::Number(length as f64);
    if is_array(original)? {
        let mut constructor = get(original, &Value::static_text(CONSTRUCTOR_KEY))?;
        if constructor.is_object() {
            constructor = get(&constructor, &Value::Symbol(SYM_SPECIES))?;
            if matches!(constructor, Value::Null) {
                constructor = Value::Undefined;
            }
        }
        if !matches!(constructor, Value::Undefined) {
            if !constructor.is_constructor() {
                return Err(JsError::Thrown(Value::error("TypeError", "array species is not a constructor")));
            }
            return constructor.construct(&[length]);
        }
    }
    array_new(vec![length])
}

async fn array_from_async(constructor: Value, items: Value, mapfn: Value, this_arg: Value) -> JsResult<Value> {
    let mapping = !matches!(mapfn, Value::Undefined);
    if mapping && !mapfn.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "Array.fromAsync mapfn is not callable")));
    }
    let async_method = get(&items, &Value::Symbol(SYM_ASYNC_ITERATOR))?;
    let is_async = !matches!(async_method, Value::Undefined | Value::Null);
    let method = if is_async { async_method } else { get(&items, &Value::Symbol(SYM_ITERATOR))? };
    let map_value = async |value, index: usize| {
        if mapping {
            let mapped = mapfn.clone().call_with_receiver(this_arg.clone(), &[value, Value::Number(index as f64)])?;
            promise::await_value(mapped).await
        } else {
            Ok(value)
        }
    };

    if matches!(method, Value::Undefined | Value::Null) {
        let items = object_receiver(items)?;
        let length = length_of_array_like(&items)?;
        let length_value = Value::Number(length as f64);
        let result = if constructor.is_constructor() {
            constructor.construct(&[length_value.clone()])?
        } else {
            array_new(vec![length_value.clone()])?
        };
        for index in 0..length {
            let value = get(&items, &Value::Number(index as f64))?;
            let value = promise::await_value(value).await?;
            define_data_property_or_throw(&result, index, map_value(value, index).await?)?;
        }
        set_property(&result, &Value::static_text(LENGTH_KEY), length_value, true)?;
        return Ok(result);
    }
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "Array.fromAsync iterator method is not callable")));
    }

    let mut iterator = get_iterator_from_method(&items, method)?;
    let outcome = async {
        let result = if constructor.is_constructor() {
            constructor.construct(&[])?
        } else {
            Value::array(Vec::new())
        };
        let mut index = 0;
        loop {
            let next_index = checked_array_like_growth(index, 1)?;
            let next = iterator.next_method.clone().call_with_receiver(iterator.iterator.clone(), &[])?;
            let next = if is_async { promise::await_value(next).await? } else { next };
            if !next.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
            }
            let done = get(&next, &Value::static_text(&[100, 111, 110, 101]))?.truthy();
            if done {
                iterator.done = true;
            }
            // Async-from-sync iterators also unwrap the value of a completed result.
            let value = if !done || !is_async {
                let value = get(&next, &Value::static_text(&[118, 97, 108, 117, 101]))?;
                if !is_async || mapping { promise::await_value(value).await? } else { value }
            } else {
                Value::Undefined
            };
            if done {
                break;
            }
            define_data_property_or_throw(&result, index, map_value(value, index).await?)?;
            index = next_index;
        }
        set_property(&result, &Value::static_text(LENGTH_KEY), Value::Number(index as f64), true)?;
        Ok(result)
    }.await;
    if outcome.is_err() && !iterator.done {
        let _ = close_array_from_async_iterator(iterator, is_async).await;
    }
    outcome
}

async fn close_array_from_async_iterator(iterator: IteratorRecord, is_async: bool) -> JsResult<()> {
    let method = get(&iterator.iterator, &Value::static_text(&[114, 101, 116, 117, 114, 110]))?;
    if matches!(method, Value::Undefined | Value::Null) {
        return Ok(());
    }
    let result = method.call_with_receiver(iterator.iterator, &[])?;
    if is_async {
        promise::await_value(result).await?;
    } else if result.is_object() {
        get(&result, &Value::static_text(&[100, 111, 110, 101]))?;
        promise::await_value(get(&result, &Value::static_text(&[118, 97, 108, 117, 101]))?).await?;
    }
    Ok(())
}

pub fn make_array_constructor() -> Value {
    let mut constructor = Value::compiled_function(true, |_, new_target, args| {
        let prototype = if matches!(new_target, Value::Undefined) {
            array_prototype()
        } else {
            new_target_prototype(&new_target, array_prototype)?
        };
        let array = array_new(args.to_vec())?.array_handle()?;
        *array.0.prototype.borrow_mut() = Some(prototype);
        Ok(Value::Array(array))
    }).with_self_allocating_constructor().with_builtin_signature("Array", 1);
    if let Value::Function(function) = &mut constructor {
        Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
        let proto = array_prototype();
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(PROTOTYPE_KEY),
            proto.clone(),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("isArray".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Bool(is_array(&argument(args, 0))?))
            }).with_builtin_signature("isArray", 1),
        );
        props.symbols.get_or_insert_with(Default::default).define_accessor(
            SYM_SPECIES,
            Accessor {
                getter: Value::compiled_function(false, |receiver, _, _| Ok(receiver))
                    .with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("of".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, args| {
                let length = Value::Number(args.len() as f64);
                let result = if receiver.is_constructor() {
                    receiver.construct(&[length.clone()])?
                } else {
                    array_new(vec![length.clone()])?
                };
                for (index, item) in args.iter().enumerate() {
                    define_data_property_or_throw(&result, index, item.clone())?;
                }
                set_property(&result, &Value::static_text(LENGTH_KEY), length, true)?;
                Ok(result)
            }).with_builtin_signature("of", 0),
        );
        install_array_static_from_of(&mut props);
        if let Value::Object(proto_obj) = &proto {
            proto_obj.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), Value::Function(function.clone()));
        }
    }
    constructor
}


pub fn array_like_len(receiver: &Value) -> JsResult<usize> {
    Ok(length_of_array_like(receiver)?.min(u32::MAX as usize))
}

pub const MAX_ARRAY_LIKE_LENGTH: u64 = 9_007_199_254_740_991;

pub fn checked_array_like_growth(length: usize, count: usize) -> JsResult<usize> {
    length.checked_add(count)
        .filter(|&length| length as u64 <= MAX_ARRAY_LIKE_LENGTH)
        .ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Invalid array length")))
}

pub fn length_of_array_like(receiver: &Value) -> JsResult<usize> {
    to_length(&get(receiver, &Value::static_text(LENGTH_KEY))?)
}

pub fn rel_index(raw: &Value, len: usize) -> JsResult<usize> {
    let n = to_number(raw)?.trunc();
    if n.is_nan() || n == 0.0 {
        return Ok(0);
    }
    if n < 0.0 {
        Ok((len as f64 + n).max(0.0) as usize)
    } else {
        Ok(n.min(len as f64) as usize)
    }
}

pub fn flatten_into_array(
    target: &Value,
    target_index: &mut usize,
    source: &Value,
    length: usize,
    depth: f64,
    mapper: Option<(&Value, &Value)>,
) -> JsResult<()> {
    let mut cursor = 0;
    while let Some(index) = next_array_iteration_index(source, cursor, length as u64)? {
        cursor = index + 1;
        let key = Value::Number(index as f64);
        if !has_property(key.clone(), source.clone())?.truthy() {
            continue;
        }
        let mut element = get(source, &key)?;
        if let Some((callback, this_arg)) = mapper {
            element = callback.clone().call_with_receiver(this_arg.clone(), &[element, key, source.clone()])?;
        }
        if depth > 0.0 && is_array(&element)? {
            let length = length_of_array_like(&element)?;
            flatten_into_array(target, target_index, &element, length, depth - 1.0, None)?;
        } else {
            if *target_index as u64 >= 9_007_199_254_740_991 {
                return Err(JsError::Thrown(Value::error("TypeError", "flattened array is too long")));
            }
            define_data_property_or_throw(target, *target_index, element)?;
            *target_index += 1;
        }
    }
    Ok(())
}

pub fn check_array_result_length(length: usize) -> JsResult<()> {
    if length > u32::MAX as usize {
        return Err(JsError::Thrown(Value::error("RangeError", "invalid array length")));
    }
    Ok(())
}


fn install_array_static_from_of(props: &mut ObjectStorage) {
        props.insert_hidden(
        JsText::Owned(Rc::new("from".encode_utf16().collect())),
        Value::compiled_function(false, |receiver, _, args| {
            let items = argument(args, 0);
            let mapfn = argument(args, 1);
            let has_map = !matches!(mapfn, Value::Undefined);
            if has_map && !mapfn.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Array.from mapfn is not callable")));
            }
            let this_arg = argument(args, 2);
            let map_value = |value, index: usize| {
                if has_map {
                    mapfn.clone().call_with_receiver(this_arg.clone(), &[value, Value::Number(index as f64)])
                } else {
                    Ok(value)
                }
            };
            let method = get(&items, &Value::Symbol(SYM_ITERATOR))?;
            let (result, length) = if matches!(method, Value::Undefined | Value::Null) {
                let obj = object_receiver(items)?;
                let length = length_of_array_like(&obj)?;
                let length_arg = Value::Number(length as f64);
                let result = if receiver.is_constructor() {
                    receiver.construct(&[length_arg])?
                } else {
                    array_new(vec![length_arg])?
                };
                for index in 0..length {
                    let value = get(&obj, &Value::Number(index as f64))?;
                    define_data_property_or_throw(&result, index, map_value(value, index)?)?;
                }
                (result, length)
            } else {
                if !method.is_callable() {
                    return Err(JsError::Thrown(Value::error("TypeError", "Symbol.iterator is not callable")));
                }
                let result = if receiver.is_constructor() {
                    receiver.construct(&[])?
                } else {
                    Value::array(Vec::new())
                };
                let mut iter = get_iterator_from_method(&items, method)?;
                let mut index = 0;
                loop {
                    if index as u64 == 9_007_199_254_740_991 {
                        let _ = iter.close();
                        return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
                    }
                    let Some(value) = iter.step()? else { break };
                    if let Err(error) = map_value(value, index)
                        .and_then(|mapped| define_data_property_or_throw(&result, index, mapped))
                    {
                        let _ = iter.close();
                        return Err(error);
                    }
                    index += 1;
                }
                (result, index)
            };
            set_property(&result, &Value::static_text(LENGTH_KEY), Value::Number(length as f64), true)?;
            Ok(result)
        }).with_builtin_signature("from", 1),
    );
    props.insert_hidden(
        JsText::Owned(Rc::new("fromAsync".encode_utf16().collect())),
        Value::compiled_function(false, |receiver, _, args| {
            Ok(promise::spawn(array_from_async(receiver, argument(args, 0), argument(args, 1), argument(args, 2))))
        }).with_builtin_signature("fromAsync", 1),
    );
}
