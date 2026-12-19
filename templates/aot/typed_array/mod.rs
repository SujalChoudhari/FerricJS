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
    pub(super) fn in_bounds_len(&self) -> Option<usize> {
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

pub(super) fn clamp_u8(n: f64) -> u8 {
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

pub(super) fn f16_bits_to_f64(bits: u16) -> f64 {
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

pub(super) fn f64_to_f16_bits(v: f64) -> u16 {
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

pub(super) fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

pub(super) fn install_getter(storage: &mut ObjectStorage, name: &str, f: impl Fn(Value) -> JsResult<Value> + 'static) {
    let getter = Value::compiled_function(false, move |receiver, _, _| f(receiver))
        .with_builtin_signature(&format!("get {name}"), 0);
    storage.define_accessor(
        js_text(name),
        Accessor { getter, setter: Value::Undefined },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
}

thread_local! {
    pub(super) static ARRAY_BUFFER_INTRINSICS: (ObjectHandle, Value) = make_array_buffer_intrinsics(false);
    pub(super) static SHARED_ARRAY_BUFFER_INTRINSICS: (ObjectHandle, Value) = make_array_buffer_intrinsics(true);
    pub(super) static TYPED_ARRAY_BASE: (ObjectHandle, Value) = make_typed_array_base();
    pub(super) static DATA_VIEW_INTRINSICS: (ObjectHandle, Value) = make_data_view_intrinsics();
    pub(super) static INT8_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Int8);
    pub(super) static UINT8_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint8);
    pub(super) static UINT8_CLAMPED_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint8Clamped);
    pub(super) static INT16_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Int16);
    pub(super) static UINT16_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint16);
    pub(super) static INT32_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Int32);
    pub(super) static UINT32_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Uint32);
    pub(super) static FLOAT16_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Float16);
    pub(super) static FLOAT32_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Float32);
    pub(super) static FLOAT64_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::Float64);
    pub(super) static BIGINT64_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::BigInt64);
    pub(super) static BIGUINT64_INTRINSICS: (ObjectHandle, Value) = make_typed_array_ctor(TypedArrayKind::BigUint64);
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

mod array_buffer;
mod atomics;
mod data_view;
mod typed_array_ops;

use array_buffer::*;
pub use atomics::*;
use data_view::*;
pub use typed_array_ops::*;
