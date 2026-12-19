use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use super::{
    Accessor, ArrayData, JsError, JsResult, JsText, ObjectHandle, ObjectStorage,
    PropertyAttributes, ProxyData, SYM_ITERATOR, SYM_SPECIES, SYM_TO_STRING_TAG, Value,
    argument, gc, get_iterator, iter_result, object_prototype, promise,
    typed_array::ArrayBufferData,
};

pub struct MapData {
    pub entries: Vec<(Value, Value)>,
    pub properties: RefCell<ObjectStorage>,
}

pub struct SetData {
    pub entries: Vec<Value>,
    pub properties: RefCell<ObjectStorage>,
}

#[derive(Clone)]
pub enum WeakTarget {
    Error(Weak<RefCell<ObjectStorage>>),
    RegExp(Weak<super::regexp::RegExpData>),
    Date(Weak<super::date::DateData>),
    WeakSet(Weak<RefCell<WeakSetData>>),
    WeakMap(Weak<RefCell<WeakMapData>>),
    WeakRef(Weak<WeakRefData>),
    FinalizationRegistry(Weak<FinalizationRegistryData>),
    Namespace(Weak<Vec<(JsText, super::Binding)>>),
    Temporal(Weak<super::temporal::TemporalData>),
    Symbol(u64),
    Object(Weak<RefCell<ObjectStorage>>),
    Array(Weak<ArrayData>),
    Callable(Weak<super::Callable>),
    Proxy(Weak<ProxyData>),
    Promise(Weak<promise::PromiseInner>),
    ArrayBuffer(Weak<ArrayBufferData>),
    TypedArray(Weak<TypedArrayDataAlias>),
    DataView(Weak<super::typed_array::DataViewData>),
    Map(Weak<RefCell<MapData>>),
    Set(Weak<RefCell<SetData>>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WeakTargetId {
    Symbol(u64),
    Object(usize),
}

pub(super) type TypedArrayDataAlias = super::typed_array::TypedArrayData;

impl WeakTarget {
    pub fn from_value(value: &Value) -> JsResult<Self> {
        match value {
            Value::Symbol(id) if !super::is_registered_symbol(*id) => Ok(Self::Symbol(*id)),
            Value::Object(o) => Ok(Self::Object(Rc::downgrade(o))),
            Value::Error(target) => Ok(Self::Error(Rc::downgrade(target))),
            Value::RegExp(target) => Ok(Self::RegExp(Rc::downgrade(target))),
            Value::Date(target) => Ok(Self::Date(Rc::downgrade(target))),
            Value::WeakSet(target) => Ok(Self::WeakSet(Rc::downgrade(target))),
            Value::WeakMap(target) => Ok(Self::WeakMap(Rc::downgrade(target))),
            Value::WeakRef(target) => Ok(Self::WeakRef(Rc::downgrade(target))),
            Value::FinalizationRegistry(target) => Ok(Self::FinalizationRegistry(Rc::downgrade(target))),
            Value::Namespace(target) => Ok(Self::Namespace(Rc::downgrade(target))),
            Value::Temporal(target) => Ok(Self::Temporal(Rc::downgrade(target))),
            Value::Array(a) => Ok(Self::Array(Rc::downgrade(&a.0))),
            Value::Function(f) => Ok(Self::Callable(Rc::downgrade(f))),
            Value::Proxy(p) => Ok(Self::Proxy(Rc::downgrade(p))),
            Value::Promise(p) => Ok(Self::Promise(Rc::downgrade(&p.0))),
            Value::ArrayBuffer(b) => Ok(Self::ArrayBuffer(Rc::downgrade(b))),
            Value::TypedArray(t) => Ok(Self::TypedArray(Rc::downgrade(t))),
            Value::DataView(d) => Ok(Self::DataView(Rc::downgrade(d))),
            Value::Map(m) => Ok(Self::Map(Rc::downgrade(m))),
            Value::Set(s) => Ok(Self::Set(Rc::downgrade(s))),
            _ => Err(JsError::Thrown(Value::error("TypeError", "Invalid value used as weak target"))),
        }
    }

    pub(super) fn identity(&self) -> WeakTargetId {
        let address = match self {
            Self::Symbol(id) => return WeakTargetId::Symbol(*id),
            Self::Object(w) => w.as_ptr() as usize,
            Self::Error(w) => w.as_ptr() as usize,
            Self::RegExp(w) => w.as_ptr() as usize,
            Self::Date(w) => w.as_ptr() as usize,
            Self::WeakSet(w) => w.as_ptr() as usize,
            Self::WeakMap(w) => w.as_ptr() as usize,
            Self::WeakRef(w) => w.as_ptr() as usize,
            Self::FinalizationRegistry(w) => w.as_ptr() as usize,
            Self::Namespace(w) => w.as_ptr() as usize,
            Self::Temporal(w) => w.as_ptr() as usize,
            Self::Array(w) => w.as_ptr() as usize,
            Self::Callable(w) => w.as_ptr() as usize,
            Self::Proxy(w) => w.as_ptr() as usize,
            Self::Promise(w) => w.as_ptr() as usize,
            Self::ArrayBuffer(w) => w.as_ptr() as usize,
            Self::TypedArray(w) => w.as_ptr() as usize,
            Self::DataView(w) => w.as_ptr() as usize,
            Self::Map(w) => w.as_ptr() as usize,
            Self::Set(w) => w.as_ptr() as usize,
        };
        WeakTargetId::Object(address)
    }

    pub fn is_alive(&self) -> bool {
        match self {
            Self::Symbol(_) => true,
            Self::Object(w) => w.strong_count() > 0,
            Self::Error(w) => w.strong_count() > 0,
            Self::RegExp(w) => w.strong_count() > 0,
            Self::Date(w) => w.strong_count() > 0,
            Self::WeakSet(w) => w.strong_count() > 0,
            Self::WeakMap(w) => w.strong_count() > 0,
            Self::WeakRef(w) => w.strong_count() > 0,
            Self::FinalizationRegistry(w) => w.strong_count() > 0,
            Self::Namespace(w) => w.strong_count() > 0,
            Self::Temporal(w) => w.strong_count() > 0,
            Self::Array(w) => w.strong_count() > 0,
            Self::Callable(w) => w.strong_count() > 0,
            Self::Proxy(w) => w.strong_count() > 0,
            Self::Promise(w) => w.strong_count() > 0,
            Self::ArrayBuffer(w) => w.strong_count() > 0,
            Self::TypedArray(w) => w.strong_count() > 0,
            Self::DataView(w) => w.strong_count() > 0,
            Self::Map(w) => w.strong_count() > 0,
            Self::Set(w) => w.strong_count() > 0,
        }
    }

    pub fn upgrade(&self) -> Option<Value> {
        match self {
            Self::Symbol(id) => Some(Value::Symbol(*id)),
            Self::Object(w) => w.upgrade().map(Value::Object),
            Self::Error(w) => w.upgrade().map(Value::Error),
            Self::RegExp(w) => w.upgrade().map(Value::RegExp),
            Self::Date(w) => w.upgrade().map(Value::Date),
            Self::WeakSet(w) => w.upgrade().map(Value::WeakSet),
            Self::WeakMap(w) => w.upgrade().map(Value::WeakMap),
            Self::WeakRef(w) => w.upgrade().map(Value::WeakRef),
            Self::FinalizationRegistry(w) => w.upgrade().map(Value::FinalizationRegistry),
            Self::Namespace(w) => w.upgrade().map(Value::Namespace),
            Self::Temporal(w) => w.upgrade().map(Value::Temporal),
            Self::Array(w) => w.upgrade().map(|a| Value::Array(super::ArrayHandle(a))),
            Self::Callable(w) => w.upgrade().map(Value::Function),
            Self::Proxy(w) => w.upgrade().map(Value::Proxy),
            Self::Promise(w) => w.upgrade().map(|p| Value::Promise(promise::PromiseHandle(p))),
            Self::ArrayBuffer(w) => w.upgrade().map(Value::ArrayBuffer),
            Self::TypedArray(w) => w.upgrade().map(Value::TypedArray),
            Self::DataView(w) => w.upgrade().map(Value::DataView),
            Self::Map(w) => w.upgrade().map(Value::Map),
            Self::Set(w) => w.upgrade().map(Value::Set),
        }
    }
}

pub struct WeakMapData {
    pub entries: Vec<(WeakTarget, Value)>,
    pub properties: RefCell<ObjectStorage>,
}

pub struct WeakSetData {
    pub entries: Vec<WeakTarget>,
    pub properties: RefCell<ObjectStorage>,
}

pub struct WeakRefData {
    pub target: WeakTarget,
    pub properties: RefCell<ObjectStorage>,
}

pub(super) struct FinalizerEntry {
    pub(super) target: WeakTarget,
    pub(super) held_value: Value,
    pub(super) unregister_token: Option<WeakTargetId>,
}

pub struct FinalizationRegistryData {
    pub(super) callback: Value,
    pub(super) entries: RefCell<Vec<FinalizerEntry>>,
    pub properties: RefCell<ObjectStorage>,
}

pub(super) fn same_value_zero(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || (x.is_nan() && y.is_nan()),
        _ => a.equals(b),
    }
}

pub(super) fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

thread_local! {
    pub(super) static MAP_INTRINSICS: (ObjectHandle, Value) = make_map_intrinsics();
    pub(super) static SET_INTRINSICS: (ObjectHandle, Value) = make_set_intrinsics();
    pub(super) static WEAKMAP_INTRINSICS: (ObjectHandle, Value) = make_weakmap_intrinsics();
    pub(super) static WEAKSET_INTRINSICS: (ObjectHandle, Value) = make_weakset_intrinsics();
    pub(super) static WEAKREF_INTRINSICS: (ObjectHandle, Value) = make_weakref_intrinsics();
    pub(super) static FINALIZATION_INTRINSICS: (ObjectHandle, Value) = make_finalization_intrinsics();
}

pub fn map_function() -> Value { MAP_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn map_prototype() -> Value { MAP_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn set_function() -> Value { SET_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn set_prototype() -> Value { SET_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn weakmap_function() -> Value { WEAKMAP_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn weakmap_prototype() -> Value { WEAKMAP_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn weakset_function() -> Value { WEAKSET_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn weakset_prototype() -> Value { WEAKSET_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn weakref_function() -> Value { WEAKREF_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn weakref_prototype() -> Value { WEAKREF_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }
pub fn finalization_registry_function() -> Value { FINALIZATION_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn finalization_registry_prototype() -> Value { FINALIZATION_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }

thread_local! {
    pub(super) static MAP_ITERATOR_PROTOTYPE: Value = super::extras::tagged_iterator_prototype("Map Iterator");
    pub(super) static SET_ITERATOR_PROTOTYPE: Value = super::extras::tagged_iterator_prototype("Set Iterator");
}


mod map;
mod set;
mod weak;

use map::*;
use set::*;
use weak::*;
