use super::*;

pub(super) fn type_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("TypeError", message))
}

pub(super) fn range_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("RangeError", message))
}

pub(super) fn require_typed_array(value: &Value) -> JsResult<&TypedArrayHandle> {
    match value {
        Value::TypedArray(array) => Ok(array),
        _ => Err(type_error("Expected a TypedArray")),
    }
}

pub(super) fn typed_array_create(ctor: Value, args: &[Value]) -> JsResult<TypedArrayHandle> {
    if !ctor.is_constructor() {
        return Err(type_error("Expected a TypedArray constructor"));
    }
    let result = ctor.construct(args)?;
    let array = require_typed_array(&result)?;
    let len = array.validate()?;
    if let [Value::Number(requested)] = args
        && (len as f64) < *requested
    {
        return Err(type_error("Constructed TypedArray is too short"));
    }
    Ok(array.clone())
}

pub(super) fn typed_array_species_create(
    receiver: &Value,
    kind: TypedArrayKind,
    args: &[Value],
) -> JsResult<TypedArrayHandle> {
    let constructor = get(receiver, &Value::static_text(crate::runtime::CONSTRUCTOR_KEY))?;
    let species = if constructor.is_object() {
        get(&constructor, &Value::Symbol(SYM_SPECIES))?
    } else if matches!(constructor, Value::Undefined) {
        Value::Undefined
    } else {
        return Err(type_error("TypedArray constructor property must be an object"));
    };
    let ctor = if matches!(species, Value::Null | Value::Undefined) {
        typed_array_function(kind)
    } else {
        species
    };
    let array = typed_array_create(ctor, args)?;
    if array.kind.is_bigint() != kind.is_bigint() {
        return Err(type_error("TypedArray species content type does not match"));
    }
    Ok(array)
}

pub(super) fn same_type_array(kind: TypedArrayKind, len: usize) -> JsResult<TypedArrayHandle> {
    typed_array_create(typed_array_function(kind), &[Value::Number(len as f64)])
}

pub(super) fn end_index(args: &[Value], index: usize, len: usize) -> JsResult<usize> {
    match args.get(index) {
        None | Some(Value::Undefined) => Ok(len),
        Some(value) => crate::runtime::rel_index(value, len),
    }
}

pub(super) fn numeric_element(kind: TypedArrayKind, value: Value) -> JsResult<Value> {
    if kind.is_bigint() {
        Ok(Value::BigInt(Rc::new(crate::runtime::to_bigint(value)?)))
    } else {
        Ok(Value::Number(to_number(&value)?))
    }
}

pub(super) fn copy_elements(
    source: &TypedArrayData,
    start: usize,
    target: &TypedArrayData,
    offset: usize,
    count: usize,
    snapshot: bool,
) -> JsResult<()> {
    if count == 0 {
        return Ok(());
    }
    check_mutable(&target.buffer)?;
    let shared_buffer = Rc::ptr_eq(&source.buffer, &target.buffer);
    if source.kind == target.kind {
        let size = source.kind.element_size();
        let from = source.byte_offset + start * size;
        let to = target.byte_offset + offset * size;
        let byte_count = count * size;
        if shared_buffer {
            let mut bytes = target.buffer.bytes.borrow_mut();
            if snapshot {
                bytes.copy_within(from..from + byte_count, to);
            } else {
                for i in 0..byte_count {
                    bytes[to + i] = bytes[from + i];
                }
            }
        } else {
            target.buffer.bytes.borrow_mut()[to..to + byte_count]
                .copy_from_slice(&source.buffer.bytes.borrow()[from..from + byte_count]);
        }
    } else if shared_buffer && snapshot {
        let values: Vec<_> = (start..start + count).map(|i| source.read_element(i).unwrap()).collect();
        for (i, value) in values.iter().enumerate() {
            target.write_element(offset + i, value)?;
        }
    } else {
        for i in 0..count {
            target.write_element(offset + i, &source.read_element(start + i).unwrap())?;
        }
    }
    Ok(())
}

pub(super) fn typed_array_set(receiver: Value, _: Value, args: &[Value]) -> JsResult<Value> {
    let target = require_typed_array(&receiver)?;
    check_mutable(&target.buffer)?;
    let offset = to_number(&argument(args, 1))?.trunc();
    let offset = if offset.is_nan() { 0.0 } else { offset };
    if offset < 0.0 {
        return Err(range_error("Invalid typed array offset"));
    }
    let target_len = target.validate()?;
    let source = crate::runtime::object_receiver(argument(args, 0))?;
    let source_len = match &source {
        Value::TypedArray(source) => source.validate()?,
        _ => crate::runtime::length_of_array_like(&source)?,
    };
    if offset > target_len as f64 || source_len > target_len - offset as usize {
        return Err(range_error("TypedArray.set source exceeds target bounds"));
    }
    let offset = offset as usize;
    if let Value::TypedArray(source) = source {
        if source.kind.is_bigint() != target.kind.is_bigint() {
            return Err(type_error("TypedArray.set content types do not match"));
        }
        copy_elements(&source, 0, target, offset, source_len, true)?;
    } else {
        for i in 0..source_len {
            let value = get(&source, &Value::Number(i as f64))?;
            target.write_element(offset + i, &value)?;
        }
    }
    Ok(Value::Undefined)
}

pub(super) fn compare_elements(comparator: &Value, a: &Value, b: &Value) -> JsResult<Ordering> {
    if !matches!(comparator, Value::Undefined) {
        let result = to_number(&comparator.clone().call(&[a.clone(), b.clone()])?)?;
        return Ok(result.partial_cmp(&0.0).unwrap_or(Ordering::Equal));
    }
    Ok(match (a, b) {
        (Value::BigInt(a), Value::BigInt(b)) => a.cmp(b),
        (Value::Number(a), Value::Number(b)) => match (a.is_nan(), b.is_nan()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => a.total_cmp(b),
        },
        _ => unreachable!("sorting reads numeric TypedArray elements"),
    })
}

pub(super) fn sort_elements(values: &mut [Value], scratch: &mut [Value], comparator: &Value) -> JsResult<()> {
    if values.len() < 2 {
        return Ok(());
    }
    let mid = values.len() / 2;
    let (left, right) = values.split_at_mut(mid);
    let (left_scratch, right_scratch) = scratch.split_at_mut(mid);
    sort_elements(left, left_scratch, comparator)?;
    sort_elements(right, right_scratch, comparator)?;
    // A JavaScript comparator may throw or give inconsistent answers.
    let mut left = left.iter().peekable();
    let mut right = right.iter().peekable();
    for slot in scratch.iter_mut() {
        let next = match (left.peek(), right.peek()) {
            (Some(a), Some(b)) if compare_elements(comparator, a, b)? != Ordering::Greater => left.next(),
            (_, Some(_)) => right.next(),
            _ => left.next(),
        };
        *slot = next.unwrap().clone();
    }
    values.clone_from_slice(scratch);
    Ok(())
}

pub fn element_index(index: f64) -> usize {
    if index.is_sign_positive() && index.fract() == 0.0 {
        index as usize
    } else {
        usize::MAX
    }
}

pub(super) fn relative_element_index(value: &Value, len: usize) -> JsResult<f64> {
    let index = to_number(value)?.trunc();
    Ok(if index.is_nan() { 0.0 } else if index < 0.0 { len as f64 + index } else { index })
}

pub(super) fn install_typed_array_methods(proto: &mut ObjectStorage) {
    fn install(
        proto: &mut ObjectStorage,
        name: &'static str,
        len: u8,
        body: impl Fn(Value, Value, &[Value]) -> JsResult<Value> + 'static,
    ) {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, body).with_builtin_signature(name, len));
    }

    install(proto, "at", 1, |receiver, _, args| {
        let array = require_typed_array(&receiver)?;
        let len = array.validate()?;
        let index = relative_element_index(&argument(args, 0), len)?;
        if index < 0.0 || index >= len as f64 {
            return Ok(Value::Undefined);
        }
        Ok(array.read_element(index as usize).unwrap_or(Value::Undefined))
    });
    for (name, kind) in [
        ("entries", crate::runtime::ArrayIterationKind::Entry),
        ("keys", crate::runtime::ArrayIterationKind::Key),
        ("values", crate::runtime::ArrayIterationKind::Value),
    ] {
        install(proto, name, 0, move |receiver, _, _| {
            require_typed_array(&receiver)?.validate()?;
            Ok(crate::runtime::make_array_iterator_with_kind(receiver, kind))
        });
    }
    let values = proto.get(&js_text("values")).unwrap().clone();
    proto.symbols.get_or_insert_with(Default::default).define_data(
        crate::runtime::SYM_ITERATOR,
        values,
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.insert_hidden(JsText::Static(crate::runtime::TOSTRING_KEY), crate::runtime::ARRAY_TO_STRING.with(Value::clone));

    for name in ["every", "some", "forEach"] {
        install(proto, name, 1, move |receiver, _, args| {
            let array = require_typed_array(&receiver)?;
            let len = array.validate()?;
            let callback = argument(args, 0);
            if !callback.is_callable() {
                return Err(type_error("TypedArray callback must be callable"));
            }
            let this_arg = argument(args, 1);
            for i in 0..len {
                let value = array.read_element(i).unwrap_or(Value::Undefined);
                let arguments = [value, Value::Number(i as f64), receiver.clone()];
                let result = callback.clone().call_with_receiver(this_arg.clone(), &arguments)?;
                match name {
                    "every" if !result.truthy() => return Ok(Value::Bool(false)),
                    "some" if result.truthy() => return Ok(Value::Bool(true)),
                    _ => {}
                }
            }
            Ok(if name == "forEach" { Value::Undefined } else { Value::Bool(name == "every") })
        });
    }
    for (name, reverse) in [("reduce", false), ("reduceRight", true)] {
        install(proto, name, 1, move |receiver, _, args| {
            let array = require_typed_array(&receiver)?;
            let len = array.validate()?;
            let callback = argument(args, 0);
            if !callback.is_callable() {
                return Err(type_error("TypedArray reducer must be callable"));
            }
            let mut indices = (0..len).map(|i| if reverse { len - 1 - i } else { i });
            let mut accumulator = match args.get(1) {
                Some(value) => value.clone(),
                None => {
                    let index = indices.next().ok_or_else(|| type_error("Reduce of empty TypedArray with no initial value"))?;
                    array.read_element(index).unwrap_or(Value::Undefined)
                }
            };
            for i in indices {
                let value = array.read_element(i).unwrap_or(Value::Undefined);
                let arguments = [accumulator, value, Value::Number(i as f64), receiver.clone()];
                accumulator = callback.clone().call_with_receiver(Value::Undefined, &arguments)?;
            }
            Ok(accumulator)
        });
    }

    for name in ["includes", "indexOf", "lastIndexOf"] {
        install(proto, name, 1, move |receiver, _, args| {
            let array = require_typed_array(&receiver)?;
            let len = array.validate()?;
            let includes = name == "includes";
            let reverse = name == "lastIndexOf";
            let missing = if includes { Value::Bool(false) } else { Value::Number(-1.0) };
            if len == 0 {
                return Ok(missing);
            }
            let start = if reverse && args.len() < 2 {
                (len - 1) as f64
            } else {
                relative_element_index(&argument(args, 1), len)?
            };
            let start = if reverse {
                if start < 0.0 {
                    return Ok(missing);
                }
                len - 1 - start.min((len - 1) as f64) as usize
            } else {
                start.max(0.0) as usize
            };
            let search = argument(args, 0);
            for step in start..len {
                let i = if reverse { len - 1 - step } else { step };
                let element = array.read_element(i);
                let found = if includes {
                    let element = element.unwrap_or(Value::Undefined);
                    element.equals(&search) || crate::runtime::same_value(&element, &search)
                } else {
                    element.is_some_and(|element| element.equals(&search))
                };
                if found {
                    return Ok(if includes { Value::Bool(true) } else { Value::Number(i as f64) });
                }
            }
            Ok(missing)
        });
    }

    install(proto, "join", 1, |receiver, _, args| {
        let len = require_typed_array(&receiver)?.validate()?;
        let separator = match argument(args, 0) {
            Value::Undefined => Value::static_text(&[44]),
            value => crate::runtime::to_string(value)?,
        };
        let Value::Text(separator) = separator else { unreachable!() };
        crate::runtime::join_elements(&receiver, len as u64, &separator)
    });
    install(proto, "toLocaleString", 0, |receiver, _, _| {
        let array = require_typed_array(&receiver)?;
        let len = array.validate()?;
        let mut output = Vec::new();
        let key = Value::Text(js_text("toLocaleString"));
        for i in 0..len {
            if i != 0 {
                output.push(u16::from(b','));
            }
            if let Some(value) = array.read_element(i) {
                let method = get(&value, &key)?;
                let result = method.call_with_receiver(value, &[])?;
                let Value::Text(text) = crate::runtime::to_string(result)? else { unreachable!() };
                output.extend_from_slice(&text);
            }
        }
        Ok(Value::text_vec(output))
    });
    install(proto, "reverse", 0, |receiver, _, _| {
        let array = require_typed_array(&receiver)?;
        let len = array.validate()?;
        check_mutable(&array.buffer)?;
        let size = array.kind.element_size();
        let mut bytes = array.buffer.bytes.borrow_mut();
        for i in 0..len / 2 {
            let left = array.byte_offset + i * size;
            let right = array.byte_offset + (len - 1 - i) * size;
            for byte in 0..size {
                bytes.swap(left + byte, right + byte);
            }
        }
        drop(bytes);
        Ok(receiver)
    });

    install(proto, "subarray", 2, |receiver, _, args| {
        let source = require_typed_array(&receiver)?;
        let len = source.len();
        let start = crate::runtime::rel_index(&argument(args, 0), len)?;
        let offset = source.byte_offset + start * source.kind.element_size();
        let mut ctor_args = vec![Value::ArrayBuffer(source.buffer.clone()), Value::Number(offset as f64)];
        if source.length.is_some() || !matches!(argument(args, 1), Value::Undefined) {
            let end = end_index(args, 1, len)?;
            ctor_args.push(Value::Number(end.saturating_sub(start) as f64));
        }
        Ok(Value::TypedArray(typed_array_species_create(&receiver, source.kind, &ctor_args)?))
    });
    install(proto, "slice", 2, |receiver, _, args| {
        let source = require_typed_array(&receiver)?;
        let len = source.validate()?;
        let start = crate::runtime::rel_index(&argument(args, 0), len)?;
        let end = end_index(args, 1, len)?;
        let count = end.saturating_sub(start);
        let target = typed_array_species_create(&receiver, source.kind, &[Value::Number(count as f64)])?;
        if count > 0 {
            let count = end.min(source.validate()?).saturating_sub(start);
            copy_elements(source, start, &target, 0, count, false)?;
        }
        Ok(Value::TypedArray(target))
    });
    install(proto, "set", 1, typed_array_set);
    install(proto, "fill", 1, |receiver, _, args| {
        let array = require_typed_array(&receiver)?;
        check_mutable(&array.buffer)?;
        let len = array.validate()?;
        let value = numeric_element(array.kind, argument(args, 0))?;
        let start = crate::runtime::rel_index(&argument(args, 1), len)?;
        let end = end_index(args, 2, len)?.min(array.validate()?);
        for i in start..end {
            array.write_element(i, &value)?;
        }
        Ok(receiver)
    });
    install(proto, "copyWithin", 2, |receiver, _, args| {
        let array = require_typed_array(&receiver)?;
        check_mutable(&array.buffer)?;
        let len = array.validate()?;
        let target = crate::runtime::rel_index(&argument(args, 0), len)?;
        let start = crate::runtime::rel_index(&argument(args, 1), len)?;
        let end = end_index(args, 2, len)?;
        let count = end.saturating_sub(start).min(len - target);
        if count > 0 {
            let len = array.validate()?;
            let count = count.min(len.saturating_sub(start)).min(len.saturating_sub(target));
            copy_elements(array, start, array, target, count, true)?;
        }
        Ok(receiver)
    });

    for (name, mapping) in [("map", true), ("filter", false)] {
        install(proto, name, 1, move |receiver, _, args| {
            let source = require_typed_array(&receiver)?;
            let len = source.validate()?;
            let callback = argument(args, 0);
            let this_arg = argument(args, 1);
            if !callback.is_callable() {
                return Err(type_error("TypedArray callback must be callable"));
            }
            let target = if mapping {
                let target = typed_array_species_create(&receiver, source.kind, &[Value::Number(len as f64)])?;
                check_mutable(&target.buffer)?;
                Some(target)
            } else {
                None
            };
            let mut kept = Vec::new();
            for i in 0..len {
                let value = source.read_element(i).unwrap_or(Value::Undefined);
                let args = [value.clone(), Value::Number(i as f64), receiver.clone()];
                let result = callback.clone().call_with_receiver(this_arg.clone(), &args)?;
                if let Some(target) = &target {
                    target.write_element(i, &result)?;
                } else if result.truthy() {
                    kept.push(value);
                }
            }
            if let Some(target) = target {
                return Ok(Value::TypedArray(target));
            }
            let target = typed_array_species_create(&receiver, source.kind, &[Value::Number(kept.len() as f64)])?;
            for (i, value) in kept.iter().enumerate() {
                target.write_element(i, value)?;
            }
            Ok(Value::TypedArray(target))
        });
    }
    for (name, reverse, return_index) in [
        ("find", false, false),
        ("findLast", true, false),
        ("findIndex", false, true),
        ("findLastIndex", true, true),
    ] {
        install(proto, name, 1, move |receiver, _, args| {
            let array = require_typed_array(&receiver)?;
            let len = array.validate()?;
            let callback = argument(args, 0);
            let this_arg = argument(args, 1);
            if !callback.is_callable() {
                return Err(type_error("TypedArray predicate must be callable"));
            }
            for step in 0..len {
                let i = if reverse { len - 1 - step } else { step };
                let index = Value::Number(i as f64);
                let value = array.read_element(i).unwrap_or(Value::Undefined);
                let args = [value.clone(), index.clone(), receiver.clone()];
                if callback.clone().call_with_receiver(this_arg.clone(), &args)?.truthy() {
                    return Ok(if return_index { index } else { value });
                }
            }
            Ok(if return_index { Value::Number(-1.0) } else { Value::Undefined })
        });
    }
    for (name, copy) in [("sort", false), ("toSorted", true)] {
        install(proto, name, 1, move |receiver, _, args| {
            let source = require_typed_array(&receiver)?;
            if !copy {
                check_mutable(&source.buffer)?;
            }
            let comparator = argument(args, 0);
            if !matches!(comparator, Value::Undefined) && !comparator.is_callable() {
                return Err(type_error("TypedArray comparator must be callable"));
            }
            let len = source.validate()?;
            let target = if copy { same_type_array(source.kind, len)? } else { source.clone() };
            let mut values: Vec<_> = (0..len).map(|i| source.read_element(i).unwrap()).collect();
            let mut scratch = vec![Value::Undefined; len];
            sort_elements(&mut values, &mut scratch, &comparator)?;
            for (i, value) in values.iter().enumerate() {
                target.write_element(i, value)?;
            }
            Ok(Value::TypedArray(target))
        });
    }
    install(proto, "toReversed", 0, |receiver, _, _| {
        let source = require_typed_array(&receiver)?;
        let len = source.validate()?;
        let target = same_type_array(source.kind, len)?;
        for i in 0..len {
            target.write_element(i, &source.read_element(len - i - 1).unwrap())?;
        }
        Ok(Value::TypedArray(target))
    });
    install(proto, "with", 2, |receiver, _, args| {
        let source = require_typed_array(&receiver)?;
        let len = source.validate()?;
        let index = relative_element_index(&argument(args, 0), len)?;
        let value = numeric_element(source.kind, argument(args, 1))?;
        if index < 0.0 || index >= source.len() as f64 {
            return Err(range_error("TypedArray.with index is out of bounds"));
        }
        let target = same_type_array(source.kind, len)?;
        for i in 0..len {
            if i == index as usize {
                target.write_element(i, &value)?;
            } else {
                target.write_element(i, &source.read_element(i).unwrap_or(Value::Undefined))?;
            }
        }
        Ok(Value::TypedArray(target))
    });
}

pub(super) fn make_typed_array_base() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    install_getter(&mut proto, "byteLength", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.byteLength requires a TypedArray")));
        };
        Ok(Value::Number(ta.byte_len() as f64))
    });
    install_getter(&mut proto, "byteOffset", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.byteOffset requires a TypedArray")));
        };
        Ok(Value::Number(if ta.in_bounds_len().is_none() { 0.0 } else { ta.byte_offset as f64 }))
    });
    install_getter(&mut proto, "length", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.length requires a TypedArray")));
        };
        Ok(Value::Number(ta.len() as f64))
    });
    install_getter(&mut proto, "buffer", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.buffer requires a TypedArray")));
        };
        Ok(Value::ArrayBuffer(ta.buffer.clone()))
    });
    proto.symbols.get_or_insert_with(Default::default).define_accessor(
        SYM_TO_STRING_TAG,
        Accessor {
            getter: Value::compiled_function(false, |receiver, _, _| {
                Ok(match receiver {
                    Value::TypedArray(array) => Value::Text(js_text(array.kind.name())),
                    _ => Value::Undefined,
                })
            }).with_builtin_signature("get [Symbol.toStringTag]", 0),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    install_typed_array_methods(&mut proto);
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Abstract class TypedArray not directly constructable")))
    }).with_builtin_signature("TypedArray", 0);
    if let Value::Function(function) = &mut ctor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(crate::runtime::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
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
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |r, _, args| {
            if !r.is_constructor() {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.from requires a constructor")));
            }
            let source = argument(args, 0);
            let mapfn = args.get(1).cloned().unwrap_or(Value::Undefined);
            let mapping = if matches!(mapfn, Value::Undefined) {
                false
            } else {
                if !mapfn.is_callable() {
                    return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.from mapfn is not callable")));
                }
                true
            };
            let this_arg = argument(args, 2);
            let iter_method = get(&source, &Value::Symbol(crate::runtime::SYM_ITERATOR))?;
            let values = if !matches!(iter_method, Value::Undefined | Value::Null) {
                let mut iter = get_iterator(&source)?;
                let mut v = Vec::new();
                while let Some(item) = iter.step()? {
                    v.push(item);
                }
                v
            } else {
                let obj = crate::runtime::object_receiver(source)?;
                let len = crate::runtime::to_length(&get(&obj, &Value::static_text(crate::runtime::LENGTH_KEY))?)?;
                if len > 67_108_864 {
                    return Err(JsError::Thrown(Value::error("RangeError", "Invalid typed array length")));
                }
                let mut v = Vec::with_capacity(len as usize);
                for k in 0..len {
                    v.push(get(&obj, &Value::Number(k as f64))?);
                }
                v
            };
            let len = values.len();
            let target = r.construct(&[Value::Number(len as f64)])?;
            if !matches!(target, Value::TypedArray(_)) {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.from constructor must return a TypedArray")));
            }
            for (k, val) in values.into_iter().enumerate() {
                let mapped = if mapping {
                    mapfn.clone().call_with_receiver(this_arg.clone(), &[val, Value::Number(k as f64)])?
                } else {
                    val
                };
                crate::runtime::set_property(&target, &Value::Number(k as f64), mapped, true)?;
            }
            Ok(target)
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("of"), Value::compiled_function(false, |r, _, args| {
            if !r.is_constructor() {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.of requires a constructor")));
            }
            let target = r.construct(&[Value::Number(args.len() as f64)])?;
            if !matches!(target, Value::TypedArray(_)) {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.of constructor must return a TypedArray")));
            }
            for (k, val) in args.iter().enumerate() {
                crate::runtime::set_property(&target, &Value::Number(k as f64), val.clone(), true)?;
            }
            Ok(target)
        }).with_builtin_signature("of", 0));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(super) fn make_typed_array_ctor(kind: TypedArrayKind) -> (ObjectHandle, Value) {
    let (base_proto, base_ctor) = TYPED_ARRAY_BASE.with(|(p, c)| (Value::Object(p.clone()), c.clone()));
    let mut proto = ObjectStorage {
        prototype: Some(base_proto),
        ..ObjectStorage::default()
    };
    proto.define_data(
        js_text("BYTES_PER_ELEMENT"),
        Value::Number(kind.element_size() as f64),
        PropertyAttributes { writable: false, enumerable: false, configurable: false },
    );
    let proto_handle = Rc::new(RefCell::new(proto));

    let mut ctor = Value::Function(Rc::new(crate::runtime::Callable {
        body: Box::new(move |_, new_target, args| {
            if matches!(new_target, Value::Undefined) {
                return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {} requires 'new'", kind.name()))));
            }
            let first = argument(args, 0);
            let custom_proto = get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
            let proto_val = if custom_proto.is_object() { custom_proto } else { typed_array_prototype(kind) };
            match first {
                Value::ArrayBuffer(buf) => {
                    let offset = crate::runtime::to_index(&argument(args, 1))?;
                    let elem = kind.element_size();
                    if offset % elem as u64 != 0 {
                        return Err(range_error("Invalid typed array byte offset"));
                    }
                    let length_arg = argument(args, 2);
                    let length = if matches!(length_arg, Value::Undefined) {
                        None
                    } else {
                        Some(crate::runtime::to_index(&length_arg)?)
                    };
                    if buf.detached.get() {
                        return Err(type_error("ArrayBuffer is detached"));
                    }
                    let byte_len = buf.byte_len();
                    if offset > byte_len as u64 {
                        return Err(range_error("Invalid typed array byte offset"));
                    }
                    let offset = offset as usize;
                    let remaining = byte_len - offset;
                    let length = match length {
                        Some(len) if len <= (remaining / elem) as u64 => Some(len as usize),
                        Some(_) => return Err(range_error("Invalid typed array length")),
                        None if buf.max_byte_length.is_some() => None,
                        None if remaining % elem == 0 => Some(remaining / elem),
                        None => return Err(range_error("Invalid typed array length")),
                    };
                    Ok(Value::TypedArray(Rc::new(TypedArrayData {
                        kind,
                        buffer: buf,
                        byte_offset: offset,
                        length,
                        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
                    })))
                }
                Value::TypedArray(src) => {
                    let len = src.validate()?;
                    if kind.is_bigint() != src.kind.is_bigint() {
                        return Err(type_error("TypedArray content types do not match"));
                    }
                    let buf = Rc::new(ArrayBufferData {
                        bytes: RefCell::new(vec![0u8; len * kind.element_size()]),
                        detached: Cell::new(false),
                        max_byte_length: None,
                        shared: false,
                        immutable: false,
                        properties: RefCell::new(ObjectStorage { prototype: Some(array_buffer_prototype()), ..ObjectStorage::default() }),
                    });
                    let ta = Rc::new(TypedArrayData {
                        kind,
                        buffer: buf,
                        byte_offset: 0,
                        length: Some(len),
                        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
                    });
                    copy_elements(&src, 0, &ta, 0, len, true)?;
                    Ok(Value::TypedArray(ta))
                }
                other if other.is_object() => {
                    let mut items = Vec::new();
                    let iter_fn = get(&other, &Value::Symbol(crate::runtime::SYM_ITERATOR))?;
                    if !matches!(iter_fn, Value::Undefined | Value::Null) {
                        let mut iter = get_iterator(&other)?;
                        while let Some(v) = iter.step()? { items.push(v); }
                    } else {
                        let len = crate::runtime::to_length(&get(&other, &Value::static_text(crate::runtime::LENGTH_KEY))?)?;
                        if len > 67_108_864 {
                            return Err(JsError::Thrown(Value::error("RangeError", "Invalid typed array length")));
                        }
                        for i in 0..len {
                            items.push(get(&other, &Value::Number(i as f64))?);
                        }
                    }
                    let buf = Rc::new(ArrayBufferData {
                        bytes: RefCell::new(vec![0u8; items.len() * kind.element_size()]),
                        detached: Cell::new(false),
                        max_byte_length: None,
                        shared: false,
                        immutable: false,
                        properties: RefCell::new(ObjectStorage { prototype: Some(array_buffer_prototype()), ..ObjectStorage::default() }),
                    });
                    let ta = Rc::new(TypedArrayData {
                        kind,
                        buffer: buf,
                        byte_offset: 0,
                        length: Some(items.len()),
                        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
                    });
                    for (i, v) in items.iter().enumerate() {
                        ta.write_element(i, v)?;
                    }
                    Ok(Value::TypedArray(ta))
                }
                other => {
                    let len = crate::runtime::to_index(&other)? as usize;
                    if len > 67_108_864 {
                        return Err(JsError::Thrown(Value::error("RangeError", "Invalid typed array length")));
                    }
                    let buf = Rc::new(ArrayBufferData {
                        bytes: RefCell::new(vec![0u8; len * kind.element_size()]),
                        detached: Cell::new(false),
                        max_byte_length: None,
                        shared: false,
                        immutable: false,
                        properties: RefCell::new(ObjectStorage { prototype: Some(array_buffer_prototype()), ..ObjectStorage::default() }),
                    });
                    Ok(Value::TypedArray(Rc::new(TypedArrayData {
                        kind,
                        buffer: buf,
                        byte_offset: 0,
                        length: Some(len),
                        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
                    })))
                }
            }
        }),
        properties: RefCell::default(),
        constructable: true,
        parent: RefCell::new(Some(base_ctor)),
        fixed_prototype: true,
        no_prototype: false,
        allocates_receiver: false,
        generator_kind: None,
        bound_target: None,
        error_realm: None,
    })).with_builtin_signature(kind.name(), 3);

    if let Value::Function(function) = &mut ctor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(crate::runtime::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.define_data(
            js_text("BYTES_PER_ELEMENT"),
            Value::Number(kind.element_size() as f64),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

