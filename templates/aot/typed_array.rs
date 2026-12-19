use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

use super::{
    Accessor, ArrayBufferHandle, JsError, JsResult, JsText, ObjectHandle,
    ObjectStorage, PropertyAttributes, SYM_SPECIES, SYM_TO_STRING_TAG, TypedArrayHandle, Value,
    argument, get, get_iterator, object_prototype, promise, to_number,
    to_u32, to_i32,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypedArrayKind {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float16,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}

impl TypedArrayKind {
    pub fn element_size(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 | Self::Float16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Int8 => "Int8Array",
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int16 => "Int16Array",
            Self::Uint16 => "Uint16Array",
            Self::Int32 => "Int32Array",
            Self::Uint32 => "Uint32Array",
            Self::Float16 => "Float16Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
            Self::BigInt64 => "BigInt64Array",
            Self::BigUint64 => "BigUint64Array",
        }
    }

    pub fn is_bigint(self) -> bool {
        matches!(self, Self::BigInt64 | Self::BigUint64)
    }
}

pub struct ArrayBufferData {
    pub bytes: RefCell<Vec<u8>>,
    pub detached: Cell<bool>,
    pub max_byte_length: Option<usize>,
    pub shared: bool,
    pub immutable: bool,
    pub properties: RefCell<ObjectStorage>,
}

impl ArrayBufferData {
    pub fn byte_len(&self) -> usize {
        if self.detached.get() {
            0
        } else {
            self.bytes.borrow().len()
        }
    }
}

pub struct TypedArrayData {
    pub kind: TypedArrayKind,
    pub buffer: ArrayBufferHandle,
    pub byte_offset: usize,
    pub length: Option<usize>,
    pub properties: RefCell<ObjectStorage>,
}

impl TypedArrayData {
    fn in_bounds_len(&self) -> Option<usize> {
        if self.buffer.detached.get() {
            return None;
        }
        let available = self.buffer.byte_len().checked_sub(self.byte_offset)?
            / self.kind.element_size();
        match self.length {
            Some(len) if len > available => None,
            length => Some(length.unwrap_or(available)),
        }
    }

    pub(super) fn validate(&self) -> JsResult<usize> {
        self.in_bounds_len().ok_or_else(|| type_error("TypedArray is detached or out of bounds"))
    }

    pub(super) fn valid_index(&self, index: f64) -> Option<usize> {
        let index = element_index(index);
        (index < self.len()).then_some(index)
    }

    pub fn len(&self) -> usize {
        self.in_bounds_len().unwrap_or(0)
    }

    pub fn byte_len(&self) -> usize {
        self.len() * self.kind.element_size()
    }

    pub fn read_element(&self, index: usize) -> Option<Value> {
        if index >= self.len() || self.buffer.detached.get() {
            return None;
        }
        let offset = self.byte_offset + index * self.kind.element_size();
        let bytes = self.buffer.bytes.borrow();
        if offset + self.kind.element_size() > bytes.len() {
            return None;
        }
        let slice = &bytes[offset..offset + self.kind.element_size()];
        Some(match self.kind {
            TypedArrayKind::Int8 => Value::Number(f64::from(slice[0] as i8)),
            TypedArrayKind::Uint8 | TypedArrayKind::Uint8Clamped => Value::Number(f64::from(slice[0])),
            TypedArrayKind::Int16 => Value::Number(f64::from(i16::from_le_bytes(slice.try_into().unwrap()))),
            TypedArrayKind::Uint16 => Value::Number(f64::from(u16::from_le_bytes(slice.try_into().unwrap()))),
            TypedArrayKind::Int32 => Value::Number(f64::from(i32::from_le_bytes(slice.try_into().unwrap()))),
            TypedArrayKind::Uint32 => Value::Number(f64::from(u32::from_le_bytes(slice.try_into().unwrap()))),
            TypedArrayKind::Float16 => Value::Number(f16_bits_to_f64(u16::from_le_bytes(slice.try_into().unwrap()))),
            TypedArrayKind::Float32 => Value::Number(f64::from(f32::from_le_bytes(slice.try_into().unwrap()))),
            TypedArrayKind::Float64 => Value::Number(f64::from_le_bytes(slice.try_into().unwrap())),
            TypedArrayKind::BigInt64 => Value::BigInt(Rc::new(num_bigint::BigInt::from(i64::from_le_bytes(slice.try_into().unwrap())))),
            TypedArrayKind::BigUint64 => Value::BigInt(Rc::new(num_bigint::BigInt::from(u64::from_le_bytes(slice.try_into().unwrap())))),
        })
    }

    pub fn write_element(&self, index: usize, value: &Value) -> JsResult<()> {
        check_mutable(&self.buffer)?;
        if self.kind.is_bigint() {
            let bi = super::to_bigint(value.clone())?;
            if index >= self.len() || self.buffer.detached.get() {
                return Ok(());
            }
            let offset = self.byte_offset + index * 8;
            let mut bytes = self.buffer.bytes.borrow_mut();
            if offset + 8 > bytes.len() {
                return Ok(());
            }
            bytes[offset..offset + 8].copy_from_slice(&bigint_low_bits(&bi).to_le_bytes());
            return Ok(());
        }
        let n = to_number(value)?;
        if index >= self.len() || self.buffer.detached.get() {
            return Ok(());
        }
        let offset = self.byte_offset + index * self.kind.element_size();
        let mut bytes = self.buffer.bytes.borrow_mut();
        if offset + self.kind.element_size() > bytes.len() {
            return Ok(());
        }
        match self.kind {
            TypedArrayKind::Int8 => bytes[offset] = to_i32(n) as i8 as u8,
            TypedArrayKind::Uint8 => bytes[offset] = to_u32(n) as u8,
            TypedArrayKind::Uint8Clamped => bytes[offset] = clamp_u8(n),
            TypedArrayKind::Int16 => bytes[offset..offset + 2].copy_from_slice(&(to_i32(n) as i16).to_le_bytes()),
            TypedArrayKind::Uint16 => bytes[offset..offset + 2].copy_from_slice(&(to_u32(n) as u16).to_le_bytes()),
            TypedArrayKind::Int32 => bytes[offset..offset + 4].copy_from_slice(&to_i32(n).to_le_bytes()),
            TypedArrayKind::Uint32 => bytes[offset..offset + 4].copy_from_slice(&to_u32(n).to_le_bytes()),
            TypedArrayKind::Float16 => bytes[offset..offset + 2].copy_from_slice(&f64_to_f16_bits(n).to_le_bytes()),
            TypedArrayKind::Float32 => bytes[offset..offset + 4].copy_from_slice(&(n as f32).to_le_bytes()),
            TypedArrayKind::Float64 => bytes[offset..offset + 8].copy_from_slice(&n.to_le_bytes()),
            TypedArrayKind::BigInt64 | TypedArrayKind::BigUint64 => unreachable!(),
        }
        Ok(())
    }
}

pub struct DataViewData {
    pub buffer: ArrayBufferHandle,
    pub byte_offset: usize,
    pub byte_length: Option<usize>,
    pub properties: RefCell<ObjectStorage>,
}

impl DataViewData {
    pub fn is_out_of_bounds(&self) -> bool {
        if self.buffer.detached.get() {
            return true;
        }
        let buf_len = self.buffer.bytes.borrow().len();
        if self.byte_offset > buf_len {
            return true;
        }
        self.byte_length.is_some_and(|l| self.byte_offset + l > buf_len)
    }

    pub fn byte_len(&self) -> usize {
        if self.is_out_of_bounds() {
            return 0;
        }
        let buf_len = self.buffer.bytes.borrow().len();
        self.byte_length.unwrap_or(buf_len - self.byte_offset)
    }
}

fn clamp_u8(n: f64) -> u8 {
    if n.is_nan() || n <= 0.0 {
        0
    } else if n >= 255.0 {
        255
    } else {
        let f = n.floor();
        let diff = n - f;
        if diff > 0.5 {
            (f + 1.0) as u8
        } else if diff < 0.5 {
            f as u8
        } else if (f as u32) % 2 == 1 {
            (f + 1.0) as u8
        } else {
            f as u8
        }
    }
}

fn f16_bits_to_f64(bits: u16) -> f64 {
    let sign = if (bits & 0x8000) != 0 { -1.0 } else { 1.0 };
    let exp = (bits >> 10) & 0x1f;
    let frac = bits & 0x03ff;
    if exp == 0 {
        if frac == 0 { sign * 0.0 } else { sign * f64::from(frac) * 2.0f64.powi(-24) }
    } else if exp == 0x1f {
        if frac == 0 { sign * f64::INFINITY } else { f64::NAN }
    } else {
        sign * (1.0 + f64::from(frac) / 1024.0) * 2.0f64.powi(i32::from(exp) - 15)
    }
}

fn f64_to_f16_bits(v: f64) -> u16 {
    if v.is_nan() { return 0x7e00; }
    let sign = if v.is_sign_negative() { 0x8000u16 } else { 0 };
    let abs = super::f16_round(v).abs();
    if abs == 0.0 { return sign; }
    // Every rounded binary16 value is exactly representable as binary32.
    let f = abs as f32;
    let bits = f.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = bits & 0x7fffff;
    if exp <= 0 {
        if exp < -10 { return sign; }
        let m = (mant | 0x800000) >> (14 - exp);
        sign | (m as u16)
    } else if exp >= 31 {
        sign | 0x7c00
    } else {
        sign | ((exp as u16) << 10) | ((mant >> 13) as u16)
    }
}

fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

fn install_getter(storage: &mut ObjectStorage, name: &str, f: impl Fn(Value) -> JsResult<Value> + 'static) {
    let getter = Value::compiled_function(false, move |receiver, _, _| f(receiver))
        .with_builtin_signature(&format!("get {name}"), 0);
    storage.define_accessor(
        js_text(name),
        Accessor { getter, setter: Value::Undefined },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
}

thread_local! {
    static ARRAY_BUFFER_INTRINSICS: (ObjectHandle, Value) = make_array_buffer_intrinsics(false);
    static SHARED_ARRAY_BUFFER_INTRINSICS: (ObjectHandle, Value) = make_array_buffer_intrinsics(true);
    static TYPED_ARRAY_BASE: (ObjectHandle, Value) = make_typed_array_base();
    static DATA_VIEW_INTRINSICS: (ObjectHandle, Value) = make_data_view_intrinsics();
    static INT8_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Int8);
    static UINT8_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint8);
    static UINT8_CLAMPED_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint8Clamped);
    static INT16_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Int16);
    static UINT16_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint16);
    static INT32_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Int32);
    static UINT32_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint32);
    static FLOAT16_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Float16);
    static FLOAT32_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Float32);
    static FLOAT64_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Float64);
    static BIGINT64_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::BigInt64);
    static BIGUINT64_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::BigUint64);
}

pub fn array_buffer_function() -> Value {
    ARRAY_BUFFER_INTRINSICS.with(|(_, c)| c.clone())
}

pub fn array_buffer_prototype() -> Value {
    ARRAY_BUFFER_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))
}

pub fn shared_array_buffer_function() -> Value {
    SHARED_ARRAY_BUFFER_INTRINSICS.with(|(_, c)| c.clone())
}

pub fn shared_array_buffer_prototype() -> Value {
    SHARED_ARRAY_BUFFER_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))
}

pub fn data_view_function() -> Value {
    DATA_VIEW_INTRINSICS.with(|(_, c)| c.clone())
}

pub fn data_view_prototype() -> Value {
    DATA_VIEW_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))
}

pub fn detach_array_buffer(buf: &Value) -> JsResult<()> {
    let Value::ArrayBuffer(ab) = buf else {
        return Err(JsError::Thrown(Value::error("TypeError", "detachArrayBuffer requires an ArrayBuffer")));
    };
    if ab.shared {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot detach a SharedArrayBuffer")));
    }
    check_mutable(ab)?;
    ab.detached.set(true);
    ab.bytes.take();
    Ok(())
}

pub fn typed_array_function(kind: TypedArrayKind) -> Value {
    match kind {
        TypedArrayKind::Int8 => INT8_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Uint8 => UINT8_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Uint8Clamped => UINT8_CLAMPED_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Int16 => INT16_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Uint16 => UINT16_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Int32 => INT32_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Uint32 => UINT32_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Float16 => FLOAT16_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Float32 => FLOAT32_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::Float64 => FLOAT64_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::BigInt64 => BIGINT64_INTRINSICS.with(|(_, c)| c.clone()),
        TypedArrayKind::BigUint64 => BIGUINT64_INTRINSICS.with(|(_, c)| c.clone()),
    }
}

pub fn typed_array_prototype(kind: TypedArrayKind) -> Value {
    match kind {
        TypedArrayKind::Int8 => INT8_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Uint8 => UINT8_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Uint8Clamped => UINT8_CLAMPED_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Int16 => INT16_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Uint16 => UINT16_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Int32 => INT32_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Uint32 => UINT32_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Float16 => FLOAT16_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Float32 => FLOAT32_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::Float64 => FLOAT64_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::BigInt64 => BIGINT64_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
        TypedArrayKind::BigUint64 => BIGUINT64_INTRINSICS.with(|(p, _)| Value::Object(p.clone())),
    }
}

// The AOT runtime materializes backing stores in memory.
const MAX_BUFFER_BYTES: usize = 256 * 1024 * 1024;

fn buffer_range_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("RangeError", message))
}

fn require_buffer(receiver: &Value, shared: bool) -> JsResult<&ArrayBufferHandle> {
    match receiver {
        Value::ArrayBuffer(buffer) if buffer.shared == shared => Ok(buffer),
        _ => Err(type_error(if shared { "Expected a SharedArrayBuffer" } else { "Expected an ArrayBuffer" })),
    }
}

fn check_attached(buffer: &ArrayBufferData) -> JsResult<()> {
    if buffer.detached.get() {
        return Err(type_error("ArrayBuffer is detached"));
    }
    Ok(())
}

fn check_mutable(buffer: &ArrayBufferData) -> JsResult<()> {
    if buffer.immutable {
        return Err(type_error("ArrayBuffer is immutable"));
    }
    Ok(())
}

fn resize_buffer_bytes(bytes: &mut Vec<u8>, length: usize) -> JsResult<()> {
    if length > MAX_BUFFER_BYTES {
        return Err(buffer_range_error("ArrayBuffer exceeds the allocation limit"));
    }
    bytes.try_reserve_exact(length.saturating_sub(bytes.len()))
        .map_err(|_| buffer_range_error("Unable to allocate ArrayBuffer"))?;
    bytes.resize(length, 0);
    Ok(())
}

fn allocate_buffer(
    length: usize,
    max_byte_length: Option<u64>,
    shared: bool,
    immutable: bool,
    prototype: Value,
) -> JsResult<Value> {
    if max_byte_length.is_some_and(|max| max > MAX_BUFFER_BYTES as u64) {
        return Err(buffer_range_error("ArrayBuffer exceeds the allocation limit"));
    }
    let mut bytes = Vec::new();
    resize_buffer_bytes(&mut bytes, length)?;
    Ok(buffer_from_bytes(bytes, max_byte_length.map(|max| max as usize), shared, immutable, prototype))
}

fn buffer_from_bytes(
    bytes: Vec<u8>,
    max_byte_length: Option<usize>,
    shared: bool,
    immutable: bool,
    prototype: Value,
) -> Value {
    Value::ArrayBuffer(Rc::new(ArrayBufferData {
        bytes: RefCell::new(bytes),
        detached: Cell::new(false),
        max_byte_length,
        shared,
        immutable,
        properties: RefCell::new(ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() }),
    }))
}

fn buffer_slice(receiver: Value, args: &[Value], shared: bool, immutable: bool) -> JsResult<Value> {
    let source = require_buffer(&receiver, shared)?;
    check_attached(source)?;
    let length = source.byte_len();
    let start = super::rel_index(&argument(args, 0), length)?;
    let end = end_index(args, 1, length)?;
    let count = end.saturating_sub(start);
    if immutable {
        check_attached(source)?;
        if source.byte_len() < end {
            return Err(buffer_range_error("ArrayBuffer shrank during sliceToImmutable"));
        }
        let result = allocate_buffer(count, None, false, true, array_buffer_prototype())?;
        if count > 0 {
            require_buffer(&result, false)?.bytes.borrow_mut()
                .copy_from_slice(&source.bytes.borrow()[start..end]);
        }
        return Ok(result);
    }

    let default_ctor = if shared { shared_array_buffer_function() } else { array_buffer_function() };
    let ctor = super::promise::species_constructor(&receiver, default_ctor)?;
    let result = ctor.construct(&[Value::Number(count as f64)])?;
    let target = require_buffer(&result, shared)?;
    check_attached(target)?;
    check_mutable(target)?;
    if Rc::ptr_eq(source, target) || target.byte_len() < count {
        return Err(type_error("Invalid ArrayBuffer slice result"));
    }
    check_attached(source)?;
    let copy_end = end.min(source.byte_len());
    if copy_end > start {
        target.bytes.borrow_mut()[..copy_end - start]
            .copy_from_slice(&source.bytes.borrow()[start..copy_end]);
    }
    Ok(result)
}

fn buffer_transfer(receiver: Value, args: &[Value], preserve_resizability: bool, immutable: bool) -> JsResult<Value> {
    let source = require_buffer(&receiver, false)?;
    let length = match argument(args, 0) {
        Value::Undefined => source.byte_len(),
        length => super::to_index(&length)? as usize,
    };
    check_attached(source)?;
    check_mutable(source)?;
    let max = source.max_byte_length.filter(|_| preserve_resizability);
    if max.is_some_and(|max| length > max) {
        return Err(buffer_range_error("New length exceeds maxByteLength"));
    }
    let prototype = array_buffer_prototype();
    let mut source_bytes = source.bytes.borrow_mut();
    resize_buffer_bytes(&mut source_bytes, length)?;
    let bytes = std::mem::take(&mut *source_bytes);
    source.detached.set(true);
    Ok(buffer_from_bytes(bytes, max, false, immutable, prototype))
}

struct AtomicWaiter {
    buffer: ArrayBufferHandle,
    offset: usize,
    deadline: Option<Instant>,
    promise: promise::PromiseHandle,
}

thread_local! {
    static ATOMICS_OBJECT: Value = make_atomics_object();
    static ATOMIC_WAITERS: RefCell<VecDeque<AtomicWaiter>> = RefCell::default();
}

pub fn atomics_object() -> Value {
    ATOMICS_OBJECT.with(Clone::clone)
}

fn atomic_status(status: &str) -> Value {
    Value::Text(js_text(status))
}

pub(super) fn expire_atomic_waiters() -> (bool, Option<Instant>) {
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
enum AtomicAccess {
    Read,
    Write,
    Wait,
    Notify,
}

fn validate_atomic_access(args: &[Value], access: AtomicAccess) -> JsResult<(TypedArrayHandle, usize)> {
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
    let index = super::to_index(&argument(args, 1))? as usize;
    if index >= length {
        return Err(buffer_range_error("Atomics index out of bounds"));
    }
    Ok((array, index))
}

fn read_atomic_element(array: &TypedArrayData, index: usize) -> JsResult<Value> {
    array.read_element(index).ok_or_else(|| type_error("Atomics index is no longer valid"))
}

fn atomic_operand(kind: TypedArrayKind, value: Value) -> JsResult<Value> {
    if kind.is_bigint() {
        Ok(Value::BigInt(Rc::new(super::to_bigint(value)?)))
    } else {
        let number = to_number(&value)?;
        Ok(Value::Number(if number.is_nan() || number == 0.0 { 0.0 } else { number.trunc() }))
    }
}

fn bigint_low_bits(value: &num_bigint::BigInt) -> u64 {
    let magnitude = value.iter_u64_digits().next().unwrap_or(0);
    if value.sign() == num_bigint::Sign::Minus {
        magnitude.wrapping_neg()
    } else {
        magnitude
    }
}

fn wrapped_atomic_operand(kind: TypedArrayKind, value: Value) -> JsResult<Value> {
    if kind.is_bigint() {
        let value = super::to_bigint(value)?;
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

fn atomic_wait(args: &[Value], asynchronous: bool) -> JsResult<Value> {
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

fn atomic_notify(args: &[Value]) -> JsResult<Value> {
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

fn make_atomics_object() -> Value {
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

fn make_array_buffer_intrinsics(shared: bool) -> (ObjectHandle, Value) {
    let name = if shared { "SharedArrayBuffer" } else { "ArrayBuffer" };
    let mut proto = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    install_getter(&mut proto, "byteLength", move |receiver| {
        Ok(Value::Number(require_buffer(&receiver, shared)?.byte_len() as f64))
    });
    install_getter(&mut proto, "maxByteLength", move |receiver| {
        let buffer = require_buffer(&receiver, shared)?;
        let length = if buffer.detached.get() { 0 } else {
            buffer.max_byte_length.unwrap_or_else(|| buffer.byte_len())
        };
        Ok(Value::Number(length as f64))
    });
    install_getter(&mut proto, if shared { "growable" } else { "resizable" }, move |receiver| {
        Ok(Value::Bool(require_buffer(&receiver, shared)?.max_byte_length.is_some()))
    });
    proto.insert_hidden(
        js_text("slice"),
        Value::compiled_function(false, move |receiver, _, args| buffer_slice(receiver, args, shared, false))
            .with_builtin_signature("slice", 2),
    );
    let resize_name = if shared { "grow" } else { "resize" };
    proto.insert_hidden(
        js_text(resize_name),
        Value::compiled_function(false, move |receiver, _, args| {
            let buffer = require_buffer(&receiver, shared)?;
            let max = buffer.max_byte_length.ok_or_else(|| type_error("ArrayBuffer has fixed length"))?;
            let length = super::to_index(&argument(args, 0))? as usize;
            check_attached(buffer)?;
            if length > max || (shared && length < buffer.byte_len()) {
                return Err(buffer_range_error("Invalid new ArrayBuffer length"));
            }
            resize_buffer_bytes(&mut buffer.bytes.borrow_mut(), length)?;
            Ok(Value::Undefined)
        }).with_builtin_signature(resize_name, 1),
    );
    if !shared {
        install_getter(&mut proto, "detached", |receiver| {
            Ok(Value::Bool(require_buffer(&receiver, false)?.detached.get()))
        });
        install_getter(&mut proto, "immutable", |receiver| {
            Ok(Value::Bool(require_buffer(&receiver, false)?.immutable))
        });
        for (name, preserve, immutable) in [
            ("transfer", true, false),
            ("transferToFixedLength", false, false),
            ("transferToImmutable", false, true),
        ] {
            proto.insert_hidden(js_text(name),
                Value::compiled_function(false, move |receiver, _, args| buffer_transfer(receiver, args, preserve, immutable))
                    .with_builtin_signature(name, 0));
        }
        proto.insert_hidden(js_text("sliceToImmutable"),
            Value::compiled_function(false, |receiver, _, args| buffer_slice(receiver, args, false, true))
                .with_builtin_signature("sliceToImmutable", 2));
    }
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec(name.encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let proto_handle = Rc::new(RefCell::new(proto));

    let mut ctor = Value::compiled_function(true, move |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {name} requires 'new'"))));
        }
        let byte_len = super::to_index(&argument(args, 0))?;
        let max_byte_length = if let Some(opts) = args.get(1).filter(|o| o.is_object()) {
            let max_val = get(opts, &Value::text_vec("maxByteLength".encode_utf16().collect()))?;
            if matches!(max_val, Value::Undefined) {
                None
            } else {
                let max_len = super::to_index(&max_val)?;
                if byte_len > max_len {
                    return Err(JsError::Thrown(Value::error("RangeError", "byteLength exceeds maxByteLength")));
                }
                Some(max_len)
            }
        } else { None };
        let candidate = get(&new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
        let prototype = if candidate.is_object() {
            candidate
        } else if shared {
            shared_array_buffer_prototype()
        } else {
            array_buffer_prototype()
        };
        let byte_len = usize::try_from(byte_len)
            .map_err(|_| buffer_range_error("ArrayBuffer exceeds the allocation limit"))?;
        allocate_buffer(byte_len, max_byte_length, shared, false, prototype)
    }).with_self_allocating_constructor().with_builtin_signature(name, 1);

    if let Value::Function(function) = &mut ctor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(super::PROTOTYPE_KEY),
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
        if !shared {
            props.insert_hidden(
                js_text("isView"),
                Value::compiled_function(false, |_, _, args| {
                    Ok(Value::Bool(matches!(args.first(), Some(Value::TypedArray(_) | Value::DataView(_)))))
                }).with_builtin_signature("isView", 1),
            );
        }
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn type_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("TypeError", message))
}

fn range_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("RangeError", message))
}

fn require_typed_array(value: &Value) -> JsResult<&TypedArrayHandle> {
    match value {
        Value::TypedArray(array) => Ok(array),
        _ => Err(type_error("Expected a TypedArray")),
    }
}

fn typed_array_create(ctor: Value, args: &[Value]) -> JsResult<TypedArrayHandle> {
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

fn typed_array_species_create(
    receiver: &Value,
    kind: TypedArrayKind,
    args: &[Value],
) -> JsResult<TypedArrayHandle> {
    let constructor = get(receiver, &Value::static_text(super::CONSTRUCTOR_KEY))?;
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

fn same_type_array(kind: TypedArrayKind, len: usize) -> JsResult<TypedArrayHandle> {
    typed_array_create(typed_array_function(kind), &[Value::Number(len as f64)])
}

fn end_index(args: &[Value], index: usize, len: usize) -> JsResult<usize> {
    match args.get(index) {
        None | Some(Value::Undefined) => Ok(len),
        Some(value) => super::rel_index(value, len),
    }
}

fn numeric_element(kind: TypedArrayKind, value: Value) -> JsResult<Value> {
    if kind.is_bigint() {
        Ok(Value::BigInt(Rc::new(super::to_bigint(value)?)))
    } else {
        Ok(Value::Number(to_number(&value)?))
    }
}

fn copy_elements(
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

fn typed_array_set(receiver: Value, _: Value, args: &[Value]) -> JsResult<Value> {
    let target = require_typed_array(&receiver)?;
    check_mutable(&target.buffer)?;
    let offset = to_number(&argument(args, 1))?.trunc();
    let offset = if offset.is_nan() { 0.0 } else { offset };
    if offset < 0.0 {
        return Err(range_error("Invalid typed array offset"));
    }
    let target_len = target.validate()?;
    let source = super::object_receiver(argument(args, 0))?;
    let source_len = match &source {
        Value::TypedArray(source) => source.validate()?,
        _ => super::length_of_array_like(&source)?,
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

fn compare_elements(comparator: &Value, a: &Value, b: &Value) -> JsResult<Ordering> {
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

fn sort_elements(values: &mut [Value], scratch: &mut [Value], comparator: &Value) -> JsResult<()> {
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

pub(super) fn element_index(index: f64) -> usize {
    if index.is_sign_positive() && index.fract() == 0.0 {
        index as usize
    } else {
        usize::MAX
    }
}

fn relative_element_index(value: &Value, len: usize) -> JsResult<f64> {
    let index = to_number(value)?.trunc();
    Ok(if index.is_nan() { 0.0 } else if index < 0.0 { len as f64 + index } else { index })
}

fn install_typed_array_methods(proto: &mut ObjectStorage) {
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
        ("entries", super::ArrayIterationKind::Entry),
        ("keys", super::ArrayIterationKind::Key),
        ("values", super::ArrayIterationKind::Value),
    ] {
        install(proto, name, 0, move |receiver, _, _| {
            require_typed_array(&receiver)?.validate()?;
            Ok(super::make_array_iterator_with_kind(receiver, kind))
        });
    }
    let values = proto.get(&js_text("values")).unwrap().clone();
    proto.symbols.get_or_insert_with(Default::default).define_data(
        super::SYM_ITERATOR,
        values,
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.insert_hidden(JsText::Static(super::TOSTRING_KEY), super::ARRAY_TO_STRING.with(Value::clone));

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
                    element.equals(&search) || super::same_value(&element, &search)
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
            value => super::to_string(value)?,
        };
        let Value::Text(separator) = separator else { unreachable!() };
        super::join_elements(&receiver, len as u64, &separator)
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
                let Value::Text(text) = super::to_string(result)? else { unreachable!() };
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
        let start = super::rel_index(&argument(args, 0), len)?;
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
        let start = super::rel_index(&argument(args, 0), len)?;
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
        let start = super::rel_index(&argument(args, 1), len)?;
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
        let target = super::rel_index(&argument(args, 0), len)?;
        let start = super::rel_index(&argument(args, 1), len)?;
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

fn make_typed_array_base() -> (ObjectHandle, Value) {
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
            JsText::Static(super::PROTOTYPE_KEY),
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
            let iter_method = get(&source, &Value::Symbol(super::SYM_ITERATOR))?;
            let values = if !matches!(iter_method, Value::Undefined | Value::Null) {
                let mut iter = get_iterator(&source)?;
                let mut v = Vec::new();
                while let Some(item) = iter.step()? {
                    v.push(item);
                }
                v
            } else {
                let obj = super::object_receiver(source)?;
                let len = super::to_length(&get(&obj, &Value::static_text(super::LENGTH_KEY))?)?;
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
                super::set_property(&target, &Value::Number(k as f64), mapped, true)?;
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
                super::set_property(&target, &Value::Number(k as f64), val.clone(), true)?;
            }
            Ok(target)
        }).with_builtin_signature("of", 0));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_typed_array_ctor(kind: TypedArrayKind) -> (ObjectHandle, Value) {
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

    let mut ctor = Value::Function(Rc::new(super::Callable {
        body: Box::new(move |_, new_target, args| {
            if matches!(new_target, Value::Undefined) {
                return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {} requires 'new'", kind.name()))));
            }
            let first = argument(args, 0);
            let custom_proto = get(&new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
            let proto_val = if custom_proto.is_object() { custom_proto } else { typed_array_prototype(kind) };
            match first {
                Value::ArrayBuffer(buf) => {
                    let offset = super::to_index(&argument(args, 1))?;
                    let elem = kind.element_size();
                    if offset % elem as u64 != 0 {
                        return Err(range_error("Invalid typed array byte offset"));
                    }
                    let length_arg = argument(args, 2);
                    let length = if matches!(length_arg, Value::Undefined) {
                        None
                    } else {
                        Some(super::to_index(&length_arg)?)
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
                    let iter_fn = get(&other, &Value::Symbol(super::SYM_ITERATOR))?;
                    if !matches!(iter_fn, Value::Undefined | Value::Null) {
                        let mut iter = get_iterator(&other)?;
                        while let Some(v) = iter.step()? { items.push(v); }
                    } else {
                        let len = super::to_length(&get(&other, &Value::static_text(super::LENGTH_KEY))?)?;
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
                    let len = super::to_index(&other)? as usize;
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
            JsText::Static(super::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.define_data(
            js_text("BYTES_PER_ELEMENT"),
            Value::Number(kind.element_size() as f64),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_data_view_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    install_getter(&mut proto, "byteLength", |receiver| {
        let Value::DataView(dv) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get DataView.prototype.byteLength requires a DataView")));
        };
        if dv.is_out_of_bounds() {
            return Ok(Value::Number(0.0));
        }
        Ok(Value::Number(dv.byte_len() as f64))
    });
    install_getter(&mut proto, "byteOffset", |receiver| {
        let Value::DataView(dv) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get DataView.prototype.byteOffset requires a DataView")));
        };
        if dv.is_out_of_bounds() {
            return Ok(Value::Number(0.0));
        }
        Ok(Value::Number(dv.byte_offset as f64))
    });
    install_getter(&mut proto, "buffer", |receiver| {
        let Value::DataView(dv) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get DataView.prototype.buffer requires a DataView")));
        };
        Ok(Value::ArrayBuffer(dv.buffer.clone()))
    });
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec("DataView".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );

    fn dv_read(r: Value, args: &[Value], size: usize, name: &str) -> JsResult<(Vec<u8>, bool)> {
        let Value::DataView(dv) = r else {
            return Err(JsError::Thrown(Value::error("TypeError", format!("DataView.prototype.{name} requires a DataView"))));
        };
        let off = super::to_index(&argument(args, 0))? as usize;
        let le = args.get(1).is_some_and(Value::truthy);
        if dv.is_out_of_bounds() {
            return Err(JsError::Thrown(Value::error("TypeError", "DataView is out of bounds of its ArrayBuffer")));
        }
        if off + size > dv.byte_len() {
            return Err(JsError::Thrown(Value::error("RangeError", "Offset is outside the bounds of the DataView")));
        }
        let bytes = dv.buffer.bytes.borrow();
        let start = dv.byte_offset + off;
        Ok((bytes[start..start + size].to_vec(), le))
    }
    fn dv_write(r: Value, args: &[Value], size: usize, name: &str, bytes_out: impl FnOnce(Value, bool) -> JsResult<[u8; 8]>) -> JsResult<Value> {
        let Value::DataView(dv) = r else {
            return Err(JsError::Thrown(Value::error("TypeError", format!("DataView.prototype.{name} requires a DataView"))));
        };
        check_mutable(&dv.buffer)?;
        let off = super::to_index(&argument(args, 0))? as usize;
        let val = argument(args, 1);
        let le = args.get(2).is_some_and(Value::truthy);
        let encoded = bytes_out(val, le)?;
        if dv.is_out_of_bounds() {
            return Err(JsError::Thrown(Value::error("TypeError", "DataView is out of bounds of its ArrayBuffer")));
        }
        if off + size > dv.byte_len() {
            return Err(JsError::Thrown(Value::error("RangeError", "Offset is outside the bounds of the DataView")));
        }
        let mut buf = dv.buffer.bytes.borrow_mut();
        let start = dv.byte_offset + off;
        buf[start..start + size].copy_from_slice(&encoded[..size]);
        Ok(Value::Undefined)
    }

    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    for (name, size, kind) in [
        ("getInt8", 1usize, 0u8), ("getUint8", 1, 1), ("getInt16", 2, 2), ("getUint16", 2, 3),
        ("getInt32", 4, 4), ("getUint32", 4, 5), ("getFloat32", 4, 6), ("getFloat64", 8, 7),
        ("getBigInt64", 8, 8), ("getBigUint64", 8, 9), ("getFloat16", 2, 10),
    ] {
        proto.insert_hidden(js(name), Value::compiled_function(false, move |r, _, args| {
            let (b, le) = dv_read(r, args, size, name)?;
            Ok(match kind {
                0 => Value::Number((b[0] as i8) as f64),
                1 => Value::Number(b[0] as f64),
                2 => Value::Number((if le { i16::from_le_bytes([b[0], b[1]]) } else { i16::from_be_bytes([b[0], b[1]]) }) as f64),
                3 => Value::Number((if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }) as f64),
                4 => Value::Number((if le { i32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { i32::from_be_bytes([b[0], b[1], b[2], b[3]]) }) as f64),
                5 => Value::Number((if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) }) as f64),
                6 => Value::Number((if le { f32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { f32::from_be_bytes([b[0], b[1], b[2], b[3]]) }) as f64),
                7 => Value::Number(if le { f64::from_le_bytes(b.try_into().unwrap()) } else { f64::from_be_bytes(b.try_into().unwrap()) }),
                8 => {
                    let v = if le { i64::from_le_bytes(b.try_into().unwrap()) } else { i64::from_be_bytes(b.try_into().unwrap()) };
                    Value::BigInt(Rc::new(num_bigint::BigInt::from(v)))
                }
                9 => {
                    let v = if le { u64::from_le_bytes(b.try_into().unwrap()) } else { u64::from_be_bytes(b.try_into().unwrap()) };
                    Value::BigInt(Rc::new(num_bigint::BigInt::from(v)))
                }
                _ => Value::Number(f16_bits_to_f64(if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })),
            })
        }).with_builtin_signature(name, 1));
    }
    for (name, size, kind) in [
        ("setInt8", 1usize, 0u8), ("setUint8", 1, 1), ("setInt16", 2, 2), ("setUint16", 2, 3),
        ("setInt32", 4, 4), ("setUint32", 4, 5), ("setFloat32", 4, 6), ("setFloat64", 8, 7),
        ("setBigInt64", 8, 8), ("setBigUint64", 8, 9), ("setFloat16", 2, 10),
    ] {
        proto.insert_hidden(js(name), Value::compiled_function(false, move |r, _, args| {
            dv_write(r, args, size, name, |val, le| {
                let mut out = [0u8; 8];
                match kind {
                    0 | 1 => { out[0] = super::to_i32(super::to_number(&val)?) as u8; }
                    2 | 3 => {
                        let v = super::to_i32(super::to_number(&val)?) as u16;
                        out[..2].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    4 => {
                        let v = super::to_i32(super::to_number(&val)?);
                        out[..4].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    5 => {
                        let v = super::to_u32(super::to_number(&val)?);
                        out[..4].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    6 => {
                        let v = super::to_number(&val)? as f32;
                        out[..4].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    7 => {
                        let v = super::to_number(&val)?;
                        out.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    8 => {
                        let bi = super::to_bigint(val)?;
                        let (_, bytes) = bi.to_bytes_le();
                        let mut v = 0u64;
                        for (i, &b) in bytes.iter().take(8).enumerate() { v |= (b as u64) << (i * 8); }
                        let v = if bi.sign() == num_bigint::Sign::Minus { (v as i64).wrapping_neg() } else { v as i64 };
                        out.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    9 => {
                        let bi = super::to_bigint(val)?;
                        let (_, bytes) = bi.to_bytes_le();
                        let mut v = 0u64;
                        for (i, &b) in bytes.iter().take(8).enumerate() { v |= (b as u64) << (i * 8); }
                        let v = if bi.sign() == num_bigint::Sign::Minus { v.wrapping_neg() } else { v };
                        out.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    _ => {
                        let v = f64_to_f16_bits(super::to_number(&val)?);
                        out[..2].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                }
                Ok(out)
            })
        }).with_builtin_signature(name, 2));
    }
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor DataView requires 'new'")));
        }
        let Value::ArrayBuffer(buf) = argument(args, 0) else {
            return Err(JsError::Thrown(Value::error("TypeError", "First argument to DataView constructor must be an ArrayBuffer")));
        };
        let offset = if args.len() >= 2 && !matches!(args[1], Value::Undefined) {
            super::to_index(&args[1])? as usize
        } else { 0 };
        if buf.detached.get() {
            return Err(JsError::Thrown(Value::error("TypeError", "ArrayBuffer is detached")));
        }
        let buf_len = buf.bytes.borrow().len();
        if offset > buf_len {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid DataView offset")));
        }
        let byte_length = if args.len() >= 3 && !matches!(args[2], Value::Undefined) {
            let l = super::to_index(&args[2])? as usize;
            if offset + l > buf_len {
                return Err(JsError::Thrown(Value::error("RangeError", "Invalid DataView byteLength")));
            }
            Some(l)
        } else { None };
        let custom_proto = get(&new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
        let proto_val = if custom_proto.is_object() { custom_proto } else { data_view_prototype() };
        if buf.detached.get() {
            return Err(JsError::Thrown(Value::error("TypeError", "ArrayBuffer is detached")));
        }
        let buf_len_after = buf.bytes.borrow().len();
        if offset > buf_len_after || byte_length.is_some_and(|l| offset + l > buf_len_after) {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid DataView bounds")));
        }
        Ok(Value::DataView(Rc::new(DataViewData {
            buffer: buf,
            byte_offset: offset,
            byte_length,
            properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
        })))
    }).with_builtin_signature("DataView", 1);
    if let Value::Function(function) = &mut ctor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(super::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}
