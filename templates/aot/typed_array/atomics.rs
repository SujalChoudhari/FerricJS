use super::*;

pub(super) struct AtomicWaiter {
    pub(super) buffer: ArrayBufferHandle,
    pub(super) offset: usize,
    pub(super) deadline: Option<Instant>,
    pub(super) promise: promise::PromiseHandle,
}

thread_local! {
    pub(super) static ATOMICS_OBJECT: Value = make_atomics_object();
    pub(super) static ATOMIC_WAITERS: RefCell<VecDeque<AtomicWaiter>> = RefCell::default();
}

pub fn atomics_object() -> Value {
    ATOMICS_OBJECT.with(Clone::clone)
}

pub(super) fn atomic_status(status: &str) -> Value {
    Value::Text(js_text(status))
}

pub fn expire_atomic_waiters() -> (bool, Option<Instant>) {
    let now = Instant::now();
    let (mut expired, next_deadline) = ATOMIC_WAITERS.with(|waiters| {
        let mut expired = Vec::new();
        let mut next_deadline = None;
        waiters.borrow_mut().retain(|waiter| {
            if let Some(deadline) = waiter.deadline {
                if deadline <= now {
                    expired.push((deadline, waiter.promise.clone()));
                    return false;
                }
                next_deadline = Some(next_deadline.map_or(deadline, |next: Instant| next.min(deadline)));
            }
            true
        });
        (expired, next_deadline)
    });
    let settled = !expired.is_empty();
    expired.sort_by_key(|(deadline, _)| *deadline);
    for (_, promise) in expired {
        promise::enqueue(move || promise.finish(Ok(atomic_status("timed-out"))));
    }
    (settled, next_deadline)
}

#[derive(Clone, Copy)]
pub(super) enum AtomicAccess {
    Read,
    Write,
    Wait,
    Notify,
}

pub(super) fn validate_atomic_access(args: &[Value], access: AtomicAccess) -> JsResult<(TypedArrayHandle, usize)> {
    use TypedArrayKind::*;
    let array = require_typed_array(&argument(args, 0))?.clone();
    let length = array.validate()?;
    let valid_kind = match access {
        AtomicAccess::Wait | AtomicAccess::Notify => matches!(array.kind, Int32 | BigInt64),
        _ => !matches!(array.kind, Uint8Clamped | Float16 | Float32 | Float64),
    };
    if !valid_kind {
        return Err(type_error("Invalid TypedArray kind for Atomics"));
    }
    if matches!(access, AtomicAccess::Write) {
        check_mutable(&array.buffer)?;
    }
    if matches!(access, AtomicAccess::Wait) && !array.buffer.shared {
        return Err(type_error("Atomics.wait and waitAsync require a SharedArrayBuffer"));
    }
    let index = crate::runtime::to_index(&argument(args, 1))? as usize;
    if index >= length {
        return Err(buffer_range_error("Atomics index out of bounds"));
    }
    Ok((array, index))
}

pub(super) fn read_atomic_element(array: &TypedArrayData, index: usize) -> JsResult<Value> {
    array.read_element(index).ok_or_else(|| type_error("Atomics index is no longer valid"))
}

pub(super) fn atomic_operand(kind: TypedArrayKind, value: Value) -> JsResult<Value> {
    if kind.is_bigint() {
        Ok(Value::BigInt(Rc::new(crate::runtime::to_bigint(value)?)))
    } else {
        let number = to_number(&value)?;
        Ok(Value::Number(if number.is_nan() || number == 0.0 { 0.0 } else { number.trunc() }))
    }
}

pub(super) fn bigint_low_bits(value: &num_bigint::BigInt) -> u64 {
    let magnitude = value.iter_u64_digits().next().unwrap_or(0);
    if value.sign() == num_bigint::Sign::Minus {
        magnitude.wrapping_neg()
    } else {
        magnitude
    }
}

pub(super) fn wrapped_atomic_operand(kind: TypedArrayKind, value: Value) -> JsResult<Value> {
    if kind.is_bigint() {
        let value = crate::runtime::to_bigint(value)?;
        let bits = bigint_low_bits(&value);
        let wrapped = if kind == TypedArrayKind::BigInt64 {
            num_bigint::BigInt::from(bits as i64)
        } else {
            num_bigint::BigInt::from(bits)
        };
        return Ok(Value::BigInt(Rc::new(wrapped)));
    }
    let bits = to_i32(to_number(&value)?);
    let number = match kind {
        TypedArrayKind::Int8 => f64::from(bits as i8),
        TypedArrayKind::Uint8 => f64::from(bits as u8),
        TypedArrayKind::Int16 => f64::from(bits as i16),
        TypedArrayKind::Uint16 => f64::from(bits as u16),
        TypedArrayKind::Uint32 => f64::from(bits as u32),
        _ => f64::from(bits),
    };
    Ok(Value::Number(number))
}

pub(super) fn atomic_wait(args: &[Value], asynchronous: bool) -> JsResult<Value> {
    let (array, index) = validate_atomic_access(args, AtomicAccess::Wait)?;
    let expected = wrapped_atomic_operand(array.kind, argument(args, 2))?;
    let timeout = to_number(&argument(args, 3))?;
    let timeout = if timeout.is_nan() { f64::INFINITY } else { timeout.max(0.0) };
    let actual = read_atomic_element(&array, index)?;
    let status = if !actual.equals(&expected) {
        Some("not-equal")
    } else if timeout == 0.0 {
        Some("timed-out")
    } else {
        None
    };
    let duration = Duration::try_from_secs_f64(timeout / 1000.0).ok();
    if !asynchronous {
        if let Some(status) = status {
            return Ok(atomic_status(status));
        }
        if let Some(duration) = duration {
            std::thread::sleep(duration);
            return Ok(atomic_status("timed-out"));
        }
        loop {
            std::thread::park();
        }
    }

    let (pending, value) = if let Some(status) = status {
        (false, atomic_status(status))
    } else {
        let promise = promise::PromiseHandle::default();
        ATOMIC_WAITERS.with(|waiters| waiters.borrow_mut().push_back(AtomicWaiter {
            buffer: array.buffer.clone(),
            offset: array.byte_offset + index * array.kind.element_size(),
            deadline: duration.and_then(|duration| Instant::now().checked_add(duration)),
            promise: promise.clone(),
        }));
        (true, Value::Promise(promise))
    };
    let result = Value::object();
    if let Value::Object(storage) = &result {
        let mut storage = storage.borrow_mut();
        storage.insert(js_text("async"), Value::Bool(pending));
        storage.insert(js_text("value"), value);
    }
    Ok(result)
}

pub(super) fn atomic_notify(args: &[Value]) -> JsResult<Value> {
    let (array, index) = validate_atomic_access(args, AtomicAccess::Notify)?;
    let mut count = match argument(args, 2) {
        Value::Undefined => usize::MAX,
        count => to_number(&count)?.trunc() as usize,
    };
    if !array.buffer.shared {
        return Ok(Value::Number(0.0));
    }
    expire_atomic_waiters();
    let offset = array.byte_offset + index * array.kind.element_size();
    let notified = ATOMIC_WAITERS.with(|waiters| {
        let mut notified = Vec::new();
        waiters.borrow_mut().retain(|waiter| {
            if count > 0 && waiter.offset == offset && Rc::ptr_eq(&waiter.buffer, &array.buffer) {
                count -= 1;
                notified.push(waiter.promise.clone());
                return false;
            }
            true
        });
        notified
    });
    let count = notified.len();
    for promise in notified {
        promise::enqueue(move || promise.finish(Ok(atomic_status("ok"))));
    }
    Ok(Value::Number(count as f64))
}

pub(super) fn make_atomics_object() -> Value {
    let mut object = ObjectStorage { prototype: Some(object_prototype()), ..Default::default() };
    object.set_to_string_tag("Atomics");
    object.insert_hidden(js_text("load"), Value::compiled_function(false, |_, _, args| {
        let (array, index) = validate_atomic_access(args, AtomicAccess::Read)?;
        read_atomic_element(&array, index)
    }).with_builtin_signature("load", 2));
    object.insert_hidden(js_text("store"), Value::compiled_function(false, |_, _, args| {
        let (array, index) = validate_atomic_access(args, AtomicAccess::Write)?;
        let value = atomic_operand(array.kind, argument(args, 2))?;
        read_atomic_element(&array, index)?;
        array.write_element(index, &value)?;
        Ok(value)
    }).with_builtin_signature("store", 3));
    object.insert_hidden(js_text("exchange"), Value::compiled_function(false, |_, _, args| {
        let (array, index) = validate_atomic_access(args, AtomicAccess::Write)?;
        let value = atomic_operand(array.kind, argument(args, 2))?;
        let old = read_atomic_element(&array, index)?;
        array.write_element(index, &value)?;
        Ok(old)
    }).with_builtin_signature("exchange", 3));
    object.insert_hidden(js_text("compareExchange"), Value::compiled_function(false, |_, _, args| {
        let (array, index) = validate_atomic_access(args, AtomicAccess::Write)?;
        let expected = wrapped_atomic_operand(array.kind, argument(args, 2))?;
        let replacement = atomic_operand(array.kind, argument(args, 3))?;
        let old = read_atomic_element(&array, index)?;
        if old.equals(&expected) {
            array.write_element(index, &replacement)?;
        }
        Ok(old)
    }).with_builtin_signature("compareExchange", 4));
    for (name, op) in [("add", 0), ("sub", 1), ("and", 2), ("or", 3), ("xor", 4)] {
        object.insert_hidden(js_text(name), Value::compiled_function(false, move |_, _, args| {
            let (array, index) = validate_atomic_access(args, AtomicAccess::Write)?;
            let rhs = atomic_operand(array.kind, argument(args, 2))?;
            let old = read_atomic_element(&array, index)?;
            let next = if let (Value::BigInt(a), Value::BigInt(b)) = (&old, &rhs) {
                let result = match op { 0 => &**a + &**b, 1 => &**a - &**b, 2 => &**a & &**b, 3 => &**a | &**b, _ => &**a ^ &**b };
                Value::BigInt(Rc::new(result))
            } else {
                let a = to_i32(to_number(&old)?);
                let b = to_i32(to_number(&rhs)?);
                let result = match op { 0 => a.wrapping_add(b), 1 => a.wrapping_sub(b), 2 => a & b, 3 => a | b, _ => a ^ b };
                Value::Number(f64::from(result))
            };
            array.write_element(index, &next)?;
            Ok(old)
        }).with_builtin_signature(name, 3));
    }
    object.insert_hidden(js_text("isLockFree"), Value::compiled_function(false, |_, _, args| {
        let size = to_number(&argument(args, 0))?;
        Ok(Value::Bool(matches!(size as i64, 1 | 2 | 4 | 8)))
    }).with_builtin_signature("isLockFree", 1));
    for (name, asynchronous) in [("wait", false), ("waitAsync", true)] {
        object.insert_hidden(js_text(name), Value::compiled_function(false, move |_, _, args| {
            atomic_wait(args, asynchronous)
        }).with_builtin_signature(name, 4));
    }
    object.insert_hidden(js_text("notify"), Value::compiled_function(false, |_, _, args| {
        atomic_notify(args)
    }).with_builtin_signature("notify", 3));
    object.insert_hidden(js_text("pause"), Value::compiled_function(false, |_, _, _| Ok(Value::Undefined))
        .with_builtin_signature("pause", 0));
    Value::Object(Rc::new(RefCell::new(object)))
}

