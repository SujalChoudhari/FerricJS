use std::{cell::{Cell, RefCell}, cmp::Ordering, rc::Rc};

use super::{
    JsError, JsResult, JsText, ObjectHandle, ObjectStorage, PropertyAttributes,
    SYM_ASYNC_DISPOSE, SYM_ASYNC_ITERATOR, SYM_DISPOSE, SYM_ITERATOR, SYM_TO_STRING_TAG, Value,
    argument, get, get_iterator, object_prototype, promise, to_number,
};

pub(super) fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

pub(super) fn array_sort_comparator(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Undefined) || value.is_callable() {
        Ok(value)
    } else {
        Err(JsError::Thrown(Value::error("TypeError", "sort comparator must be callable")))
    }
}

pub(super) fn compare_array_items(a: &Value, b: &Value, comparator: &Value) -> JsResult<Ordering> {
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

pub(super) struct IteratorHelper {
    pub(super) next: RefCell<Box<dyn FnMut() -> JsResult<Value>>>,
    pub(super) close: RefCell<Box<dyn FnMut() -> JsResult<Value>>>,
    pub(super) started: Cell<bool>,
    pub(super) running: Cell<bool>,
    pub(super) finished: Cell<bool>,
}

pub(super) fn make_iterator_helper(
    next: Box<dyn FnMut() -> JsResult<Value>>,
    close: Box<dyn FnMut() -> JsResult<Value>>,
) -> JsResult<Value> {
    let helper = super::object_create(ITERATOR_HELPER_PROTOTYPE.with(Clone::clone))?;
    if let Value::Object(storage) = &helper {
        storage.borrow_mut().iterator_helper = Some(Rc::new(IteratorHelper {
            next: RefCell::new(next),
            close: RefCell::new(close),
            started: Cell::new(false),
            running: Cell::new(false),
            finished: Cell::new(false),
        }));
    }
    Ok(helper)
}

pub(super) fn make_iterator_helper_prototype() -> Value {
    let prototype = tagged_iterator_prototype("Iterator Helper");
    if let Value::Object(storage) = &prototype {
        let mut storage = storage.borrow_mut();
        for (name, close) in [("next", false), ("return", true)] {
            storage.insert_hidden(js_text(name), Value::compiled_function(false, move |receiver, _, _| {
                let state = match receiver {
                    Value::Object(object) => object.borrow().iterator_helper.clone(),
                    _ => None,
                }.ok_or_else(|| iterator_type_error("Expected an iterator helper"))?;
                if state.running.get() {
                    return Err(iterator_type_error("Iterator helper is already running"));
                }

                let result = if state.finished.get() {
                    Ok(super::iter_result(Value::Undefined, true))
                } else if close {
                    state.finished.set(true);
                    if state.started.get() {
                        state.running.set(true);
                        let res = (state.close.borrow_mut())();
                        state.running.set(false);
                        res
                    } else {
                        (state.close.borrow_mut())()
                    }
                } else {
                    state.started.set(true);
                    state.running.set(true);
                    let res = (state.next.borrow_mut())();
                    if res.is_err() {
                        state.finished.set(true);
                    }
                    state.running.set(false);
                    res
                };
                result
            }).with_builtin_signature(name, 0));
        }
    }
    prototype
}

pub(super) fn iterator_type_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("TypeError", message))
}

pub(super) fn get_iterator_flattenable(obj: &Value, allow_strings: bool) -> JsResult<super::IteratorRecord> {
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
    super::get_iterator_from_method(obj, method)
}

thread_local! {
    pub(super) static ASYNC_ITERATOR_PROTOTYPE: Value = make_async_iterator_prototype();
    pub(super) static WRAP_FOR_VALID_ITERATOR_PROTOTYPE: Value = make_wrap_for_valid_iterator_prototype();
    pub(super) static ITERATOR_HELPER_PROTOTYPE: Value = make_iterator_helper_prototype();
    pub(super) static ITERATOR_INTRINSICS: (ObjectHandle, Value) = make_iterator_intrinsics();
    pub(super) static DISPOSABLE_STACK_INTRINSICS: (ObjectHandle, Value) = make_disposable_stack_intrinsics(false);
    pub(super) static ASYNC_DISPOSABLE_STACK_INTRINSICS: (ObjectHandle, Value) = make_disposable_stack_intrinsics(true);
}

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


mod disposable;
mod iterator_helpers;

pub use disposable::*;
use iterator_helpers::*;
