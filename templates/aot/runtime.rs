// Runtime operations called by generated Rust. Control flow and calls are compiled.
#![allow(dead_code)]

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, hash_map::Entry},
    fmt,
    hash::{BuildHasher, Hash, Hasher},
    io::{self, Read},
    ops::Deref,
    rc::Rc,
};

#[path = "promise.rs"]
pub mod promise;
#[path = "modules.rs"]
pub mod modules;

pub type JsResult<T> = Result<T, JsError>;

#[derive(Clone)]
pub enum JsError {
    Thrown(Value),
    Runtime(String),
}

impl From<String> for JsError {
    fn from(message: String) -> Self {
        Self::Runtime(message)
    }
}

impl From<&str> for JsError {
    fn from(message: &str) -> Self {
        Self::Runtime(message.into())
    }
}

impl fmt::Display for JsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Thrown(value @ Value::Error(_)) => match error_to_string(value.clone()) {
                Ok(Value::Text(text)) => formatter.write_str(&String::from_utf16_lossy(&text)),
                _ => formatter.write_str("Error"),
            },
            Self::Thrown(value) => match value.primitive_text() {
                Ok(text) => formatter.write_str(&String::from_utf16_lossy(&text)),
                Err(error) => error.fmt(formatter),
            },
            Self::Runtime(message) => formatter.write_str(message),
        }
    }
}

pub fn report_test_error(error: &JsError) {
    let constructor = match error {
        JsError::Thrown(value) if value.is_object() => {
            get(value, &Value::static_text(CONSTRUCTOR_KEY)).ok()
                .filter(|constructor| matches!(constructor, Value::Function(_)))
                .and_then(|constructor| get(&constructor, &Value::static_text(NAME_KEY)).ok())
                .and_then(|name| match name {
                    Value::Text(text) => Some(String::from_utf16_lossy(&text)),
                    _ => None,
                })
        }
        _ => None,
    };
    if let Some(constructor) = constructor {
        // Quoting keeps arbitrary JavaScript names out of the line protocol.
        eprintln!("FerricJS:UncaughtConstructor:{constructor:?}");
    } else {
        eprintln!("FerricJS:UncaughtConstructor:null");
    }
    if let JsError::Thrown(value @ Value::Object(_)) = error
        && let Ok(Some(OwnProperty { value: Value::Text(message), .. })) = lookup_property(value, MESSAGE_KEY)
    {
        eprintln!("{}", String::from_utf16_lossy(&message));
    } else {
        eprintln!("{error}");
    }
}

pub enum Completion {
    Normal,
    Return(Value),
    Break,
    Continue,
}

#[derive(Clone)]
pub struct Binding(Rc<RefCell<BindingState>>);

#[derive(Default)]
enum BindingState {
    PendingGlobal,
    #[default]
    Uninitialized,
    Initialized(Value),
}

impl Binding {
    pub fn new(value: Value) -> Self {
        Self(Rc::new(RefCell::new(BindingState::Initialized(value))))
    }

    pub fn uninitialized() -> Self {
        Self(Rc::default())
    }

    pub fn pending_global() -> Self {
        Self(Rc::new(RefCell::new(BindingState::PendingGlobal)))
    }

    pub fn enter_tdz(&self) {
        *self.0.borrow_mut() = BindingState::Uninitialized;
    }

    pub fn initialize(&self, value: Value) {
        *self.0.borrow_mut() = BindingState::Initialized(value);
    }

    fn before_initialization() -> JsError {
        JsError::Thrown(Value::error(
            "ReferenceError",
            "Cannot access a lexical binding before initialization",
        ))
    }

    pub fn get(&self) -> JsResult<Value> {
        match &*self.0.borrow() {
            BindingState::Initialized(value) => Ok(value.clone()),
            BindingState::Uninitialized => Err(Self::before_initialization()),
            BindingState::PendingGlobal => Err(JsError::Thrown(Value::error("ReferenceError", "global binding does not exist yet"))),
        }
    }

    pub fn type_of(&self) -> JsResult<Value> {
        match &*self.0.borrow() {
            BindingState::Initialized(value) => Ok(value.type_of()),
            BindingState::Uninitialized => Err(Self::before_initialization()),
            BindingState::PendingGlobal => Ok(Value::Undefined.type_of()),
        }
    }

    pub fn set(&self, value: Value, mutable: bool) -> JsResult<Value> {
        let mut slot = self.0.borrow_mut();
        if !matches!(*slot, BindingState::Initialized(_)) {
            return Err(Self::before_initialization());
        }
        if !mutable {
            return Err(JsError::Thrown(Value::error("TypeError", "assignment to a constant binding")));
        }
        *slot = BindingState::Initialized(value.clone());
        Ok(value)
    }
}

type FunctionBody = dyn Fn(Value, Value, &[Value]) -> JsResult<Value>;

pub struct Callable {
    body: Box<FunctionBody>,
    properties: RefCell<ObjectStorage>,
    constructable: bool,
    parent: Option<Value>,
    fixed_prototype: bool,
}

const PROTOTYPE_KEY: &[u16] = &[112, 114, 111, 116, 111, 116, 121, 112, 101];
const MESSAGE_KEY: &[u16] = &[109, 101, 115, 115, 97, 103, 101];
const CAUSE_KEY: &[u16] = &[99, 97, 117, 115, 101];
const TOSTRING_KEY: &[u16] = &[116, 111, 83, 116, 114, 105, 110, 103];
const VALUE_OF_KEY: &[u16] = &[118, 97, 108, 117, 101, 79, 102];
const JOIN_KEY: &[u16] = &[106, 111, 105, 110];
const NAME_KEY: &[u16] = &[110, 97, 109, 101];
const LENGTH_KEY: &[u16] = &[108, 101, 110, 103, 116, 104];
const CONSTRUCTOR_KEY: &[u16] = &[99, 111, 110, 115, 116, 114, 117, 99, 116, 111, 114];

impl Callable {
    fn ensure_prototype(self: &Rc<Self>) {
        if self.constructable && self.properties.borrow().get(PROTOTYPE_KEY).is_none() {
            let prototype = Value::object();
            if let Value::Object(storage) = &prototype {
                storage.borrow_mut().insert_hidden(
                    JsText::Static(CONSTRUCTOR_KEY), Value::Function(self.clone()),
                );
            }
            self.properties.borrow_mut().insert_hidden(JsText::Static(PROTOTYPE_KEY), prototype);
        }
    }
}

#[derive(Clone, Default)]
pub struct FxBuildHasher;

impl BuildHasher for FxBuildHasher {
    type Hasher = FxHasher;
    #[inline]
    fn build_hasher(&self) -> FxHasher {
        FxHasher(0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PropertyAttributes {
    writable: bool,
    enumerable: bool,
    configurable: bool,
}

impl Default for PropertyAttributes {
    fn default() -> Self {
        Self { writable: true, enumerable: true, configurable: true }
    }
}

#[derive(Default)]
pub struct ObjectStorage {
    values: HashMap<JsText, Value, FxBuildHasher>,
    insertion_order: Vec<JsText>,
    attributes: Option<Box<HashMap<JsText, PropertyAttributes, FxBuildHasher>>>,
    accessors: Option<Box<HashMap<JsText, Accessor, FxBuildHasher>>>,
    global_bindings: HashMap<JsText, Binding, FxBuildHasher>,
    prototype: Option<Value>,
    boxed_primitive: Option<Value>,
    raw_json: Option<Box<JsText>>,
    non_extensible: bool,
}

type ObjectHandle = Rc<RefCell<ObjectStorage>>;

thread_local! {
    static OBJECT_INTRINSICS: (ObjectHandle, Value) = {
        let mut storage = ObjectStorage::default();
        storage.insert_hidden(JsText::Static(&[116, 111, 83, 116, 114, 105, 110, 103]),
            Value::compiled_function(false, |receiver, _, _| Ok(object_to_string(&receiver)))
                .with_builtin_signature("toString", 0));
        storage.insert_hidden(JsText::Owned(Rc::new("toLocaleString".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, _| {
                let method = get(&receiver, &Value::static_text(TOSTRING_KEY))?;
                method.call_with_receiver(receiver, &[])
            }).with_builtin_signature("toLocaleString", 0));
        storage.insert_hidden(
            JsText::Static(&[104, 97, 115, 79, 119, 110, 80, 114, 111, 112, 101, 114, 116, 121]),
            Value::compiled_function(false, |receiver, _, args| {
                let key = args.first().cloned().unwrap_or(Value::Undefined);
                has_own(receiver, key)
            }).with_builtin_signature("hasOwnProperty", 1),
        );
        storage.insert_hidden(JsText::Owned(Rc::new("propertyIsEnumerable".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, args| {
                let key = to_string(argument(args, 0))?.primitive_text()?;
                Ok(Value::Bool(own_property(&receiver, &key)?.is_some_and(|property| property.enumerable)))
            }).with_builtin_signature("propertyIsEnumerable", 1));
        storage.define_accessor(
            JsText::Owned(Rc::new("__proto__".encode_utf16().collect())),
            Accessor {
                getter: Value::compiled_function(false, |receiver, _, _| {
                    get_prototype_of(receiver)
                }).with_builtin_signature("get __proto__", 0),
                setter: Value::compiled_function(false, |receiver, _, args| {
                    if matches!(receiver, Value::Null | Value::Undefined) {
                        return Err(JsError::Thrown(Value::error("TypeError", "invalid prototype receiver")));
                    }
                    let prototype = argument(args, 0);
                    if receiver.is_object() && (prototype.is_object() || matches!(prototype, Value::Null)) {
                        set_prototype_of(receiver, prototype)?;
                    }
                    Ok(Value::Undefined)
                }).with_builtin_signature("set __proto__", 1),
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        storage.insert_hidden(
            JsText::Static(&[118, 97, 108, 117, 101, 79, 102]),
            Value::compiled_function(false, |receiver, _, _| object_receiver(receiver))
                .with_builtin_signature("valueOf", 0),
        );
        storage.insert_hidden(
            JsText::Static(&[105, 115, 80, 114, 111, 116, 111, 116, 121, 112, 101, 79, 102]),
            Value::compiled_function(false, |receiver, _, args| {
                let mut candidate = args.first().cloned().unwrap_or(Value::Undefined);
                if !candidate.is_object() {
                    return Ok(Value::Bool(false));
                }
                let prototype = object_receiver(receiver)?;
                loop {
                    candidate = get_prototype_of(candidate)?;
                    if matches!(candidate, Value::Null) {
                        return Ok(Value::Bool(false));
                    }
                    if candidate.equals(&prototype) {
                        return Ok(Value::Bool(true));
                    }
                }
            }).with_builtin_signature("isPrototypeOf", 1),
        );
        let prototype = Rc::new(RefCell::new(storage));
        let constructor = make_object_constructor(&prototype);
        (prototype, constructor)
    };
    static ERROR_INTRINSICS: HashMap<&'static str, Value> = make_error_intrinsics();
    static ARRAY_PROTOTYPE: ObjectHandle = {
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
        object.borrow_mut().insert_hidden(JsText::Static(TOSTRING_KEY),
            Value::compiled_function(false, |receiver, _, _| {
                let receiver = object_receiver(receiver)?;
                let join = get(&receiver, &Value::static_text(JOIN_KEY))?;
                if matches!(join, Value::Function(_)) {
                    join.call_with_receiver(receiver, &[])
                } else {
                    Ok(object_to_string(&receiver))
                }
            }).with_builtin_signature("toString", 0));
        object
    };
    static ARRAYS_JOINING: RefCell<Vec<ArrayHandle>> = const { RefCell::new(Vec::new()) };
    static FUNCTION_INTRINSICS: (Value, Value) = make_function_intrinsics();
    static PROMISE_THEN: Value = Value::compiled_function(false, |receiver, _, args| {
        let Value::Promise(promise) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise.prototype.then requires a Promise")));
        };
        Ok(promise.then(
            args.first().cloned().unwrap_or(Value::Undefined),
            args.get(1).cloned().unwrap_or(Value::Undefined),
        ))
    }).with_builtin_signature("then", 2);
    static NUMBER_FUNCTION: Value = {
        let constructor = primitive_constructor("Number", Value::Number(0.0), |value| {
            Ok(Value::Number(to_number(value)?))
        });
        let Value::Function(function) = &constructor else { unreachable!() };
        let mut properties = function.properties.borrow_mut();
        for (name, number) in [
            ("EPSILON", f64::EPSILON),
            ("MAX_SAFE_INTEGER", 9_007_199_254_740_991.0),
            ("MAX_VALUE", f64::MAX),
            ("MIN_SAFE_INTEGER", -9_007_199_254_740_991.0),
            ("MIN_VALUE", f64::from_bits(1)),
            ("NaN", f64::NAN),
            ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
            ("POSITIVE_INFINITY", f64::INFINITY),
        ] {
            let key = JsText::Owned(Rc::new(name.encode_utf16().collect()));
            properties.define_data(key, Value::Number(number), PropertyAttributes {
                writable: false, enumerable: false, configurable: false,
            });
        }
        let predicates: [(&str, fn(f64) -> bool); 4] = [
            ("isFinite", f64::is_finite),
            ("isInteger", |value| value.is_finite() && value.trunc() == value),
            ("isNaN", f64::is_nan),
            ("isSafeInteger", |value| value.abs() <= 9_007_199_254_740_991.0 && value.trunc() == value),
        ];
        for (name, test) in predicates {
            properties.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| {
                    Ok(Value::Bool(matches!(args.first(), Some(Value::Number(value)) if test(*value))))
                }).with_builtin_signature(name, 1));
        }
        drop(properties);
        constructor
    };
    static BOOLEAN_FUNCTION: Value = primitive_constructor("Boolean", Value::Bool(false),
        |value| Ok(Value::Bool(value.truthy())));
    static STRING_FUNCTION: Value = {
        let mut constructor = Value::compiled_function(true, |receiver, new_target, args| {
            let value = match args.first() {
                Some(value) => to_string(value.clone())?,
                None => Value::static_text(&[]),
            };
            if !matches!(new_target, Value::Undefined) {
                let Value::Object(object) = &receiver else { unreachable!() };
                object.borrow_mut().boxed_primitive = Some(value);
                return Ok(receiver);
            }
            Ok(value)
        }).with_builtin_signature("String", 1);
        if let Value::Function(function) = &mut constructor {
            Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
            function.ensure_prototype();
            if let Some(Value::Object(prototype)) = function.properties.borrow().get(PROTOTYPE_KEY) {
                let mut prototype = prototype.borrow_mut();
                let default = Value::static_text(&[]);
                install_primitive_methods(&mut prototype, &default);
                prototype.boxed_primitive = Some(default);
            }
        }
        constructor
    };
    static JSON: Value = {
        let object = Value::object();
        if let Value::Object(storage) = &object {
            let mut storage = storage.borrow_mut();
            storage.insert_hidden(JsText::Static(&[112, 97, 114, 115, 101]),
                Value::function(json_parse).with_builtin_signature("parse", 2));
            storage.insert_hidden(JsText::Static(&[115, 116, 114, 105, 110, 103, 105, 102, 121]),
                Value::function(json_stringify).with_builtin_signature("stringify", 3));
            storage.insert_hidden(JsText::Static(&[114, 97, 119, 74, 83, 79, 78]),
                Value::function(json_raw).with_builtin_signature("rawJSON", 1));
            storage.insert_hidden(JsText::Static(&[105, 115, 82, 97, 119, 74, 83, 79, 78]),
                Value::function(|args| Ok(Value::Bool(matches!(
                    args.first(), Some(Value::Object(storage)) if storage.borrow().raw_json.is_some()
                )))).with_builtin_signature("isRawJSON", 1));
        }
        object
    };
    static GLOBAL_THIS: Value = {
        let global = Value::object();
        if let Value::Object(object) = &global {
            let mut storage = object.borrow_mut();
            for (name, value) in [
                ("undefined", Value::Undefined),
                ("NaN", Value::Number(f64::NAN)),
                ("Infinity", Value::Number(f64::INFINITY)),
            ] {
                let key = JsText::Owned(Rc::new(name.encode_utf16().collect()));
                storage.define_data(key, value, PropertyAttributes {
                    writable: false, enumerable: false, configurable: false,
                });
            }
        }
        global
    };
}

impl ObjectStorage {
    fn get(&self, key: &[u16]) -> Option<&Value> {
        self.values.get(key)
    }

    fn insert(&mut self, key: JsText, value: Value) {
        match self.values.entry(key) {
            Entry::Occupied(mut slot) => {
                slot.insert(value);
            }
            Entry::Vacant(slot) => {
                self.insertion_order.push(slot.key().clone());
                slot.insert(value);
            }
        }
    }

    fn attributes(&self, key: &[u16]) -> PropertyAttributes {
        self.attributes.as_ref().and_then(|attributes| attributes.get(key)).copied().unwrap_or_default()
    }

    fn set_attributes(&mut self, key: JsText, attributes: PropertyAttributes) {
        if attributes == PropertyAttributes::default() {
            if let Some(existing) = &mut self.attributes {
                existing.remove(key.as_ref());
            }
        } else {
            self.attributes.get_or_insert_with(Default::default).insert(key, attributes);
        }
    }

    fn define_data(&mut self, key: JsText, value: Value, attributes: PropertyAttributes) {
        if let Some(accessors) = &mut self.accessors {
            accessors.remove(key.as_ref());
        }
        self.set_attributes(key.clone(), attributes);
        self.insert(key, value);
    }

    fn define_accessor(&mut self, key: JsText, accessor: Accessor, attributes: PropertyAttributes) {
        self.accessors.get_or_insert_with(Default::default).insert(key.clone(), accessor);
        self.set_attributes(key.clone(), attributes);
        self.insert(key, Value::Undefined);
    }

    fn accessor(&self, key: &[u16]) -> Option<&Accessor> {
        self.accessors.as_ref()?.get(key)
    }

    fn insert_hidden(&mut self, key: JsText, value: Value) {
        self.define_data(key, value, PropertyAttributes { enumerable: false, ..PropertyAttributes::default() });
    }

    fn insert_read_only(&mut self, key: JsText, value: Value) {
        self.define_data(key, value, PropertyAttributes {
            writable: false, enumerable: false, configurable: true,
        });
    }

    fn is_read_only(&self, key: &[u16]) -> bool {
        !self.attributes(key).writable
    }

    fn delete(&mut self, key: &[u16]) -> bool {
        if self.global_bindings.contains_key(key) || !self.attributes(key).configurable || self.boxed_string_key(key) {
            return false;
        }
        if self.values.remove(key).is_some() {
            if let Some(accessors) = &mut self.accessors {
                accessors.remove(key);
            }
            if let Some(attributes) = &mut self.attributes {
                attributes.remove(key);
            }
            self.insertion_order.retain(|name| name.as_ref() != key);
        }
        true
    }

    fn boxed_string_key(&self, key: &[u16]) -> bool {
        match &self.boxed_primitive {
            Some(Value::Text(text)) => length_key(key) || index(key).is_some_and(|index| index < text.len()),
            _ => false,
        }
    }

    fn keys(&self, include_hidden: bool) -> Vec<Value> {
        let mut indices = Vec::new();
        let mut names = Vec::new();
        for key in &self.insertion_order {
            if !include_hidden && !self.attributes(key).enumerable {
                continue;
            }
            if let Some(index) = index(key) {
                indices.push((index, key));
            } else {
                names.push(Value::Text(key.clone()));
            }
        }
        indices.sort_unstable_by_key(|(index, _)| *index);
        let string_length = match &self.boxed_primitive {
            Some(Value::Text(text)) => text.len(),
            _ => 0,
        };
        (0..string_length)
            .map(|index| Value::text_vec(index.to_string().encode_utf16().collect()))
            .chain(indices.into_iter().map(|(_, key)| Value::Text(key.clone())))
            .chain((include_hidden && matches!(self.boxed_primitive, Some(Value::Text(_))))
                .then(|| Value::static_text(LENGTH_KEY)))
            .chain(names)
            .collect()
    }
}

pub struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517cc1b727220a95);
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        let mut i = 0;
        while i + 8 <= bytes.len() {
            let w = u64::from_ne_bytes(bytes[i..i + 8].try_into().unwrap());
            h = (h.rotate_left(5) ^ w).wrapping_mul(0x517cc1b727220a95);
            i += 8;
        }
        while i < bytes.len() {
            h = (h.rotate_left(5) ^ u64::from(bytes[i])).wrapping_mul(0x517cc1b727220a95);
            i += 1;
        }
        self.0 = h;
    }
}

#[derive(Clone, Eq)]
pub enum JsText {
    Static(&'static [u16]),
    Owned(Rc<Vec<u16>>),
    Slice(Rc<Vec<u16>>, u32, u32),
}

impl JsText {
    #[inline]
    pub fn slice_range(&self, start: usize, end: usize) -> Self {
        match self {
            Self::Static(s) => Self::Static(&s[start..end]),
            Self::Owned(r) if u32::try_from(end).is_ok() => {
                Self::Slice(Rc::clone(r), start as u32, end as u32)
            }
            Self::Slice(r, base, _) => {
                let b = *base as usize;
                Self::Slice(Rc::clone(r), (b + start) as u32, (b + end) as u32)
            }
            _ => Self::Owned(Rc::new(self[start..end].to_vec())),
        }
    }
}

impl Deref for JsText {
    type Target = [u16];
    #[inline]
    fn deref(&self) -> &[u16] {
        match self {
            Self::Static(s) => s,
            Self::Owned(r) => r,
            Self::Slice(r, s, e) => &r[*s as usize..*e as usize],
        }
    }
}

impl std::borrow::Borrow<[u16]> for JsText {
    #[inline]
    fn borrow(&self) -> &[u16] {
        self
    }
}

impl PartialEq for JsText {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.deref() == other.deref()
    }
}

impl Hash for JsText {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.deref().hash(state);
    }
}

#[derive(Clone)]
pub enum Value {
    Undefined,
    Hole,
    Null,
    Bool(bool),
    Number(f64),
    Text(JsText),
    Array(ArrayHandle),
    Object(ObjectHandle),
    Function(Rc<Callable>),
    Error(ObjectHandle),
    Namespace(Rc<Vec<(JsText, Binding)>>),
    Promise(promise::PromiseHandle),
}

impl Value {
    pub fn type_of(&self) -> Self {
        let name = match self {
            Self::Undefined | Self::Hole => "undefined",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::Text(_) => "string",
            Self::Function(_) => "function",
            _ => "object",
        };
        Self::text_vec(name.encode_utf16().collect())
    }

    pub fn namespace(exports: Vec<(JsText, Binding)>) -> Self {
        Self::Namespace(Rc::new(exports))
    }

    pub fn error(name: &'static str, message: impl Into<String>) -> Self {
        create_error(name, Some(Self::text_vec(message.into().encode_utf16().collect())), None)
    }

    pub fn function(body: impl Fn(&[Value]) -> JsResult<Value> + 'static) -> Self {
        Self::compiled_function(false, move |_, _, args| body(args))
    }

    pub fn compiled_function(
        constructable: bool,
        body: impl Fn(Value, Value, &[Value]) -> JsResult<Value> + 'static,
    ) -> Self {
        Self::Function(Rc::new(Callable {
            body: Box::new(body),
            properties: RefCell::default(),
            constructable,
            parent: None,
            fixed_prototype: false,
        }))
    }

    fn with_builtin_signature(self, name: &str, length: u8) -> Self {
        if let Self::Function(function) = &self {
            let mut properties = function.properties.borrow_mut();
            properties.insert_read_only(JsText::Static(LENGTH_KEY), Self::Number(f64::from(length)));
            properties.insert_read_only(JsText::Static(NAME_KEY), Self::text_vec(name.encode_utf16().collect()));
        }
        self
    }

    pub fn with_function_name(self, name: Value) -> Self {
        if let Self::Function(function) = &self {
            function.properties.borrow_mut().insert_read_only(JsText::Static(NAME_KEY), name);
        }
        self
    }

    pub fn call(self, args: &[Value]) -> JsResult<Value> {
        self.call_with_receiver(Self::Undefined, args)
    }

    pub fn call_with_receiver(self, receiver: Self, args: &[Value]) -> JsResult<Value> {
        match self {
            Self::Function(function) => (function.body)(receiver, Self::Undefined, args),
            _ => Err(JsError::Thrown(Self::error("TypeError", "value is not a function"))),
        }
    }

    pub fn construct(self, args: &[Value]) -> JsResult<Value> {
        let Self::Function(function) = &self else {
            return Err(JsError::Thrown(Self::error("TypeError", "value is not a constructor")));
        };
        if !function.constructable {
            return Err(JsError::Thrown(Self::error("TypeError", "value is not a constructor")));
        }
        let prototype = get(&self, &Self::static_text(PROTOTYPE_KEY))?;
        let receiver = match prototype {
            Self::Object(_) | Self::Function(_) | Self::Error(_) => object_create(prototype)?,
            other if other.is_object() => {
                return Err("non-ordinary constructor prototypes are outside the native subset".into());
            }
            _ => Self::object(),
        };
        let result = (function.body)(receiver.clone(), self.clone(), args)?;
        Ok(if result.is_object() { result } else { receiver })
    }

    fn is_object(&self) -> bool {
        matches!(self, Self::Array(_) | Self::Object(_) | Self::Function(_) |
            Self::Error(_) | Self::Namespace(_) | Self::Promise(_))
    }

    #[inline]
    pub fn static_text(text: &'static [u16]) -> Self {
        Self::Text(JsText::Static(text))
    }

    #[inline]
    pub fn text(text: &[u16]) -> Self {
        Self::Text(JsText::Owned(Rc::new(text.to_vec())))
    }

    #[inline]
    pub fn text_vec(text: Vec<u16>) -> Self {
        Self::Text(JsText::Owned(Rc::new(text)))
    }

    pub fn array(items: Vec<Self>) -> Self {
        Self::Array(ArrayHandle::new(ArrayStorage::General(items)))
    }

    pub fn array_handle(self) -> JsResult<ArrayHandle> {
        match self {
            Self::Array(array) => Ok(array),
            _ => Err("expected array".into()),
        }
    }

    pub fn object() -> Self {
        OBJECT_INTRINSICS.with(|(prototype, _)| Self::Object(Rc::new(RefCell::new(ObjectStorage {
            prototype: Some(Value::Object(prototype.clone())),
            ..ObjectStorage::default()
        }))))
    }

    pub fn truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Hole | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::Text(value) => !value.is_empty(),
            _ => true,
        }
    }

    fn primitive_text_into(&self, out: &mut Vec<u16>) -> JsResult<()> {
        match self {
            Self::Undefined | Self::Hole => out.extend("undefined".encode_utf16()),
            Self::Null => out.extend("null".encode_utf16()),
            Self::Bool(true) => out.extend("true".encode_utf16()),
            Self::Bool(false) => out.extend("false".encode_utf16()),
            Self::Number(value) => {
                let v = *value;
                if v >= 0.0 && v < 100.0 {
                    let iv = v as u32;
                    if f64::from(iv) == v {
                        if iv < 10 {
                            out.push(u16::from(b'0' + iv as u8));
                        } else {
                            out.push(u16::from(b'0' + (iv / 10) as u8));
                            out.push(u16::from(b'0' + (iv % 10) as u8));
                        }
                        return Ok(());
                    }
                }
                let mut buf = ryu_js::Buffer::new();
                out.extend(buf.format(v).bytes().map(u16::from));
            }
            Self::Text(value) => out.extend_from_slice(value),
            Self::Object(object) if object.borrow().boxed_primitive.is_some() =>
                object.borrow().boxed_primitive.as_ref().unwrap().primitive_text_into(out)?,
            _ => return Err("object-to-primitive conversion is outside the native subset".into()),
        }
        Ok(())
    }

    fn primitive_text(&self) -> JsResult<Vec<u16>> {
        if let Self::Text(value) = self {
            return Ok(value.to_vec());
        }
        let mut out = Vec::with_capacity(16);
        self.primitive_text_into(&mut out)?;
        Ok(out)
    }

    fn key_rc(self) -> JsResult<JsText> {
        if let Self::Text(value) = self {
            return Ok(value);
        }
        Ok(JsText::Owned(Rc::new(self.primitive_text()?)))
    }

    pub fn number(&self) -> JsResult<f64> {
        Ok(match self {
            Self::Number(value) => *value,
            Self::Undefined | Self::Hole => f64::NAN,
            Self::Null => 0.0,
            Self::Bool(value) => u8::from(*value).into(),
            Self::Text(value) => parse_utf16_int_fast(value)
                .unwrap_or_else(|| parse_number(&String::from_utf16_lossy(value))),
            Self::Object(object) if object.borrow().boxed_primitive.is_some() =>
                object.borrow().boxed_primitive.as_ref().unwrap().number()?,
            _ => return Err("object-to-number conversion is outside the native subset".into()),
        })
    }

    pub fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(&a.0, &b.0),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            (Self::Function(a), Self::Function(b)) => Rc::ptr_eq(a, b),
            (Self::Error(a), Self::Error(b)) => Rc::ptr_eq(a, b),
            (Self::Namespace(a), Self::Namespace(b)) => Rc::ptr_eq(a, b),
            (Self::Promise(a), Self::Promise(b)) => a.same(b),
            _ => false,
        }
    }

    fn materialize(self) -> Self {
        if matches!(self, Self::Hole) {
            Self::Undefined
        } else {
            self
        }
    }
}

pub fn global_this() -> Value {
    GLOBAL_THIS.with(Clone::clone)
}

pub fn read_global(key: Value, allow_missing: bool) -> JsResult<Value> {
    let global = global_this();
    if has_property(key.clone(), global.clone())?.truthy() {
        return get(&global, &key);
    }
    if allow_missing {
        return Ok(Value::Undefined);
    }
    Err(unbound_global(&key))
}

pub fn write_global(key: Value, value: Value, strict: bool) -> JsResult<Value> {
    let global = global_this();
    if strict && !has_property(key.clone(), global.clone())?.truthy() {
        return Err(unbound_global(&key));
    }
    set_property(&global, &key, value, strict)
}

fn unbound_global(key: &Value) -> JsError {
    let name = match key {
        Value::Text(text) => String::from_utf16_lossy(text),
        _ => unreachable!("global identifier must be text"),
    };
    JsError::Thrown(Value::error("ReferenceError", format!("{name} is not defined")))
}

pub fn expose_global_binding(name: Value, binding: Binding) -> JsResult<()> {
    let key = name.key_rc()?;
    if let Value::Object(object) = global_this() {
        let mut storage = object.borrow_mut();
        storage.insert(key.clone(), Value::Undefined);
        storage.global_bindings.insert(key, binding);
    }
    Ok(())
}

fn object_receiver(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot convert null or undefined to an object")));
    }
    Ok(sloppy_receiver(value))
}

pub fn sloppy_receiver(value: Value) -> Value {
    match value {
        Value::Undefined | Value::Null => global_this(),
        Value::Bool(_) | Value::Number(_) | Value::Text(_) => {
            let prototype = primitive_prototype(&value);
            Value::Object(Rc::new(RefCell::new(ObjectStorage {
                prototype,
                boxed_primitive: Some(value),
                ..ObjectStorage::default()
            })))
        }
        _ => value,
    }
}

#[inline]
fn parse_utf16_int_fast(units: &[u16]) -> Option<f64> {
    let mut s = 0;
    let mut e = units.len();
    while s < e && matches!(units[s], 9..=13 | 32) {
        s += 1;
    }
    while e > s && matches!(units[e - 1], 9..=13 | 32) {
        e -= 1;
    }
    if s == e {
        return None;
    }
    let mut neg = false;
    if units[s] == b'-' as u16 {
        neg = true;
        s += 1;
    } else if units[s] == b'+' as u16 {
        s += 1;
    }
    let len = e - s;
    if len == 0 || len > 15 {
        return None;
    }
    let mut acc: i64 = 0;
    for &u in &units[s..e] {
        if !(b'0' as u16..=b'9' as u16).contains(&u) {
            return None;
        }
        acc = acc * 10 + i64::from(u - b'0' as u16);
    }
    Some(if neg { -(acc as f64) } else { acc as f64 })
}

fn parse_number(input: &str) -> f64 {
    let input = input.trim_matches(|c| {
        matches!(c,
        '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
    });
    match input {
        "" => return 0.0,
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (prefixes, radix) in [(["0x", "0X"], 16), (["0o", "0O"], 8), (["0b", "0B"], 2)] {
        if let Some(digits) = prefixes
            .iter()
            .find_map(|prefix| input.strip_prefix(prefix))
        {
            if digits.is_empty() {
                return f64::NAN;
            }
            return digits
                .chars()
                .try_fold(0.0, |value, digit| {
                    digit
                        .to_digit(radix)
                        .map(|digit| value * f64::from(radix) + f64::from(digit))
                })
                .unwrap_or(f64::NAN);
        }
    }
    if !input
        .bytes()
        .all(|byte| byte.is_ascii_digit() || b".+-eE".contains(&byte))
    {
        return f64::NAN;
    }
    input.parse().unwrap_or(f64::NAN)
}

#[inline]
pub fn add(left: Value, right: Value) -> JsResult<Value> {
    if matches!(left, Value::Text(_)) || matches!(right, Value::Text(_)) {
        let mut text = Vec::with_capacity(24);
        left.primitive_text_into(&mut text)?;
        right.primitive_text_into(&mut text)?;
        return Ok(Value::text(&text));
    }
    Ok(Value::Number(left.number()? + right.number()?))
}

#[inline(always)]
pub fn concat_text(parts: &[Value]) -> JsResult<Value> {
    let mut text = Vec::with_capacity(parts.len() * 8);
    for part in parts {
        part.primitive_text_into(&mut text)?;
    }
    Ok(Value::text_vec(text))
}

#[inline(always)]
pub fn text_append_parts(target: &mut Value, parts: &[Value]) -> JsResult<()> {
    if let Value::Text(JsText::Owned(rc)) = target
        && let Some(buf) = Rc::get_mut(rc)
    {
        for part in parts {
            part.primitive_text_into(buf)?;
        }
        return Ok(());
    }
    let mut text = target.primitive_text()?;
    for part in parts {
        part.primitive_text_into(&mut text)?;
    }
    *target = Value::text_vec(text);
    Ok(())
}

#[inline]
pub fn compare(
    left: &Value,
    right: &Value,
    predicate: impl FnOnce(std::cmp::Ordering) -> bool,
) -> JsResult<Value> {
    let ordering = match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.partial_cmp(b),
        (Value::Text(left), Value::Text(right)) => Some(left.cmp(right)),
        _ => left.number()?.partial_cmp(&right.number()?),
    };
    Ok(Value::Bool(ordering.is_some_and(predicate)))
}

fn index(key: &[u16]) -> Option<usize> {
    if key.len() > 10 || key.is_empty() || key.len() > 1 && key[0] == u16::from(b'0') {
        return None;
    }
    let mut index = 0u32;
    for unit in key {
        let digit = unit
            .checked_sub(u16::from(b'0'))
            .filter(|digit| *digit <= 9)?;
        index = index.checked_mul(10)?.checked_add(u32::from(digit))?;
    }
    (index < u32::MAX).then_some(index as usize)
}

fn length_key(key: &[u16]) -> bool {
    key.iter().copied().eq("length".encode_utf16())
}

#[derive(Clone)]
pub struct ArrayHandle(Rc<ArrayData>);

struct ArrayData {
    elements: RefCell<ArrayStorage>,
    named: RefCell<Option<Box<ObjectStorage>>>,
    indexed: RefCell<Option<Box<BTreeMap<usize, ElementMetadata>>>>,
    length_read_only: Cell<bool>,
    non_extensible: Cell<bool>,
    sparse: RefCell<Option<Box<SparseElements>>>,
}

struct SparseElements {
    length: usize,
    values: BTreeMap<usize, Value>,
}

const MAX_DENSE_ARRAY_GAP: usize = 1024;

struct ElementMetadata {
    attributes: PropertyAttributes,
    accessor: Option<Accessor>,
}

impl ArrayHandle {
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

enum ArrayStorage {
    Packed(Vec<f64>),
    General(Vec<Value>),
}

impl ArrayStorage {
    fn len(&self) -> usize {
        match self {
            Self::Packed(values) => values.len(),
            Self::General(values) => values.len(),
        }
    }

    fn generalize(&mut self) -> &mut Vec<Value> {
        if let Self::Packed(values) = self {
            let elements = std::mem::take(values)
                .into_iter()
                .map(Value::Number)
                .collect();
            *self = Self::General(elements);
        }
        let Self::General(values) = self else {
            unreachable!()
        };
        values
    }
}

#[inline(always)]
fn numeric_index(number: f64) -> Option<usize> {
    let idx = number as u32;
    if f64::from(idx) == number && idx < u32::MAX {
        Some(idx as usize)
    } else {
        None
    }
}

fn array_length_number(value: &Value) -> JsResult<usize> {
    // Both conversions are observable and may mutate the array.
    let length = to_u32(to_number(value)?);
    if f64::from(length) != to_number(value)? {
        return Err(JsError::Thrown(Value::error("RangeError", "invalid array length")));
    }
    Ok(length as usize)
}

impl ArrayHandle {
    fn new(storage: ArrayStorage) -> Self {
        Self(Rc::new(ArrayData {
            elements: RefCell::new(storage),
            named: RefCell::new(None),
            indexed: RefCell::new(None),
            length_read_only: Cell::new(false),
            non_extensible: Cell::new(false),
            sparse: RefCell::new(None),
        }))
    }

    fn named(&self, key: &[u16]) -> Option<Value> {
        self.0.named.borrow().as_ref()?.get(key).cloned()
    }

    fn has_indexed_metadata(&self) -> bool {
        self.0.indexed.borrow().is_some()
    }

    fn is_sparse(&self) -> bool {
        self.0.sparse.borrow().is_some()
    }

    fn set_named(&self, key: JsText, value: Value) {
        self.0.named.borrow_mut().get_or_insert_with(Default::default).insert(key, value);
    }

    fn set_length(&self, value: &Value) -> JsResult<bool> {
        self.resize(array_length_number(value)?)
    }

    fn resize(&self, requested: usize) -> JsResult<bool> {
        let mut indexed = self.0.indexed.borrow_mut();
        let length = indexed.as_ref().and_then(|metadata| {
            metadata.range(requested..).rev()
                .find(|(_, descriptor)| !descriptor.attributes.configurable)
                .map(|(&index, _)| index + 1)
        }).unwrap_or(requested);
        let mut storage = self.0.elements.borrow_mut();
        let mut sparse = self.0.sparse.borrow_mut();
        if length <= storage.len() {
            match &mut *storage {
                ArrayStorage::Packed(values) => values.truncate(length),
                ArrayStorage::General(values) => values.truncate(length),
            }
        } else if sparse.is_none() && length - storage.len() <= MAX_DENSE_ARRAY_GAP {
            let values = storage.generalize();
            values.try_reserve(length - values.len()).map_err(|error| error.to_string())?;
            values.resize(length, Value::Hole);
        }
        if length > storage.len() {
            let sparse = sparse.get_or_insert_with(|| Box::new(SparseElements {
                length, values: BTreeMap::new(),
            }));
            sparse.length = length;
            sparse.values.retain(|&index, _| index < length);
        } else {
            *sparse = None;
        }
        if let Some(metadata) = indexed.as_mut() {
            metadata.retain(|&index, _| index < length);
            if metadata.is_empty() {
                *indexed = None;
            }
        }
        Ok(length == requested)
    }

    fn define_index(&self, index: usize, next: OwnProperty, attributes: PropertyAttributes) -> JsResult<()> {
        if !self.can_write_index(index) {
            return Err(JsError::Thrown(Value::error("TypeError", "array length is read-only")));
        }
        self.set(index, next.value)?;
        let mut indexed = self.0.indexed.borrow_mut();
        if attributes == PropertyAttributes::default() && next.accessor.is_none() {
            if let Some(metadata) = indexed.as_mut() {
                metadata.remove(&index);
                if metadata.is_empty() {
                    *indexed = None;
                }
            }
        } else {
            indexed.get_or_insert_with(Default::default).insert(index, ElementMetadata {
                attributes, accessor: next.accessor,
            });
        }
        Ok(())
    }

    fn can_write_index(&self, index: usize) -> bool {
        !self.0.length_read_only.get() || index < self.len_int() as usize
    }

    fn define_length(&self, update: PropertyUpdate) -> JsResult<()> {
        let length = update.value.as_ref().map(array_length_number).transpose()?;
        let read_only = self.0.length_read_only.get();
        if update.configurable == Some(true) || update.enumerable == Some(true)
            || update.getter.is_some() || update.setter.is_some()
            || read_only && (update.writable == Some(true)
                || length.is_some_and(|length| length != self.len_int() as usize))
        {
            return Err(JsError::Thrown(Value::error("TypeError", "cannot redefine array length")));
        }
        let resized = match length {
            Some(length) if !read_only => self.resize(length)?,
            _ => true,
        };
        if update.writable == Some(false) {
            self.0.length_read_only.set(true);
        }
        if !resized {
            return Err(JsError::Thrown(Value::error("TypeError", "cannot delete a non-configurable array element")));
        }
        Ok(())
    }

    fn delete_index(&self, index: usize) -> bool {
        let mut indexed = self.0.indexed.borrow_mut();
        if let Some(metadata) = indexed.as_mut() {
            if metadata.get(&index).is_some_and(|element| !element.attributes.configurable) {
                return false;
            }
            metadata.remove(&index);
            if metadata.is_empty() {
                *indexed = None;
            }
        }
        let mut storage = self.0.elements.borrow_mut();
        if index < storage.len() {
            storage.generalize()[index] = Value::Hole;
        } else if let Some(sparse) = self.0.sparse.borrow_mut().as_mut() {
            sparse.values.remove(&index);
        }
        true
    }

    fn named_method(&self, name: &str) -> Option<Value> {
        let named = self.0.named.borrow();
        let named = named.as_ref()?;
        let key: Vec<_> = name.encode_utf16().collect();
        named.get(&key).cloned()
    }

    pub fn own_push(&self) -> Option<Value> {
        self.named(&[112, 117, 115, 104])
    }

    pub fn packed(values: Vec<f64>) -> Self {
        Self::new(ArrayStorage::Packed(values))
    }

    #[inline]
    pub fn len(&self) -> f64 {
        self.len_int() as f64
    }

    #[inline(always)]
    pub fn len_int(&self) -> i64 {
        self.0.sparse.borrow().as_ref().map_or_else(
            || self.0.elements.borrow().len() as i64,
            |sparse| sparse.length as i64,
        )
    }

    #[inline(always)]
    pub fn get_number_int(&self, index: i64) -> JsResult<Option<f64>> {
        Self::number_element(self.get_numeric_int(index)?)
    }

    #[inline(always)]
    pub fn set_number_int(&self, index: i64, value: f64, strict: bool) -> JsResult<f64> {
        self.set_numeric(index as f64, Value::Number(value), strict)?;
        Ok(value)
    }

    #[inline]
    pub fn get_nested_number_int(&self, row: i64, col: i64) -> JsResult<Option<f64>> {
        let Value::Array(inner) = self.get_numeric_int(row)? else {
            return Err("cannot read properties of undefined".into());
        };
        inner.get_number_int(col)
    }

    #[inline]
    pub fn set_nested_number_int(&self, row: i64, col: i64, value: f64, strict: bool) -> JsResult<f64> {
        let Value::Array(inner) = self.get_numeric_int(row)? else {
            return Err("cannot set properties of undefined".into());
        };
        inner.set_number_int(col, value, strict)
    }

    #[inline(always)]
    pub fn get_number(&self, key: f64) -> JsResult<Option<f64>> {
        Self::number_element(self.get_numeric(key)?)
    }

    #[inline(always)]
    pub fn set_number(&self, key: f64, value: f64, strict: bool) -> JsResult<f64> {
        self.set_numeric(key, Value::Number(value), strict)?;
        Ok(value)
    }

    #[inline]
    pub fn set_number_opt(&self, key: f64, value: Option<f64>, strict: bool) -> JsResult<Option<f64>> {
        match value {
            Some(number) => self.set_number(key, number, strict).map(Some),
            None => {
                self.set_numeric(key, Value::Undefined, strict)?;
                Ok(None)
            }
        }
    }

    #[inline]
    pub fn get_nested_number(&self, row: f64, col: f64) -> JsResult<Option<f64>> {
        let Value::Array(inner) = self.get_numeric(row)? else {
            return Err("cannot read properties of undefined".into());
        };
        inner.get_number(col)
    }

    #[inline]
    pub fn set_nested_number(&self, row: f64, col: f64, value: f64, strict: bool) -> JsResult<f64> {
        let Value::Array(inner) = self.get_numeric(row)? else {
            return Err("cannot set properties of undefined".into());
        };
        inner.set_number(col, value, strict)
    }

    #[inline]
    pub fn set_nested_number_opt(
        &self,
        row: f64,
        col: f64,
        value: Option<f64>,
        strict: bool,
    ) -> JsResult<Option<f64>> {
        let Value::Array(inner) = self.get_numeric(row)? else {
            return Err("cannot set properties of undefined".into());
        };
        inner.set_number_opt(col, value, strict)
    }

    fn number_element(value: Value) -> JsResult<Option<f64>> {
        match value {
            Value::Undefined => Ok(None),
            Value::Number(number) => Ok(Some(number)),
            _ => Err("expected numeric array element".into()),
        }
    }

    fn own_element(&self, index: usize) -> Option<Value> {
        let storage = self.0.elements.borrow();
        if index >= storage.len() {
            drop(storage);
            return self.0.sparse.borrow().as_ref()?.values.get(&index).cloned();
        }
        match &*storage {
            ArrayStorage::Packed(values) => Some(Value::Number(values[index])),
            ArrayStorage::General(values) => (!matches!(values[index], Value::Hole)).then(|| values[index].clone()),
        }
    }

    #[inline(always)]
    pub fn get_numeric(&self, key: f64) -> JsResult<Value> {
        if self.0.indexed.borrow().is_none()
            && let Some(index) = numeric_index(key) && let Some(value) = self.own_element(index)
        {
            return Ok(value);
        }
        get(&Value::Array(self.clone()), &Value::Number(key))
    }

    #[inline(always)]
    pub fn get_numeric_int(&self, index: i64) -> JsResult<Value> {
        if self.0.indexed.borrow().is_none() && (0..i64::from(u32::MAX)).contains(&index)
            && let Some(value) = self.own_element(index as usize)
        {
            return Ok(value);
        }
        get(&Value::Array(self.clone()), &Value::Number(index as f64))
    }

    pub fn set_numeric(&self, key: f64, value: Value, strict: bool) -> JsResult<Value> {
        if self.0.indexed.borrow().is_none()
            && let Some(index) = numeric_index(key) && self.own_element(index).is_some()
        {
            return self.set(index, value);
        }
        set_property(&Value::Array(self.clone()), &Value::Number(key), value, strict)
    }

    fn set(&self, index: usize, value: Value) -> JsResult<Value> {
        let mut storage = self.0.elements.borrow_mut();
        let dense_length = storage.len();
        if index >= dense_length {
            let mut sparse = self.0.sparse.borrow_mut();
            if sparse.is_some() || index - dense_length > MAX_DENSE_ARRAY_GAP {
                let sparse = sparse.get_or_insert_with(|| Box::new(SparseElements {
                    length: dense_length, values: BTreeMap::new(),
                }));
                sparse.length = sparse.length.max(index + 1);
                sparse.values.insert(index, value.clone());
                return Ok(value);
            }
        }
        if let ArrayStorage::Packed(values) = &mut *storage
            && let Value::Number(number) = value
            && index <= values.len()
        {
            if index == values.len() {
                values.push(number);
            } else {
                values[index] = number;
            }
            return Ok(Value::Number(number));
        }
        let values = storage.generalize();
        if index >= values.len() {
            let additional = index + 1 - values.len();
            values
                .try_reserve(additional)
                .map_err(|error| error.to_string())?;
            values.resize(index + 1, Value::Hole);
        }
        values[index] = value.clone();
        Ok(value)
    }

    #[inline]
    pub fn push_number(&self, number: f64) -> JsResult<Value> {
        if self.0.length_read_only.get() || self.0.non_extensible.get() || self.has_indexed_metadata() || self.is_sparse() {
            return described_array_method(self, Value::Array(self.clone()), "push", &[Value::Number(number)]);
        }
        let mut storage = self.0.elements.borrow_mut();
        match &mut *storage {
            ArrayStorage::Packed(values) => values.push(number),
            ArrayStorage::General(values) => values.push(Value::Number(number)),
        }
        Ok(Value::Number(storage.len() as f64))
    }

    fn push(&self, args: &[Value]) -> Value {
        let mut storage = self.0.elements.borrow_mut();
        if let ArrayStorage::Packed(values) = &mut *storage
            && args.iter().all(|arg| matches!(arg, Value::Number(_)))
        {
            values.extend(args.iter().filter_map(|arg| match arg {
                Value::Number(number) => Some(*number),
                _ => None,
            }));
        } else {
            storage.generalize().extend_from_slice(args);
        }
        Value::Number(storage.len() as f64)
    }

    pub fn filled_number(len: f64, value: f64) -> JsResult<Self> {
        let count = numeric_index(len).ok_or("invalid array length")?;
        Ok(Self::packed(vec![value; count]))
    }

    fn pop(&self) -> Value {
        match &mut *self.0.elements.borrow_mut() {
            ArrayStorage::Packed(values) => values.pop().map(Value::Number),
            ArrayStorage::General(values) => values.pop(),
        }
        .unwrap_or(Value::Undefined)
        .materialize()
    }
}

#[inline]
pub fn get(target: &Value, key: &Value) -> JsResult<Value> {
    if let (Value::Object(object) | Value::Error(object), Value::Text(key)) = (target, key) {
        let storage = object.borrow();
        if storage.accessor(key).is_none() && !storage.global_bindings.contains_key(key.as_ref())
            && let Some(value) = storage.get(key)
        {
            return Ok(value.clone());
        }
    }
    let key = match key {
        Value::Text(text) => text.clone(),
        _ => property_key(key.clone())?,
    };
    if matches!(target, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot read a property of null or undefined")));
    }
    if matches!(target, Value::Promise(_)) && key.as_ref() == [116, 104, 101, 110] {
        return Ok(PROMISE_THEN.with(Clone::clone));
    }
    let Some(property) = lookup_property(target, &key)? else {
        return Ok(Value::Undefined);
    };
    match property.accessor {
        Some(accessor) if matches!(accessor.getter, Value::Undefined) => Ok(Value::Undefined),
        Some(accessor) => accessor.getter.call_with_receiver(target.clone(), &[]),
        None => Ok(property.value),
    }
}

fn lookup_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    if let Some(property) = own_property(target, key)? {
        return Ok(Some(property));
    }
    let mut parent = lookup_prototype(target)?;
    while !matches!(parent, Value::Null) {
        if let Some(property) = own_property(&parent, key)? {
            return Ok(Some(property));
        }
        parent = lookup_prototype(&parent)?;
    }
    Ok(None)
}

fn lookup_prototype(target: &Value) -> JsResult<Value> {
    match target {
        Value::Promise(_) => Ok(object_prototype()),
        _ => get_prototype_of(target.clone()),
    }
}

pub fn function_constructor() -> Value {
    FUNCTION_INTRINSICS.with(|intrinsics| intrinsics.0.clone())
}

fn function_prototype() -> Value {
    FUNCTION_INTRINSICS.with(|intrinsics| intrinsics.1.clone())
}

fn make_function_intrinsics() -> (Value, Value) {
    let prototype = Value::Function(Rc::new(Callable {
        body: Box::new(|_, _, _| Ok(Value::Undefined)),
        properties: RefCell::default(),
        constructable: false,
        parent: Some(object_prototype()),
        fixed_prototype: false,
    })).with_builtin_signature("", 0);
    let mut properties = ObjectStorage::default();
    properties.insert_hidden(JsText::Static(PROTOTYPE_KEY), prototype.clone());
    let constructor = Value::Function(Rc::new(Callable {
        body: Box::new(|_, _, _| Err("runtime-created JavaScript source is outside the native subset".into())),
        properties: RefCell::new(properties),
        constructable: true,
        parent: Some(prototype.clone()),
        fixed_prototype: true,
    })).with_builtin_signature("Function", 1);
    if let Value::Function(function) = &prototype {
        let mut properties = function.properties.borrow_mut();
        properties.insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
        let call = Value::compiled_function(false, |receiver, _, args| {
            let (this, rest) = args.split_first().unwrap_or((&Value::Undefined, &[]));
            receiver.call_with_receiver(this.clone(), rest)
        }).with_builtin_signature("call", 1);
        properties.insert_hidden(JsText::Static(&[99, 97, 108, 108]), call);
        let apply = Value::compiled_function(false, |receiver, _, args| {
            if !matches!(receiver, Value::Function(_)) {
                return Err(JsError::Thrown(Value::error("TypeError", "apply requires a callable receiver")));
            }
            let this = args.first().cloned().unwrap_or(Value::Undefined);
            let supplied = args.get(1).cloned().unwrap_or(Value::Undefined);
            if matches!(supplied, Value::Undefined | Value::Null) {
                return receiver.call_with_receiver(this, &[]);
            }
            if !supplied.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "apply arguments must be an object")));
            }
            let length = get(&supplied, &Value::static_text(&[108, 101, 110, 103, 116, 104]))?
                .number()?.max(0.0).floor().min(9_007_199_254_740_991.0) as usize;
            let mut values = Vec::new();
            values.try_reserve_exact(length).map_err(|_| JsError::Thrown(Value::error("RangeError", "too many apply arguments")))?;
            for index in 0..length {
                values.push(get(&supplied, &Value::Number(index as f64))?);
            }
            receiver.call_with_receiver(this, &values)
        }).with_builtin_signature("apply", 2);
        properties.insert_hidden(JsText::Static(&[97, 112, 112, 108, 121]), apply);
    }
    (constructor, prototype)
}

pub fn error_constructor(name: &'static str) -> Value {
    ERROR_INTRINSICS.with(|intrinsics| intrinsics[name].clone())
}

fn make_error_intrinsics() -> HashMap<&'static str, Value> {
    let mut intrinsics = HashMap::new();
    let mut base_prototype = None;
    for name in ["Error", "EvalError", "RangeError", "ReferenceError", "SyntaxError", "TypeError", "URIError"] {
        let parent = base_prototype.clone().unwrap_or_else(|| OBJECT_INTRINSICS.with(|(prototype, _)| prototype.clone()));
        let prototype = Rc::new(RefCell::new(ObjectStorage { prototype: Some(Value::Object(parent)), ..ObjectStorage::default() }));
        let body = move |_: Value, _: Value, args: &[Value]| {
            let message = match args.first() {
                None | Some(Value::Undefined) => None,
                Some(message) => Some(to_string(message.clone())?),
            };
            let cause = if let Some(options) = args.get(1).filter(|value| value.is_object())
                && has_property(Value::static_text(CAUSE_KEY), options.clone())?.truthy()
            {
                Some(get(options, &Value::static_text(CAUSE_KEY))?)
            } else {
                None
            };
            Ok(create_error(name, message, cause))
        };
        let mut properties = ObjectStorage::default();
        let name_value = Value::text_vec(name.encode_utf16().collect());
        properties.insert_hidden(JsText::Static(NAME_KEY), name_value.clone());
        properties.insert_hidden(JsText::Static(PROTOTYPE_KEY), Value::Object(prototype.clone()));
        properties.insert_hidden(JsText::Static(&[108, 101, 110, 103, 116, 104]), Value::Number(1.0));
        if name == "Error" {
            properties.insert_hidden(JsText::Static(&[105, 115, 69, 114, 114, 111, 114]),
                Value::function(|args| Ok(Value::Bool(matches!(args.first(), Some(Value::Error(_))))))
                    .with_builtin_signature("isError", 1));
        }
        let constructor = Value::Function(Rc::new(Callable {
            body: Box::new(body),
            properties: RefCell::new(properties),
            constructable: true,
            parent: intrinsics.get("Error").cloned(),
            fixed_prototype: true,
        }));
        {
            let mut storage = prototype.borrow_mut();
            storage.insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
            storage.insert_hidden(JsText::Static(NAME_KEY), name_value);
            storage.insert_hidden(JsText::Static(MESSAGE_KEY), Value::static_text(&[]));
            if name == "Error" {
                storage.insert_hidden(JsText::Static(TOSTRING_KEY),
                    Value::compiled_function(false, |receiver, _, _| error_to_string(receiver))
                        .with_builtin_signature("toString", 0));
            }
        }
        if name == "Error" {
            base_prototype = Some(prototype);
        }
        intrinsics.insert(name, constructor);
    }
    intrinsics
}

fn create_error(name: &'static str, message: Option<Value>, cause: Option<Value>) -> Value {
    let Value::Function(constructor) = error_constructor(name) else { unreachable!() };
    let Some(Value::Object(prototype)) = constructor.properties.borrow().get(PROTOTYPE_KEY).cloned() else {
        unreachable!("error intrinsics require their original prototype");
    };
    let mut storage = ObjectStorage { prototype: Some(Value::Object(prototype)), ..ObjectStorage::default() };
    if let Some(message) = message {
        storage.insert_hidden(JsText::Static(MESSAGE_KEY), message);
    }
    if let Some(cause) = cause {
        storage.insert_hidden(JsText::Static(CAUSE_KEY), cause);
    }
    Value::Error(Rc::new(RefCell::new(storage)))
}

fn error_to_string(receiver: Value) -> JsResult<Value> {
    if !receiver.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Error.prototype.toString requires an object")));
    }
    let name = get(&receiver, &Value::static_text(NAME_KEY))?;
    let name = if matches!(name, Value::Undefined) {
        "Error".encode_utf16().collect()
    } else {
        to_string(name)?.primitive_text()?
    };
    let message = get(&receiver, &Value::static_text(MESSAGE_KEY))?;
    let message = if matches!(message, Value::Undefined) {
        Vec::new()
    } else {
        to_string(message)?.primitive_text()?
    };
    let mut text = name;
    if !text.is_empty() && !message.is_empty() {
        text.extend([58, 32]);
    }
    text.extend(message);
    Ok(Value::text_vec(text))
}

pub fn array_prototype() -> Value {
    ARRAY_PROTOTYPE.with(|prototype| Value::Object(prototype.clone()))
}

pub fn string_function() -> Value {
    STRING_FUNCTION.with(Clone::clone)
}

pub fn number_function() -> Value {
    NUMBER_FUNCTION.with(Clone::clone)
}

pub fn boolean_function() -> Value {
    BOOLEAN_FUNCTION.with(Clone::clone)
}

fn primitive_constructor(
    name: &'static str,
    default: Value,
    convert: fn(&Value) -> JsResult<Value>,
) -> Value {
    let fallback = default.clone();
    let mut constructor = Value::compiled_function(true, move |receiver, new_target, args| {
        let value = match args.first() {
            Some(arg) => convert(arg)?,
            None => fallback.clone(),
        };
        if matches!(new_target, Value::Undefined) {
            return Ok(value);
        }
        let Value::Object(object) = &receiver else { unreachable!() };
        object.borrow_mut().boxed_primitive = Some(value);
        Ok(receiver)
    }).with_builtin_signature(name, 1);
    let Value::Function(function) = &mut constructor else { unreachable!() };
    Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
    function.ensure_prototype();
    if let Some(Value::Object(prototype)) = function.properties.borrow().get(PROTOTYPE_KEY) {
        let mut prototype = prototype.borrow_mut();
        install_primitive_methods(&mut prototype, &default);
        prototype.boxed_primitive = Some(default);
    }
    constructor
}

fn install_primitive_methods(prototype: &mut ObjectStorage, default: &Value) {
    let primitive_type = std::mem::discriminant(default);
    let numeric = matches!(default, Value::Number(_));
    let value_of = move |receiver: Value| {
        let value = match receiver {
            Value::Object(object) => object.borrow().boxed_primitive.clone(),
            primitive => Some(primitive),
        };
        value.filter(|value| std::mem::discriminant(value) == primitive_type)
            .ok_or_else(|| JsError::Thrown(Value::error("TypeError", "incompatible primitive receiver")))
    };
    prototype.insert_hidden(JsText::Static(VALUE_OF_KEY),
        Value::compiled_function(false, move |receiver, _, _| value_of(receiver))
            .with_builtin_signature("valueOf", 0));
    prototype.insert_hidden(JsText::Static(TOSTRING_KEY),
        Value::compiled_function(false, move |receiver, _, args| {
            let value = value_of(receiver)?;
            if numeric && let Some(radix) = args.first().filter(|arg| !matches!(arg, Value::Undefined)) {
                let radix = to_number(radix)?.trunc();
                if !(2.0..=36.0).contains(&radix) {
                    return Err(JsError::Thrown(Value::error("RangeError", "invalid number radix")));
                }
                if radix != 10.0 {
                    return Err("non-decimal Number.toString is outside the native subset".into());
                }
            }
            to_string(value)
        }).with_builtin_signature("toString", u8::from(numeric)));
}

pub fn json_object() -> Value {
    JSON.with(Clone::clone)
}

fn object_to_string(value: &Value) -> Value {
    let tag = match value {
        Value::Undefined | Value::Hole => "Undefined",
        Value::Null => "Null",
        Value::Bool(_) => "Boolean",
        Value::Number(_) => "Number",
        Value::Text(_) => "String",
        Value::Array(_) => "Array",
        Value::Function(_) => "Function",
        Value::Error(_) => "Error",
        Value::Promise(_) => "Promise",
        Value::Namespace(_) => "Module",
        Value::Object(object) => match &object.borrow().boxed_primitive {
            Some(Value::Bool(_)) => "Boolean",
            Some(Value::Number(_)) => "Number",
            Some(Value::Text(_)) => "String",
            _ => "Object",
        },
    };
    Value::text_vec(format!("[object {tag}]").encode_utf16().collect())
}

fn map_array_like(receiver: Value, args: &[Value]) -> JsResult<Value> {
    if matches!(receiver, Value::Undefined | Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "map requires a receiver")));
    }
    let receiver = sloppy_receiver(receiver);
    let length = get(&receiver, &Value::static_text(&[108, 101, 110, 103, 116, 104]))?
        .number()?.max(0.0).floor();
    let callback = args.first().cloned().unwrap_or(Value::Undefined);
    if !matches!(callback, Value::Function(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "map callback must be callable")));
    }
    if length > f64::from(u32::MAX) {
        return Err(JsError::Thrown(Value::error("RangeError", "invalid array length")));
    }
    let this_arg = args.get(1).cloned().unwrap_or(Value::Undefined);
    if matches!(&receiver, Value::Array(array) if array.is_sparse()) {
        let result = ArrayHandle::packed(Vec::new());
        result.resize(length as usize)?;
        let mut cursor = 0;
        while let Some(index) = next_array_iteration_index(&receiver, cursor, length as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), receiver.clone())?.truthy() {
                let value = get(&receiver, &key)?;
                let mapped = callback.clone().call_with_receiver(this_arg.clone(), &[value, key, receiver.clone()])?;
                result.set(index as usize, mapped)?;
            }
        }
        return Ok(Value::Array(result));
    }
    let mut result = Vec::new();
    result.try_reserve_exact(length as usize).map_err(|_| "array length exceeds available memory")?;
    for index in 0..length as usize {
        let position = Value::Number(index as f64);
        result.push(if has_property(position.clone(), receiver.clone())?.truthy() {
            let value = get(&receiver, &position)?;
            callback.clone().call_with_receiver(this_arg.clone(), &[value, position, receiver.clone()])?
        } else {
            Value::Hole
        });
    }
    Ok(Value::array(result))
}

fn next_array_iteration_index(target: &Value, start: u64, end: u64) -> JsResult<Option<u64>> {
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
    let mut parent = array_prototype();
    while !matches!(parent, Value::Null) {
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

pub fn object_prototype() -> Value {
    OBJECT_INTRINSICS.with(|(prototype, _)| Value::Object(prototype.clone()))
}

pub fn object_function() -> Value {
    OBJECT_INTRINSICS.with(|(_, constructor)| constructor.clone())
}

fn make_object_constructor(prototype: &ObjectHandle) -> Value {
    let mut constructor = Value::compiled_function(true, |receiver, new_target, args| {
        let value = args.first().cloned().unwrap_or(Value::Undefined);
        if matches!(value, Value::Undefined | Value::Null) {
            return Ok(if matches!(new_target, Value::Undefined) { Value::object() } else { receiver });
        }
        object_receiver(value)
    }).with_builtin_signature("Object", 1);
    let Value::Function(function) = &mut constructor else { unreachable!() };
    Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
    let mut properties = function.properties.borrow_mut();
    properties.insert_hidden(JsText::Static(PROTOTYPE_KEY), Value::Object(prototype.clone()));
    type ObjectMethod = fn(&[Value]) -> JsResult<Value>;
    let methods: [(&str, u8, ObjectMethod); 19] = [
        ("keys", 1, |args| object_keys(argument(args, 0))),
        ("values", 1, |args| object_enumerate(argument(args, 0), false)),
        ("entries", 1, |args| object_enumerate(argument(args, 0), true)),
        ("assign", 2, object_assign),
        ("defineProperty", 3, |args| define_property(argument(args, 0), argument(args, 1), argument(args, 2))),
        ("defineProperties", 2, |args| define_properties(argument(args, 0), argument(args, 1))),
        ("getOwnPropertyDescriptor", 2, |args| get_own_property_descriptor(argument(args, 0), argument(args, 1))),
        ("getOwnPropertyDescriptors", 1, |args| get_own_property_descriptors(argument(args, 0))),
        ("getOwnPropertyNames", 1, |args| own_property_keys(argument(args, 0), true)),
        ("getPrototypeOf", 1, |args| get_prototype_of(argument(args, 0))),
        ("setPrototypeOf", 2, |args| set_prototype_of(argument(args, 0), argument(args, 1))),
        ("hasOwn", 2, |args| has_own(argument(args, 0), argument(args, 1))),
        ("preventExtensions", 1, |args| prevent_extensions(argument(args, 0))),
        ("isExtensible", 1, |args| Ok(Value::Bool(is_extensible(&argument(args, 0))))),
        ("seal", 1, |args| set_integrity_level(argument(args, 0), false)),
        ("freeze", 1, |args| set_integrity_level(argument(args, 0), true)),
        ("isSealed", 1, |args| test_integrity_level(argument(args, 0), false).map(Value::Bool)),
        ("isFrozen", 1, |args| test_integrity_level(argument(args, 0), true).map(Value::Bool)),
        ("create", 2, |args| {
            let target = object_create(argument(args, 0))?;
            match argument(args, 1) {
                Value::Undefined => Ok(target),
                descriptors => define_properties(target, descriptors),
            }
        }),
    ];
    for (name, length, method) in methods {
        properties.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| method(args)).with_builtin_signature(name, length));
    }
    drop(properties);
    prototype.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), Value::Function(function.clone()));
    constructor
}

fn argument(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or(Value::Undefined)
}

fn ordinary_storage(target: &Value) -> Option<&RefCell<ObjectStorage>> {
    match target {
        Value::Object(object) | Value::Error(object) => Some(object),
        Value::Function(function) => Some(&function.properties),
        _ => None,
    }
}

fn is_extensible(target: &Value) -> bool {
    if let Some(storage) = ordinary_storage(target) {
        return !storage.borrow().non_extensible;
    }
    match target {
        Value::Array(array) => !array.0.non_extensible.get(),
        Value::Promise(_) => true,
        _ => false,
    }
}

fn prevent_extensions(target: Value) -> JsResult<Value> {
    if let Value::Function(function) = &target {
        function.ensure_prototype();
    }
    if let Some(storage) = ordinary_storage(&target) {
        storage.borrow_mut().non_extensible = true;
    } else if let Value::Array(array) = &target {
        array.0.non_extensible.set(true);
    } else if matches!(target, Value::Promise(_)) {
        return Err("preventing extensions on this object is outside the native subset".into());
    }
    Ok(target)
}

fn set_integrity_level(target: Value, frozen: bool) -> JsResult<Value> {
    prevent_extensions(target.clone())?;
    if let Some(storage) = ordinary_storage(&target) {
        let mut storage = storage.borrow_mut();
        for key in storage.insertion_order.clone() {
            let mut attributes = storage.attributes(&key);
            attributes.configurable = false;
            attributes.writable &= !frozen;
            storage.set_attributes(key, attributes);
        }
    } else if let Value::Array(array) = &target {
        let Value::Array(keys) = own_property_keys(target.clone(), true)? else { unreachable!() };
        for position in 0..keys.len_int() {
            let Some(Value::Text(key)) = keys.own_element(position as usize) else { unreachable!() };
            if length_key(&key) {
                if frozen {
                    array.0.length_read_only.set(true);
                }
            } else if let Some(index) = index(&key) {
                let Some(property) = own_property(&target, &key)? else { continue };
                let attributes = PropertyAttributes {
                    writable: property.writable && !frozen,
                    enumerable: property.enumerable,
                    configurable: false,
                };
                array.define_index(index, property, attributes)?;
            } else if let Some(named) = array.0.named.borrow_mut().as_mut() {
                let mut attributes = named.attributes(&key);
                attributes.configurable = false;
                attributes.writable &= !frozen;
                named.set_attributes(key, attributes);
            }
        }
    } else if frozen && let Value::Namespace(exports) = &target && !exports.is_empty() {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot freeze a module namespace with exports")));
    }
    Ok(target)
}

fn test_integrity_level(target: Value, frozen: bool) -> JsResult<bool> {
    if is_extensible(&target) {
        return Ok(false);
    }
    if let Value::Array(_) = &target {
        let Value::Array(keys) = own_property_keys(target.clone(), true)? else { unreachable!() };
        for index in 0..keys.len_int() {
            let Some(Value::Text(key)) = keys.own_element(index as usize) else { unreachable!() };
            if let Some(property) = own_property(&target, &key)?
                && (property.configurable || frozen && property.writable)
            {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if let Some(storage) = ordinary_storage(&target) {
        let keys = storage.borrow().insertion_order.clone();
        for key in keys {
            if let Some(property) = own_property(&target, &key)?
                && (property.configurable || frozen && property.writable)
            {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    Ok(!frozen || !matches!(target, Value::Namespace(exports) if !exports.is_empty()))
}

fn primitive_prototype(value: &Value) -> Option<Value> {
    let constructor = match value {
        Value::Bool(_) => boolean_function(),
        Value::Number(_) => number_function(),
        Value::Text(_) => string_function(),
        _ => return None,
    };
    let Value::Function(function) = constructor else { unreachable!() };
    function.properties.borrow().get(PROTOTYPE_KEY).cloned()
}

fn prototype_value(value: Value) -> JsResult<Option<Value>> {
    match value {
        Value::Object(_) | Value::Function(_) | Value::Error(_) => Ok(Some(value)),
        Value::Null => Ok(None),
        _ => Err(JsError::Thrown(Value::error("TypeError", "expected an ordinary object or null prototype"))),
    }
}

pub fn object_create(prototype: Value) -> JsResult<Value> {
    Ok(Value::Object(Rc::new(RefCell::new(ObjectStorage {
        prototype: prototype_value(prototype)?,
        ..ObjectStorage::default()
    }))))
}

pub fn get_prototype_of(value: Value) -> JsResult<Value> {
    match value {
        Value::Function(function) => Ok(function.parent.clone().unwrap_or_else(function_prototype)),
        Value::Array(_) => Ok(array_prototype()),
        Value::Object(object) | Value::Error(object) => Ok(object.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Namespace(_) => Ok(Value::Null),
        Value::Bool(_) | Value::Number(_) | Value::Text(_) => Ok(primitive_prototype(&value).unwrap()),
        Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot get prototype of null or undefined"))),
        _ => Err("prototype lookup for this value is outside the native subset".into()),
    }
}

pub fn set_prototype_of(target: Value, prototype: Value) -> JsResult<Value> {
    if matches!(target, Value::Undefined | Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot set prototype of null or undefined")));
    }
    if !prototype.is_object() && !matches!(prototype, Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "expected an object or null prototype")));
    }
    if !target.is_object() {
        return Ok(target);
    }
    let prototype = prototype_value(prototype)?;
    let requested = prototype.clone().unwrap_or(Value::Null);
    if get_prototype_of(target.clone())?.equals(&requested) {
        return Ok(target);
    }
    let (Value::Object(object) | Value::Error(object)) = &target else {
        return Err(JsError::Thrown(Value::error("TypeError", "expected an ordinary object")));
    };
    if object.borrow().non_extensible {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot change prototype of a non-extensible object")));
    }
    if OBJECT_INTRINSICS.with(|(root, _)| Rc::ptr_eq(object, root)) && prototype.is_some() {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot change Object.prototype's prototype")));
    }
    let mut parent = prototype.clone().unwrap_or(Value::Null);
    while !matches!(parent, Value::Null) {
        if parent.equals(&target) {
            return Err(JsError::Thrown(Value::error("TypeError", "cyclic object prototype")));
        }
        parent = get_prototype_of(parent)?;
    }
    object.borrow_mut().prototype = prototype;
    Ok(target)
}

pub fn instance_of(value: Value, constructor: Value) -> JsResult<Value> {
    if !matches!(constructor, Value::Function(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "instanceof requires a callable object")));
    }
    if !value.is_object() {
        return Ok(Value::Bool(false));
    }
    let prototype = get(&constructor, &Value::static_text(PROTOTYPE_KEY))?;
    if !prototype.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "constructor prototype is not an object")));
    }
    let mut current = get_prototype_of(value)?;
    while !matches!(current, Value::Null) {
        if current.equals(&prototype) {
            return Ok(Value::Bool(true));
        }
        current = get_prototype_of(current)?;
    }
    Ok(Value::Bool(false))
}

fn owns_key(target: &Value, key: &[u16]) -> JsResult<bool> {
    match target {
        Value::Object(object) | Value::Error(object) => {
            let object = object.borrow();
            Ok(object.global_bindings.contains_key(key) || object.get(key).is_some() || object.boxed_string_key(key))
        }
        Value::Function(function) => {
            Ok((function.constructable && key == PROTOTYPE_KEY)
                || function.properties.borrow().get(key).is_some())
        }
        Value::Array(array) => {
            if length_key(key) {
                return Ok(true);
            }
            let Some(index) = index(key) else {
                return Ok(array.named(key).is_some());
            };
            Ok(array.own_element(index).is_some())
        }
        Value::Text(text) => Ok(length_key(key) || index(key).is_some_and(|index| index < text.len())),
        Value::Namespace(exports) => match exports.iter().find(|(name, _)| name.as_ref() == key) {
            Some((_, binding)) => binding.get().map(|_| true),
            None => Ok(false),
        },
        Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
        Value::Number(_) | Value::Bool(_) => Ok(false),
        _ => Err("own property checks for this value are outside the native subset".into()),
    }
}

#[derive(Clone)]
struct Accessor {
    getter: Value,
    setter: Value,
}

struct OwnProperty {
    value: Value,
    accessor: Option<Accessor>,
    writable: bool,
    enumerable: bool,
    configurable: bool,
}

impl OwnProperty {
    fn new(value: Value, writable: bool, enumerable: bool, configurable: bool) -> Self {
        Self { value, accessor: None, writable, enumerable, configurable }
    }

    fn into_object(self) -> Value {
        let object = Value::object();
        if let Value::Object(storage) = &object {
            let mut storage = storage.borrow_mut();
            let fields = match self.accessor {
                Some(accessor) => [("get", accessor.getter), ("set", accessor.setter)],
                None => [("value", self.value), ("writable", Value::Bool(self.writable))],
            };
            for (name, value) in fields.into_iter().chain([
                ("enumerable", Value::Bool(self.enumerable)),
                ("configurable", Value::Bool(self.configurable)),
            ]) {
                storage.insert(JsText::Owned(Rc::new(name.encode_utf16().collect())), value);
            }
        }
        object
    }
}

fn stored_property(storage: &ObjectStorage, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    if let Some(accessor) = storage.accessor(key) {
        let attributes = storage.attributes(key);
        return Ok(Some(OwnProperty {
            value: Value::Undefined, accessor: Some(accessor.clone()), writable: false,
            enumerable: attributes.enumerable, configurable: attributes.configurable,
        }));
    }
    let binding = storage.global_bindings.get(key);
    let value = match binding {
        Some(binding) => Some(binding.get()?),
        None => storage.get(key).cloned(),
    };
    if let Some(value) = value {
        return Ok(Some(OwnProperty::new(
            value,
            !storage.is_read_only(key),
            storage.attributes(key).enumerable,
            binding.is_none() && storage.attributes(key).configurable,
        )));
    }
    if let Some(Value::Text(text)) = &storage.boxed_primitive {
        return Ok(string_data_property(text, key));
    }
    Ok(None)
}

fn string_data_property(text: &JsText, key: &[u16]) -> Option<OwnProperty> {
    if length_key(key) {
        return Some(OwnProperty::new(Value::Number(text.len() as f64), false, false, false));
    }
    index(key).and_then(|index| text.get(index))
        .map(|unit| OwnProperty::new(Value::text(&[*unit]), false, true, false))
}

fn own_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    match target {
        Value::Object(object) | Value::Error(object) => stored_property(&object.borrow(), key),
        Value::Function(function) => {
            let prototype = function.constructable && key == PROTOTYPE_KEY;
            if prototype {
                function.ensure_prototype();
            }
            let mut property = stored_property(&function.properties.borrow(), key)?;
            if prototype && let Some(descriptor) = &mut property {
                descriptor.writable &= !function.fixed_prototype;
                descriptor.configurable = false;
            }
            Ok(property)
        }
        Value::Array(array) => {
            if length_key(key) {
                return Ok(Some(OwnProperty::new(Value::Number(array.len()), !array.0.length_read_only.get(), false, false)));
            }
            if let Some(index) = index(key) {
                if let Some(indexed) = array.0.indexed.borrow().as_ref()
                    && let Some(metadata) = indexed.get(&index)
                {
                    return Ok(Some(OwnProperty {
                        value: array.own_element(index).unwrap_or(Value::Undefined),
                        accessor: metadata.accessor.clone(),
                        writable: metadata.attributes.writable,
                        enumerable: metadata.attributes.enumerable,
                        configurable: metadata.attributes.configurable,
                    }));
                }
                return Ok(array.own_element(index).map(|value| OwnProperty::new(value, true, true, true)));
            }
            match array.0.named.borrow().as_ref() {
                Some(storage) => stored_property(storage, key),
                None => Ok(None),
            }
        }
        Value::Text(text) => Ok(string_data_property(text, key)),
        Value::Namespace(exports) => exports.iter().find(|(name, _)| name.as_ref() == key)
            .map(|(_, binding)| binding.get().map(|value| OwnProperty::new(value, true, true, false)))
            .transpose(),
        Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
        _ => Ok(None),
    }
}

fn get_own_property_descriptor(target: Value, key: Value) -> JsResult<Value> {
    if matches!(target, Value::Undefined | Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined")));
    }
    let key = to_string(key)?.primitive_text()?;
    Ok(own_property(&target, &key)?.map_or(Value::Undefined, OwnProperty::into_object))
}

#[derive(Default)]
struct PropertyUpdate {
    value: Option<Value>,
    getter: Option<Value>,
    setter: Option<Value>,
    writable: Option<bool>,
    enumerable: Option<bool>,
    configurable: Option<bool>,
}

impl PropertyUpdate {
    fn read(descriptor: Value) -> JsResult<Self> {
        if !descriptor.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "property descriptor must be an object")));
        }
        let field = |name: &str| -> JsResult<Option<Value>> {
            let key = Value::text_vec(name.encode_utf16().collect());
            if has_property(key.clone(), descriptor.clone())?.truthy() {
                Ok(Some(get(&descriptor, &key)?))
            } else {
                Ok(None)
            }
        };
        let enumerable = field("enumerable")?.map(|value| value.truthy());
        let configurable = field("configurable")?.map(|value| value.truthy());
        let value = field("value")?;
        let writable = field("writable")?.map(|value| value.truthy());
        let getter = field("get")?;
        if getter.as_ref().is_some_and(|method| !matches!(method, Value::Undefined | Value::Function(_))) {
            return Err(JsError::Thrown(Value::error("TypeError", "invalid property getter")));
        }
        let setter = field("set")?;
        if setter.as_ref().is_some_and(|method| !matches!(method, Value::Undefined | Value::Function(_))) {
            return Err(JsError::Thrown(Value::error("TypeError", "invalid property setter")));
        }
        if (getter.is_some() || setter.is_some()) && (value.is_some() || writable.is_some()) {
            return Err(JsError::Thrown(Value::error("TypeError", "invalid property descriptor")));
        }
        Ok(Self { value, getter, setter, writable, enumerable, configurable })
    }

    fn complete(self, current: Option<&OwnProperty>) -> OwnProperty {
        let existing_accessor = current.and_then(|property| property.accessor.as_ref());
        let accessor = self.getter.is_some() || self.setter.is_some()
            || (self.value.is_none() && self.writable.is_none() && existing_accessor.is_some());
        let enumerable = self.enumerable.unwrap_or_else(|| current.is_some_and(|property| property.enumerable));
        let configurable = self.configurable.unwrap_or_else(|| current.is_some_and(|property| property.configurable));
        if accessor {
            let accessor = Accessor {
                getter: self.getter.unwrap_or_else(|| existing_accessor.map_or(Value::Undefined, |existing| existing.getter.clone())),
                setter: self.setter.unwrap_or_else(|| existing_accessor.map_or(Value::Undefined, |existing| existing.setter.clone())),
            };
            return OwnProperty { value: Value::Undefined, accessor: Some(accessor), writable: false, enumerable, configurable };
        }
        OwnProperty::new(
            self.value.unwrap_or_else(|| current.map_or(Value::Undefined, |property| property.value.clone())),
            self.writable.unwrap_or_else(|| current.is_some_and(|property| property.writable)),
            enumerable,
            configurable,
        )
    }
}

fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) =>
            left.to_bits() == right.to_bits() || left.is_nan() && right.is_nan(),
        _ => left.equals(right),
    }
}

pub fn loose_equal(left: &Value, right: &Value) -> JsResult<bool> {
    if std::mem::discriminant(left) == std::mem::discriminant(right) {
        return Ok(left.equals(right));
    }
    match (left, right) {
        (Value::Undefined | Value::Hole, Value::Null | Value::Undefined | Value::Hole)
        | (Value::Null, Value::Undefined | Value::Hole) => Ok(true),
        (Value::Number(number), text @ Value::Text(_))
        | (text @ Value::Text(_), Value::Number(number)) => Ok(*number == text.number()?),
        (Value::Bool(value), right) => loose_equal(&Value::Number(f64::from(u8::from(*value))), right),
        (left, Value::Bool(value)) => loose_equal(left, &Value::Number(f64::from(u8::from(*value)))),
        (object, primitive @ (Value::Number(_) | Value::Text(_))) if object.is_object() =>
            loose_equal(&ordinary_to_primitive(object, [VALUE_OF_KEY, TOSTRING_KEY])?, primitive),
        (primitive @ (Value::Number(_) | Value::Text(_)), object) if object.is_object() =>
            loose_equal(primitive, &ordinary_to_primitive(object, [VALUE_OF_KEY, TOSTRING_KEY])?),
        _ => Ok(false),
    }
}

fn array_join(receiver: Value, separator: Value) -> JsResult<Value> {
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

fn join_elements(receiver: &Value, length: u64, separator: &[u16]) -> JsResult<Value> {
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

fn define_property(target: Value, key: Value, descriptor: Value) -> JsResult<Value> {
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "property target must be an object")));
    }
    let key = property_key(key)?;
    let update = PropertyUpdate::read(descriptor)?;
    apply_property_update(&target, key, update)?;
    Ok(target)
}

fn apply_property_update(target: &Value, key: JsText, update: PropertyUpdate) -> JsResult<()> {
    if let Value::Array(array) = target && length_key(&key) {
        array.define_length(update)?;
        return Ok(());
    }
    let current = own_property(target, &key)?;
    if current.is_none() && !is_extensible(target) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot add a property to a non-extensible object")));
    }
    let next = update.complete(current.as_ref());
    if let Some(current) = current && !current.configurable {
        let incompatible = match (&current.accessor, &next.accessor) {
            (Some(current), Some(next)) =>
                !same_value(&current.getter, &next.getter) || !same_value(&current.setter, &next.setter),
            (None, None) => !current.writable && (next.writable || !same_value(&current.value, &next.value)),
            _ => true,
        };
        if next.configurable || next.enumerable != current.enumerable || incompatible {
            return Err(JsError::Thrown(Value::error("TypeError", "cannot redefine a non-configurable property")));
        }
    }
    let attributes = PropertyAttributes {
        writable: next.writable, enumerable: next.enumerable, configurable: next.configurable,
    };
    match target {
        Value::Object(object) | Value::Error(object) => {
            let mut storage = object.borrow_mut();
            if !storage.boxed_string_key(&key) {
                if let Some(binding) = storage.global_bindings.get(key.as_ref()) {
                    if storage.attributes(&key).writable {
                        binding.set(next.value.clone(), true)?;
                    }
                }
                if let Some(accessor) = next.accessor {
                    storage.define_accessor(key, accessor, attributes);
                } else {
                    storage.define_data(key, next.value, attributes);
                }
            }
        }
        Value::Function(function) => {
            function.ensure_prototype();
            let mut storage = function.properties.borrow_mut();
            if let Some(accessor) = next.accessor {
                storage.define_accessor(key, accessor, attributes);
            } else {
                storage.define_data(key, next.value, attributes);
            }
        }
        Value::Array(array) if !length_key(&key) => {
            if let Some(index) = index(&key) {
                array.define_index(index, next, attributes)?;
            } else {
                let mut named = array.0.named.borrow_mut();
                let storage = named.get_or_insert_with(Default::default);
                if let Some(accessor) = next.accessor {
                    storage.define_accessor(key, accessor, attributes);
                } else {
                    storage.define_data(key, next.value, attributes);
                }
            }
        }
        _ => return Err("defining properties on this object is outside the native subset".into()),
    }
    Ok(())
}

pub fn has_own(target: Value, key: Value) -> JsResult<Value> {
    Ok(Value::Bool(owns_key(&target, &key.primitive_text()?)?))
}

pub fn has_property(key: Value, mut target: Value) -> JsResult<Value> {
    let key = property_key(key)?;
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "in requires an object")));
    }
    while !matches!(target, Value::Null) {
        let owns = match &target {
            Value::Namespace(exports) => exports.iter().any(|(name, _)| name.as_ref() == key.as_ref()),
            Value::Promise(_) => key.as_ref() == [116, 104, 101, 110],
            _ => owns_key(&target, &key)?,
        };
        if owns {
            return Ok(Value::Bool(true));
        }
        target = lookup_prototype(&target)?;
    }
    Ok(Value::Bool(false))
}

pub fn delete_property(target: Value, key: Value, strict: bool) -> JsResult<Value> {
    if matches!(target, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot delete a property of null or undefined")));
    }
    let key = to_string(key)?;
    let Value::Text(key) = key else { unreachable!() };
    let key = key.as_ref();
    let deleted = match target {
        Value::Object(object) | Value::Error(object) => object.borrow_mut().delete(key),
        Value::Function(function) => {
            // Constructable functions have a non-configurable prototype even
            // before its value has been materialized.
            !(function.constructable && key == PROTOTYPE_KEY)
                && function.properties.borrow_mut().delete(key)
        }
        Value::Array(_) if length_key(key) => false,
        Value::Array(array) => {
            if let Some(index) = index(key) {
                array.delete_index(index)
            } else {
                array.0.named.borrow_mut().as_mut().is_none_or(|named| named.delete(key))
            }
        }
        Value::Text(text) => !length_key(key) && !index(key).is_some_and(|index| index < text.len()),
        Value::Namespace(exports) => !exports.iter().any(|(name, _)| name.as_ref() == key),
        _ => true,
    };
    if !deleted && strict {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot delete a non-configurable property")));
    }
    Ok(Value::Bool(deleted))
}

#[inline]
pub fn set(target: &Value, key: &Value, value: Value) -> JsResult<Value> {
    set_property(target, key, value, false)
}

pub fn property_key(key: Value) -> JsResult<JsText> {
    if key.is_object() { to_string(key)?.key_rc() } else { key.key_rc() }
}

pub fn define_literal_property(target: &Value, key: JsText, value: Value, prototype_setter: bool) -> JsResult<()> {
    if prototype_setter && key.iter().copied().eq("__proto__".encode_utf16()) {
        if value.is_object() || matches!(value, Value::Null) {
            set_prototype_of(target.clone(), value)?;
        }
        return Ok(());
    }
    let Value::Object(object) = target else { unreachable!("object literal target") };
    object.borrow_mut().define_data(key, value, PropertyAttributes::default());
    Ok(())
}

pub fn define_literal_accessor(target: &Value, key: JsText, method: Value, getter: bool) {
    let Value::Object(object) = target else { unreachable!("object literal target") };
    let mut storage = object.borrow_mut();
    let mut accessor = storage.accessor(&key).cloned().unwrap_or(Accessor {
        getter: Value::Undefined, setter: Value::Undefined,
    });
    if getter {
        accessor.getter = method;
    } else {
        accessor.setter = method;
    }
    storage.define_accessor(key, accessor, PropertyAttributes { writable: false, ..PropertyAttributes::default() });
}

pub fn set_property(target: &Value, key: &Value, value: Value, strict: bool) -> JsResult<Value> {
    let key = property_key(key.clone())?;
    if matches!(target, Value::Namespace(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "module namespace properties are read-only")));
    }
    if let Some(property) = lookup_property(target, &key)? {
        if let Some(accessor) = property.accessor {
            if matches!(accessor.setter, Value::Undefined) {
                return reject_property_write(value, strict);
            }
            accessor.setter.call_with_receiver(target.clone(), &[value.clone()])?;
            return Ok(value);
        }
        if !property.writable {
            return reject_property_write(value, strict);
        }
    }
    if !is_extensible(target) && !owns_key(target, &key)? {
        return reject_property_addition(value, strict);
    }
    match target {
        Value::Array(array) => {
            if let Some(index) = index(&key) {
                if !array.can_write_index(index) {
                    return reject_property_write(value, strict);
                }
                return array.set(index, value);
            }
            if length_key(&key) {
                if !array.set_length(&value)? {
                    return reject_property_write(value, strict);
                }
            } else {
                array.set_named(key, value.clone());
            }
        }
        Value::Object(object) | Value::Error(object) => {
            let mut storage = object.borrow_mut();
            if let Some(binding) = storage.global_bindings.get(key.as_ref()) {
                binding.set(value.clone(), true)?;
            } else {
                storage.insert(key, value.clone());
            }
        }
        Value::Function(function) => {
            function.ensure_prototype();
            function.properties.borrow_mut().insert(key, value.clone());
        }
        _ => return reject_property_write(value, strict),
    }
    Ok(value)
}

fn reject_property_write(value: Value, strict: bool) -> JsResult<Value> {
    if strict {
        Err(JsError::Thrown(Value::error("TypeError", "property is read-only")))
    } else {
        Ok(value)
    }
}

fn reject_property_addition(value: Value, strict: bool) -> JsResult<Value> {
    if strict {
        Err(JsError::Thrown(Value::error("TypeError", "cannot add a property to a non-extensible object")))
    } else {
        Ok(value)
    }
}

pub enum MethodCall {
    Property { receiver: Value, callee: Value },
    Intrinsic { receiver: Value, name: &'static str },
}

impl MethodCall {
    pub fn invoke(self, args: Vec<Value>) -> JsResult<Value> {
        match self {
            Self::Property { receiver, callee } => callee.call_with_receiver(receiver, &args),
            Self::Intrinsic { receiver, name } => method(receiver, name, args),
        }
    }
}

pub fn prepare_method(receiver: Value, name: &'static str) -> JsResult<MethodCall> {
    if let Value::Array(array) = &receiver
        && let Some(callee) = array.named_method(name)
    {
        return Ok(MethodCall::Property { receiver, callee });
    }
    let is_intrinsic = match receiver {
        Value::Array(_) | Value::Promise(_) => !matches!(name, "join" | "toString" | "toLocaleString" | "propertyIsEnumerable"),
        Value::Text(_) => !matches!(name, "valueOf" | "toString" | "propertyIsEnumerable"),
        _ => false,
    };
    if is_intrinsic {
        Ok(MethodCall::Intrinsic { receiver, name })
    } else {
        let callee = get(&receiver, &Value::text_vec(name.encode_utf16().collect()))?;
        Ok(MethodCall::Property { receiver, callee })
    }
}

pub fn method(target: Value, key: &'static str, args: Vec<Value>) -> JsResult<Value> {
    if let Value::Array(array) = &target
        && (array.has_indexed_metadata() || array.0.length_read_only.get() || array.0.non_extensible.get()
            || array.is_sparse())
    {
        return described_array_method(array, target.clone(), key, &args);
    }
    if let Value::Promise(promise) = target {
        let first = args.first().cloned().unwrap_or(Value::Undefined);
        return match key {
            "then" => Ok(promise.then(first, args.get(1).cloned().unwrap_or(Value::Undefined))),
            "catch" => Ok(promise.then(Value::Undefined, first)),
            _ => Err(JsError::Thrown(Value::error("TypeError", "unsupported Promise method"))),
        };
    }
    match (target, key, args.as_slice()) {
        (Value::Array(values), "push", args) => Ok(values.push(args)),
        (Value::Array(values), "pop", []) => Ok(values.pop()),
        (Value::Text(text), "trim", []) => {
            let whitespace = |unit: &u16| matches!(*unit, 9..=13 | 32 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028..=0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff);
            let start = text
                .iter()
                .position(|unit| !whitespace(unit))
                .unwrap_or(text.len());
            let end = text
                .iter()
                .rposition(|unit| !whitespace(unit))
                .map_or(start, |index| index + 1);
            Ok(Value::Text(text.slice_range(start, end)))
        }
        (Value::Text(text), "split", [Value::Text(separator)]) => {
            if separator.is_empty() {
                return Ok(Value::array(
                    text.iter().map(|unit| Value::text(&[*unit])).collect(),
                ));
            }
            let slice = &text[..];
            let mut pos = 0;
            let mut parts = Vec::new();
            if separator.len() == 1 {
                let sep = separator[0];
                while let Some(rel) = slice[pos..].iter().position(|&u| u == sep) {
                    parts.push(Value::Text(text.slice_range(pos, pos + rel)));
                    pos += rel + 1;
                }
            } else {
                while let Some(rel) = slice[pos..]
                    .windows(separator.len())
                    .position(|window| window == &separator[..])
                {
                    parts.push(Value::Text(text.slice_range(pos, pos + rel)));
                    pos += rel + separator.len();
                }
            }
            parts.push(Value::Text(text.slice_range(pos, slice.len())));
            Ok(Value::array(parts))
        }
        (Value::Text(text), "charCodeAt", args) => {
            let idx = match args.first() {
                None => 0.0,
                Some(v) => v.number()?,
            };
            if let Some(i) = numeric_index(idx)
                && let Some(&unit) = text.get(i)
            {
                Ok(Value::Number(f64::from(unit)))
            } else {
                Ok(Value::Number(f64::NAN))
            }
        }
        (Value::Text(text), "charAt", args) => {
            let idx = match args.first() {
                None => 0.0,
                Some(v) => v.number()?,
            };
            if let Some(i) = numeric_index(idx)
                && let Some(&unit) = text.get(i)
            {
                Ok(Value::text(&[unit]))
            } else {
                Ok(Value::text(&[]))
            }
        }
        (Value::Text(text), "slice" | "substring", args) => {
            let len = text.len() as isize;
            let clamp_idx = |v: &Value, is_slice: bool| -> JsResult<isize> {
                let n = v.number()?;
                if n.is_nan() {
                    return Ok(0);
                }
                let t = n.trunc() as isize;
                if is_slice && t < 0 {
                    Ok((len + t).max(0))
                } else {
                    Ok(t.clamp(0, len))
                }
            };
            let is_slice = key == "slice";
            let start = match args.first() {
                None | Some(Value::Undefined) => 0,
                Some(v) => clamp_idx(v, is_slice)?,
            };
            let end = match args.get(1) {
                None | Some(Value::Undefined) => len,
                Some(v) => clamp_idx(v, is_slice)?,
            };
            let (a, b) = if !is_slice && start > end {
                (end as usize, start as usize)
            } else if start >= end {
                (0, 0)
            } else {
                (start as usize, end as usize)
            };
            Ok(Value::text(&text[a..b]))
        }
        (Value::Text(text), "indexOf", args) => {
            let sub = match args.first() {
                Some(v) => v.primitive_text()?,
                None => "undefined".encode_utf16().collect(),
            };
            let from = match args.get(1) {
                None | Some(Value::Undefined) => 0usize,
                Some(v) => (v.number()?.trunc().max(0.0) as usize).min(text.len()),
            };
            if sub.is_empty() {
                return Ok(Value::Number(from as f64));
            }
            let pos = text[from..]
                .windows(sub.len())
                .position(|w| w == sub.as_slice())
                .map_or(-1.0, |p| (from + p) as f64);
            Ok(Value::Number(pos))
        }
        (Value::Text(text), "startsWith", args) => {
            let sub = match args.first() {
                Some(v) => v.primitive_text()?,
                None => "undefined".encode_utf16().collect(),
            };
            Ok(Value::Bool(text.starts_with(&sub)))
        }
        (Value::Text(text), "endsWith", args) => {
            let sub = match args.first() {
                Some(v) => v.primitive_text()?,
                None => "undefined".encode_utf16().collect(),
            };
            Ok(Value::Bool(text.ends_with(&sub)))
        }
        (Value::Text(text), "includes", args) => {
            let sub = match args.first() {
                Some(v) => v.primitive_text()?,
                None => "undefined".encode_utf16().collect(),
            };
            if sub.is_empty() {
                return Ok(Value::Bool(true));
            }
            Ok(Value::Bool(
                text.windows(sub.len()).any(|w| w == sub.as_slice()),
            ))
        }
        (Value::Text(text), "replaceAll", [from, to]) => {
            let a = from.primitive_text()?;
            let b = to.primitive_text()?;
            if a.is_empty() {
                return Ok(Value::Text(text));
            }
            let mut out = Vec::new();
            let mut i = 0;
            while i + a.len() <= text.len() {
                if &text[i..i + a.len()] == a.as_slice() {
                    out.extend_from_slice(&b);
                    i += a.len();
                } else {
                    out.push(text[i]);
                    i += 1;
                }
            }
            out.extend_from_slice(&text[i..]);
            Ok(Value::text(&out))
        }
        (Value::Array(values), "fill", args) => {
            let val = args.first().cloned().unwrap_or(Value::Undefined);
            let mut storage = values.0.elements.borrow_mut();
            if let ArrayStorage::Packed(nums) = &mut *storage
                && let Value::Number(n) = val
            {
                nums.fill(n);
            } else {
                storage.generalize().fill(val);
            }
            Ok(Value::Array(values.clone()))
        }
        (Value::Array(values), "slice", args) => {
            let storage = values.0.elements.borrow();
            let len = storage.len() as isize;
            let norm = |v: &Value| -> JsResult<isize> {
                let t = v.number()?.trunc() as isize;
                Ok(if t < 0 {
                    (len + t).max(0)
                } else {
                    t.min(len)
                })
            };
            let start = match args.first() {
                None | Some(Value::Undefined) => 0,
                Some(v) => norm(v)?,
            };
            let end = match args.get(1) {
                None | Some(Value::Undefined) => len,
                Some(v) => norm(v)?,
            };
            if start >= end {
                return Ok(Value::Array(ArrayHandle::packed(Vec::new())));
            }
            let (a, b) = (start as usize, end as usize);
            match &*storage {
                ArrayStorage::Packed(nums) => {
                    Ok(Value::Array(ArrayHandle::packed(nums[a..b].to_vec())))
                }
                ArrayStorage::General(vals) => Ok(Value::array(vals[a..b].to_vec())),
            }
        }
        (Value::Array(values), "indexOf", args) => {
            let target = args.first().cloned().unwrap_or(Value::Undefined);
            let storage = values.0.elements.borrow();
            let found = match &*storage {
                ArrayStorage::Packed(nums) => match target {
                    Value::Number(n) => nums.iter().position(|x| *x == n),
                    _ => None,
                },
                ArrayStorage::General(vals) => vals.iter().position(|v| v.equals(&target)),
            };
            Ok(Value::Number(found.map_or(-1.0, |i| i as f64)))
        }
        (Value::Array(values), "includes", args) => {
            let target = args.first().cloned().unwrap_or(Value::Undefined);
            let storage = values.0.elements.borrow();
            let found = match &*storage {
                ArrayStorage::Packed(nums) => match target {
                    Value::Number(n) => nums.iter().any(|x| *x == n || (x.is_nan() && n.is_nan())),
                    _ => false,
                },
                ArrayStorage::General(vals) => vals.iter().any(|v| {
                    v.equals(&target)
                        || matches!((v, &target), (Value::Hole, Value::Undefined))
                        || matches!((v, &target), (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan())
                }),
            };
            Ok(Value::Bool(found))
        }
        (Value::Array(values), "reverse", []) => {
            let mut storage = values.0.elements.borrow_mut();
            match &mut *storage {
                ArrayStorage::Packed(nums) => nums.reverse(),
                ArrayStorage::General(vals) => vals.reverse(),
            }
            Ok(Value::Array(values.clone()))
        }
        (Value::Array(values), "shift", []) => {
            let mut storage = values.0.elements.borrow_mut();
            let first = match &mut *storage {
                ArrayStorage::Packed(nums) => {
                    if nums.is_empty() {
                        Value::Undefined
                    } else {
                        Value::Number(nums.remove(0))
                    }
                }
                ArrayStorage::General(vals) => {
                    if vals.is_empty() {
                        Value::Undefined
                    } else {
                        vals.remove(0)
                    }
                }
            };
            Ok(first.materialize())
        }
        _ => Err(format!("unsupported receiver or arguments for {key}").into()),
    }
}

fn described_array_method(array: &ArrayHandle, target: Value, method: &str, args: &[Value]) -> JsResult<Value> {
    let length = array.len_int();
    let number_key = |index: i64| Value::Number(index as f64);
    let has = |index| has_property(number_key(index), target.clone()).map(|value| value.truthy());
    let read = |index| get(&target, &number_key(index));
    let write = |index, value| set_property(&target, &number_key(index), value, true);
    let remove = |index| delete_property(target.clone(), number_key(index), true);
    let resize = |length| set_property(&target, &Value::static_text(LENGTH_KEY), number_key(length), true);
    let relative_index = |value: &Value| -> JsResult<i64> {
        let from = to_number(value)?.trunc() as i64;
        Ok(if from < 0 { length.saturating_add(from).max(0) } else { from.min(length) })
    };
    match method {
        "push" => {
            for (offset, value) in args.iter().enumerate() {
                write(length + offset as i64, value.clone())?;
            }
            let next = length + args.len() as i64;
            resize(next)?;
            Ok(number_key(next))
        }
        "pop" | "shift" if length == 0 => {
            resize(0)?;
            Ok(Value::Undefined)
        }
        "pop" => {
            let value = read(length - 1)?;
            remove(length - 1)?;
            resize(length - 1)?;
            Ok(value)
        }
        "shift" => {
            let value = read(0)?;
            for source in 1..length {
                if has(source)? {
                    write(source - 1, read(source)?)?;
                } else {
                    remove(source - 1)?;
                }
            }
            remove(length - 1)?;
            resize(length - 1)?;
            Ok(value)
        }
        "reverse" => {
            for lower in 0..length / 2 {
                let upper = length - lower - 1;
                let lower_value = if has(lower)? { Some(read(lower)?) } else { None };
                let upper_value = if has(upper)? { Some(read(upper)?) } else { None };
                match (lower_value, upper_value) {
                    (Some(lower_value), Some(upper_value)) => {
                        write(lower, upper_value)?;
                        write(upper, lower_value)?;
                    }
                    (None, Some(upper_value)) => {
                        write(lower, upper_value)?;
                        remove(upper)?;
                    }
                    (Some(lower_value), None) => {
                        remove(lower)?;
                        write(upper, lower_value)?;
                    }
                    (None, None) => {}
                }
            }
            Ok(target)
        }
        "fill" | "slice" => {
            let (start, end) = if method == "fill" { (1, 2) } else { (0, 1) };
            let start = relative_index(&argument(args, start))?;
            let end = match args.get(end) {
                None | Some(Value::Undefined) => length,
                Some(value) => relative_index(value)?,
            };
            if method == "fill" {
                let value = argument(args, 0);
                for index in start..end {
                    write(index, value.clone())?;
                }
                return Ok(target);
            }
            let result = ArrayHandle::packed(Vec::new());
            result.resize(end.saturating_sub(start).max(0) as usize)?;
            let mut cursor = start as u64;
            while let Some(index) = next_array_iteration_index(&target, cursor, end as u64)? {
                cursor = index + 1;
                if has(index as i64)? {
                    result.set(index as usize - start as usize, read(index as i64)?)?;
                }
            }
            Ok(Value::Array(result))
        }
        "indexOf" | "includes" => {
            let needle = argument(args, 0);
            let start = relative_index(&argument(args, 1))?;
            let mut cursor = start as u64;
            while let Some(position) = next_array_iteration_index(&target, cursor, length as u64)? {
                if position > cursor && method == "includes" && matches!(needle, Value::Undefined) {
                    return Ok(Value::Bool(true));
                }
                cursor = position + 1;
                let index = position as i64;
                if method == "indexOf" && !has(index)? {
                    continue;
                }
                let item = read(index)?;
                if item.equals(&needle)
                    || method == "includes" && matches!((&item, &needle),
                        (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan())
                {
                    return Ok(if method == "indexOf" { number_key(index) } else { Value::Bool(true) });
                }
            }
            if cursor < length as u64 && method == "includes" && matches!(needle, Value::Undefined) {
                return Ok(Value::Bool(true));
            }
            Ok(if method == "indexOf" { Value::Number(-1.0) } else { Value::Bool(false) })
        }
        _ => Err(format!("unsupported array method {method}").into()),
    }
}

#[inline(always)]
pub fn to_i32(n: f64) -> i32 {
    if n >= -2_147_483_648.0 && n <= 2_147_483_647.0 {
        return n as i32;
    }
    if n >= 0.0 && n < 4_294_967_296.0 {
        return (n as u32) as i32;
    }
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    (n.trunc().rem_euclid(4294967296.0) as u32) as i32
}

#[inline(always)]
pub fn to_u32(n: f64) -> u32 {
    to_i32(n) as u32
}

#[inline(always)]
pub fn bit_and(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a) & to_i32(b))
}

#[inline(always)]
pub fn bit_or(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a) | to_i32(b))
}

#[inline(always)]
pub fn bit_xor(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a) ^ to_i32(b))
}

#[inline(always)]
pub fn bit_not(a: f64) -> f64 {
    f64::from(!to_i32(a))
}

#[inline]
pub fn shl(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a).wrapping_shl(to_u32(b) & 31))
}

#[inline]
pub fn shr(a: f64, b: f64) -> f64 {
    f64::from(to_i32(a).wrapping_shr(to_u32(b) & 31))
}

#[inline]
pub fn ushr(a: f64, b: f64) -> f64 {
    f64::from(to_u32(a).wrapping_shr(to_u32(b) & 31))
}

pub fn parse_int(value: Value, radix: Option<Value>) -> JsResult<f64> {
    let text_u16 = value.primitive_text()?;
    let text = String::from_utf16_lossy(&text_u16);
    let trimmed = text.trim_start();
    let (sign, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (-1.0, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (1.0, r)
    } else {
        (1.0, trimmed)
    };
    let mut rad = match radix {
        None | Some(Value::Undefined) => 0i32,
        Some(v) => to_i32(v.number()?),
    };
    let mut digits = rest;
    if rad == 0 {
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            rad = 16;
            digits = hex;
        } else {
            rad = 10;
        }
    } else if rad == 16 {
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            digits = hex;
        }
    } else if !(2..=36).contains(&rad) {
        return Ok(f64::NAN);
    }
    let rad_u32 = rad as u32;
    let mut acc = 0.0f64;
    let mut any = false;
    for ch in digits.chars() {
        let Some(d) = ch.to_digit(rad_u32) else {
            break;
        };
        any = true;
        acc = acc * f64::from(rad_u32) + f64::from(d);
    }
    if !any {
        Ok(f64::NAN)
    } else {
        Ok(sign * acc)
    }
}

pub fn object_keys(target: Value) -> JsResult<Value> {
    own_property_keys(target, false)
}

fn own_property_keys(target: Value, include_hidden: bool) -> JsResult<Value> {
    collect_own_property_keys(&target, include_hidden).map(Value::array)
}

fn collect_own_property_keys(target: &Value, include_hidden: bool) -> JsResult<Vec<Value>> {
    match target {
        Value::Namespace(exports) => exports.iter().map(|(name, binding)| {
            if !include_hidden {
                binding.get()?;
            }
            Ok(Value::Text(name.clone()))
        }).collect(),
        Value::Object(map) | Value::Error(map) => Ok(map.borrow().keys(include_hidden)),
        Value::Function(function) => {
            if include_hidden {
                function.ensure_prototype();
            }
            Ok(function.properties.borrow().keys(include_hidden))
        }
        Value::Array(arr) => {
            let storage = arr.0.elements.borrow();
            let indexed = arr.0.indexed.borrow();
            let mut keys: Vec<_> = (0..storage.len())
                .filter(|index| !matches!(&*storage, ArrayStorage::General(values) if matches!(values[*index], Value::Hole)))
                .filter(|index| include_hidden || indexed.as_ref().and_then(|metadata| metadata.get(index))
                    .is_none_or(|property| property.attributes.enumerable))
                .map(|i| Value::text(&i.to_string().encode_utf16().collect::<Vec<_>>()))
                .collect();
            if let Some(sparse) = arr.0.sparse.borrow().as_ref() {
                keys.extend(sparse.values.keys()
                    .filter(|index| include_hidden || indexed.as_ref().and_then(|metadata| metadata.get(index))
                        .is_none_or(|property| property.attributes.enumerable))
                    .map(|index| Value::text_vec(index.to_string().encode_utf16().collect())));
            }
            if include_hidden {
                keys.push(Value::static_text(LENGTH_KEY));
            }
            if let Some(named) = arr.0.named.borrow().as_ref() {
                keys.extend(named.keys(include_hidden));
            }
            Ok(keys)
        }
        Value::Text(text) => Ok((0..text.len())
            .map(|index| Value::text_vec(index.to_string().encode_utf16().collect()))
            .chain(include_hidden.then(|| Value::static_text(LENGTH_KEY)))
            .collect()),
        Value::Bool(_) | Value::Number(_) | Value::Promise(_) => Ok(Vec::new()),
        _ => Err(JsError::Thrown(Value::error("TypeError", "cannot enumerate null or undefined"))),
    }
}

fn object_enumerate(target: Value, entries: bool) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let mut result = Vec::new();
    for key in collect_own_property_keys(&target, true)? {
        if own_property(&target, &key.primitive_text()?)?.is_some_and(|property| property.enumerable) {
            let value = get(&target, &key)?;
            result.push(if entries { Value::array(vec![key, value]) } else { value });
        }
    }
    Ok(Value::array(result))
}

fn object_assign(args: &[Value]) -> JsResult<Value> {
    let target = object_receiver(argument(args, 0))?;
    for source in args.iter().skip(1) {
        if matches!(source, Value::Null | Value::Undefined) {
            continue;
        }
        let source = object_receiver(source.clone())?;
        for key in collect_own_property_keys(&source, true)? {
            if own_property(&source, &key.primitive_text()?)?.is_some_and(|property| property.enumerable) {
                let value = get(&source, &key)?;
                set_property(&target, &key, value, true)?;
            }
        }
    }
    Ok(target)
}

fn define_properties(target: Value, descriptors: Value) -> JsResult<Value> {
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "property target must be an object")));
    }
    let descriptors = object_receiver(descriptors)?;
    let mut updates = Vec::new();
    for key in collect_own_property_keys(&descriptors, true)? {
        let Value::Text(name) = key else { unreachable!() };
        if own_property(&descriptors, &name)?.is_some_and(|property| property.enumerable) {
            let update = PropertyUpdate::read(get(&descriptors, &Value::Text(name.clone()))?)?;
            updates.push((name, update));
        }
    }
    for (key, update) in updates {
        apply_property_update(&target, key, update)?;
    }
    Ok(target)
}

fn get_own_property_descriptors(target: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let result = Value::object();
    let Value::Object(storage) = &result else { unreachable!() };
    for key in collect_own_property_keys(&target, true)? {
        let Value::Text(name) = key else { unreachable!() };
        if let Some(property) = own_property(&target, &name)? {
            storage.borrow_mut().insert(name, property.into_object());
        }
    }
    Ok(result)
}

#[inline]
pub fn to_number(value: &Value) -> JsResult<f64> {
    if !value.is_object() {
        return value.number();
    }
    ordinary_to_primitive(value, [VALUE_OF_KEY, TOSTRING_KEY])?.number()
}

fn ordinary_to_primitive(value: &Value, methods: [&'static [u16]; 2]) -> JsResult<Value> {
    for key in methods {
        let method = get(value, &Value::static_text(key))?;
        if matches!(method, Value::Function(_)) {
            let result = method.call_with_receiver(value.clone(), &[])?;
            if !result.is_object() {
                return Ok(result);
            }
        }
    }
    Err(JsError::Thrown(Value::error("TypeError", "cannot convert object to a primitive")))
}

pub fn to_string(value: Value) -> JsResult<Value> {
    if value.is_object() {
        return Ok(Value::text_vec(
            ordinary_to_primitive(&value, [TOSTRING_KEY, VALUE_OF_KEY])?.primitive_text()?,
        ));
    }
    Ok(Value::text_vec(value.primitive_text()?))
}

#[inline(always)]
pub fn fmod_fast(a: f64, b: f64) -> f64 {
    if a >= 0.0 && b > 0.0 && a < 9_223_372_036_854_775_808.0 && b < 9_223_372_036_854_775_808.0 {
        let ai = a as i64;
        let bi = b as i64;
        if (ai as f64) == a && (bi as f64) == b {
            return (ai % bi) as f64;
        }
    }
    a % b
}

#[inline(always)]
pub fn fmod_fast_int(a: f64, bi: i64) -> f64 {
    if a >= 0.0 && bi > 0 && a < 9_223_372_036_854_775_808.0 {
        let ai = a as i64;
        if (ai as f64) == a {
            return (ai % bi) as f64;
        }
    }
    a % (bi as f64)
}

#[inline(always)]
pub fn as_i32_int(v: f64) -> Option<i64> {
    if v >= -2_147_483_648.0 && v <= 2_147_483_647.0 {
        let i = v as i64;
        if (i as f64) == v {
            return Some(i);
        }
    }
    None
}

#[inline(always)]
pub fn as_u31_int(v: f64) -> Option<i64> {
    if v >= 0.0 && v <= 2_147_483_647.0 {
        let i = v as i64;
        if (i as f64) == v {
            return Some(i);
        }
    }
    None
}

#[inline(always)]
pub fn as_pos_u31_int(v: f64) -> Option<i64> {
    if v >= 1.0 && v <= 2_147_483_647.0 {
        let i = v as i64;
        if (i as f64) == v {
            return Some(i);
        }
    }
    None
}

#[inline(always)]
pub fn vec_get_int(v: &[f64], idx: i64) -> Option<f64> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[cold]
#[inline(never)]
fn vec_push_cold(v: &mut Vec<f64>, val: f64) {
    v.push(val);
}

#[inline(always)]
pub fn vec_set_int(v: &mut Vec<f64>, idx: i64, val: f64) -> JsResult<f64> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else if u == v.len() {
        vec_push_cold(v, val);
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_get(v: &[f64], key: f64) -> Option<f64> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_set(v: &mut Vec<f64>, key: f64, val: f64) -> JsResult<f64> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else if idx == v.len() {
        vec_push_cold(v, val);
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_elem_get<T: Copy>(v: &[T], key: f64) -> Option<T> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_elem_get_int<T: Copy>(v: &[T], idx: i64) -> Option<T> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[inline(always)]
pub fn vec_elem_set<T: Copy>(v: &mut Vec<T>, key: f64, val: T) -> JsResult<T> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_elem_set_int<T: Copy>(v: &mut Vec<T>, idx: i64, val: T) -> JsResult<T> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i32_get(v: &[i32], key: f64) -> Option<i32> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_i32_get_int(v: &[i32], idx: i64) -> Option<i32> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[inline(always)]
pub fn vec_i32_set(v: &mut Vec<i32>, key: f64, val: i32) -> JsResult<i32> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i32_set_int(v: &mut Vec<i32>, idx: i64, val: i32) -> JsResult<i32> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i32_bit_op(v: &mut [i32], key: f64, rhs: i32, op: u8) -> JsResult<i32> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    let slot = v.get_mut(idx).ok_or("sparse write on packed numeric array")?;
    let next = match op {
        0 => *slot | rhs,
        1 => *slot ^ rhs,
        _ => *slot & rhs,
    };
    *slot = next;
    Ok(next)
}

#[inline(always)]
pub fn vec_i32_bit_op_int(v: &mut [i32], idx: i64, rhs: i32, op: u8) -> JsResult<i32> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let slot = v
        .get_mut(idx as usize)
        .ok_or("sparse write on packed numeric array")?;
    let next = match op {
        0 => *slot | rhs,
        1 => *slot ^ rhs,
        _ => *slot & rhs,
    };
    *slot = next;
    Ok(next)
}

#[inline(always)]
pub fn vec_i64_get(v: &[i64], key: f64) -> Option<i64> {
    numeric_index(key).and_then(|i| v.get(i).copied())
}

#[inline(always)]
pub fn vec_i64_get_int(v: &[i64], idx: i64) -> Option<i64> {
    if idx >= 0 {
        v.get(idx as usize).copied()
    } else {
        None
    }
}

#[inline(always)]
pub fn vec_i64_set(v: &mut Vec<i64>, key: f64, val: i64) -> JsResult<i64> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    if idx < v.len() {
        v[idx] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn vec_i64_set_int(v: &mut Vec<i64>, idx: i64, val: i64) -> JsResult<i64> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let u = idx as usize;
    if u < v.len() {
        v[u] = val;
    } else {
        return Err("sparse write on packed numeric array".into());
    }
    Ok(val)
}

#[inline(always)]
pub fn floor_div_const(a: f64, b: i64) -> f64 {
    if a >= 0.0 && a < 9_223_372_036_854_775_808.0 {
        let ai = a as i64;
        if (ai as f64) == a {
            return (ai / b) as f64;
        }
    }
    (a / (b as f64)).floor()
}

#[inline(always)]
pub fn vec_bit_op(v: &mut [f64], key: f64, rhs: i32, op: u8) -> JsResult<f64> {
    let idx = numeric_index(key).ok_or("array assignment requires an index")?;
    let slot = v.get_mut(idx).ok_or("sparse write on packed numeric array")?;
    let cur = to_i32(*slot);
    let next = match op {
        0 => cur | rhs,
        1 => cur ^ rhs,
        _ => cur & rhs,
    };
    let res = f64::from(next);
    *slot = res;
    Ok(res)
}

#[inline(always)]
pub fn vec_bit_op_int(v: &mut [f64], idx: i64, rhs: i32, op: u8) -> JsResult<f64> {
    if idx < 0 {
        return Err("array assignment requires an index".into());
    }
    let slot = v
        .get_mut(idx as usize)
        .ok_or("sparse write on packed numeric array")?;
    let cur = to_i32(*slot);
    let next = match op {
        0 => cur | rhs,
        1 => cur ^ rhs,
        _ => cur & rhs,
    };
    let res = f64::from(next);
    *slot = res;
    Ok(res)
}

#[inline(always)]
pub fn str_char_code_at(value: &Value, idx: i64) -> JsResult<f64> {
    match value {
        Value::Text(text) => {
            if idx >= 0
                && let Some(&unit) = text.get(idx as usize)
            {
                Ok(f64::from(unit))
            } else {
                Ok(f64::NAN)
            }
        }
        _ => method(value.clone(), "charCodeAt", vec![Value::Number(idx as f64)])?.number(),
    }
}

#[inline(always)]
pub fn str_len_int(value: &Value) -> JsResult<i64> {
    match value {
        Value::Text(text) => Ok(text.len() as i64),
        _ => Ok(to_i32(get(value, &Value::static_text(&[108, 101, 110, 103, 116, 104]))?.number()?) as i64),
    }
}

#[inline(always)]
pub fn str_trim(value: &Value) -> JsResult<Value> {
    match value {
        Value::Text(text) => {
            let whitespace = |unit: &u16| matches!(*unit, 9..=13 | 32 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028..=0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff);
            let start = text.iter().position(|unit| !whitespace(unit)).unwrap_or(text.len());
            let end = text.iter().rposition(|unit| !whitespace(unit)).map_or(start, |index| index + 1);
            if start == 0 && end == text.len() {
                Ok(value.clone())
            } else {
                Ok(Value::text(&text[start..end]))
            }
        }
        _ => method(value.clone(), "trim", vec![]),
    }
}

#[inline]
pub fn array_new(args: Vec<Value>) -> JsResult<Value> {
    if let [Value::Number(n)] = args.as_slice() {
        let length = array_length_number(&Value::Number(*n))?;
        let array = ArrayHandle::packed(Vec::new());
        array.resize(length)?;
        return Ok(Value::Array(array));
    }
    Ok(Value::array(args))
}

pub fn read_text() -> JsResult<Value> {
    let mut input = String::new();
    match std::env::args_os().nth(1) {
        Some(path) if path != "-" => {
            input = std::fs::read_to_string(path).map_err(|error| error.to_string())?
        }
        _ => {
            io::stdin()
                .read_to_string(&mut input)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(Value::text(&input.encode_utf16().collect::<Vec<_>>()))
}

pub fn log(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Number(number) if number == 0.0 && number.is_sign_negative()) {
        println!("-0");
    } else {
        println!("{}", String::from_utf16_lossy(&value.primitive_text()?));
    }
    Ok(Value::Undefined)
}

pub fn monotonic_millis() -> Value {
    use std::{sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    Value::Number(START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0)
}

fn json_parse(args: &[Value]) -> JsResult<Value> {
    let Value::Text(text) = to_string(argument(args, 0))? else { unreachable!() };
    let reviver = args.get(1).filter(|value| matches!(value, Value::Function(_)));
    let mut parser = JsonParser { text: &text, position: 0, track_sources: reviver.is_some() };
    let node = parser.value(0)?;
    parser.skip_space();
    if parser.position != text.len() {
        return Err(parser.syntax_error());
    }
    let Some(reviver) = reviver else { return Ok(node.value) };
    let key = JsText::Static(&[]);
    let holder = Value::object();
    define_literal_property(&holder, key.clone(), node.value, false)?;
    json_revive(&holder, key, node.source.as_ref(), &text, reviver, 0)
}

fn json_raw(args: &[Value]) -> JsResult<Value> {
    let Value::Text(text) = to_string(argument(args, 0))? else { unreachable!() };
    let mut parser = JsonParser { text: &text, position: 0, track_sources: false };
    if matches!(parser.peek(), None | Some(9 | 10 | 13 | 32 | 91 | 123)) {
        return Err(parser.syntax_error());
    }
    parser.value(0)?;
    if parser.position != text.len() {
        return Err(parser.syntax_error());
    }
    let object = object_create(Value::Null)?;
    let Value::Object(storage) = &object else { unreachable!() };
    let mut storage = storage.borrow_mut();
    storage.define_data(
        JsText::Static(&[114, 97, 119, 74, 83, 79, 78]),
        Value::Text(text.clone()),
        PropertyAttributes { writable: false, enumerable: true, configurable: false },
    );
    storage.raw_json = Some(Box::new(text));
    storage.non_extensible = true;
    drop(storage);
    Ok(object)
}

type JsonChildren = HashMap<JsText, JsonSource, FxBuildHasher>;

struct JsonSource {
    original: Value,
    kind: JsonSourceKind,
}

enum JsonSourceKind {
    Primitive(std::ops::Range<usize>),
    Children(JsonChildren),
}

struct JsonNode {
    value: Value,
    source: Option<JsonSource>,
}

fn json_revive(
    holder: &Value, key: JsText, source: Option<&JsonSource>,
    text: &[u16], reviver: &Value, depth: usize,
) -> JsResult<Value> {
    if depth >= 512 {
        return Err(JsError::Thrown(Value::error("RangeError", "JSON reviver nesting exceeds native limit")));
    }
    let value = get(holder, &Value::Text(key.clone()))?;
    let source = source.filter(|source| same_value(&source.original, &value));
    let context = Value::object();
    if value.is_object() {
        let children = source.and_then(|source| match &source.kind {
            JsonSourceKind::Children(children) => Some(children),
            JsonSourceKind::Primitive(_) => None,
        });
        let visit = |child: JsText| -> JsResult<()> {
            let origin = children.and_then(|entries| entries.get(&child));
            let replacement = json_revive(&value, child.clone(), origin, text, reviver, depth + 1)?;
            if matches!(replacement, Value::Undefined) {
                delete_property(value.clone(), Value::Text(child), false)?;
            } else {
                json_replace_property(&value, child, replacement)?;
            }
            Ok(())
        };
        if let Value::Array(array) = &value {
            for index in 0..array.len_int() {
                visit(JsText::Owned(Rc::new(index.to_string().encode_utf16().collect())))?;
            }
        } else {
            let Value::Array(keys) = object_keys(value.clone())? else { unreachable!() };
            for index in 0..keys.len_int() {
                let Some(Value::Text(key)) = keys.own_element(index as usize) else { unreachable!() };
                visit(key)?;
            }
        }
    } else if let Some(JsonSource { kind: JsonSourceKind::Primitive(span), .. }) = source {
        define_literal_property(
            &context,
            JsText::Static(&[115, 111, 117, 114, 99, 101]),
            Value::text(&text[span.clone()]),
            false,
        )?;
    }
    reviver.clone().call_with_receiver(holder.clone(), &[Value::Text(key), value, context])
}

fn json_replace_property(holder: &Value, key: JsText, value: Value) -> JsResult<()> {
    if !own_property(holder, &key)?.map_or_else(|| is_extensible(holder), |property| property.configurable) {
        return Ok(());
    }
    if let Value::Array(array) = holder && let Some(index) = index(&key) {
        if array.can_write_index(index) {
            array.define_index(index, OwnProperty::new(value, true, true, true), PropertyAttributes::default())?;
        }
    } else if let Some(storage) = ordinary_storage(holder) {
        storage.borrow_mut().define_data(key, value, PropertyAttributes::default());
    }
    Ok(())
}

struct JsonParser<'a> {
    text: &'a [u16],
    position: usize,
    track_sources: bool,
}

impl JsonParser<'_> {
    fn node(&self, value: Value, kind: impl FnOnce() -> JsonSourceKind) -> JsonNode {
        let source = self.track_sources.then(|| JsonSource { original: value.clone(), kind: kind() });
        JsonNode { value, source }
    }

    fn peek(&self) -> Option<u16> {
        self.text.get(self.position).copied()
    }

    fn take(&mut self, unit: u16) -> bool {
        if self.peek() == Some(unit) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(9 | 10 | 13 | 32)) {
            self.position += 1;
        }
    }

    fn syntax_error(&self) -> JsError {
        JsError::Thrown(Value::error("SyntaxError", format!("invalid JSON at UTF-16 offset {}", self.position)))
    }

    fn value(&mut self, depth: usize) -> JsResult<JsonNode> {
        self.skip_space();
        let start = self.position;
        let value = match self.peek() {
            Some(34) => self.string().map(Value::text_vec),
            Some(45 | 48..=57) => self.number().map(Value::Number),
            Some(110) => self.literal(b"null", Value::Null),
            Some(116) => self.literal(b"true", Value::Bool(true)),
            Some(102) => self.literal(b"false", Value::Bool(false)),
            Some(91 | 123) if depth >= 512 =>
                Err(JsError::Thrown(Value::error("RangeError", "JSON nesting exceeds native parser limit"))),
            Some(91) => return self.array(depth),
            Some(123) => return self.object(depth),
            _ => Err(self.syntax_error()),
        }?;
        Ok(self.node(value, || JsonSourceKind::Primitive(start..self.position)))
    }

    fn literal(&mut self, word: &[u8], value: Value) -> JsResult<Value> {
        for &byte in word {
            if !self.take(u16::from(byte)) {
                return Err(self.syntax_error());
            }
        }
        Ok(value)
    }

    fn string(&mut self) -> JsResult<Vec<u16>> {
        if !self.take(34) {
            return Err(self.syntax_error());
        }
        let mut output = Vec::new();
        while let Some(unit) = self.peek() {
            self.position += 1;
            match unit {
                34 => return Ok(output),
                0..=31 => return Err(self.syntax_error()),
                92 => {
                    let escaped = self.peek().ok_or_else(|| self.syntax_error())?;
                    self.position += 1;
                    output.push(match escaped {
                        34 | 47 | 92 => escaped,
                        98 => 8,
                        102 => 12,
                        110 => 10,
                        114 => 13,
                        116 => 9,
                        117 => self.hex_unit()?,
                        _ => return Err(self.syntax_error()),
                    });
                }
                unit => output.push(unit),
            }
        }
        Err(self.syntax_error())
    }

    fn hex_unit(&mut self) -> JsResult<u16> {
        let mut result = 0;
        for _ in 0..4 {
            let digit = match self.peek() {
                Some(unit @ 48..=57) => unit - 48,
                Some(unit @ 65..=70) => unit - 65 + 10,
                Some(unit @ 97..=102) => unit - 97 + 10,
                _ => return Err(self.syntax_error()),
            };
            self.position += 1;
            result = result * 16 + digit;
        }
        Ok(result)
    }

    fn digits(&mut self) -> bool {
        let start = self.position;
        while matches!(self.peek(), Some(48..=57)) {
            self.position += 1;
        }
        self.position != start
    }

    fn number(&mut self) -> JsResult<f64> {
        let start = self.position;
        self.take(45);
        if !self.take(48) && !self.digits() {
            return Err(self.syntax_error());
        }
        if self.take(46) && !self.digits() {
            return Err(self.syntax_error());
        }
        if self.take(69) || self.take(101) {
            if !self.take(43) {
                self.take(45);
            }
            if !self.digits() {
                return Err(self.syntax_error());
            }
        }
        let units = &self.text[start..self.position];
        if let Some(integer) = parse_utf16_int_fast(units) {
            return Ok(integer);
        }
        let token: String = units.iter().map(|&unit| unit as u8 as char).collect();
        token.parse().map_err(|_| self.syntax_error())
    }

    fn array(&mut self, depth: usize) -> JsResult<JsonNode> {
        self.position += 1;
        self.skip_space();
        let mut values = Vec::new();
        let mut children = JsonChildren::default();
        if !self.take(93) {
            loop {
                let node = self.value(depth + 1)?;
                if let Some(source) = node.source {
                    let key = JsText::Owned(Rc::new(values.len().to_string().encode_utf16().collect()));
                    children.insert(key, source);
                }
                values.push(node.value);
                self.skip_space();
                if self.take(93) {
                    break;
                }
                if !self.take(44) {
                    return Err(self.syntax_error());
                }
            }
        }
        Ok(self.node(Value::array(values), || JsonSourceKind::Children(children)))
    }

    fn object(&mut self, depth: usize) -> JsResult<JsonNode> {
        self.position += 1;
        self.skip_space();
        let object = Value::object();
        let mut children = JsonChildren::default();
        if !self.take(125) {
            loop {
                self.skip_space();
                let key = JsText::Owned(Rc::new(self.string()?));
                self.skip_space();
                if !self.take(58) {
                    return Err(self.syntax_error());
                }
                let node = self.value(depth + 1)?;
                if let Some(source) = node.source {
                    children.insert(key.clone(), source);
                }
                define_literal_property(&object, key, node.value, false)?;
                self.skip_space();
                if self.take(125) {
                    break;
                }
                if !self.take(44) {
                    return Err(self.syntax_error());
                }
            }
        }
        Ok(self.node(object, || JsonSourceKind::Children(children)))
    }
}

fn json_stringify(args: &[Value]) -> JsResult<Value> {
    let replacer = argument(args, 1);
    let keys = match &replacer {
        Value::Array(array) => Some(json_property_list(array)?),
        _ => None,
    };
    let gap = json_gap(argument(args, 2))?;
    let mut writer = JsonWriter {
        replacer: matches!(replacer, Value::Function(_)).then_some(replacer),
        keys,
        gap,
        output: Vec::new(),
        ancestors: Vec::new(),
    };
    let holder = Value::object();
    let root = JsText::Static(&[]);
    define_literal_property(&holder, root.clone(), argument(args, 0), false)?;
    if writer.write(&holder, &Value::Text(root))? {
        Ok(Value::text_vec(writer.output))
    } else {
        Ok(Value::Undefined)
    }
}

fn json_boxed_value(value: &Value) -> Option<Value> {
    match value {
        Value::Object(object) => object.borrow().boxed_primitive.clone(),
        _ => None,
    }
}

fn json_property_list(array: &ArrayHandle) -> JsResult<Vec<Value>> {
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let array = Value::Array(array.clone());
    let Value::Number(length) = get(&array, &Value::static_text(LENGTH_KEY))? else { unreachable!() };
    for index in 0..length as u64 {
        let value = get(&array, &Value::Number(index as f64))?;
        if matches!(value, Value::Text(_) | Value::Number(_))
            || matches!(json_boxed_value(&value), Some(Value::Text(_) | Value::Number(_)))
        {
            let key = to_string(value)?.key_rc()?;
            if seen.insert(key.clone()) {
                keys.push(Value::Text(key));
            }
        }
    }
    Ok(keys)
}

fn json_gap(value: Value) -> JsResult<Vec<u16>> {
    match json_boxed_value(&value).unwrap_or_else(|| value.clone()) {
        Value::Number(_) => {
            let width = to_number(&value)?.trunc().clamp(0.0, 10.0) as usize;
            Ok(vec![32; width])
        }
        Value::Text(_) => {
            let Value::Text(text) = to_string(value)? else { unreachable!() };
            Ok(text.iter().copied().take(10).collect())
        }
        _ => Ok(Vec::new()),
    }
}

struct JsonWriter {
    replacer: Option<Value>,
    keys: Option<Vec<Value>>,
    gap: Vec<u16>,
    output: Vec<u16>,
    ancestors: Vec<Value>,
}

impl JsonWriter {
    fn indent(&mut self, depth: usize) {
        if !self.gap.is_empty() {
            self.output.push(10);
            for _ in 0..depth {
                self.output.extend_from_slice(&self.gap);
            }
        }
    }

    fn write(&mut self, holder: &Value, key: &Value) -> JsResult<bool> {
        let mut value = get(holder, key)?;
        if value.is_object() {
            let method = get(&value, &Value::static_text(&[116, 111, 74, 83, 79, 78]))?;
            if matches!(method, Value::Function(_)) {
                value = method.call_with_receiver(value, std::slice::from_ref(key))?;
            }
        }
        if let Some(replacer) = &self.replacer {
            value = replacer.clone().call_with_receiver(holder.clone(), &[key.clone(), value])?;
        }
        if let Value::Object(object) = &value && let Some(raw) = &object.borrow().raw_json {
            self.output.extend_from_slice(raw);
            return Ok(true);
        }
        if let Some(primitive) = json_boxed_value(&value) {
            value = match primitive {
                Value::Number(_) => Value::Number(to_number(&value)?),
                Value::Text(_) => to_string(value)?,
                _ => primitive,
            };
        }
        match &value {
            Value::Undefined | Value::Hole | Value::Function(_) => return Ok(false),
            Value::Text(text) => json_quote(text, &mut self.output),
            Value::Number(number) if !number.is_finite() => self.output.extend([110, 117, 108, 108]),
            _ if value.is_object() => self.container(value)?,
            _ => value.primitive_text_into(&mut self.output)?,
        }
        Ok(true)
    }

    fn container(&mut self, value: Value) -> JsResult<()> {
        if self.ancestors.iter().any(|ancestor| ancestor.equals(&value)) {
            return Err(JsError::Thrown(Value::error("TypeError", "cyclic JSON value")));
        }
        if self.ancestors.len() >= 512 {
            return Err(JsError::Thrown(Value::error("RangeError", "JSON serialization exceeds native nesting limit")));
        }
        self.ancestors.push(value.clone());
        let depth = self.ancestors.len();
        if let Value::Array(array) = &value {
            self.output.push(91);
            let length = array.len_int();
            for index in 0..length {
                if index != 0 {
                    self.output.push(44);
                }
                self.indent(depth);
                let key = Value::text_vec(index.to_string().encode_utf16().collect());
                if !self.write(&value, &key)? {
                    self.output.extend([110, 117, 108, 108]);
                }
            }
            if length != 0 {
                self.indent(depth - 1);
            }
            self.output.push(93);
        } else {
            let keys = match &self.keys {
                Some(keys) => keys.clone(),
                None => {
                    let Value::Array(keys) = object_keys(value.clone())? else { unreachable!() };
                    (0..keys.len_int()).filter_map(|index| keys.own_element(index as usize)).collect()
                }
            };
            self.output.push(123);
            let mut first = true;
            for key in keys {
                let before = self.output.len();
                if !first {
                    self.output.push(44);
                }
                self.indent(depth);
                let Value::Text(text) = &key else { unreachable!() };
                json_quote(text, &mut self.output);
                self.output.push(58);
                if !self.gap.is_empty() {
                    self.output.push(32);
                }
                if self.write(&value, &key)? {
                    first = false;
                } else {
                    self.output.truncate(before);
                }
            }
            if !first {
                self.indent(depth - 1);
            }
            self.output.push(125);
        }
        self.ancestors.pop();
        Ok(())
    }
}

fn json_quote(text: &[u16], output: &mut Vec<u16>) {
    output.push(u16::from(b'"'));
    let mut units = text.iter().copied().peekable();
    while let Some(unit) = units.next() {
        let escape = match unit {
            0x08 => Some(r"\b"),
            0x09 => Some(r"\t"),
            0x0a => Some(r"\n"),
            0x0c => Some(r"\f"),
            0x0d => Some(r"\r"),
            0x22 => Some(r#"\""#),
            0x5c => Some(r"\\"),
            _ => None,
        };
        if let Some(escape) = escape {
            output.extend(escape.encode_utf16());
        } else if (0xd800..=0xdbff).contains(&unit)
            && let Some(low) = units.next_if(|low| (0xdc00..=0xdfff).contains(low))
        {
            output.extend([unit, low]);
        } else if unit < 0x20 || (0xd800..=0xdfff).contains(&unit) {
            output.extend(format!("\\u{unit:04x}").encode_utf16());
        } else {
            output.push(unit);
        }
    }
    output.push(u16::from(b'"'));
}
