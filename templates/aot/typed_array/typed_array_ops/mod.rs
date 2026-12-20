use crate::runtime::*;
use crate::runtime::typed_array::*;


pub(in crate::runtime::typed_array) fn type_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("TypeError", message))
}

pub(in crate::runtime::typed_array) fn range_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("RangeError", message))
}

pub(in crate::runtime::typed_array) fn require_typed_array(value: &Value) -> JsResult<&TypedArrayHandle> {
    match value {
        Value::TypedArray(array) => Ok(array),
        _ => Err(type_error("Expected a TypedArray")),
    }
}

pub(in crate::runtime::typed_array) fn typed_array_create(ctor: Value, args: &[Value]) -> JsResult<TypedArrayHandle> {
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

pub(in crate::runtime::typed_array) fn typed_array_species_create(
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

pub(in crate::runtime::typed_array) fn same_type_array(kind: TypedArrayKind, len: usize) -> JsResult<TypedArrayHandle> {
    typed_array_create(typed_array_function(kind), &[Value::Number(len as f64)])
}

pub(in crate::runtime::typed_array) fn end_index(args: &[Value], index: usize, len: usize) -> JsResult<usize> {
    match args.get(index) {
        None | Some(Value::Undefined) => Ok(len),
        Some(value) => crate::runtime::rel_index(value, len),
    }
}

pub(in crate::runtime::typed_array) fn numeric_element(kind: TypedArrayKind, value: Value) -> JsResult<Value> {
    if kind.is_bigint() {
        Ok(Value::BigInt(Rc::new(crate::runtime::to_bigint(value)?)))
    } else {
        Ok(Value::Number(to_number(&value)?))
    }
}

pub(in crate::runtime::typed_array) fn copy_elements(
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

pub(in crate::runtime::typed_array) fn typed_array_set(receiver: Value, _: Value, args: &[Value]) -> JsResult<Value> {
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

pub(in crate::runtime::typed_array) fn compare_elements(comparator: &Value, a: &Value, b: &Value) -> JsResult<Ordering> {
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

pub(in crate::runtime::typed_array) fn sort_elements(values: &mut [Value], scratch: &mut [Value], comparator: &Value) -> JsResult<()> {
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

pub(in crate::runtime::typed_array) fn relative_element_index(value: &Value, len: usize) -> JsResult<f64> {
    let index = to_number(value)?.trunc();
    Ok(if index.is_nan() { 0.0 } else if index < 0.0 { len as f64 + index } else { index })
}


mod ctors;
mod methods;
pub(in crate::runtime::typed_array) use ctors::*;
use methods::*;
