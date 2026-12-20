use crate::runtime::*;
use crate::runtime::typed_array::*;
use super::*;

fn install(
    proto: &mut ObjectStorage,
    name: &'static str,
    len: u8,
    body: impl Fn(Value, Value, &[Value]) -> JsResult<Value> + 'static,
) {
    proto.insert_hidden(js_text(name), Value::compiled_function(false, body).with_builtin_signature(name, len));
}

pub(in crate::runtime::typed_array) fn install_typed_array_methods(proto: &mut ObjectStorage) {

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
    install_ta_methods_1(proto, values);
    install_ta_methods_2(proto);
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

    install_ta_slice_and_copy(proto);
    install_ta_map_filter_find(proto);
    install_ta_every_reduce_search(proto);
}

fn install_ta_slice_and_copy(proto: &mut ObjectStorage) {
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
}

fn install_ta_methods_2(proto: &mut ObjectStorage) {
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

}

fn install_ta_map_filter_find(proto: &mut ObjectStorage) {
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
    install_ta_sort_and_with(proto);
}

fn install_ta_sort_and_with(proto: &mut ObjectStorage) {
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


fn install_ta_methods_1(proto: &mut ObjectStorage, values: Value) {
    proto.symbols.get_or_insert_with(Default::default).define_data(
        crate::runtime::SYM_ITERATOR,
        values,
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.insert_hidden(JsText::Static(crate::runtime::TOSTRING_KEY), crate::runtime::ARRAY_TO_STRING.with(Value::clone));

}

fn install_ta_every_reduce_search(proto: &mut ObjectStorage) {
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

}
