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
enum WeakTargetId {
    Symbol(u64),
    Object(usize),
}

type TypedArrayDataAlias = super::typed_array::TypedArrayData;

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

    fn identity(&self) -> WeakTargetId {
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

struct FinalizerEntry {
    target: WeakTarget,
    held_value: Value,
    unregister_token: Option<WeakTargetId>,
}

pub struct FinalizationRegistryData {
    callback: Value,
    entries: RefCell<Vec<FinalizerEntry>>,
    pub properties: RefCell<ObjectStorage>,
}

fn same_value_zero(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || (x.is_nan() && y.is_nan()),
        _ => a.equals(b),
    }
}

fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

thread_local! {
    static MAP_INTRINSICS: (ObjectHandle, Value) = make_map_intrinsics();
    static SET_INTRINSICS: (ObjectHandle, Value) = make_set_intrinsics();
    static WEAKMAP_INTRINSICS: (ObjectHandle, Value) = make_weakmap_intrinsics();
    static WEAKSET_INTRINSICS: (ObjectHandle, Value) = make_weakset_intrinsics();
    static WEAKREF_INTRINSICS: (ObjectHandle, Value) = make_weakref_intrinsics();
    static FINALIZATION_INTRINSICS: (ObjectHandle, Value) = make_finalization_intrinsics();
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
    static MAP_ITERATOR_PROTOTYPE: Value = super::extras::tagged_iterator_prototype("Map Iterator");
    static SET_ITERATOR_PROTOTYPE: Value = super::extras::tagged_iterator_prototype("Set Iterator");
}

fn make_map_iterator(map: Rc<RefCell<MapData>>, kind: u8) -> Value {
    let idx = Rc::new(std::cell::Cell::new(0usize));
    let iter = Value::object();
    let next = Value::compiled_function(false, move |_, _, _| {
        let i = idx.get();
        let entries = map.borrow().entries.clone();
        if i >= entries.len() {
            return Ok(iter_result(Value::Undefined, true));
        }
        idx.set(i + 1);
        let (k, v) = &entries[i];
        let out = match kind {
            0 => k.clone(),
            1 => v.clone(),
            _ => Value::array(vec![k.clone(), v.clone()]),
        };
        Ok(iter_result(out, false))
    }).with_builtin_signature("next", 0);
    if let Value::Object(s) = &iter {
        let mut s = s.borrow_mut();
        s.prototype = Some(MAP_ITERATOR_PROTOTYPE.with(Clone::clone));
        s.insert_hidden(js_text("next"), next);
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |r, _, _| Ok(r)),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
    }
    iter
}

fn make_set_iterator(set: Rc<RefCell<SetData>>, kind: u8) -> Value {
    let idx = Rc::new(std::cell::Cell::new(0usize));
    let iter = Value::object();
    let next = Value::compiled_function(false, move |_, _, _| {
        let i = idx.get();
        let entries = set.borrow().entries.clone();
        if i >= entries.len() {
            return Ok(iter_result(Value::Undefined, true));
        }
        idx.set(i + 1);
        let v = &entries[i];
        let out = if kind == 2 { Value::array(vec![v.clone(), v.clone()]) } else { v.clone() };
        Ok(iter_result(out, false))
    }).with_builtin_signature("next", 0);
    if let Value::Object(s) = &iter {
        let mut s = s.borrow_mut();
        s.prototype = Some(SET_ITERATOR_PROTOTYPE.with(Clone::clone));
        s.insert_hidden(js_text("next"), next);
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |r, _, _| Ok(r)),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
    }
    iter
}

fn make_map_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.define_accessor(
        js_text("size"),
        Accessor {
            getter: Value::compiled_function(false, |r, _, _| {
                let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "get Map.prototype.size requires a Map"))); };
                Ok(Value::Number(m.borrow().entries.len() as f64))
            }),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("get"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.get requires a Map"))); };
        let key = argument(args, 0);
        Ok(m.borrow().entries.iter().find(|(k, _)| same_value_zero(k, &key)).map_or(Value::Undefined, |(_, v)| v.clone()))
    }).with_builtin_signature("get", 1));
    proto.insert_hidden(js_text("set"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.set requires a Map"))); };
        let mut key = argument(args, 0);
        if let Value::Number(n) = key && n == 0.0 { key = Value::Number(0.0); }
        let val = argument(args, 1);
        let mut map = m.borrow_mut();
        if let Some(slot) = map.entries.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
            slot.1 = val;
        } else {
            map.entries.push((key, val));
        }
        drop(map);
        Ok(r)
    }).with_builtin_signature("set", 2));
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.has requires a Map"))); };
        let key = argument(args, 0);
        Ok(Value::Bool(m.borrow().entries.iter().any(|(k, _)| same_value_zero(k, &key))))
    }).with_builtin_signature("has", 1));
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.delete requires a Map"))); };
        let key = argument(args, 0);
        let mut map = m.borrow_mut();
        if let Some(pos) = map.entries.iter().position(|(k, _)| same_value_zero(k, &key)) {
            map.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.insert_hidden(js_text("clear"), Value::compiled_function(false, |r, _, _| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.clear requires a Map"))); };
        m.borrow_mut().entries.clear();
        Ok(Value::Undefined)
    }).with_builtin_signature("clear", 0));
    proto.insert_hidden(js_text("getOrInsert"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.getOrInsert requires a Map"))); };
        let mut key = argument(args, 0);
        if let Value::Number(n) = key && n == 0.0 { key = Value::Number(0.0); }
        let val = argument(args, 1);
        let mut map = m.borrow_mut();
        if let Some((_, existing)) = map.entries.iter().find(|(k, _)| same_value_zero(k, &key)) {
            return Ok(existing.clone());
        }
        map.entries.push((key, val.clone()));
        Ok(val)
    }).with_builtin_signature("getOrInsert", 2));
    proto.insert_hidden(js_text("getOrInsertComputed"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.getOrInsertComputed requires a Map"))); };
        let cb = argument(args, 1);
        if !cb.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "getOrInsertComputed callback must be callable")));
        }
        let mut key = argument(args, 0);
        if let Value::Number(n) = key && n == 0.0 { key = Value::Number(0.0); }
        if let Some((_, existing)) = m.borrow().entries.iter().find(|(k, _)| same_value_zero(k, &key)) {
            return Ok(existing.clone());
        }
        let val = cb.call(&[key.clone()])?;
        let mut map = m.borrow_mut();
        if let Some(slot) = map.entries.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
            slot.1 = val.clone();
        } else {
            map.entries.push((key, val.clone()));
        }
        Ok(val)
    }).with_builtin_signature("getOrInsertComputed", 2));
    proto.insert_hidden(js_text("forEach"), Value::compiled_function(false, |r, _, args| {
        let Value::Map(m) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.forEach requires a Map"))); };
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "forEach callback is not callable"))); }
        let this_arg = argument(args, 1);
        let entries = m.borrow().entries.clone();
        for (k, v) in entries {
            cb.clone().call_with_receiver(this_arg.clone(), &[v, k, r.clone()])?;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("forEach", 1));
    for (name, kind) in [("keys", 0u8), ("values", 1), ("entries", 2)] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let Value::Map(m) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Map iterator requires a Map"))); };
            Ok(make_map_iterator(m, kind))
        }).with_builtin_signature(name, 0));
    }
    let entries_fn = proto.get(&"entries".encode_utf16().collect::<Vec<_>>()).unwrap().clone();
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_ITERATOR, entries_fn, PropertyAttributes { writable: true, enumerable: false, configurable: true });
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("Map".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor Map requires 'new'")));
        }
        let nt_proto = super::get(&new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
        let proto = if nt_proto.is_object() { nt_proto } else { map_prototype() };
        let map = Rc::new(RefCell::new(MapData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
        }));
        gc::register_map(&map);
        let map_val = Value::Map(map.clone());
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = super::get(&map_val, &Value::text_vec("set".encode_utf16().collect()))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.prototype.set is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(item) = iter.step()? {
                if !item.is_object() {
                    let _ = iter.close();
                    return Err(JsError::Thrown(Value::error("TypeError", "Iterator value is not an entry object")));
                }
                let k = match super::get(&item, &Value::Number(0.0)) {
                    Ok(k) => k,
                    Err(e) => { let _ = iter.close(); return Err(e); }
                };
                let v = match super::get(&item, &Value::Number(1.0)) {
                    Ok(v) => v,
                    Err(e) => { let _ = iter.close(); return Err(e); }
                };
                if let Err(e) = adder.clone().call_with_receiver(map_val.clone(), &[k, v]) {
                    let _ = iter.close();
                    return Err(e);
                }
            }
        }
        Ok(map_val)
    }).with_builtin_signature("Map", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.symbols.get_or_insert_with(Default::default).define_accessor(
            SYM_SPECIES,
            Accessor {
                getter: Value::compiled_function(false, |r, _, _| Ok(r)).with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_set_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.define_accessor(
        js_text("size"),
        Accessor {
            getter: Value::compiled_function(false, |r, _, _| {
                let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "get Set.prototype.size requires a Set"))); };
                Ok(Value::Number(s.borrow().entries.len() as f64))
            }),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.add requires a Set"))); };
        let mut val = argument(args, 0);
        if let Value::Number(n) = val && n == 0.0 { val = Value::Number(0.0); }
        let mut set = s.borrow_mut();
        if !set.entries.iter().any(|v| same_value_zero(v, &val)) {
            set.entries.push(val);
        }
        drop(set);
        Ok(r)
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.has requires a Set"))); };
        let val = argument(args, 0);
        Ok(Value::Bool(s.borrow().entries.iter().any(|v| same_value_zero(v, &val))))
    }).with_builtin_signature("has", 1));
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.delete requires a Set"))); };
        let val = argument(args, 0);
        let mut set = s.borrow_mut();
        if let Some(pos) = set.entries.iter().position(|v| same_value_zero(v, &val)) {
            set.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.insert_hidden(js_text("clear"), Value::compiled_function(false, |r, _, _| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.clear requires a Set"))); };
        s.borrow_mut().entries.clear();
        Ok(Value::Undefined)
    }).with_builtin_signature("clear", 0));
    proto.insert_hidden(js_text("forEach"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.forEach requires a Set"))); };
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "forEach callback is not callable"))); }
        let this_arg = argument(args, 1);
        let entries = s.borrow().entries.clone();
        for v in entries {
            cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), v, r.clone()])?;
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("forEach", 1));
    for (name, kind) in [("keys", 0u8), ("values", 1), ("entries", 2)] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, _| {
            let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set iterator requires a Set"))); };
            Ok(make_set_iterator(s, kind))
        }).with_builtin_signature(name, 0));
    }
    let values_fn = proto.get(&"values".encode_utf16().collect::<Vec<_>>()).unwrap().clone();
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_ITERATOR, values_fn, PropertyAttributes { writable: true, enumerable: false, configurable: true });
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("Set".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });

    struct SetRecord {
        set: Value,
        size: f64,
        has: Value,
        keys: Value,
    }
    fn get_set_record(obj: Value) -> JsResult<SetRecord> {
        if !obj.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Argument must be an object")));
        }
        let raw_size = super::get(&obj, &Value::text_vec("size".encode_utf16().collect()))?;
        let num_size = super::to_number(&raw_size)?;
        if num_size.is_nan() {
            return Err(JsError::Thrown(Value::error("TypeError", "size is NaN")));
        }
        let size = num_size.trunc();
        if size < 0.0 {
            return Err(JsError::Thrown(Value::error("RangeError", "size cannot be negative")));
        }
        let has = super::get(&obj, &Value::text_vec("has".encode_utf16().collect()))?;
        if !has.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "has must be callable")));
        }
        let keys = super::get(&obj, &Value::text_vec("keys".encode_utf16().collect()))?;
        if !keys.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "keys must be callable")));
        }
        Ok(SetRecord { set: obj, size, has, keys })
    }
    fn get_keys_iter(rec: &SetRecord) -> JsResult<super::IteratorRecord> {
        let iter = rec.keys.clone().call_with_receiver(rec.set.clone(), &[])?;
        if !iter.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "keys() must return an object")));
        }
        let next = super::get(&iter, &Value::text_vec("next".encode_utf16().collect()))?;
        Ok(super::IteratorRecord::from_parts(iter, next))
    }
    fn make_set_from_vec(entries: Vec<Value>) -> Value {
        let set = Rc::new(RefCell::new(SetData {
            entries,
            properties: RefCell::new(ObjectStorage { prototype: Some(set_prototype()), ..ObjectStorage::default() }),
        }));
        gc::register_set(&set);
        Value::Set(set)
    }

    proto.insert_hidden(js_text("union"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.union requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let mut iter = get_keys_iter(&rec)?;
        let mut out = s.borrow().entries.clone();
        while let Some(v) = iter.step()? {
            if !out.iter().any(|ev| same_value_zero(ev, &v)) {
                out.push(v);
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("union", 1));

    proto.insert_hidden(js_text("intersection"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.intersection requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let this_entries = s.borrow().entries.clone();
        let mut out = Vec::new();
        if (this_entries.len() as f64) <= rec.size {
            for e in this_entries {
                if rec.has.clone().call_with_receiver(rec.set.clone(), &[e.clone()])?.truthy()
                    && !out.iter().any(|ev| same_value_zero(ev, &e))
                {
                    out.push(e);
                }
            }
        } else {
            let mut iter = get_keys_iter(&rec)?;
            while let Some(v) = iter.step()? {
                if s.borrow().entries.iter().any(|ev| same_value_zero(ev, &v))
                    && !out.iter().any(|ev| same_value_zero(ev, &v))
                {
                    out.push(v);
                }
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("intersection", 1));

    proto.insert_hidden(js_text("difference"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.difference requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let mut out = s.borrow().entries.clone();
        if (out.len() as f64) <= rec.size {
            let mut kept = Vec::new();
            for e in out {
                if !rec.has.clone().call_with_receiver(rec.set.clone(), &[e.clone()])?.truthy() {
                    kept.push(e);
                }
            }
            out = kept;
        } else {
            let mut iter = get_keys_iter(&rec)?;
            while let Some(v) = iter.step()? {
                out.retain(|ev| !same_value_zero(ev, &v));
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("difference", 1));

    proto.insert_hidden(js_text("symmetricDifference"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.symmetricDifference requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let mut iter = get_keys_iter(&rec)?;
        let base = s.borrow().entries.clone();
        let mut out = base.clone();
        while let Some(v) = iter.step()? {
            if let Some(pos) = out.iter().position(|ev| same_value_zero(ev, &v)) {
                out.remove(pos);
            } else if !base.iter().any(|ev| same_value_zero(ev, &v)) {
                out.push(v);
            }
        }
        Ok(make_set_from_vec(out))
    }).with_builtin_signature("symmetricDifference", 1));

    proto.insert_hidden(js_text("isSubsetOf"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.isSubsetOf requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let this_entries = s.borrow().entries.clone();
        if (this_entries.len() as f64) > rec.size {
            return Ok(Value::Bool(false));
        }
        for e in this_entries {
            if !rec.has.clone().call_with_receiver(rec.set.clone(), &[e])?.truthy() {
                return Ok(Value::Bool(false));
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("isSubsetOf", 1));

    proto.insert_hidden(js_text("isSupersetOf"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.isSupersetOf requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let len = s.borrow().entries.len() as f64;
        if len < rec.size {
            return Ok(Value::Bool(false));
        }
        let mut iter = get_keys_iter(&rec)?;
        while let Some(v) = iter.step()? {
            if !s.borrow().entries.iter().any(|ev| same_value_zero(ev, &v)) {
                let _ = iter.close();
                return Ok(Value::Bool(false));
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("isSupersetOf", 1));

    proto.insert_hidden(js_text("isDisjointFrom"), Value::compiled_function(false, |r, _, args| {
        let Value::Set(s) = r else { return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.isDisjointFrom requires a Set"))); };
        let rec = get_set_record(argument(args, 0))?;
        let this_entries = s.borrow().entries.clone();
        if (this_entries.len() as f64) <= rec.size {
            for e in this_entries {
                if rec.has.clone().call_with_receiver(rec.set.clone(), &[e])?.truthy() {
                    return Ok(Value::Bool(false));
                }
            }
        } else {
            let mut iter = get_keys_iter(&rec)?;
            while let Some(v) = iter.step()? {
                if s.borrow().entries.iter().any(|ev| same_value_zero(ev, &v)) {
                    let _ = iter.close();
                    return Ok(Value::Bool(false));
                }
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("isDisjointFrom", 1));
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor Set requires 'new'")));
        }
        let nt_proto = super::get(&new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
        let proto = if nt_proto.is_object() { nt_proto } else { set_prototype() };
        let set = Rc::new(RefCell::new(SetData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
        }));
        gc::register_set(&set);
        let set_val = Value::Set(set.clone());
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = super::get(&set_val, &Value::text_vec("add".encode_utf16().collect()))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Set.prototype.add is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(v) = iter.step()? {
                if let Err(e) = adder.clone().call_with_receiver(set_val.clone(), &[v]) {
                    let _ = iter.close();
                    return Err(e);
                }
            }
        }
        Ok(set_val)
    }).with_builtin_signature("Set", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.symbols.get_or_insert_with(Default::default).define_accessor(
            SYM_SPECIES,
            Accessor {
                getter: Value::compiled_function(false, |r, _, _| Ok(r)).with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_weakmap_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("get"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.get requires a WeakMap"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Undefined); };
        let id = target.identity();
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        Ok(map.entries.iter().find(|(k, _)| k.identity() == id).map_or(Value::Undefined, |(_, v)| v.clone()))
    }).with_builtin_signature("get", 1));
    proto.insert_hidden(js_text("set"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.set requires a WeakMap"))); };
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let id = target.identity();
        let val = argument(args, 1);
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        if let Some(slot) = map.entries.iter_mut().find(|(k, _)| k.identity() == id) {
            slot.1 = val;
        } else {
            map.entries.push((target, val));
        }
        drop(map);
        Ok(r)
    }).with_builtin_signature("set", 2));
    for (name, computed) in [("getOrInsert", false), ("getOrInsertComputed", true)] {
        proto.insert_hidden(js_text(name), Value::compiled_function(false, move |r, _, args| {
            let Value::WeakMap(wm) = r else {
                return Err(JsError::Thrown(Value::error("TypeError", "WeakMap method requires a WeakMap")));
            };
            let value = argument(args, 1);
            if computed && !value.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "getOrInsertComputed callback must be callable")));
            }
            let key = argument(args, 0);
            let target = WeakTarget::from_value(&key)?;
            let id = target.identity();
            {
                let mut map = wm.borrow_mut();
                map.entries.retain(|(k, _)| k.is_alive());
                if let Some((_, existing)) = map.entries.iter().find(|(k, _)| k.identity() == id) {
                    return Ok(existing.clone());
                }
                if !computed {
                    map.entries.push((target, value.clone()));
                    return Ok(value);
                }
            }
            let value = value.call(&[key.clone()])?;
            let mut map = wm.borrow_mut();
            if let Some(slot) = map.entries.iter_mut().find(|(k, _)| k.identity() == id) {
                slot.1 = value.clone();
            } else {
                map.entries.push((target, value.clone()));
            }
            Ok(value)
        }).with_builtin_signature(name, 2));
    }
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.has requires a WeakMap"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        Ok(Value::Bool(map.entries.iter().any(|(k, _)| k.identity() == id)))
    }).with_builtin_signature("has", 1));
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakMap(wm) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakMap.prototype.delete requires a WeakMap"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut map = wm.borrow_mut();
        map.entries.retain(|(k, _)| k.is_alive());
        if let Some(pos) = map.entries.iter().position(|(k, _)| k.identity() == id) {
            map.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("WeakMap".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor WeakMap requires 'new'")));
        }
        let nt_proto = super::get(&new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
        let proto = if nt_proto.is_object() { nt_proto } else { weakmap_prototype() };
        let map = Value::WeakMap(Rc::new(RefCell::new(WeakMapData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(proto), ..ObjectStorage::default() }),
        })));
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = super::get(&map, &Value::text_vec("set".encode_utf16().collect()))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "WeakMap set method is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(item) = iter.step()? {
                let result = (|| {
                    if !item.is_object() {
                        return Err(JsError::Thrown(Value::error("TypeError", "Iterator value is not an entry object")));
                    }
                    let key = super::get(&item, &Value::Number(0.0))?;
                    let value = super::get(&item, &Value::Number(1.0))?;
                    adder.clone().call_with_receiver(map.clone(), &[key, value])
                })();
                if let Err(error) = result {
                    let _ = iter.close();
                    return Err(error);
                }
            }
        }
        Ok(map)
    }).with_self_allocating_constructor().with_builtin_signature("WeakMap", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_weakset_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("add"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakSet(ws) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakSet.prototype.add requires a WeakSet"))); };
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let id = target.identity();
        let mut set = ws.borrow_mut();
        set.entries.retain(WeakTarget::is_alive);
        if !set.entries.iter().any(|k| k.identity() == id) {
            set.entries.push(target);
        }
        drop(set);
        Ok(r)
    }).with_builtin_signature("add", 1));
    proto.insert_hidden(js_text("has"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakSet(ws) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakSet.prototype.has requires a WeakSet"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut set = ws.borrow_mut();
        set.entries.retain(WeakTarget::is_alive);
        Ok(Value::Bool(set.entries.iter().any(|k| k.identity() == id)))
    }).with_builtin_signature("has", 1));
    proto.insert_hidden(js_text("delete"), Value::compiled_function(false, |r, _, args| {
        let Value::WeakSet(ws) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakSet.prototype.delete requires a WeakSet"))); };
        let Ok(target) = WeakTarget::from_value(&argument(args, 0)) else { return Ok(Value::Bool(false)); };
        let id = target.identity();
        let mut set = ws.borrow_mut();
        set.entries.retain(WeakTarget::is_alive);
        if let Some(pos) = set.entries.iter().position(|k| k.identity() == id) {
            set.entries.remove(pos);
            Ok(Value::Bool(true))
        } else {
            Ok(Value::Bool(false))
        }
    }).with_builtin_signature("delete", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("WeakSet".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor WeakSet requires 'new'")));
        }
        let prototype = super::new_target_prototype(&new_target, weakset_prototype)?;
        let set = Value::WeakSet(Rc::new(RefCell::new(WeakSetData {
            entries: Vec::new(),
            properties: RefCell::new(ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() }),
        })));
        let init = argument(args, 0);
        if !matches!(init, Value::Undefined | Value::Null) {
            let adder = super::get(&set, &Value::Text(js_text("add")))?;
            if !adder.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "WeakSet add is not callable")));
            }
            let mut iter = get_iterator(&init)?;
            while let Some(value) = iter.step()? {
                if let Err(error) = adder.clone().call_with_receiver(set.clone(), &[value]) {
                    let _ = iter.close();
                    return Err(error);
                }
            }
        }
        Ok(set)
    }).with_self_allocating_constructor().with_builtin_signature("WeakSet", 0);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_weakref_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("deref"), Value::compiled_function(false, |r, _, _| {
        let Value::WeakRef(wr) = r else { return Err(JsError::Thrown(Value::error("TypeError", "WeakRef.prototype.deref requires a WeakRef"))); };
        Ok(wr.target.upgrade().unwrap_or(Value::Undefined))
    }).with_builtin_signature("deref", 0));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("WeakRef".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor WeakRef requires 'new'")));
        }
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let prototype = super::new_target_prototype(&new_target, weakref_prototype)?;
        Ok(Value::WeakRef(Rc::new(WeakRefData {
            target,
            properties: RefCell::new(ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() }),
        })))
    }).with_self_allocating_constructor().with_builtin_signature("WeakRef", 1);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn make_finalization_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("register"), Value::compiled_function(false, |r, _, args| {
        let Value::FinalizationRegistry(reg) = r else { return Err(JsError::Thrown(Value::error("TypeError", "FinalizationRegistry.prototype.register requires a FinalizationRegistry"))); };
        let target = WeakTarget::from_value(&argument(args, 0))?;
        let held_value = argument(args, 1);
        if held_value.equals(&argument(args, 0)) {
            return Err(JsError::Thrown(Value::error("TypeError", "target and holdings must not be same")));
        }
        let token = match args.get(2) {
            None | Some(Value::Undefined) => None,
            Some(v) => Some(WeakTarget::from_value(v)?.identity()),
        };
        reg.entries.borrow_mut().push(FinalizerEntry { target, held_value, unregister_token: token });
        Ok(Value::Undefined)
    }).with_builtin_signature("register", 2));
    proto.insert_hidden(js_text("unregister"), Value::compiled_function(false, |r, _, args| {
        let Value::FinalizationRegistry(reg) = r else { return Err(JsError::Thrown(Value::error("TypeError", "FinalizationRegistry.prototype.unregister requires a FinalizationRegistry"))); };
        let token_id = WeakTarget::from_value(&argument(args, 0))?.identity();
        let mut entries = reg.entries.borrow_mut();
        let before = entries.len();
        entries.retain(|e| e.unregister_token != Some(token_id));
        Ok(Value::Bool(entries.len() != before))
    }).with_builtin_signature("unregister", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(SYM_TO_STRING_TAG, Value::text_vec("FinalizationRegistry".encode_utf16().collect()), PropertyAttributes { writable: false, enumerable: false, configurable: true });
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor FinalizationRegistry requires 'new'")));
        }
        let callback = argument(args, 0);
        if !callback.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "FinalizationRegistry cleanup callback must be callable")));
        }
        let reg = Rc::new(FinalizationRegistryData {
            callback,
            entries: RefCell::new(Vec::new()),
            properties: RefCell::new(ObjectStorage { prototype: Some(finalization_registry_prototype()), ..ObjectStorage::default() }),
        });
        let weak_reg = Rc::downgrade(&reg);
        gc::register_finalizer(Box::new(move || {
            let Some(reg) = weak_reg.upgrade() else { return; };
            let mut entries = reg.entries.borrow_mut();
            let mut dead = Vec::new();
            entries.retain(|e| {
                if e.target.is_alive() {
                    true
                } else {
                    dead.push(e.held_value.clone());
                    false
                }
            });
            drop(entries);
            for held in dead {
                let cb = reg.callback.clone();
                promise::enqueue(move || {
                    let _ = cb.call(&[held]);
                });
            }
        }));
        Ok(Value::FinalizationRegistry(reg))
    }).with_builtin_signature("FinalizationRegistry", 1);
    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
        props.insert_hidden(js_text("groupBy"), Value::compiled_function(false, |_, _, args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Map.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let mut key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                if matches!(key, Value::Number(n) if n == 0.0) {
                    key = Value::Number(0.0); // canonicalize -0
                }
                if let Some((_, list)) = groups.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                    list.push(item);
                } else {
                    groups.push((key, vec![item]));
                }
                idx += 1;
            }
            let map = Rc::new(RefCell::new(MapData {
                entries: groups.into_iter().map(|(k, v)| (k, Value::array(v))).collect(),
                properties: RefCell::new(ObjectStorage { prototype: Some(map_prototype()), ..ObjectStorage::default() }),
            }));
            gc::register_map(&map);
            Ok(Value::Map(map))
        }).with_builtin_signature("groupBy", 2));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}
