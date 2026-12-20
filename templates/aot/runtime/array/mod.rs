use crate::runtime::*;

use super::*;

thread_local! {
    pub static ARRAY_CONSTRUCTOR: Value = make_array_constructor();
    pub static ARRAY_PROTOTYPE: ObjectHandle = {
        let Value::Object(object) = Value::object() else { unreachable!() };
        object.borrow_mut().insert_hidden(JsText::Static(&[109, 97, 112]),
            Value::compiled_function(false, |receiver, _, args| map_array_like(receiver, args))
                .with_builtin_signature("map", 1));
        object.borrow_mut().insert_hidden(JsText::Owned(Rc::new("forEach".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, args| {
                let receiver = object_receiver(receiver)?;
                let length = to_number(&get(&receiver, &Value::static_text(LENGTH_KEY))?)?
                    .floor().clamp(0.0, 9_007_199_254_740_991.0) as u64;
                let callback = argument(args, 0);
                if !matches!(callback, Value::Function(_)) {
                    return Err(JsError::Thrown(Value::error("TypeError", "forEach callback must be callable")));
                }
                let this_arg = argument(args, 1);
                let mut cursor = 0;
                while let Some(index) = next_array_iteration_index(&receiver, cursor, length)? {
                    cursor = index + 1;
                    let key = Value::Number(index as f64);
                    if has_property(key.clone(), receiver.clone())?.truthy() {
                        let value = get(&receiver, &key)?;
                        callback.clone().call_with_receiver(this_arg.clone(), &[value, key, receiver.clone()])?;
                    }
                }
                Ok(Value::Undefined)
            }).with_builtin_signature("forEach", 1));
        object.borrow_mut().insert_hidden(JsText::Static(JOIN_KEY),
            Value::compiled_function(false, |receiver, _, args| array_join(receiver, argument(args, 0)))
                .with_builtin_signature("join", 1));
        for (name, len) in [("push", 1u8), ("pop", 0), ("indexOf", 1), ("includes", 1), ("reverse", 0), ("fill", 1)] {
            object.borrow_mut().insert_hidden(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |receiver, _, args| {
                    array_builtin(receiver, name, args)
                }).with_builtin_signature(name, len),
            );
        }
        install_extra_array_methods(&object);
        object.borrow_mut().insert_hidden(JsText::Static(TOSTRING_KEY), ARRAY_TO_STRING.with(Value::clone));
        object.borrow_mut().symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |receiver, _, _| {
                let receiver = object_receiver(receiver)?;
                Ok(make_array_iterator(receiver))
            }).with_builtin_signature("values", 0),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
        object
    };
    pub static ARRAY_TO_STRING: Value = Value::compiled_function(false, |receiver, _, _| {
        let receiver = object_receiver(receiver)?;
        let join = get(&receiver, &Value::static_text(JOIN_KEY))?;
        if join.is_callable() {
            join.call_with_receiver(receiver, &[])
        } else {
            object_to_string(&receiver)
        }
    }).with_builtin_signature("toString", 0);
    pub static ARRAYS_JOINING: RefCell<Vec<ArrayHandle>> = const { RefCell::new(Vec::new()) };
}

impl ArrayData {
    pub(crate) fn trace_gc(&self, out: &mut Vec<usize>) {
        if let Some(prototype) = self.prototype.borrow().as_ref() {
            prototype.trace_gc(out);
        }
        if let ArrayStorage::General(items) = &*self.elements.borrow() {
            for v in items {
                v.trace_gc(out);
            }
        }
        if let Some(sparse) = self.sparse.borrow().as_ref() {
            for v in sparse.values.values() {
                v.trace_gc(out);
            }
        }
        if let Some(named) = self.named.borrow().as_ref() {
            named.trace_gc(out);
        }
    }

    pub(crate) fn clear_for_gc(&self) {
        *self.prototype.borrow_mut() = None;
        *self.elements.borrow_mut() = ArrayStorage::General(Vec::new());
        *self.sparse.borrow_mut() = None;
        *self.named.borrow_mut() = None;
        *self.indexed.borrow_mut() = None;
    }
}


pub fn array_prototype() -> Value {
    ARRAY_PROTOTYPE.with(|prototype| Value::Object(prototype.clone()))
}


pub fn map_array_like(receiver: Value, args: &[Value]) -> JsResult<Value> {
    let receiver = object_receiver(receiver)?;
    let length = length_of_array_like(&receiver)?;
    let callback = argument(args, 0);
    if !callback.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "map callback must be callable")));
    }
    let this_arg = argument(args, 1);
    let result = array_species_create(&receiver, length)?;
    let mut cursor = 0;
    while let Some(index) = next_array_iteration_index(&receiver, cursor, length as u64)? {
        cursor = index + 1;
        let key = Value::Number(index as f64);
        if has_property(key.clone(), receiver.clone())?.truthy() {
            let value = get(&receiver, &key)?;
            let mapped = callback.clone().call_with_receiver(this_arg.clone(), &[value, key, receiver.clone()])?;
            define_data_property_or_throw(&result, index as usize, mapped)?;
        }
    }
    Ok(result)
}

pub fn next_array_iteration_index(target: &Value, start: u64, end: u64) -> JsResult<Option<u64>> {
    if start >= end {
        return Ok(None);
    }
    let Value::Array(array) = target else { return Ok(Some(start)) };
    if end - start <= MAX_DENSE_ARRAY_GAP as u64 {
        return Ok(Some(start));
    }
    let dense = array.0.elements.borrow();
    if end <= dense.len() as u64 {
        return Ok(Some(start));
    }
    let dense_end = dense.len().min(end as usize);
    let mut next = match &*dense {
        ArrayStorage::Packed(_) => (start < dense_end as u64).then_some(start),
        ArrayStorage::General(values) if start < dense_end as u64 => values[start as usize..dense_end]
            .iter().position(|value| !matches!(value, Value::Hole)).map(|offset| start + offset as u64),
        _ => None,
    };
    drop(dense);
    if let Some(sparse) = &*array.0.sparse.borrow()
        && let Some((&index, _)) = sparse.values.range(start as usize..end as usize).next()
    {
        next = Some(next.map_or(index as u64, |current| current.min(index as u64)));
    }
    let mut parent = lookup_prototype(target)?;
    while !matches!(parent, Value::Null) {
        if !matches!(parent, Value::Object(_) | Value::Function(_) | Value::Error(_)) {
            return Ok(Some(start));
        }
        if let Some(storage) = ordinary_storage(&parent) {
            let storage = storage.borrow();
            if let Some(Value::Text(text)) = &storage.boxed_primitive
                && start < text.len() as u64
            {
                return Ok(Some(start));
            }
            for key in &storage.insertion_order {
                if let Some(index) = index(key).map(|index| index as u64)
                    && (start..end).contains(&index)
                {
                    next = Some(next.map_or(index, |current| current.min(index)));
                }
            }
        }
        parent = get_prototype_of(parent)?;
    }
    Ok(next)
}

// Recompute after each observable read or callback so added and deleted keys are visible.
pub fn previous_array_iteration_index(target: &Value, end: usize, sparse_scan: bool) -> JsResult<Option<usize>> {
    if end == 0 {
        return Ok(None);
    }
    if !sparse_scan {
        return Ok(Some(end - 1));
    }

    let mut previous = None;
    let mut current = target.clone();
    while !matches!(current, Value::Null) {
        if !matches!(current, Value::Object(_) | Value::Error(_) | Value::Function(_) | Value::Array(_)) {
            // A proxy can report a property even when it does not enumerate that key.
            return Ok(Some(end - 1));
        }
        if let Value::Array(array) = &current
            && end <= array.0.elements.borrow().len()
        {
            return Ok(Some(end - 1));
        }
        for key in collect_own_property_keys(&current, true)? {
            if let Value::Text(text) = key
                && let Some(index) = array_like_index(&text)
                && index < end
            {
                previous = previous.max(Some(index));
            }
        }
        current = lookup_prototype(&current)?;
    }
    Ok(previous)
}

pub fn array_like_index(key: &[u16]) -> Option<usize> {
    if key.is_empty() || key.len() > 16 || key.len() > 1 && key[0] == u16::from(b'0') {
        return None;
    }
    let mut index = 0u64;
    for &unit in key {
        let digit = unit.checked_sub(u16::from(b'0')).filter(|&digit| digit <= 9)?;
        index = index * 10 + u64::from(digit);
    }
    usize::try_from(index).ok()
}


pub fn array_join(receiver: Value, separator: Value) -> JsResult<Value> {
    let receiver = object_receiver(receiver)?;
    let length = to_number(&get(&receiver, &Value::static_text(LENGTH_KEY))?)?
        .floor().clamp(0.0, 9_007_199_254_740_991.0) as u64;
    let separator = if matches!(separator, Value::Undefined) {
        Value::static_text(&[44])
    } else {
        to_string(separator)?
    };
    let Value::Text(separator) = separator else { unreachable!() };
    if let Value::Array(array) = &receiver {
        if let ArrayStorage::Packed(values) = &*array.0.elements.borrow()
            && let Some(values) = values.get(..length as usize)
        {
            let mut output = Vec::new();
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.extend_from_slice(&separator);
                }
                Value::Number(*value).primitive_text_into(&mut output)?;
            }
            return Ok(Value::text_vec(output));
        }
        let started = ARRAYS_JOINING.with(|active| {
            let mut active = active.borrow_mut();
            if active.iter().any(|other| other.ptr_eq(array)) {
                return false;
            }
            active.push(array.clone());
            true
        });
        if !started {
            return Ok(Value::static_text(&[]));
        }
        let result = join_elements(&receiver, length, &separator);
        ARRAYS_JOINING.with(|active| active.borrow_mut().pop());
        return result;
    }
    join_elements(&receiver, length, &separator)
}

pub fn join_elements(receiver: &Value, length: u64, separator: &[u16]) -> JsResult<Value> {
    let mut output = Vec::new();
    for index in 0..length {
        if index != 0 {
            output.extend_from_slice(separator);
        }
        let value = get(receiver, &Value::Number(index as f64))?;
        if !matches!(value, Value::Null | Value::Undefined) {
            let Value::Text(text) = to_string(value)? else { unreachable!() };
            output.extend_from_slice(&text);
        }
    }
    Ok(Value::text_vec(output))
}



mod constructor;
mod extra_methods;
mod methods;
mod mutating_methods;
mod storage;

pub use constructor::*;
pub use extra_methods::*;
pub use methods::*;
pub use mutating_methods::*;
pub use storage::*;
