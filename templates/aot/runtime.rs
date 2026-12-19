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
#[path = "typed_array.rs"]
pub mod typed_array;
#[path = "gc.rs"]
pub mod gc;
#[path = "collections.rs"]
pub mod collections;
#[path = "regexp.rs"]
pub mod regexp;
#[path = "date.rs"]
pub mod date;
#[path = "generator.rs"]
pub mod generator;
#[path = "extras.rs"]
pub mod extras;
#[path = "temporal.rs"]
pub mod temporal;

pub type ArrayBufferHandle = Rc<typed_array::ArrayBufferData>;
pub type TypedArrayHandle = Rc<typed_array::TypedArrayData>;
pub type DataViewHandle = Rc<typed_array::DataViewData>;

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
    Break(usize),
    Continue(usize),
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
    parent: RefCell<Option<Value>>,
    fixed_prototype: bool,
    no_prototype: bool,
    allocates_receiver: bool,
    generator_kind: Option<bool>,
    bound_target: Option<Value>,
    error_realm: Option<ErrorRealm>,
}

const PROTOTYPE_KEY: &[u16] = &[112, 114, 111, 116, 111, 116, 121, 112, 101];
const MESSAGE_KEY: &[u16] = &[109, 101, 115, 115, 97, 103, 101];
const CAUSE_KEY: &[u16] = &[99, 97, 117, 115, 101];
const TOSTRING_KEY: &[u16] = &[116, 111, 83, 116, 114, 105, 110, 103];
const VALUE_KEY: &[u16] = &[118, 97, 108, 117, 101];
const VALUE_OF_KEY: &[u16] = &[118, 97, 108, 117, 101, 79, 102];
const JOIN_KEY: &[u16] = &[106, 111, 105, 110];
const NAME_KEY: &[u16] = &[110, 97, 109, 101];
const RAW_KEY: &[u16] = &[114, 97, 119];
const STACK_KEY: &[u16] = &[115, 116, 97, 99, 107];
const LENGTH_KEY: &[u16] = &[108, 101, 110, 103, 116, 104];
const CONSTRUCTOR_KEY: &[u16] = &[99, 111, 110, 115, 116, 114, 117, 99, 116, 111, 114];

pub const SYM_ITERATOR: u64 = 1;
pub const SYM_ASYNC_ITERATOR: u64 = 2;
pub const SYM_HAS_INSTANCE: u64 = 3;
pub const SYM_IS_CONCAT_SPREADABLE: u64 = 4;
pub const SYM_MATCH: u64 = 5;
pub const SYM_MATCH_ALL: u64 = 6;
pub const SYM_REPLACE: u64 = 7;
pub const SYM_SEARCH: u64 = 8;
pub const SYM_SPECIES: u64 = 9;
pub const SYM_SPLIT: u64 = 10;
pub const SYM_TO_PRIMITIVE: u64 = 11;
pub const SYM_TO_STRING_TAG: u64 = 12;
pub const SYM_UNSCOPABLES: u64 = 13;
pub const SYM_DISPOSE: u64 = 14;
pub const SYM_ASYNC_DISPOSE: u64 = 15;
const FIRST_DYNAMIC_SYMBOL: u64 = 16;

#[derive(Clone, Copy)]
enum PropKey<'a> {
    Text(&'a [u16]),
    Symbol(u64),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum OwnedPropKey {
    Text(JsText),
    Symbol(u64),
}

impl OwnedPropKey {
    fn as_ref(&self) -> PropKey<'_> {
        match self {
            Self::Text(text) => PropKey::Text(text.as_ref()),
            Self::Symbol(id) => PropKey::Symbol(*id),
        }
    }

    pub fn into_value(self) -> Value {
        match self {
            Self::Text(text) => Value::Text(text),
            Self::Symbol(id) => Value::Symbol(id),
        }
    }
}

fn is_registered_symbol(id: u64) -> bool {
    SYMBOL_REGISTRY.with(|registry| registry.borrow().global_key.contains_key(&id))
}

struct SymbolRegistry {
    descriptions: HashMap<u64, JsText, FxBuildHasher>,
    global_for: HashMap<JsText, u64, FxBuildHasher>,
    global_key: HashMap<u64, JsText, FxBuildHasher>,
    next_id: u64,
}

impl Default for SymbolRegistry {
    fn default() -> Self {
        let mut descriptions = HashMap::default();
        for (id, name) in [
            (SYM_ITERATOR, "Symbol.iterator"),
            (SYM_ASYNC_ITERATOR, "Symbol.asyncIterator"),
            (SYM_HAS_INSTANCE, "Symbol.hasInstance"),
            (SYM_IS_CONCAT_SPREADABLE, "Symbol.isConcatSpreadable"),
            (SYM_MATCH, "Symbol.match"),
            (SYM_MATCH_ALL, "Symbol.matchAll"),
            (SYM_REPLACE, "Symbol.replace"),
            (SYM_SEARCH, "Symbol.search"),
            (SYM_SPECIES, "Symbol.species"),
            (SYM_SPLIT, "Symbol.split"),
            (SYM_TO_PRIMITIVE, "Symbol.toPrimitive"),
            (SYM_TO_STRING_TAG, "Symbol.toStringTag"),
            (SYM_UNSCOPABLES, "Symbol.unscopables"),
            (SYM_DISPOSE, "Symbol.dispose"),
            (SYM_ASYNC_DISPOSE, "Symbol.asyncDispose"),
        ] {
            descriptions.insert(id, JsText::Owned(Rc::new(name.encode_utf16().collect())));
        }
        Self {
            descriptions,
            global_for: HashMap::default(),
            global_key: HashMap::default(),
            next_id: FIRST_DYNAMIC_SYMBOL,
        }
    }
}

fn new_symbol(description: Option<JsText>) -> u64 {
    SYMBOL_REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let id = registry.next_id;
        registry.next_id += 1;
        if let Some(description) = description {
            registry.descriptions.insert(id, description);
        }
        id
    })
}

fn symbol_description(id: u64) -> Option<JsText> {
    SYMBOL_REGISTRY.with(|registry| registry.borrow().descriptions.get(&id).cloned())
}

fn symbol_descriptive_string(id: u64) -> Vec<u16> {
    let mut out: Vec<u16> = "Symbol(".encode_utf16().collect();
    if let Some(desc) = symbol_description(id) {
        out.extend_from_slice(&desc);
    }
    out.push(b')' as u16);
    out
}

fn this_symbol_value(value: &Value) -> JsResult<u64> {
    match value {
        Value::Symbol(id) => Ok(*id),
        Value::Object(object) => match object.borrow().boxed_primitive {
            Some(Value::Symbol(id)) => Ok(id),
            _ => Err(JsError::Thrown(Value::error("TypeError", "Symbol.prototype method requires a Symbol"))),
        },
        _ => Err(JsError::Thrown(Value::error("TypeError", "Symbol.prototype method requires a Symbol"))),
    }
}

impl Callable {
    fn set_function_kind_prototype(&mut self, asynchronous: bool, generator: bool) {
        *self.parent.get_mut() = Some(generator::function_kind_prototype(asynchronous, generator));
        if generator {
            self.generator_kind = Some(asynchronous);
            let prototype = generator::generator_prototype(asynchronous);
            self.properties.get_mut().define_data(
                JsText::Static(PROTOTYPE_KEY),
                object_create(prototype).unwrap_or_else(|_| unreachable!()),
                PropertyAttributes { writable: true, enumerable: false, configurable: false },
            );
        }
    }

    fn ensure_prototype(self: &Rc<Self>) {
        if self.constructable && !self.no_prototype && self.properties.borrow().get(PROTOTYPE_KEY).is_none() {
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
struct SymbolStorage {
    values: HashMap<u64, Value, FxBuildHasher>,
    insertion_order: Vec<u64>,
    attributes: HashMap<u64, PropertyAttributes, FxBuildHasher>,
    accessors: HashMap<u64, Accessor, FxBuildHasher>,
}

impl SymbolStorage {
    fn get(&self, key: u64) -> Option<&Value> {
        self.values.get(&key)
    }

    fn insert(&mut self, key: u64, value: Value) {
        match self.values.entry(key) {
            Entry::Occupied(mut slot) => {
                slot.insert(value);
            }
            Entry::Vacant(slot) => {
                self.insertion_order.push(key);
                slot.insert(value);
            }
        }
    }

    fn attributes(&self, key: u64) -> PropertyAttributes {
        self.attributes.get(&key).copied().unwrap_or_default()
    }

    fn set_attributes(&mut self, key: u64, attributes: PropertyAttributes) {
        if attributes == PropertyAttributes::default() {
            self.attributes.remove(&key);
        } else {
            self.attributes.insert(key, attributes);
        }
    }

    fn define_data(&mut self, key: u64, value: Value, attributes: PropertyAttributes) {
        self.accessors.remove(&key);
        self.set_attributes(key, attributes);
        self.insert(key, value);
    }

    fn define_accessor(&mut self, key: u64, accessor: Accessor, attributes: PropertyAttributes) {
        self.accessors.insert(key, accessor);
        self.set_attributes(key, attributes);
        self.insert(key, Value::Undefined);
    }

    fn accessor(&self, key: u64) -> Option<&Accessor> {
        self.accessors.get(&key)
    }

    fn delete(&mut self, key: u64) -> bool {
        if !self.attributes(key).configurable {
            return false;
        }
        if self.values.remove(&key).is_some() {
            self.accessors.remove(&key);
            self.attributes.remove(&key);
            self.insertion_order.retain(|existing| *existing != key);
        }
        true
    }
}

#[derive(Default)]
pub struct ObjectStorage {
    values: HashMap<JsText, Value, FxBuildHasher>,
    insertion_order: Vec<JsText>,
    attributes: Option<Box<HashMap<JsText, PropertyAttributes, FxBuildHasher>>>,
    accessors: Option<Box<HashMap<JsText, Accessor, FxBuildHasher>>>,
    symbols: Option<Box<SymbolStorage>>,
    private_fields: Option<Box<HashMap<u64, (Value, bool), FxBuildHasher>>>,
    private_accessors: Option<Box<HashMap<u64, (Option<Value>, Option<Value>), FxBuildHasher>>>,
    global_bindings: HashMap<JsText, Binding, FxBuildHasher>,
    prototype: Option<Value>,
    boxed_primitive: Option<Value>,
    error_stack: Option<JsText>,
    raw_json: Option<Box<JsText>>,
    wrapped_iterator: Option<Box<IteratorRecord>>,
    iterator_helper: Option<Rc<extras::IteratorHelper>>,
    disposable_stack: Option<Box<extras::DisposableStackState>>,
    generator_step: Option<(bool, generator::GeneratorStep)>,
    non_extensible: bool,
    is_arguments: bool,
    mapped_arguments: Option<Box<HashMap<JsText, Binding, FxBuildHasher>>>,
}

type ObjectHandle = Rc<RefCell<ObjectStorage>>;

thread_local! {
    static OBJECT_INTRINSICS: (ObjectHandle, Value) = {
        let mut storage = ObjectStorage::default();
        storage.insert_hidden(JsText::Static(&[116, 111, 83, 116, 114, 105, 110, 103]),
            Value::compiled_function(false, |receiver, _, _| object_to_string(&receiver))
                .with_builtin_signature("toString", 0));
        storage.insert_hidden(JsText::Owned(Rc::new("toLocaleString".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, _| {
                let object = object_receiver(receiver.clone())?;
                let method = get_with_receiver(&object, &Value::static_text(TOSTRING_KEY), &receiver)?;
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
                let key = property_key(argument(args, 0))?;
                Ok(Value::Bool(own_property_key(&receiver, key.as_ref())?.is_some_and(|property| property.enumerable)))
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
        for (name, getter) in [("__defineGetter__", true), ("__defineSetter__", false)] {
            storage.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |receiver, _, args| {
                    define_legacy_accessor(receiver, args, getter)
                }).with_builtin_signature(name, 2));
        }
        for (name, getter) in [("__lookupGetter__", true), ("__lookupSetter__", false)] {
            storage.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |receiver, _, args| {
                    lookup_legacy_accessor(receiver, argument(args, 0), getter)
                }).with_builtin_signature(name, 1));
        }
        let prototype = Rc::new(RefCell::new(storage));
        let constructor = make_object_constructor(&prototype);
        (prototype, constructor)
    };
    static ERROR_INTRINSICS: HashMap<&'static str, Value> = make_error_intrinsics().0;
    static ARRAY_CONSTRUCTOR: Value = make_array_constructor();
    static MATH_OBJECT: Value = make_math_object();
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
    static ARRAY_TO_STRING: Value = Value::compiled_function(false, |receiver, _, _| {
        let receiver = object_receiver(receiver)?;
        let join = get(&receiver, &Value::static_text(JOIN_KEY))?;
        if join.is_callable() {
            join.call_with_receiver(receiver, &[])
        } else {
            object_to_string(&receiver)
        }
    }).with_builtin_signature("toString", 0);
    static ARRAYS_JOINING: RefCell<Vec<ArrayHandle>> = const { RefCell::new(Vec::new()) };
    static FUNCTION_INTRINSICS: (Value, Value) = make_function_intrinsics(None);
    static NUMBER_FUNCTION: Value = {
        let constructor = primitive_constructor("Number", Value::Number(0.0), |value| {
            let prim = to_primitive(value.clone(), Some("number"))?;
            if let Value::BigInt(n) = &prim {
                use num_bigint::Sign;
                let s = n.to_string();
                return Ok(Value::Number(s.parse::<f64>().unwrap_or_else(|_| {
                    if n.sign() == Sign::Minus { f64::NEG_INFINITY } else { f64::INFINITY }
                })));
            }
            Ok(Value::Number(prim.number()?))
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
                Some(Value::Symbol(id)) if matches!(new_target, Value::Undefined) => {
                    return Ok(Value::text_vec(symbol_descriptive_string(*id)));
                }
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
            install_string_statics(&mut function.properties.borrow_mut());
            if let Some(Value::Object(prototype)) = function.properties.borrow().get(PROTOTYPE_KEY) {
                let mut prototype = prototype.borrow_mut();
                let default = Value::static_text(&[]);
                install_primitive_methods(&mut prototype, &default);
                prototype.boxed_primitive = Some(default);
                prototype.symbols.get_or_insert_with(Default::default).define_data(
                    SYM_ITERATOR,
                    Value::compiled_function(false, |receiver, _, _| {
                        let s = to_string(require_object_coercible(receiver)?)?;
                        Ok(make_string_iterator(s))
                    }).with_builtin_signature("[Symbol.iterator]", 0),
                    PropertyAttributes { writable: true, enumerable: false, configurable: true },
                );
            }
        }
        constructor
    };
    static JSON: Value = {
        let object = Value::object();
        if let Value::Object(storage) = &object {
            let mut storage = storage.borrow_mut();
            storage.set_to_string_tag("JSON");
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
    static SYMBOL_REGISTRY: RefCell<SymbolRegistry> = RefCell::new(SymbolRegistry::default());
    static BIGINT_INTRINSICS: (ObjectHandle, Value) = make_bigint_intrinsics();
    static SYMBOL_INTRINSICS: (ObjectHandle, Value) = {
        let mut prototype_storage = ObjectStorage {
            prototype: Some(object_prototype()),
            ..ObjectStorage::default()
        };
        prototype_storage.insert_hidden(
            JsText::Static(TOSTRING_KEY),
            Value::compiled_function(false, |receiver, _, _| {
                let id = this_symbol_value(&receiver)?;
                Ok(Value::text_vec(symbol_descriptive_string(id)))
            }).with_builtin_signature("toString", 0),
        );
        prototype_storage.insert_hidden(
            JsText::Static(VALUE_OF_KEY),
            Value::compiled_function(false, |receiver, _, _| {
                Ok(Value::Symbol(this_symbol_value(&receiver)?))
            }).with_builtin_signature("valueOf", 0),
        );
        prototype_storage.define_accessor(
            JsText::Owned(Rc::new("description".encode_utf16().collect())),
            Accessor {
                getter: Value::compiled_function(false, |receiver, _, _| {
                    let id = this_symbol_value(&receiver)?;
                    Ok(symbol_description(id).map_or(Value::Undefined, Value::Text))
                }).with_builtin_signature("get description", 0),
                setter: Value::Undefined,
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        let to_prim_fn = Value::compiled_function(false, |receiver, _, _| {
            Ok(Value::Symbol(this_symbol_value(&receiver)?))
        }).with_builtin_signature("[Symbol.toPrimitive]", 1);
        prototype_storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_PRIMITIVE,
            to_prim_fn,
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        prototype_storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Symbol".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        let prototype = Rc::new(RefCell::new(prototype_storage));

        let mut constructor = Value::compiled_function(true, |_, new_target, args| {
            if !matches!(new_target, Value::Undefined) {
                return Err(JsError::Thrown(Value::error("TypeError", "Symbol is not a constructor")));
            }
            let desc = match args.first() {
                None | Some(Value::Undefined) => None,
                Some(value) => Some(to_string(value.clone())?.key_rc()?),
            };
            Ok(Value::Symbol(new_symbol(desc)))
        }).with_builtin_signature("Symbol", 0);
        if let Value::Function(function) = &mut constructor {
            let mut props = function.properties.borrow_mut();
            props.define_data(
                JsText::Static(PROTOTYPE_KEY),
                Value::Object(prototype.clone()),
                PropertyAttributes { writable: false, enumerable: false, configurable: false },
            );
            props.insert_hidden(
                JsText::Owned(Rc::new("for".encode_utf16().collect())),
                Value::compiled_function(false, |_, _, args| {
                    let key = to_string(argument(args, 0))?.key_rc()?;
                    let id = SYMBOL_REGISTRY.with(|registry| {
                        let mut registry = registry.borrow_mut();
                        if let Some(&id) = registry.global_for.get(&key) {
                            return id;
                        }
                        let id = registry.next_id;
                        registry.next_id += 1;
                        registry.descriptions.insert(id, key.clone());
                        registry.global_for.insert(key.clone(), id);
                        registry.global_key.insert(id, key);
                        id
                    });
                    Ok(Value::Symbol(id))
                }).with_builtin_signature("for", 1),
            );
            props.insert_hidden(
                JsText::Owned(Rc::new("keyFor".encode_utf16().collect())),
                Value::compiled_function(false, |_, _, args| {
                    let Value::Symbol(id) = argument(args, 0) else {
                        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.keyFor requires a symbol")));
                    };
                    Ok(SYMBOL_REGISTRY.with(|registry| {
                        registry.borrow().global_key.get(&id).cloned().map_or(Value::Undefined, Value::Text)
                    }))
                }).with_builtin_signature("keyFor", 1),
            );
            for (name, id) in [
                ("iterator", SYM_ITERATOR),
                ("asyncIterator", SYM_ASYNC_ITERATOR),
                ("hasInstance", SYM_HAS_INSTANCE),
                ("isConcatSpreadable", SYM_IS_CONCAT_SPREADABLE),
                ("match", SYM_MATCH),
                ("matchAll", SYM_MATCH_ALL),
                ("replace", SYM_REPLACE),
                ("search", SYM_SEARCH),
                ("species", SYM_SPECIES),
                ("split", SYM_SPLIT),
                ("toPrimitive", SYM_TO_PRIMITIVE),
                ("toStringTag", SYM_TO_STRING_TAG),
                ("unscopables", SYM_UNSCOPABLES),
                ("dispose", SYM_DISPOSE),
                ("asyncDispose", SYM_ASYNC_DISPOSE),
            ] {
                props.define_data(
                    JsText::Owned(Rc::new(name.encode_utf16().collect())),
                    Value::Symbol(id),
                    PropertyAttributes { writable: false, enumerable: false, configurable: false },
                );
            }
        }
        prototype.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
        (prototype, constructor)
    };
    static REFLECT_OBJECT: Value = make_reflect_object();
    static PROXY_CONSTRUCTOR: Value = make_proxy_constructor();
    static GLOBAL_BUILTINS_INIT: Cell<bool> = const { Cell::new(false) };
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
    fn set_to_string_tag(&mut self, tag: &str) {
        self.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec(tag.encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
    }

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
            if let Some(mapped) = &mut self.mapped_arguments {
                mapped.remove(key);
            }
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

    fn symbol_keys(&self, include_hidden: bool) -> Vec<u64> {
        let Some(symbols) = &self.symbols else {
            return Vec::new();
        };
        symbols.insertion_order.iter().copied()
            .filter(|id| include_hidden || symbols.attributes(*id).enumerable)
            .collect()
    }

    pub(crate) fn trace_gc(&self, out: &mut Vec<usize>) {
        for v in self.values.values() {
            v.trace_gc(out);
        }
        if let Some(proto) = &self.prototype {
            proto.trace_gc(out);
        }
        if let Some(stack) = &self.disposable_stack {
            stack.trace_gc(out);
        }
        if let Some(record) = &self.wrapped_iterator {
            record.iterator.trace_gc(out);
            record.next_method.trace_gc(out);
        }
        if let Some(accessors) = &self.accessors {
            for acc in accessors.values() {
                acc.getter.trace_gc(out);
                acc.setter.trace_gc(out);
            }
        }
        if let Some(symbols) = &self.symbols {
            for v in symbols.values.values() {
                v.trace_gc(out);
            }
            for acc in symbols.accessors.values() {
                acc.getter.trace_gc(out);
                acc.setter.trace_gc(out);
            }
        }
        if let Some(priv_fields) = &self.private_fields {
            for (v, _) in priv_fields.values() {
                v.trace_gc(out);
            }
        }
        if let Some(accessors) = &self.private_accessors {
            for (getter, setter) in accessors.values() {
                for method in getter.iter().chain(setter) {
                    method.trace_gc(out);
                }
            }
        }
    }

    pub(crate) fn clear_for_gc(&mut self) {
        self.disposable_stack = None;
        self.values.clear();
        self.insertion_order.clear();
        self.attributes = None;
        self.accessors = None;
        self.symbols = None;
        self.private_fields = None;
        self.private_accessors = None;
        self.global_bindings.clear();
        self.mapped_arguments = None;
        self.prototype = None;
        self.boxed_primitive = None;
        self.wrapped_iterator = None;
        self.iterator_helper = None;
        self.generator_step = None;
    }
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
    BigInt(Rc<num_bigint::BigInt>),
    Text(JsText),
    Symbol(u64),
    Array(ArrayHandle),
    Object(ObjectHandle),
    Function(Rc<Callable>),
    Error(ObjectHandle),
    Namespace(Rc<Vec<(JsText, Binding)>>),
    Promise(promise::PromiseHandle),
    ArrayBuffer(ArrayBufferHandle),
    TypedArray(TypedArrayHandle),
    DataView(DataViewHandle),
    Proxy(Rc<ProxyData>),
    Map(Rc<RefCell<collections::MapData>>),
    Set(Rc<RefCell<collections::SetData>>),
    WeakMap(Rc<RefCell<collections::WeakMapData>>),
    WeakSet(Rc<RefCell<collections::WeakSetData>>),
    WeakRef(Rc<collections::WeakRefData>),
    FinalizationRegistry(Rc<collections::FinalizationRegistryData>),
    RegExp(Rc<regexp::RegExpData>),
    Date(Rc<date::DateData>),
    Temporal(Rc<temporal::TemporalData>),
}

pub struct ProxyData {
    target: RefCell<Option<Value>>,
    handler: RefCell<Option<Value>>,
    private_elements: RefCell<ObjectStorage>,
    pub callable: bool,
    pub constructable: bool,
}

impl ProxyData {
    fn parts(&self) -> JsResult<(Value, Value)> {
        match (self.target.borrow().as_ref(), self.handler.borrow().as_ref()) {
            (Some(t), Some(h)) => Ok((t.clone(), h.clone())),
            _ => Err(JsError::Thrown(Value::error("TypeError", "Cannot perform operation on a revoked Proxy"))),
        }
    }

    fn trap(&self, name: &str) -> JsResult<(Value, Value, Option<Value>)> {
        let (target, handler) = self.parts()?;
        let trap_val = get(&handler, &Value::text_vec(name.encode_utf16().collect()))?;
        if matches!(trap_val, Value::Undefined | Value::Null) {
            return Ok((target, handler, None));
        }
        if !trap_val.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", format!("Proxy trap {name} is not callable"))));
        }
        Ok((target, handler, Some(trap_val)))
    }
}

impl Value {
    pub fn type_of(&self) -> Self {
        let name = match self {
            Self::Undefined | Self::Hole => "undefined",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::BigInt(_) => "bigint",
            Self::Text(_) => "string",
            Self::Symbol(_) => "symbol",
            Self::Function(_) => "function",
            Self::Proxy(p) if p.callable => "function",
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
        Self::Function(Rc::new(Self::compiled_callable(constructable, Box::new(body))))
    }

    pub fn compiled_function_with_callee(
        constructable: bool,
        length: usize,
        asynchronous: bool,
        generator: bool,
        body: impl Fn(Value, Value, Value, &[Value]) -> JsResult<Value> + 'static,
    ) -> Self {
        Self::Function(Rc::new_cyclic(|callee: &std::rc::Weak<Callable>| {
            let callee = callee.clone();
            let mut callable = Self::compiled_callable(constructable, Box::new(move |receiver, new_target, args| {
                body(Self::Function(callee.upgrade().expect("active function")), receiver, new_target, args)
            }));
            callable.properties.get_mut().insert_read_only(JsText::Static(LENGTH_KEY), Self::Number(length as f64));
            if asynchronous || generator {
                callable.set_function_kind_prototype(asynchronous, generator);
            }
            callable
        }))
    }

    fn compiled_callable(constructable: bool, body: Box<FunctionBody>) -> Callable {
        Callable {
            body,
            properties: RefCell::default(),
            constructable,
            parent: RefCell::new(None),
            fixed_prototype: false,
            no_prototype: false,
            allocates_receiver: false,
            generator_kind: None,
            bound_target: None,
            error_realm: None,
        }
    }

    pub fn with_function_kind_prototype(self, asynchronous: bool, generator: bool) -> Self {
        let Self::Function(mut function) = self else { unreachable!() };
        let callable = Rc::get_mut(&mut function).unwrap();
        callable.set_function_kind_prototype(asynchronous, generator);
        Self::Function(function)
    }

    fn with_self_allocating_constructor(self) -> Self {
        let Self::Function(mut function) = self else { unreachable!() };
        Rc::get_mut(&mut function).unwrap().allocates_receiver = true;
        Self::Function(function)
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

    pub fn with_function_name_for_key(self, key: &OwnedPropKey, prefix: Option<&str>) -> Self {
        self.with_function_name(function_name_for_key(key, prefix))
    }

    pub fn with_function_length(self, length: usize) -> Self {
        if let Self::Function(function) = &self {
            function.properties.borrow_mut().insert_read_only(JsText::Static(LENGTH_KEY), Self::Number(length as f64));
        }
        self
    }

    pub fn call(self, args: &[Value]) -> JsResult<Value> {
        self.call_with_receiver(Self::Undefined, args)
    }

    pub fn is_callable(&self) -> bool {
        matches!(self, Self::Function(_)) || matches!(self, Self::Proxy(p) if p.callable)
    }

    pub fn is_constructor(&self) -> bool {
        matches!(self, Self::Function(f) if f.constructable)
            || matches!(self, Self::Proxy(p) if p.constructable)
    }

    pub fn call_with_receiver(self, receiver: Self, args: &[Value]) -> JsResult<Value> {
        match self {
            Self::Function(function) => {
                let result = (function.body)(receiver, Self::Undefined, args)?;
                if let Some(asynchronous) = function.generator_kind
                    && let Self::Object(storage) = &result
                {
                    let properties = function.properties.borrow();
                    let prototype = properties.get(PROTOTYPE_KEY).filter(|value| value.is_object());
                    storage.borrow_mut().prototype =
                        Some(prototype.cloned().unwrap_or_else(|| generator::generator_prototype(asynchronous)));
                }
                Ok(result)
            }
            Self::Proxy(proxy) => {
                if !proxy.callable {
                    return Err(JsError::Thrown(Self::error("TypeError", "Proxy target is not callable")));
                }
                let (target, handler, trap) = proxy.trap("apply")?;
                if let Some(trap) = trap {
                    trap.call_with_receiver(handler, &[target, receiver, Value::array(args.to_vec())])
                } else {
                    target.call_with_receiver(receiver, args)
                }
            }
            _ => Err(JsError::Thrown(Self::error("TypeError", "value is not a function"))),
        }
    }

    pub fn construct(self, args: &[Value]) -> JsResult<Value> {
        let new_target = self.clone();
        self.construct_with_target(&new_target, args)
    }

    pub fn construct_with_target(self, new_target: &Value, args: &[Value]) -> JsResult<Value> {
        if let Self::Proxy(proxy) = &self {
            if !proxy.constructable {
                return Err(JsError::Thrown(Self::error("TypeError", "Proxy target is not a constructor")));
            }
            let (target, handler, trap) = proxy.trap("construct")?;
            if let Some(trap) = trap {
                let result = trap.call_with_receiver(handler, &[target, Value::array(args.to_vec()), new_target.clone()])?;
                if !result.is_object() {
                    return Err(JsError::Thrown(Self::error("TypeError", "Proxy construct trap must return an object")));
                }
                return Ok(result);
            }
            return target.construct_with_target(new_target, args);
        }
        let Self::Function(function) = &self else {
            return Err(JsError::Thrown(Self::error("TypeError", "value is not a constructor")));
        };
        if !function.constructable {
            return Err(JsError::Thrown(Self::error("TypeError", "value is not a constructor")));
        }
        if let Some(target) = &function.bound_target {
            let new_target = if same_value(&self, new_target) { target } else { new_target };
            return (function.body)(Self::Undefined, new_target.clone(), args);
        }
        // These constructors validate arguments before reading newTarget.prototype.
        if function.allocates_receiver || self.equals(&promise::promise_function()) {
            return (function.body)(Self::Undefined, new_target.clone(), args);
        }
        let prototype = get(new_target, &Self::static_text(PROTOTYPE_KEY))?;
        let receiver = if prototype.is_object() {
            object_create(prototype)?
        } else {
            Self::object()
        };
        let result = (function.body)(receiver.clone(), new_target.clone(), args)?;
        Ok(if result.is_object() { result } else { receiver })
    }

    fn is_object(&self) -> bool {
        matches!(self, Self::Array(_) | Self::Object(_) | Self::Function(_) |
            Self::Error(_) | Self::Namespace(_) | Self::Promise(_) |
            Self::ArrayBuffer(_) | Self::TypedArray(_) | Self::DataView(_) | Self::Proxy(_) |
            Self::Map(_) | Self::Set(_) | Self::WeakMap(_) | Self::WeakSet(_) |
            Self::WeakRef(_) | Self::FinalizationRegistry(_) | Self::RegExp(_) | Self::Date(_) | Self::Temporal(_))
    }

    pub(crate) fn trace_gc(&self, out: &mut Vec<usize>) {
        // Only count direct references to nodes registered with the collector.
        // References owned by untracked values contribute to strong_count as
        // external references. Following them here can count the same edge
        // multiple times or recurse through Function.prototype.constructor.
        match self {
            Self::Object(o) | Self::Error(o) => out.push(Rc::as_ptr(o) as usize),
            Self::Array(a) => out.push(Rc::as_ptr(&a.0) as usize),
            Self::Proxy(p) => out.push(Rc::as_ptr(p) as usize),
            Self::Map(m) => out.push(Rc::as_ptr(m) as usize),
            Self::Set(s) => out.push(Rc::as_ptr(s) as usize),
            _ => {}
        }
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
        let obj = OBJECT_INTRINSICS.with(|(prototype, _)| Rc::new(RefCell::new(ObjectStorage {
            prototype: Some(Value::Object(prototype.clone())),
            ..ObjectStorage::default()
        })));
        gc::register_object(&obj);
        Self::Object(obj)
    }

    pub fn truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Hole | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::BigInt(value) => !num_bigint::BigInt::eq(value, &num_bigint::BigInt::from(0)),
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
            Self::BigInt(value) => out.extend(value.to_string().encode_utf16()),
            Self::Text(value) => out.extend_from_slice(value),
            Self::Symbol(_) => return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert a Symbol value to a string"))),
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
            Self::BigInt(_) => return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert a BigInt value to a number"))),
            Self::Symbol(_) => return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert a Symbol value to a number"))),
            // ToPrimitive rejects object results, including boxed primitives.
            _ => return to_primitive(self.clone(), Some("number"))?.number(),
        })
    }

    pub fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::BigInt(a), Self::BigInt(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Symbol(a), Self::Symbol(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(&a.0, &b.0),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            (Self::Function(a), Self::Function(b)) => Rc::ptr_eq(a, b),
            (Self::Error(a), Self::Error(b)) => Rc::ptr_eq(a, b),
            (Self::Namespace(a), Self::Namespace(b)) => Rc::ptr_eq(a, b),
            (Self::Promise(a), Self::Promise(b)) => a.same(b),
            (Self::ArrayBuffer(a), Self::ArrayBuffer(b)) => Rc::ptr_eq(a, b),
            (Self::TypedArray(a), Self::TypedArray(b)) => Rc::ptr_eq(a, b),
            (Self::DataView(a), Self::DataView(b)) => Rc::ptr_eq(a, b),
            (Self::Proxy(a), Self::Proxy(b)) => Rc::ptr_eq(a, b),
            (Self::Map(a), Self::Map(b)) => Rc::ptr_eq(a, b),
            (Self::Set(a), Self::Set(b)) => Rc::ptr_eq(a, b),
            (Self::WeakMap(a), Self::WeakMap(b)) => Rc::ptr_eq(a, b),
            (Self::WeakSet(a), Self::WeakSet(b)) => Rc::ptr_eq(a, b),
            (Self::WeakRef(a), Self::WeakRef(b)) => Rc::ptr_eq(a, b),
            (Self::FinalizationRegistry(a), Self::FinalizationRegistry(b)) => Rc::ptr_eq(a, b),
            (Self::RegExp(a), Self::RegExp(b)) => Rc::ptr_eq(a, b),
            (Self::Date(a), Self::Date(b)) => Rc::ptr_eq(a, b),
            (Self::Temporal(a), Self::Temporal(b)) => Rc::ptr_eq(a, b),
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

fn new_target_prototype(new_target: &Value, default: impl FnOnce() -> Value) -> JsResult<Value> {
    let prototype = get(new_target, &Value::static_text(PROTOTYPE_KEY))?;
    Ok(if prototype.is_object() { prototype } else { default() })
}

fn malformed_uri() -> JsError {
    JsError::Thrown(Value::error("URIError", "URI malformed"))
}

fn encode_uri(args: &[Value], component: bool) -> JsResult<Value> {
    let units = to_string(argument(args, 0))?.primitive_text()?;
    let text = String::from_utf16(&units).map_err(|_| malformed_uri())?;
    Ok(Value::text_vec(date::encode_uri_impl(&text, component)?.encode_utf16().collect()))
}

fn decode_uri(args: &[Value], component: bool) -> JsResult<Value> {
    let input = to_string(argument(args, 0))?.primitive_text()?;
    let mut output = Vec::with_capacity(input.len());
    let mut bytes = Vec::new();
    let mut offset = 0;
    while let Some(&unit) = input.get(offset) {
        if unit != u16::from(b'%') {
            output.push(unit);
            offset += 1;
            continue;
        }
        let mut escaped = offset;
        bytes.clear();
        while input.get(offset) == Some(&u16::from(b'%')) {
            let nibble = |index| {
                input.get(index).and_then(|&unit| char::from_u32(u32::from(unit)))
                    .and_then(|ch| ch.to_digit(16))
                    .ok_or_else(malformed_uri)
            };
            bytes.push((nibble(offset + 1)? * 16 + nibble(offset + 2)?) as u8);
            offset += 3;
        }
        for ch in std::str::from_utf8(&bytes).map_err(|_| malformed_uri())?.chars() {
            let end = escaped + 3 * ch.len_utf8();
            if !component && ch.is_ascii() && b";/?:@&=+$,#".contains(&(ch as u8)) {
                output.extend_from_slice(&input[escaped..end]);
            } else {
                output.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
            }
            escaped = end;
        }
    }
    Ok(Value::text_vec(output))
}

pub fn global_this() -> Value {
    let global = GLOBAL_THIS.with(Clone::clone);
    GLOBAL_BUILTINS_INIT.with(|init| {
        if !init.get() {
            init.set(true);
            if let Value::Object(object) = &global {
                let mut storage = object.borrow_mut();
                let builtins = [
                    ("Object", object_function()),
                    ("Function", function_constructor()),
                    ("Array", array_function()),
                    ("Boolean", boolean_function()),
                    ("Number", number_function()),
                    ("BigInt", bigint_function()),
                    ("String", string_function()),
                    ("Symbol", symbol_function()),
                    ("Math", math_object()),
                    ("JSON", json_object()),
                    ("Reflect", reflect_object()),
                    ("Proxy", proxy_function()),
                    ("Map", collections::map_function()),
                    ("Set", collections::set_function()),
                    ("WeakMap", collections::weakmap_function()),
                    ("WeakSet", collections::weakset_function()),
                    ("WeakRef", collections::weakref_function()),
                    ("FinalizationRegistry", collections::finalization_registry_function()),
                    ("RegExp", regexp::regexp_function()),
                    ("Date", date::date_function()),
                    ("Promise", promise::promise_function()),
                    ("Atomics", typed_array::atomics_object()),
                    ("Iterator", extras::iterator_function()),
                    ("DisposableStack", extras::disposable_stack_function()),
                    ("AsyncDisposableStack", extras::async_disposable_stack_function()),
                    ("Temporal", temporal::temporal_object()),
                    ("AggregateError", date::aggregate_error_constructor()),
                    ("SuppressedError", date::suppressed_error_constructor()),
                    ("parseInt", parse_int_function()),
                    ("isNaN", Value::function(date::global_is_nan).with_builtin_signature("isNaN", 1)),
                    ("isFinite", Value::function(date::global_is_finite).with_builtin_signature("isFinite", 1)),
                    ("parseFloat", Value::function(date::global_parse_float).with_builtin_signature("parseFloat", 1)),
                    ("encodeURI", Value::function(|args| encode_uri(args, false)).with_builtin_signature("encodeURI", 1)),
                    ("decodeURI", Value::function(|args| decode_uri(args, false)).with_builtin_signature("decodeURI", 1)),
                    ("encodeURIComponent", Value::function(|args| encode_uri(args, true)).with_builtin_signature("encodeURIComponent", 1)),
                    ("decodeURIComponent", Value::function(|args| decode_uri(args, true)).with_builtin_signature("decodeURIComponent", 1)),
                    ("ArrayBuffer", typed_array::array_buffer_function()),
                    ("SharedArrayBuffer", typed_array::shared_array_buffer_function()),
                    ("DataView", typed_array::data_view_function()),
                    ("Int8Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Int8)),
                    ("Uint8Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint8)),
                    ("Uint8ClampedArray", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint8Clamped)),
                    ("Int16Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Int16)),
                    ("Uint16Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint16)),
                    ("Int32Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Int32)),
                    ("Uint32Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint32)),
                    ("Float16Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Float16)),
                    ("Float32Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Float32)),
                    ("Float64Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Float64)),
                    ("BigInt64Array", typed_array::typed_array_function(typed_array::TypedArrayKind::BigInt64)),
                    ("BigUint64Array", typed_array::typed_array_function(typed_array::TypedArrayKind::BigUint64)),
                ];
                for (name, value) in builtins.into_iter().chain(ERROR_NAMES.into_iter().map(|name| (name, error_constructor(name)))) {
                    storage.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())), value);
                }
            }
        }
    });
    global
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
        Value::Bool(_) | Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_) => {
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

fn is_js_whitespace(c: char) -> bool {
    matches!(c,
        '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn parse_number(input: &str) -> f64 {
    let input = input.trim_matches(is_js_whitespace);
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
    let left = to_primitive(left, None)?;
    let right = to_primitive(right, None)?;
    if matches!(left, Value::Text(_)) || matches!(right, Value::Text(_)) {
        let mut text = Vec::with_capacity(24);
        left.primitive_text_into(&mut text)?;
        right.primitive_text_into(&mut text)?;
        return Ok(Value::text(&text));
    }
    let left = numeric_from_primitive(left)?;
    let right = numeric_from_primitive(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        return Ok(Value::BigInt(Rc::new(&**a + &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types, use explicit conversions")));
    }
    Ok(Value::Number(left.number()? + right.number()?))
}

#[inline]
pub fn sub(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a - b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        return Ok(Value::BigInt(Rc::new(&**a - &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? - right.number()?))
}

#[inline]
pub fn mul(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a * b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        return Ok(Value::BigInt(Rc::new(&**a * &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? * right.number()?))
}

#[inline]
pub fn div(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a / b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        if **b == num_bigint::BigInt::from(0) {
            return Err(JsError::Thrown(Value::error("RangeError", "Division by zero")));
        }
        return Ok(Value::BigInt(Rc::new(&**a / &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? / right.number()?))
}

#[inline]
pub fn rem(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(a % b));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        if **b == num_bigint::BigInt::from(0) {
            return Err(JsError::Thrown(Value::error("RangeError", "Division by zero")));
        }
        return Ok(Value::BigInt(Rc::new(&**a % &**b)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(left.number()? % right.number()?))
}

#[inline]
pub fn number_pow(base: f64, exponent: f64) -> f64 {
    if exponent == 0.0 {
        1.0
    } else if exponent.is_nan() || base.is_nan() || (base.abs() == 1.0 && exponent.is_infinite()) {
        f64::NAN
    } else {
        base.powf(exponent)
    }
}

#[inline]
pub fn number_round(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let floor = x.floor();
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded.copysign(x)
}

#[inline]
pub fn exp(left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        return Ok(Value::Number(number_pow(*a, *b)));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        if **b < num_bigint::BigInt::from(0) {
            return Err(JsError::Thrown(Value::error("RangeError", "Exponent must be positive")));
        }
        let exp_u32: u32 = (&**b).try_into().map_err(|_| JsError::Thrown(Value::error("RangeError", "BigInt maximum size exceeded")))?;
        return Ok(Value::BigInt(Rc::new(a.pow(exp_u32))));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    Ok(Value::Number(number_pow(left.number()?, right.number()?)))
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
        (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
        (Value::BigInt(a), Value::Number(b)) => compare_bigint_f64(a, *b),
        (Value::Number(a), Value::BigInt(b)) => compare_bigint_f64(b, *a).map(|o| o.reverse()),
        _ => {
            let l = to_primitive(left.clone(), Some("number"))?;
            let r = to_primitive(right.clone(), Some("number"))?;
            match (&l, &r) {
                (Value::Text(a), Value::Text(b)) => Some(a.cmp(b)),
                (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
                (Value::BigInt(a), _) => compare_bigint_f64(a, r.number()?),
                (_, Value::BigInt(b)) => compare_bigint_f64(b, l.number()?).map(|o| o.reverse()),
                _ => l.number()?.partial_cmp(&r.number()?),
            }
        }
    };
    Ok(Value::Bool(ordering.is_some_and(predicate)))
}

fn compare_bigint_f64(a: &num_bigint::BigInt, b: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if b.is_nan() {
        return None;
    }
    if b == f64::INFINITY {
        return Some(Ordering::Less);
    }
    if b == f64::NEG_INFINITY {
        return Some(Ordering::Greater);
    }
    let truncated = b.trunc();
    let b_int = num_bigint::BigInt::from(truncated as i128);
    // For very large finite f64 beyond i128::MAX/MIN:
    let cmp_int = if truncated.abs() >= 1.7e38 {
        if truncated.is_sign_positive() { Ordering::Less } else { Ordering::Greater }
    } else {
        a.cmp(&b_int)
    };
    if cmp_int != Ordering::Equal {
        return Some(cmp_int);
    }
    let frac = b - truncated;
    if frac > 0.0 {
        Some(Ordering::Less)
    } else if frac < 0.0 {
        Some(Ordering::Greater)
    } else {
        Some(Ordering::Equal)
    }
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

// Recognize the Number-to-String round trip, including the special "-0" case.
fn canonical_numeric_index(key: &[u16]) -> Option<f64> {
    if let Some(index) = index(key) {
        return Some(index as f64);
    }
    let text = String::from_utf16(key).ok()?;
    if text == "-0" {
        return Some(-0.0);
    }
    let number = parse_number(&text);
    (ryu_js::Buffer::new().format(number) == text).then_some(number)
}

fn typed_array_index<'a>(target: &'a Value, key: PropKey<'_>) -> Option<(&'a TypedArrayHandle, f64)> {
    match (target, key) {
        (Value::TypedArray(array), PropKey::Text(key)) => Some((array, canonical_numeric_index(key)?)),
        _ => None,
    }
}

fn length_key(key: &[u16]) -> bool {
    key == LENGTH_KEY
}

#[derive(Clone)]
pub struct ArrayHandle(Rc<ArrayData>);

pub struct ArrayData {
    elements: RefCell<ArrayStorage>,
    // None uses the intrinsic Array prototype. An explicit null is stored as a value.
    prototype: RefCell<Option<Value>>,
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
        let arr = Rc::new(ArrayData {
            elements: RefCell::new(storage),
            prototype: RefCell::new(None),
            named: RefCell::new(None),
            indexed: RefCell::new(None),
            length_read_only: Cell::new(false),
            non_extensible: Cell::new(false),
            sparse: RefCell::new(None),
        });
        gc::register_array(&arr);
        Self(arr)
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

    fn define_length(&self, update: PropertyUpdate) -> JsResult<bool> {
        let length = update.value.as_ref().map(array_length_number).transpose()?;
        let read_only = self.0.length_read_only.get();
        if update.configurable == Some(true) || update.enumerable == Some(true)
            || update.getter.is_some() || update.setter.is_some()
            || read_only && (update.writable == Some(true)
                || length.is_some_and(|length| length != self.len_int() as usize))
        {
            return Ok(false);
        }
        let resized = match length {
            Some(length) if !read_only => self.resize(length)?,
            _ => true,
        };
        if update.writable == Some(false) {
            self.0.length_read_only.set(true);
        }
        Ok(resized)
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
        let named = self.0.named.borrow();
        let named = named.as_ref()?;
        let key = &[112, 117, 115, 104];
        if named.accessor(key).is_some() {
            return None;
        }
        named.get(key).cloned()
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
        let receiver = Value::Array(self.clone());
        let callee = get(&receiver, &Value::static_text(&[112, 117, 115, 104]))?;
        callee.call_with_receiver(receiver, &[Value::Number(number)])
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
    if let Value::Number(number) = key {
        if let Value::TypedArray(array) = target {
            // A numeric key is always canonical, and Number::toString maps -0 to "0".
            let index = if *number == 0.0 { 0.0 } else { *number };
            return Ok(array.read_element(typed_array::element_index(index)).unwrap_or(Value::Undefined));
        }
        if let Value::Array(array) = target
            && !array.has_indexed_metadata()
            && let Some(index) = numeric_index(*number)
            && let Some(value) = array.own_element(index)
        {
            return Ok(value);
        }
    }
    if let (Value::Array(array), Value::Text(key)) = (target, key)
        && length_key(key)
    {
        return Ok(Value::Number(array.len_int() as f64));
    }
    if let (Value::Object(object) | Value::Error(object), Value::Text(key)) = (target, key) {
        let storage = object.borrow();
        if storage.accessor(key).is_none() && !storage.global_bindings.contains_key(key.as_ref())
            && !storage.mapped_arguments.as_ref().is_some_and(|mapped| mapped.contains_key(key.as_ref()))
            && let Some(value) = storage.get(key)
        {
            return Ok(value.clone());
        }
    }
    get_with_receiver(target, key, target)
}

pub fn get_with_receiver(target: &Value, key: &Value, receiver: &Value) -> JsResult<Value> {
    let key = property_key(key.clone())?;
    get_property_key_with_receiver(target, &key, receiver)
}

pub fn get_property_key_with_receiver(target: &Value, key: &OwnedPropKey, receiver: &Value) -> JsResult<Value> {
    if let Value::Proxy(proxy) = target {
        let key_val = key.clone().into_value();
        let (inner_target, handler, trap) = proxy.trap("get")?;
        if let Some(trap) = trap {
            let res = trap.call_with_receiver(handler, &[inner_target.clone(), key_val, receiver.clone()])?;
            if let Some(target_desc) = own_property_key(&inner_target, key.as_ref())? {
                if !target_desc.configurable {
                    if target_desc.accessor.is_none() && !target_desc.writable && !same_value(&res, &target_desc.value) {
                        return Err(JsError::Thrown(Value::error("TypeError", "Proxy get trap invariant violation")));
                    }
                    if let Some(acc) = &target_desc.accessor && matches!(acc.getter, Value::Undefined) && !matches!(res, Value::Undefined) {
                        return Err(JsError::Thrown(Value::error("TypeError", "Proxy get trap invariant violation")));
                    }
                }
            }
            return Ok(res);
        }
        return get_property_key_with_receiver(&inner_target, key, receiver);
    }
    if matches!(target, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot read a property of null or undefined")));
    }
    if let Some((array, index)) = typed_array_index(target, key.as_ref()) {
        return Ok(array.valid_index(index).and_then(|index| array.read_element(index)).unwrap_or(Value::Undefined));
    }
    let mut property = own_property_key(target, key.as_ref())?;
    if property.is_none() {
        let mut parent = lookup_prototype(target)?;
        while !matches!(parent, Value::Null) {
            if matches!(parent, Value::Proxy(_) | Value::TypedArray(_)) {
                return get_property_key_with_receiver(&parent, key, receiver);
            }
            property = own_property_key(&parent, key.as_ref())?;
            if property.is_some() {
                break;
            }
            parent = lookup_prototype(&parent)?;
        }
    }
    let Some(property) = property else { return Ok(Value::Undefined); };
    match property.accessor {
        Some(accessor) if matches!(accessor.getter, Value::Undefined) => Ok(Value::Undefined),
        Some(accessor) => accessor.getter.call_with_receiver(receiver.clone(), &[]),
        None => Ok(property.value),
    }
}

fn lookup_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    lookup_property_key(target, PropKey::Text(key))
}

fn lookup_property_key(target: &Value, key: PropKey<'_>) -> JsResult<Option<OwnProperty>> {
    if let Some(property) = own_property_key(target, key)? {
        return Ok(Some(property));
    }
    let mut parent = lookup_prototype(target)?;
    while !matches!(parent, Value::Null) {
        if let Some(property) = own_property_key(&parent, key)? {
            return Ok(Some(property));
        }
        parent = lookup_prototype(&parent)?;
    }
    Ok(None)
}

fn lookup_prototype(target: &Value) -> JsResult<Value> {
    get_prototype_of(target.clone())
}

pub fn function_constructor() -> Value {
    FUNCTION_INTRINSICS.with(|intrinsics| intrinsics.0.clone())
}

fn function_prototype() -> Value {
    FUNCTION_INTRINSICS.with(|intrinsics| intrinsics.1.clone())
}

fn make_function_intrinsics(error_realm: Option<ErrorRealm>) -> (Value, Value) {
    let prototype = Value::Function(Rc::new(Callable {
        body: Box::new(|_, _, _| Ok(Value::Undefined)),
        properties: RefCell::default(),
        constructable: false,
        parent: RefCell::new(Some(object_prototype())),
        fixed_prototype: false,
        no_prototype: false,
        allocates_receiver: false,
        generator_kind: None,
        bound_target: None,
        error_realm: None,
    })).with_builtin_signature("", 0);
    let mut properties = ObjectStorage::default();
    properties.insert_hidden(JsText::Static(PROTOTYPE_KEY), prototype.clone());
    let function_realm = error_realm.clone();
    let constructor = Value::Function(Rc::new(Callable {
        body: Box::new(move |_, new_target, args| {
            let mut empty_source = true;
            for arg in args {
                let text = to_string(arg.clone())?.primitive_text()?;
                empty_source &= text.iter().all(|&unit| char::from_u32(u32::from(unit)).is_some_and(is_js_whitespace));
            }
            // Multiple parameter strings insert a comma even when each one is empty.
            if !empty_source || args.len() > 2 {
                return Err("runtime-created JavaScript source is outside the native subset".into());
            }
            let mut function = Value::compiled_function(true, |_, _, _| Ok(Value::Undefined))
                .with_builtin_signature("anonymous", 0);
            if let Value::Function(function) = &mut function {
                Rc::get_mut(function).unwrap().error_realm = function_realm.clone();
            }
            if !matches!(new_target, Value::Undefined) {
                let parent = new_target_prototype(&new_target, function_prototype)?;
                set_prototype_of(function.clone(), parent)?;
            }
            Ok(function)
        }),
        properties: RefCell::new(properties),
        constructable: true,
        parent: RefCell::new(Some(prototype.clone())),
        fixed_prototype: true,
        no_prototype: false,
        allocates_receiver: true,
        generator_kind: None,
        bound_target: None,
        error_realm,
    })).with_builtin_signature("Function", 1);
    if let Value::Function(function) = &prototype {
        let mut properties = function.properties.borrow_mut();
        properties.insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
        let throw_restricted = Value::compiled_function(false, |_, _, _| {
            Err(JsError::Thrown(Value::error("TypeError", "'caller' and 'arguments' may not be accessed on this function")))
        });
        for name in ["caller", "arguments"] {
            properties.define_accessor(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Accessor { getter: throw_restricted.clone(), setter: throw_restricted.clone() },
                PropertyAttributes { writable: false, enumerable: false, configurable: true },
            );
        }
        let call = Value::compiled_function(false, |receiver, _, args| {
            let (this, rest) = args.split_first().unwrap_or((&Value::Undefined, &[]));
            receiver.call_with_receiver(this.clone(), rest)
        }).with_builtin_signature("call", 1);
        properties.insert_hidden(JsText::Static(&[99, 97, 108, 108]), call);
        let apply = Value::compiled_function(false, |receiver, _, args| {
            if !receiver.is_callable() {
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
            let length = to_length(&get(&supplied, &Value::static_text(LENGTH_KEY))?)? as usize;
            let mut values = Vec::new();
            values.try_reserve_exact(length).map_err(|_| JsError::Thrown(Value::error("RangeError", "too many apply arguments")))?;
            for index in 0..length {
                values.push(get(&supplied, &Value::Number(index as f64))?);
            }
            receiver.call_with_receiver(this, &values)
        }).with_builtin_signature("apply", 2);
        properties.insert_hidden(JsText::Static(&[97, 112, 112, 108, 121]), apply);
        let bind = Value::compiled_function(false, |receiver, _, args| {
            if !receiver.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Bind must be called on a function")));
            }
            let bound_this = args.first().cloned().unwrap_or(Value::Undefined);
            let bound_args: Vec<Value> = args.get(1..).unwrap_or(&[]).to_vec();
            let constructable = receiver.is_constructor();
            let target_len = get(&receiver, &Value::static_text(LENGTH_KEY))?
                .number().ok().map_or(0usize, |n| if n.is_nan() || n <= 0.0 { 0 } else { n.trunc() as usize });
            let bound_len = target_len.saturating_sub(bound_args.len());
            let target_name = match get(&receiver, &Value::static_text(NAME_KEY))? {
                Value::Text(t) => String::from_utf16_lossy(&t),
                _ => String::new(),
            };
            let parent = get_prototype_of(receiver.clone())?;
            let target_val = receiver.clone();
            let bound = Value::Function(Rc::new(Callable {
                body: Box::new(move |_, new_target, call_args| {
                    let mut combined = Vec::with_capacity(bound_args.len() + call_args.len());
                    combined.extend_from_slice(&bound_args);
                    combined.extend_from_slice(call_args);
                    if matches!(new_target, Value::Undefined) {
                        target_val.clone().call_with_receiver(bound_this.clone(), &combined)
                    } else {
                        target_val.clone().construct_with_target(&new_target, &combined)
                    }
                }),
                properties: RefCell::default(),
                constructable,
                parent: RefCell::new(Some(parent)),
                fixed_prototype: false,
                no_prototype: true,
                allocates_receiver: false,
                generator_kind: None,
                bound_target: Some(receiver),
                error_realm: None,
            }));
            Ok(bound
                .with_function_length(bound_len)
                .with_function_name(Value::text_vec(format!("bound {target_name}").encode_utf16().collect())))
        }).with_builtin_signature("bind", 1);
        properties.insert_hidden(JsText::Owned(Rc::new("bind".encode_utf16().collect())), bind);
        let to_string_fn = Value::compiled_function(false, |receiver, _, _| {
            if !receiver.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Function.prototype.toString requires that 'this' be a Function")));
            }
            Ok(Value::text_vec("function () { [native code] }".encode_utf16().collect()))
        }).with_builtin_signature("toString", 0);
        properties.insert_hidden(JsText::Owned(Rc::new("toString".encode_utf16().collect())), to_string_fn);
        let has_instance = Value::compiled_function(false, |receiver, _, args| {
            ordinary_has_instance(&receiver, argument(args, 0))
        }).with_builtin_signature("[Symbol.hasInstance]", 1);
        properties.symbols.get_or_insert_with(Default::default).define_data(
            SYM_HAS_INSTANCE,
            has_instance,
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    (constructor, prototype)
}

pub fn error_constructor(name: &'static str) -> Value {
    match name {
        "AggregateError" => date::aggregate_error_constructor(),
        "SuppressedError" => date::suppressed_error_constructor(),
        _ => ERROR_INTRINSICS.with(|intrinsics| intrinsics[name].clone()),
    }
}

const ERROR_NAMES: [&str; 7] = ["Error", "EvalError", "RangeError", "ReferenceError", "SyntaxError", "TypeError", "URIError"];

type ErrorRealm = Rc<HashMap<&'static str, Value>>;

fn function_error_realm(mut constructor: Value) -> JsResult<Option<ErrorRealm>> {
    loop {
        constructor = match constructor {
            Value::Proxy(proxy) => proxy.parts()?.0,
            Value::Function(function) => match &function.bound_target {
                Some(target) => target.clone(),
                None => return Ok(function.error_realm.clone()),
            },
            _ => return Ok(None),
        };
    }
}

fn make_error_intrinsics() -> (HashMap<&'static str, Value>, ErrorRealm) {
    let mut intrinsics = HashMap::new();
    let mut prototypes = HashMap::new();
    for name in ERROR_NAMES {
        let parent = prototypes.get("Error").cloned().unwrap_or_else(object_prototype);
        let prototype = Rc::new(RefCell::new(ObjectStorage { prototype: Some(parent), ..ObjectStorage::default() }));
        prototypes.insert(name, Value::Object(prototype));
    }
    let realm = Rc::new(prototypes);
    for name in ERROR_NAMES {
        let default_prototype = realm[name].clone();
        let Value::Object(prototype) = default_prototype.clone() else { unreachable!() };
        let body = move |_: Value, new_target: Value, args: &[Value]| {
            let prototype = if matches!(new_target, Value::Undefined) {
                default_prototype.clone()
            } else {
                let candidate = get(&new_target, &Value::static_text(PROTOTYPE_KEY))?;
                if candidate.is_object() {
                    candidate
                } else {
                    match function_error_realm(new_target)? {
                        Some(realm) => realm[name].clone(),
                        None => error_prototype(name),
                    }
                }
            };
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
            Ok(create_error_with_prototype(name, prototype, message, cause))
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
            parent: RefCell::new(intrinsics.get("Error").cloned()),
            fixed_prototype: true,
            no_prototype: false,
            allocates_receiver: true,
            generator_kind: None,
            bound_target: None,
            error_realm: Some(realm.clone()),
        }));
        {
            let mut storage = prototype.borrow_mut();
            storage.insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
            storage.insert_hidden(JsText::Static(NAME_KEY), name_value);
            storage.insert_hidden(JsText::Static(MESSAGE_KEY), Value::static_text(&[]));
            if name == "Error" {
                let home = Value::Object(prototype.clone());
                let type_error_prototype = realm["TypeError"].clone();
                storage.insert_hidden(JsText::Static(TOSTRING_KEY),
                    Value::compiled_function(false, |receiver, _, _| error_to_string(receiver))
                        .with_builtin_signature("toString", 0));
                storage.define_accessor(
                    JsText::Static(STACK_KEY),
                    Accessor {
                        getter: Value::compiled_function(false, |receiver, _, _| {
                            if !receiver.is_object() {
                                return Err(JsError::Thrown(Value::error("TypeError", "Error.prototype.stack requires an object")));
                            }
                            Ok(match receiver {
                                Value::Error(error) => error.borrow().error_stack.clone().map_or(Value::Undefined, Value::Text),
                                _ => Value::Undefined,
                            })
                        }).with_builtin_signature("get stack", 0),
                        setter: Value::compiled_function(false, move |receiver, _, args| {
                            let type_error = |message: &str| JsError::Thrown(create_error_with_prototype(
                                "TypeError", type_error_prototype.clone(),
                                Some(Value::text_vec(message.encode_utf16().collect())), None,
                            ));
                            let value = argument(args, 0);
                            if !receiver.is_object() || !matches!(value, Value::Text(_)) {
                                return Err(type_error("Error.prototype.stack requires an object receiver and a string value"));
                            }
                            if same_value(&receiver, &home) {
                                return Err(type_error("Cannot assign to Error.prototype.stack"));
                            }
                            if own_property(&receiver, STACK_KEY)?.is_some() {
                                set_property(&receiver, &Value::static_text(STACK_KEY), value, true)?;
                            } else {
                                create_data_property_or_throw(&receiver, OwnedPropKey::Text(JsText::Static(STACK_KEY)), value)?;
                            }
                            Ok(Value::Undefined)
                        }).with_builtin_signature("set stack", 1),
                    },
                    PropertyAttributes { writable: false, enumerable: false, configurable: true },
                );
            }
        }
        intrinsics.insert(name, constructor);
    }
    (intrinsics, realm)
}

fn create_error(name: &'static str, message: Option<Value>, cause: Option<Value>) -> Value {
    create_error_with_prototype(name, error_prototype(name), message, cause)
}

fn error_prototype(name: &'static str) -> Value {
    let Value::Function(constructor) = error_constructor(name) else { unreachable!() };
    let prototype = constructor.properties.borrow().get(PROTOTYPE_KEY).cloned();
    prototype.expect("error intrinsics require their original prototype")
}

fn create_error_with_prototype(name: &str, prototype: Value, message: Option<Value>, cause: Option<Value>) -> Value {
    let mut storage = ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() };
    let mut stack: Vec<u16> = name.encode_utf16().collect();
    if let Some(message) = message {
        if let Value::Text(text) = &message && !text.is_empty() {
            stack.extend([b':' as u16, b' ' as u16]);
            stack.extend_from_slice(text);
        }
        storage.insert_hidden(JsText::Static(MESSAGE_KEY), message);
    }
    storage.error_stack = Some(JsText::Owned(Rc::new(stack)));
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

fn number_to_radix_string(n: f64, radix: u32) -> String {
    if n.is_nan() { return "NaN".into(); }
    if n == 0.0 { return "0".into(); }
    if n.is_infinite() { return if n.is_sign_negative() { "-Infinity".into() } else { "Infinity".into() }; }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let neg = n < 0.0;
    let abs = n.abs();
    let mut int_part = abs.trunc();
    let mut frac = abs - int_part;
    let mut int_chars = Vec::new();
    let r = radix as f64;
    if int_part == 0.0 {
        int_chars.push(b'0');
    } else {
        while int_part >= 1.0 {
            let rem = (int_part % r) as usize;
            int_chars.push(DIGITS[rem]);
            int_part = (int_part / r).floor();
        }
        int_chars.reverse();
    }
    let mut out = String::new();
    if neg { out.push('-'); }
    out.push_str(std::str::from_utf8(&int_chars).unwrap_or("0"));
    if frac > 0.0 {
        out.push('.');
        for _ in 0..52 {
            if frac <= 0.0 { break; }
            frac *= r;
            let d = frac.floor() as usize;
            out.push(DIGITS[d.min(35)] as char);
            frac -= d as f64;
        }
    }
    out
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
                let r = radix as u32;
                if r != 10 {
                    let Value::Number(n) = value else { unreachable!() };
                    return Ok(Value::text_vec(number_to_radix_string(n, r).encode_utf16().collect()));
                }
            }
            to_string(value)
        }).with_builtin_signature("toString", u8::from(numeric)));
    if matches!(default, Value::Text(_)) {
        install_extra_string_methods(prototype);
    }
    if numeric {
        let value_of_num = move |receiver: Value| -> JsResult<f64> {
            let v = match receiver {
                Value::Object(object) => object.borrow().boxed_primitive.clone(),
                primitive => Some(primitive),
            };
            match v {
                Some(Value::Number(n)) => Ok(n),
                _ => Err(JsError::Thrown(Value::error("TypeError", "incompatible Number receiver"))),
            }
        };
        prototype.insert_hidden(JsText::Owned(Rc::new("toFixed".encode_utf16().collect())),
            Value::compiled_function(false, move |receiver, _, args| {
                let n = value_of_num(receiver)?;
                let digits = match args.first() {
                    None | Some(Value::Undefined) => 0.0,
                    Some(v) => {
                        let d = to_number(v)?;
                        if d.is_nan() { 0.0 } else { d.trunc() }
                    }
                };
                if !(0.0..=100.0).contains(&digits) {
                    return Err(JsError::Thrown(Value::error("RangeError", "toFixed() digits argument must be between 0 and 100")));
                }
                if !n.is_finite() {
                    return to_string(Value::Number(n));
                }
                let s = if n.abs() >= 1e21 {
                    format!("{n}")
                } else {
                    let res = format!("{:.*}", digits as usize, n);
                    if res == "-0" || res.starts_with("-0.") && n == 0.0 { res.trim_start_matches('-').to_string() } else { res }
                };
                Ok(Value::text_vec(s.encode_utf16().collect()))
            }).with_builtin_signature("toFixed", 1));
        prototype.insert_hidden(JsText::Owned(Rc::new("toExponential".encode_utf16().collect())),
            Value::compiled_function(false, move |receiver, _, args| {
                let n = value_of_num(receiver)?;
                if !n.is_finite() {
                    return to_string(Value::Number(n));
                }
                let s = match args.first() {
                    None | Some(Value::Undefined) => format!("{:e}", n),
                    Some(v) => {
                        let d = to_number(v)?.trunc();
                        if d.is_nan() || !(0.0..=100.0).contains(&d) {
                            return Err(JsError::Thrown(Value::error("RangeError", "toExponential() argument must be between 0 and 100")));
                        }
                        format!("{:.*e}", d as usize, n)
                    }
                };
                let s = if let Some((mant, exp)) = s.split_once('e') {
                    if exp.starts_with('-') { format!("{mant}e{exp}") } else { format!("{mant}e+{exp}") }
                } else { s };
                Ok(Value::text_vec(s.encode_utf16().collect()))
            }).with_builtin_signature("toExponential", 1));
        prototype.insert_hidden(JsText::Owned(Rc::new("toPrecision".encode_utf16().collect())),
            Value::compiled_function(false, move |receiver, _, args| {
                let n = value_of_num(receiver)?;
                let Some(arg) = args.first().filter(|a| !matches!(a, Value::Undefined)) else {
                    return to_string(Value::Number(n));
                };
                let p = to_number(arg)?.trunc();
                if !n.is_finite() {
                    return to_string(Value::Number(n));
                }
                if p.is_nan() || !(1.0..=100.0).contains(&p) {
                    return Err(JsError::Thrown(Value::error("RangeError", "toPrecision() argument must be between 1 and 100")));
                }
                let p = p as usize;
                let s = if n == 0.0 {
                    if p == 1 { "0".to_string() } else { format!("0.{}", "0".repeat(p - 1)) }
                } else {
                    let exp = n.abs().log10().floor() as i32;
                    if exp < -6 || exp >= p as i32 {
                        let raw = format!("{:.*e}", p - 1, n);
                        if let Some((m, e)) = raw.split_once('e') {
                            if e.starts_with('-') { format!("{m}e{e}") } else { format!("{m}e+{e}") }
                        } else { raw }
                    } else {
                        let frac = (p as i32 - 1 - exp).max(0) as usize;
                        format!("{:.*}", frac, n)
                    }
                };
                Ok(Value::text_vec(s.encode_utf16().collect()))
            }).with_builtin_signature("toPrecision", 1));
    }
}

pub fn json_object() -> Value {
    JSON.with(Clone::clone)
}

fn object_to_string(value: &Value) -> JsResult<Value> {
    let object = match value {
        Value::Undefined | Value::Hole => return Ok(Value::text_vec("[object Undefined]".encode_utf16().collect())),
        Value::Null => return Ok(Value::text_vec("[object Null]".encode_utf16().collect())),
        _ => object_receiver(value.clone())?,
    };
    let tag = if is_array(&object)? {
        "Array"
    } else {
        match &object {
            Value::Function(_) => "Function",
            Value::Proxy(proxy) if proxy.callable => "Function",
            Value::Error(_) => "Error",
            Value::RegExp(_) => "RegExp",
            Value::Date(_) => "Date",
            Value::Object(object) => {
                let storage = object.borrow();
                match &storage.boxed_primitive {
                    Some(Value::Bool(_)) => "Boolean",
                    Some(Value::Number(_)) => "Number",
                    Some(Value::Text(_)) => "String",
                    _ if storage.is_arguments => "Arguments",
                    _ => "Object",
                }
            }
            _ => "Object",
        }
    };
    let mut result: Vec<u16> = "[object ".encode_utf16().collect();
    if let Value::Text(custom) = get(&object, &Value::Symbol(SYM_TO_STRING_TAG))? {
        result.extend_from_slice(&custom);
    } else {
        result.extend(tag.encode_utf16());
    }
    result.push(b']' as u16);
    Ok(Value::text_vec(result))
}

fn define_legacy_accessor(receiver: Value, args: &[Value], getter: bool) -> JsResult<Value> {
    let object = object_receiver(receiver)?;
    let method = argument(args, 1);
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "legacy accessor must be callable")));
    }
    let key = property_key(argument(args, 0))?;
    let mut update = PropertyUpdate {
        enumerable: Some(true),
        configurable: Some(true),
        ..Default::default()
    };
    if getter {
        update.getter = Some(method);
    } else {
        update.setter = Some(method);
    }
    apply_property_update(&object, key, update)?;
    Ok(Value::Undefined)
}

fn lookup_legacy_accessor(receiver: Value, key: Value, getter: bool) -> JsResult<Value> {
    let object = object_receiver(receiver)?;
    let key = property_key(key)?;
    Ok(lookup_property_key(&object, key.as_ref())?
        .and_then(|property| property.accessor)
        .map_or(Value::Undefined, |accessor| if getter { accessor.getter } else { accessor.setter }))
}

fn map_array_like(receiver: Value, args: &[Value]) -> JsResult<Value> {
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
fn previous_array_iteration_index(target: &Value, end: usize, sparse_scan: bool) -> JsResult<Option<usize>> {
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

fn array_like_index(key: &[u16]) -> Option<usize> {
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
    let methods: [(&str, u8, ObjectMethod); 23] = [
        ("keys", 1, |args| object_keys(argument(args, 0))),
        ("values", 1, |args| object_enumerate(argument(args, 0), false)),
        ("entries", 1, |args| object_enumerate(argument(args, 0), true)),
        ("fromEntries", 1, |args| object_from_entries(argument(args, 0))),
        ("groupBy", 2, |args| {
            let items = argument(args, 0);
            let cb = argument(args, 1);
            if !cb.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Object.groupBy callback must be callable")));
            }
            let mut iter = get_iterator(&items)?;
            let obj = object_create(Value::Null)?;
            let mut idx = 0usize;
            while let Some(item) = iter.step()? {
                let raw_key = match cb.clone().call(&[item.clone(), Value::Number(idx as f64)]) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                let pk = match property_key(raw_key) {
                    Ok(k) => k,
                    Err(e) => {
                        let _ = iter.close();
                        return Err(e);
                    }
                };
                let key_val = pk.clone().into_value();
                let arr = match get(&obj, &key_val)? {
                    Value::Array(a) => a,
                    _ => {
                        let a = ArrayHandle::new(ArrayStorage::General(Vec::new()));
                        define_literal_property(&obj, pk, Value::Array(a.clone()), true)?;
                        a
                    }
                };
                if let ArrayStorage::General(vec) = &mut *arr.0.elements.borrow_mut() {
                    vec.push(item);
                }
                idx += 1;
            }
            Ok(obj)
        }),
        ("assign", 2, object_assign),
        ("defineProperty", 3, |args| define_property(argument(args, 0), argument(args, 1), argument(args, 2))),
        ("defineProperties", 2, |args| define_properties(argument(args, 0), argument(args, 1))),
        ("getOwnPropertyDescriptor", 2, |args| get_own_property_descriptor(argument(args, 0), argument(args, 1))),
        ("getOwnPropertyDescriptors", 1, |args| get_own_property_descriptors(argument(args, 0))),
        ("getOwnPropertyNames", 1, |args| own_property_keys(argument(args, 0), true)),
        ("getOwnPropertySymbols", 1, |args| own_symbol_keys(argument(args, 0))),
        ("getPrototypeOf", 1, |args| get_prototype_of(argument(args, 0))),
        ("setPrototypeOf", 2, |args| set_prototype_of(argument(args, 0), argument(args, 1))),
        ("hasOwn", 2, |args| has_own(argument(args, 0), argument(args, 1))),
        ("is", 2, |args| Ok(Value::Bool(same_value(&argument(args, 0), &argument(args, 1))))),
        ("preventExtensions", 1, |args| prevent_extensions(argument(args, 0))),
        ("isExtensible", 1, |args| is_extensible(&argument(args, 0)).map(Value::Bool)),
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
        Value::ArrayBuffer(buf) => Some(&buf.properties),
        Value::TypedArray(ta) => Some(&ta.properties),
        Value::DataView(dv) => Some(&dv.properties),
        Value::RegExp(re) => Some(&re.properties),
        Value::Date(d) => Some(&d.properties),
        Value::Temporal(t) => Some(&t.properties),
        Value::Promise(p) => Some(&p.0.properties),
        Value::WeakRef(wr) => Some(&wr.properties),
        Value::FinalizationRegistry(fr) => Some(&fr.properties),
        _ => None,
    }
}

pub fn is_extensible(target: &Value) -> JsResult<bool> {
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("isExtensible")?;
        if let Some(trap) = trap {
            let result = trap.call_with_receiver(handler, &[inner.clone()])?.truthy();
            if result != is_extensible(&inner)? {
                return Err(proxy_invariant_error("isExtensible"));
            }
            return Ok(result);
        }
        return is_extensible(&inner);
    }
    if let Some(storage) = ordinary_storage(target) {
        return Ok(!storage.borrow().non_extensible);
    }
    Ok(match target {
        Value::Array(array) => !array.0.non_extensible.get(),
        Value::Map(m) => !m.borrow().properties.borrow().non_extensible,
        Value::Set(s) => !s.borrow().properties.borrow().non_extensible,
        Value::WeakMap(m) => !m.borrow().properties.borrow().non_extensible,
        Value::WeakSet(s) => !s.borrow().properties.borrow().non_extensible,
        _ => target.is_object() && !matches!(target, Value::Namespace(_)),
    })
}

fn proxy_invariant_error(trap: &str) -> JsError {
    JsError::Thrown(Value::error("TypeError", format!("Proxy {trap} trap invariant violation")))
}

fn prevent_extensions(target: Value) -> JsResult<Value> {
    if !try_prevent_extensions(&target)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot prevent extensions")));
    }
    Ok(target)
}

fn try_prevent_extensions(target: &Value) -> JsResult<bool> {
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("preventExtensions")?;
        if let Some(trap) = trap {
            if !trap.call_with_receiver(handler, &[inner.clone()])?.truthy() {
                return Ok(false);
            }
            if is_extensible(&inner)? {
                return Err(proxy_invariant_error("preventExtensions"));
            }
            return Ok(true);
        }
        return try_prevent_extensions(&inner);
    }
    if let Value::Function(function) = target {
        function.ensure_prototype();
    }
    if let Some(storage) = ordinary_storage(target) {
        storage.borrow_mut().non_extensible = true;
    } else {
        match target {
            Value::Array(array) => array.0.non_extensible.set(true),
            Value::Map(m) => m.borrow().properties.borrow_mut().non_extensible = true,
            Value::Set(s) => s.borrow().properties.borrow_mut().non_extensible = true,
            Value::WeakMap(m) => m.borrow().properties.borrow_mut().non_extensible = true,
            Value::WeakSet(s) => s.borrow().properties.borrow_mut().non_extensible = true,
            _ => {}
        }
    }
    Ok(true)
}

fn set_integrity_level(target: Value, frozen: bool) -> JsResult<Value> {
    if !target.is_object() {
        return Ok(target);
    }
    prevent_extensions(target.clone())?;
    for key in collect_all_own_keys(&target)? {
        let key = property_key(key)?;
        let mut update = PropertyUpdate {
            configurable: Some(false),
            ..Default::default()
        };
        if frozen {
            let Some(property) = own_property_key(&target, key.as_ref())? else { continue };
            if property.accessor.is_none() {
                update.writable = Some(false);
            }
        }
        apply_property_update(&target, key, update)?;
    }
    Ok(target)
}

fn test_integrity_level(target: Value, frozen: bool) -> JsResult<bool> {
    if !target.is_object() {
        return Ok(true);
    }
    if is_extensible(&target)? {
        return Ok(false);
    }
    for key in collect_all_own_keys(&target)? {
        let key = property_key(key)?;
        if let Some(property) = own_property_key(&target, key.as_ref())?
            && (property.configurable || frozen && property.writable)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn bigint_function() -> Value {
    BIGINT_INTRINSICS.with(|(_, constructor)| constructor.clone())
}

pub fn symbol_function() -> Value {
    SYMBOL_INTRINSICS.with(|(_, constructor)| constructor.clone())
}

pub fn reflect_object() -> Value {
    REFLECT_OBJECT.with(Clone::clone)
}

fn primitive_prototype(value: &Value) -> Option<Value> {
    let constructor = match value {
        Value::Bool(_) => boolean_function(),
        Value::Number(_) => number_function(),
        Value::BigInt(_) => return Some(BIGINT_INTRINSICS.with(|(prototype, _)| Value::Object(prototype.clone()))),
        Value::Text(_) => string_function(),
        Value::Symbol(_) => return Some(SYMBOL_INTRINSICS.with(|(prototype, _)| Value::Object(prototype.clone()))),
        _ => return None,
    };
    let Value::Function(function) = constructor else { unreachable!() };
    function.properties.borrow().get(PROTOTYPE_KEY).cloned()
}

fn prototype_value(value: Value) -> JsResult<Option<Value>> {
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    if value.is_object() {
        return Ok(Some(value));
    }
    Err(JsError::Thrown(Value::error("TypeError", "expected an ordinary object or null prototype")))
}

pub fn object_create(prototype: Value) -> JsResult<Value> {
    Ok(Value::Object(Rc::new(RefCell::new(ObjectStorage {
        prototype: prototype_value(prototype)?,
        ..ObjectStorage::default()
    }))))
}

pub fn get_prototype_of(value: Value) -> JsResult<Value> {
    if let Value::Proxy(proxy) = &value {
        let (inner, handler, trap) = proxy.trap("getPrototypeOf")?;
        if let Some(trap) = trap {
            let proto = trap.call_with_receiver(handler, &[inner.clone()])?;
            if !proto.is_object() && !matches!(proto, Value::Null) {
                return Err(JsError::Thrown(Value::error("TypeError", "Proxy getPrototypeOf trap must return an object or null")));
            }
            if !is_extensible(&inner)? {
                let target_proto = get_prototype_of(inner)?;
                if !same_value(&proto, &target_proto) {
                    return Err(JsError::Thrown(Value::error("TypeError", "Proxy getPrototypeOf trap invariant violation")));
                }
            }
            return Ok(proto);
        }
        return get_prototype_of(inner);
    }
    match value {
        Value::Function(function) => Ok(function.parent.borrow().clone().unwrap_or_else(function_prototype)),
        Value::Array(array) => Ok(array.0.prototype.borrow().clone().unwrap_or_else(array_prototype)),
        Value::Object(object) | Value::Error(object) => Ok(object.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Promise(p) => Ok(p.0.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::TypedArray(ta) => Ok(ta.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::DataView(dv) => Ok(dv.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Map(m) => Ok(m.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Set(s) => Ok(s.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::WeakMap(wm) => Ok(wm.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::WeakSet(ws) => Ok(ws.borrow().properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::WeakRef(wr) => Ok(wr.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::FinalizationRegistry(fr) => Ok(fr.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::RegExp(re) => Ok(re.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Date(d) => Ok(d.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Temporal(t) => Ok(t.properties.borrow().prototype.clone().unwrap_or(Value::Null)),
        Value::Namespace(_) => Ok(Value::Null),
        Value::Bool(_) | Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_) => Ok(primitive_prototype(&value).unwrap()),
        Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot get prototype of null or undefined"))),
        _ => Err("prototype lookup for this value is outside the native subset".into()),
    }
}

pub fn set_prototype_of(target: Value, prototype: Value) -> JsResult<Value> {
    if matches!(target, Value::Undefined | Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot set prototype of null or undefined")));
    }
    let prototype = prototype_value(prototype)?;
    if target.is_object() && !try_set_prototype_of(&target, prototype)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot set prototype")));
    }
    Ok(target)
}

fn try_set_prototype_of(target: &Value, prototype: Option<Value>) -> JsResult<bool> {
    let requested = prototype.clone().unwrap_or(Value::Null);
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("setPrototypeOf")?;
        if let Some(trap) = trap {
            if !trap.call_with_receiver(handler, &[inner.clone(), requested.clone()])?.truthy() {
                return Ok(false);
            }
            if !is_extensible(&inner)? && !same_value(&requested, &get_prototype_of(inner)?) {
                return Err(proxy_invariant_error("setPrototypeOf"));
            }
            return Ok(true);
        }
        return try_set_prototype_of(&inner, prototype);
    }
    if same_value(&get_prototype_of(target.clone())?, &requested) {
        return Ok(true);
    }
    match target {
        Value::Object(object) | Value::Error(object) => {
            if OBJECT_INTRINSICS.with(|(root, _)| Rc::ptr_eq(object, root)) {
                return Ok(false);
            }
        }
        Value::Array(_) | Value::TypedArray(_) | Value::Function(_) => {}
        _ => return Ok(false),
    }
    if !is_extensible(target)? {
        return Ok(false);
    }
    let mut parent = requested;
    while !matches!(parent, Value::Null | Value::Proxy(_)) {
        if same_value(&parent, target) {
            return Ok(false);
        }
        parent = get_prototype_of(parent)?;
    }
    match target {
        Value::Object(object) | Value::Error(object) => object.borrow_mut().prototype = prototype,
        Value::Function(function) => *function.parent.borrow_mut() = Some(prototype.unwrap_or(Value::Null)),
        Value::Array(array) => *array.0.prototype.borrow_mut() = Some(prototype.unwrap_or(Value::Null)),
        Value::TypedArray(array) => array.properties.borrow_mut().prototype = prototype,
        _ => unreachable!(),
    }
    Ok(true)
}

pub fn instance_of(value: Value, constructor: Value) -> JsResult<Value> {
    if !constructor.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "instanceof requires an object")));
    }
    let method = get(&constructor, &Value::Symbol(SYM_HAS_INSTANCE))?;
    if !matches!(method, Value::Undefined | Value::Null) {
        return method.call_with_receiver(constructor, &[value]).map(|result| Value::Bool(result.truthy()));
    }
    if !constructor.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "instanceof requires a callable object")));
    }
    ordinary_has_instance(&constructor, value)
}

fn ordinary_has_instance(constructor: &Value, value: Value) -> JsResult<Value> {
    if !constructor.is_callable() {
        return Ok(Value::Bool(false));
    }
    if let Value::Function(function) = constructor
        && let Some(target) = &function.bound_target
    {
        return instance_of(value, target.clone());
    }
    if !value.is_object() {
        return Ok(Value::Bool(false));
    }
    let prototype = get(constructor, &Value::static_text(PROTOTYPE_KEY))?;
    if !prototype.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "constructor prototype is not an object")));
    }
    let mut current = get_prototype_of(value)?;
    while !matches!(current, Value::Null) {
        if same_value(&current, &prototype) {
            return Ok(Value::Bool(true));
        }
        current = get_prototype_of(current)?;
    }
    Ok(Value::Bool(false))
}

fn owns_key(target: &Value, key: &[u16]) -> JsResult<bool> {
    owns_prop_key(target, PropKey::Text(key))
}

fn owns_prop_key(target: &Value, key: PropKey<'_>) -> JsResult<bool> {
    match key {
        PropKey::Symbol(id) => match target {
            Value::Object(object) | Value::Error(object) => {
                Ok(object.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some()))
            }
            Value::Function(function) => {
                Ok(function.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some()))
            }
            Value::Array(array) => {
                Ok(array.0.named.borrow().as_ref().and_then(|n| n.symbols.as_ref()).is_some_and(|s| s.get(id).is_some()))
            }
            Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::TypedArray(ta) => Ok(ta.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::DataView(dv) => Ok(dv.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::RegExp(re) => Ok(re.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Map(m) => Ok(m.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Set(st) => Ok(st.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::WeakMap(wm) => Ok(wm.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::WeakSet(ws) => Ok(ws.borrow().properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Date(d) => Ok(d.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Promise(p) => Ok(p.0.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Temporal(t) => Ok(t.properties.borrow().symbols.as_ref().is_some_and(|s| s.get(id).is_some())),
            Value::Proxy(_) => Ok(own_property_key(target, key)?.is_some()),
            Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
            _ => Ok(false),
        },
        PropKey::Text(key) => match target {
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
            Value::TypedArray(ta) => {
                if let Some(index) = canonical_numeric_index(key) {
                    return Ok(ta.valid_index(index).is_some());
                }
                Ok(ta.properties.borrow().get(key).is_some())
            }
            Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().get(key).is_some()),
            Value::DataView(dv) => Ok(dv.properties.borrow().get(key).is_some()),
            Value::RegExp(re) => Ok(re.properties.borrow().get(key).is_some()),
            Value::Map(m) => Ok(m.borrow().properties.borrow().get(key).is_some()),
            Value::Set(st) => Ok(st.borrow().properties.borrow().get(key).is_some()),
            Value::WeakMap(wm) => Ok(wm.borrow().properties.borrow().get(key).is_some()),
            Value::WeakSet(ws) => Ok(ws.borrow().properties.borrow().get(key).is_some()),
            Value::Date(d) => Ok(d.properties.borrow().get(key).is_some()),
            Value::Promise(p) => Ok(p.0.properties.borrow().get(key).is_some()),
            Value::Temporal(t) => Ok(t.properties.borrow().get(key).is_some()),
            Value::Proxy(_) => Ok(own_property_key(target, PropKey::Text(key))?.is_some()),
            Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
            Value::Number(_) | Value::Bool(_) | Value::BigInt(_) | Value::Symbol(_) => Ok(false),
            _ => Ok(false),
        },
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
        None => match storage.mapped_arguments.as_ref().and_then(|mapped| mapped.get(key)) {
            Some(binding) => Some(binding.get()?),
            None => storage.get(key).cloned(),
        },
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

fn stored_symbol_property(storage: &ObjectStorage, id: u64) -> Option<OwnProperty> {
    let symbols = storage.symbols.as_ref()?;
    if let Some(accessor) = symbols.accessor(id) {
        let attributes = symbols.attributes(id);
        return Some(OwnProperty {
            value: Value::Undefined,
            accessor: Some(accessor.clone()),
            writable: false,
            enumerable: attributes.enumerable,
            configurable: attributes.configurable,
        });
    }
    let value = symbols.get(id)?.clone();
    let attributes = symbols.attributes(id);
    Some(OwnProperty::new(value, attributes.writable, attributes.enumerable, attributes.configurable))
}

fn own_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    own_property_key(target, PropKey::Text(key))
}

fn own_property_key(target: &Value, key: PropKey<'_>) -> JsResult<Option<OwnProperty>> {
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("getOwnPropertyDescriptor")?;
        let Some(trap) = trap else {
            return own_property_key(&inner, key);
        };
        let key_value = match key {
            PropKey::Text(text) => Value::text(text),
            PropKey::Symbol(id) => Value::Symbol(id),
        };
        let result = trap.call_with_receiver(handler, &[inner.clone(), key_value])?;
        if !result.is_object() && !matches!(result, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Proxy getOwnPropertyDescriptor trap must return an object or undefined")));
        }
        let current = own_property_key(&inner, key)?;
        if matches!(result, Value::Undefined) {
            if property_is_protected(&inner, current.as_ref())? {
                return Err(proxy_invariant_error("getOwnPropertyDescriptor"));
            }
            return Ok(None);
        }
        let extensible = is_extensible(&inner)?;
        let next = PropertyUpdate::read(result)?.complete(None);
        if !proxy_descriptor_compatible(current.as_ref(), &next, extensible,
            !next.configurable, next.accessor.is_none() && !next.writable)
        {
            return Err(proxy_invariant_error("getOwnPropertyDescriptor"));
        }
        return Ok(Some(next));
    }
    match key {
        PropKey::Symbol(id) => match target {
            Value::Array(array) => Ok(array.0.named.borrow().as_ref().and_then(|s| stored_symbol_property(s, id))),
            Value::Namespace(_) if id == SYM_TO_STRING_TAG => Ok(Some(OwnProperty::new(
                Value::text_vec("Module".encode_utf16().collect()),
                false, false, false,
            ))),
            Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
            Value::Map(m) => Ok(stored_symbol_property(&m.borrow().properties.borrow(), id)),
            Value::Set(s) => Ok(stored_symbol_property(&s.borrow().properties.borrow(), id)),
            Value::WeakMap(m) => Ok(stored_symbol_property(&m.borrow().properties.borrow(), id)),
            Value::WeakSet(s) => Ok(stored_symbol_property(&s.borrow().properties.borrow(), id)),
            _ => match ordinary_storage(target) {
                Some(storage) => Ok(stored_symbol_property(&storage.borrow(), id)),
                None => Ok(None),
            },
        },
        PropKey::Text(key) => match target {
            Value::Function(function) => {
                let prototype = function.constructable && !function.no_prototype && key == PROTOTYPE_KEY;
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
            Value::TypedArray(ta) => {
                if let Some(index) = canonical_numeric_index(key) {
                    return Ok(ta.valid_index(index).and_then(|index| ta.read_element(index)).map(|value| {
                        let mutable = !ta.buffer.immutable;
                        OwnProperty::new(value, mutable, true, mutable)
                    }));
                }
                stored_property(&ta.properties.borrow(), key)
            }
            Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot inspect null or undefined"))),
            Value::Map(m) => stored_property(&m.borrow().properties.borrow(), key),
            Value::Set(s) => stored_property(&s.borrow().properties.borrow(), key),
            Value::WeakMap(m) => stored_property(&m.borrow().properties.borrow(), key),
            Value::WeakSet(s) => stored_property(&s.borrow().properties.borrow(), key),
            _ => match ordinary_storage(target) {
                Some(storage) => stored_property(&storage.borrow(), key),
                None => Ok(None),
            },
        },
    }
}

fn get_own_property_descriptor(target: Value, key: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let key = property_key(key)?;
    Ok(own_property_key(&target, key.as_ref())?.map_or(Value::Undefined, OwnProperty::into_object))
}

fn property_is_protected(target: &Value, current: Option<&OwnProperty>) -> JsResult<bool> {
    match current {
        Some(property) => Ok(!property.configurable || !is_extensible(target)?),
        None => Ok(false),
    }
}

fn descriptor_compatible(current: &OwnProperty, next: &OwnProperty) -> bool {
    if current.configurable {
        return true;
    }
    if next.configurable || next.enumerable != current.enumerable {
        return false;
    }
    match (&current.accessor, &next.accessor) {
        (Some(current), Some(next)) =>
            same_value(&current.getter, &next.getter) && same_value(&current.setter, &next.setter),
        (None, None) => current.writable || (!next.writable && same_value(&current.value, &next.value)),
        _ => false,
    }
}

fn proxy_descriptor_compatible(
    current: Option<&OwnProperty>, next: &OwnProperty, extensible: bool,
    setting_non_configurable: bool, setting_non_writable: bool,
) -> bool {
    let Some(current) = current else {
        return extensible && !setting_non_configurable;
    };
    descriptor_compatible(current, next)
        && !(setting_non_configurable && current.configurable)
        && !(setting_non_writable && !current.configurable && current.accessor.is_none() && current.writable)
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
        if getter.as_ref().is_some_and(|method| !matches!(method, Value::Undefined) && !method.is_callable()) {
            return Err(JsError::Thrown(Value::error("TypeError", "invalid property getter")));
        }
        let setter = field("set")?;
        if setter.as_ref().is_some_and(|method| !matches!(method, Value::Undefined) && !method.is_callable()) {
            return Err(JsError::Thrown(Value::error("TypeError", "invalid property setter")));
        }
        if (getter.is_some() || setter.is_some()) && (value.is_some() || writable.is_some()) {
            return Err(JsError::Thrown(Value::error("TypeError", "invalid property descriptor")));
        }
        Ok(Self { value, getter, setter, writable, enumerable, configurable })
    }

    fn to_object(&self) -> Value {
        let object = Value::object();
        if let Value::Object(storage) = &object {
            let mut storage = storage.borrow_mut();
            for (name, value) in [
                ("value", self.value.clone()),
                ("writable", self.writable.map(Value::Bool)),
                ("get", self.getter.clone()),
                ("set", self.setter.clone()),
                ("enumerable", self.enumerable.map(Value::Bool)),
                ("configurable", self.configurable.map(Value::Bool)),
            ] {
                if let Some(value) = value {
                    storage.insert(JsText::Owned(Rc::new(name.encode_utf16().collect())), value);
                }
            }
        }
        object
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
        (Value::BigInt(a), Value::Number(b)) | (Value::Number(b), Value::BigInt(a)) => {
            Ok(compare_bigint_f64(a, *b) == Some(std::cmp::Ordering::Equal))
        }
        (Value::BigInt(a), Value::Text(t)) | (Value::Text(t), Value::BigInt(a)) => {
            Ok(parse_bigint_str(&String::from_utf16_lossy(t)).is_some_and(|b| **a == b))
        }
        (Value::Bool(value), right) => loose_equal(&Value::Number(f64::from(u8::from(*value))), right),
        (left, Value::Bool(value)) => loose_equal(left, &Value::Number(f64::from(u8::from(*value)))),
        (object, primitive @ (Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_))) if object.is_object() =>
            loose_equal(&to_primitive(object.clone(), None)?, primitive),
        (primitive @ (Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_)), object) if object.is_object() =>
            loose_equal(primitive, &to_primitive(object.clone(), None)?),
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

fn define_data_property_or_throw(target: &Value, index: usize, value: Value) -> JsResult<()> {
    if let Value::Array(array) = target
        && index < u32::MAX as usize
        && !array.has_indexed_metadata()
        && !array.0.non_extensible.get()
        && array.can_write_index(index)
    {
        array.set(index, value)?;
        return Ok(());
    }
    create_data_property_or_throw(target, property_key(Value::Number(index as f64))?, value)
}

fn create_data_property_or_throw(target: &Value, key: OwnedPropKey, value: Value) -> JsResult<()> {
    apply_property_update(target, key, PropertyUpdate {
        value: Some(value),
        writable: Some(true),
        enumerable: Some(true),
        configurable: Some(true),
        ..Default::default()
    })
}

fn apply_property_update(target: &Value, key: OwnedPropKey, update: PropertyUpdate) -> JsResult<()> {
    if !try_apply_property_update(target, key, update)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot define property")));
    }
    Ok(())
}

fn try_apply_property_update(target: &Value, key: OwnedPropKey, update: PropertyUpdate) -> JsResult<bool> {
    if let Value::Proxy(proxy) = target {
        let (inner, handler, trap) = proxy.trap("defineProperty")?;
        if let Some(trap) = trap {
            let desc = update.to_object();
            if !trap.call_with_receiver(handler, &[inner.clone(), key.clone().into_value(), desc])?.truthy() {
                return Ok(false);
            }
            let current = own_property_key(&inner, key.as_ref())?;
            let extensible = is_extensible(&inner)?;
            let setting_non_configurable = update.configurable == Some(false);
            let setting_non_writable = update.writable == Some(false);
            let next = update.complete(current.as_ref());
            if !proxy_descriptor_compatible(current.as_ref(), &next, extensible,
                setting_non_configurable, setting_non_writable)
            {
                return Err(proxy_invariant_error("defineProperty"));
            }
            return Ok(true);
        }
        return try_apply_property_update(&inner, key, update);
    }
    if let (Value::Array(array), OwnedPropKey::Text(text)) = (target, &key) && length_key(text) {
        return array.define_length(update);
    }
    if let Some((array, index)) = typed_array_index(target, key.as_ref()) {
        let Some(index) = array.valid_index(index) else { return Ok(false); };
        if array.buffer.immutable {
            return Ok(own_property_key(target, key.as_ref())?.is_some_and(|current| {
                descriptor_compatible(&current, &update.complete(Some(&current)))
            }));
        }
        if update.configurable == Some(false)
            || update.enumerable == Some(false) || update.writable == Some(false)
            || update.getter.is_some() || update.setter.is_some()
        {
            return Ok(false);
        }
        if let Some(value) = update.value {
            array.write_element(index, &value)?;
        }
        return Ok(true);
    }
    let current = own_property_key(target, key.as_ref())?;
    if current.is_none() && !is_extensible(target)? {
        return Ok(false);
    }
    let next = update.complete(current.as_ref());
    if current.as_ref().is_some_and(|current| !descriptor_compatible(current, &next)) {
        return Ok(false);
    }
    if matches!(target, Value::Namespace(_)) {
        return Ok(current.is_some_and(|property| {
            property.writable == next.writable && same_value(&property.value, &next.value)
        }));
    }
    let attributes = PropertyAttributes {
        writable: next.writable, enumerable: next.enumerable, configurable: next.configurable,
    };
    match (target, key) {
        (Value::Object(object) | Value::Error(object), OwnedPropKey::Symbol(id)) => {
            let mut storage = object.borrow_mut();
            let symbols = storage.symbols.get_or_insert_with(Default::default);
            if let Some(accessor) = next.accessor {
                symbols.define_accessor(id, accessor, attributes);
            } else {
                symbols.define_data(id, next.value, attributes);
            }
        }
        (Value::Function(function), OwnedPropKey::Symbol(id)) => {
            function.ensure_prototype();
            let mut storage = function.properties.borrow_mut();
            let symbols = storage.symbols.get_or_insert_with(Default::default);
            if let Some(accessor) = next.accessor {
                symbols.define_accessor(id, accessor, attributes);
            } else {
                symbols.define_data(id, next.value, attributes);
            }
        }
        (Value::Array(array), OwnedPropKey::Symbol(id)) => {
            let mut named = array.0.named.borrow_mut();
            let storage = named.get_or_insert_with(Default::default);
            let symbols = storage.symbols.get_or_insert_with(Default::default);
            if let Some(accessor) = next.accessor {
                symbols.define_accessor(id, accessor, attributes);
            } else {
                symbols.define_data(id, next.value, attributes);
            }
        }
        (Value::Object(object) | Value::Error(object), OwnedPropKey::Text(key)) => {
            let mut storage = object.borrow_mut();
            if !storage.boxed_string_key(&key) {
                if let Some(binding) = storage.global_bindings.get(key.as_ref()) {
                    if storage.attributes(&key).writable {
                        binding.set(next.value.clone(), true)?;
                    }
                }
                let mut value = next.value;
                if let Some(mapped) = &mut storage.mapped_arguments {
                    if next.accessor.is_none()
                        && let Some(binding) = mapped.get(key.as_ref())
                    {
                        binding.set(value.clone(), true)?;
                        if next.writable {
                            value = Value::Undefined;
                        }
                    }
                    if next.accessor.is_some() || !next.writable {
                        mapped.remove(key.as_ref());
                    }
                }
                if let Some(accessor) = next.accessor {
                    storage.define_accessor(key, accessor, attributes);
                } else {
                    storage.define_data(key, value, attributes);
                }
            }
        }
        (Value::Function(function), OwnedPropKey::Text(key)) => {
            function.ensure_prototype();
            let mut storage = function.properties.borrow_mut();
            if let Some(accessor) = next.accessor {
                storage.define_accessor(key, accessor, attributes);
            } else {
                storage.define_data(key, next.value, attributes);
            }
        }
        (Value::Array(array), OwnedPropKey::Text(key)) if !length_key(&key) => {
            if let Some(index) = index(&key) {
                if !array.can_write_index(index) {
                    return Ok(false);
                }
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
        (other, key) => {
            let define = |storage: &mut ObjectStorage| match key {
                OwnedPropKey::Symbol(id) => {
                    let symbols = storage.symbols.get_or_insert_with(Default::default);
                    if let Some(accessor) = next.accessor {
                        symbols.define_accessor(id, accessor, attributes);
                    } else {
                        symbols.define_data(id, next.value, attributes);
                    }
                }
                OwnedPropKey::Text(key) => {
                    if let Some(accessor) = next.accessor {
                        storage.define_accessor(key, accessor, attributes);
                    } else {
                        storage.define_data(key, next.value, attributes);
                    }
                }
            };
            match other {
                Value::Map(map) => define(&mut map.borrow().properties.borrow_mut()),
                Value::Set(set) => define(&mut set.borrow().properties.borrow_mut()),
                Value::WeakMap(map) => define(&mut map.borrow().properties.borrow_mut()),
                Value::WeakSet(set) => define(&mut set.borrow().properties.borrow_mut()),
                other => {
                    let Some(storage) = ordinary_storage(other) else { return Ok(false); };
                    define(&mut storage.borrow_mut());
                }
            }
        }
    }
    Ok(true)
}


pub fn has_own(target: Value, key: Value) -> JsResult<Value> {
    let key = property_key(key)?;
    Ok(Value::Bool(owns_prop_key(&target, key.as_ref())?))
}

pub fn has_property(key: Value, mut target: Value) -> JsResult<Value> {
    let key = property_key(key)?;
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "in requires an object")));
    }
    while !matches!(target, Value::Null) {
        if let Value::Proxy(proxy) = &target {
            let key_val = key.clone().into_value();
            let (inner, handler, trap) = proxy.trap("has")?;
            if let Some(trap) = trap {
                let found = trap.call_with_receiver(handler, &[inner.clone(), key_val])?.truthy();
                if !found && property_is_protected(&inner, own_property_key(&inner, key.as_ref())?.as_ref())? {
                    return Err(proxy_invariant_error("has"));
                }
                return Ok(Value::Bool(found));
            }
            target = inner;
            continue;
        }
        if let Some((array, index)) = typed_array_index(&target, key.as_ref()) {
            return Ok(Value::Bool(array.valid_index(index).is_some()));
        }
        let owns = match (&target, key.as_ref()) {
            (Value::Namespace(exports), PropKey::Text(text)) => exports.iter().any(|(name, _)| name.as_ref() == text),
            (Value::Namespace(_), PropKey::Symbol(id)) if id == SYM_TO_STRING_TAG => true,
            _ => owns_prop_key(&target, key.as_ref())?,
        };
        if owns {
            return Ok(Value::Bool(true));
        }
        target = lookup_prototype(&target)?;
    }
    Ok(Value::Bool(false))
}

pub fn to_with_object(value: Value) -> JsResult<Value> {
    Ok(sloppy_receiver(require_object_coercible(value)?))
}

pub fn resolve_with<'a>(key: &Value, objects: &[&'a Value]) -> JsResult<Option<&'a Value>> {
    for &object in objects {
        if !has_property(key.clone(), object.clone())?.truthy() {
            continue;
        }
        let unscopables = get(object, &Value::Symbol(SYM_UNSCOPABLES))?;
        if !unscopables.is_object() || !get(&unscopables, key)?.truthy() {
            return Ok(Some(object));
        }
    }
    Ok(None)
}

pub fn write_with_binding(target: &Value, key: &Value, value: Value, strict: bool) -> JsResult<Value> {
    let still_exists = has_property(key.clone(), target.clone())?.truthy();
    if !still_exists && strict {
        return Err(unbound_global(key));
    }
    set_property(target, key, value, strict)
}

pub fn update_values(value: Value, delta: f64) -> JsResult<(Value, Value)> {
    let numeric = to_numeric(value)?;
    if let Value::BigInt(value) = numeric {
        let new = Value::BigInt(Rc::new(&*value + num_bigint::BigInt::from(delta as i32)));
        Ok((Value::BigInt(value), new))
    } else {
        let old = numeric.number()?;
        Ok((Value::Number(old), Value::Number(old + delta)))
    }
}

pub fn delete_property(target: Value, key: Value, strict: bool) -> JsResult<Value> {
    if matches!(target, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot delete a property of null or undefined")));
    }
    let key = property_key(key)?;
    if let Value::Proxy(proxy) = &target {
        let key_val = key.clone().into_value();
        let (inner, handler, trap) = proxy.trap("deleteProperty")?;
        if let Some(trap) = trap {
            let ok = trap.call_with_receiver(handler, &[inner.clone(), key_val])?.truthy();
            if ok && property_is_protected(&inner, own_property_key(&inner, key.as_ref())?.as_ref())? {
                return Err(proxy_invariant_error("deleteProperty"));
            }
            if !ok && strict {
                return Err(JsError::Thrown(Value::error("TypeError", "Proxy deleteProperty trap returned falsy")));
            }
            return Ok(Value::Bool(ok));
        }
        return delete_property(inner, key_val, strict);
    }
    let deleted = match (&target, key.as_ref()) {
        (Value::Object(object) | Value::Error(object), PropKey::Symbol(id)) => {
            object.borrow_mut().symbols.as_mut().is_none_or(|s| s.delete(id))
        }
        (Value::Function(function), PropKey::Symbol(id)) => {
            function.properties.borrow_mut().symbols.as_mut().is_none_or(|s| s.delete(id))
        }
        (Value::Array(array), PropKey::Symbol(id)) => {
            array.0.named.borrow_mut().as_mut().and_then(|n| n.symbols.as_mut()).is_none_or(|s| s.delete(id))
        }
        (Value::Namespace(_), PropKey::Symbol(id)) if id == SYM_TO_STRING_TAG => false,
        (Value::TypedArray(array), PropKey::Symbol(id)) => {
            array.properties.borrow_mut().symbols.as_mut().is_none_or(|symbols| symbols.delete(id))
        }
        (_, PropKey::Symbol(_)) => true,
        (Value::Object(object) | Value::Error(object), PropKey::Text(key)) => object.borrow_mut().delete(key),
        (Value::Function(function), PropKey::Text(key)) => {
            !(function.constructable && key == PROTOTYPE_KEY)
                && function.properties.borrow_mut().delete(key)
        }
        (Value::Array(_), PropKey::Text(key)) if length_key(key) => false,
        (Value::Array(array), PropKey::Text(key)) => {
            if let Some(index) = index(key) {
                array.delete_index(index)
            } else {
                array.0.named.borrow_mut().as_mut().is_none_or(|named| named.delete(key))
            }
        }
        (Value::TypedArray(array), PropKey::Text(key)) => match canonical_numeric_index(key) {
            Some(index) => array.valid_index(index).is_none(),
            None => array.properties.borrow_mut().delete(key),
        },
        (Value::Text(text), PropKey::Text(key)) => !length_key(key) && !index(key).is_some_and(|index| index < text.len()),
        (Value::Namespace(exports), PropKey::Text(key)) => !exports.iter().any(|(name, _)| name.as_ref() == key),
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

pub fn property_key(key: Value) -> JsResult<OwnedPropKey> {
    match key {
        Value::Symbol(id) => Ok(OwnedPropKey::Symbol(id)),
        Value::Text(text) => Ok(OwnedPropKey::Text(text)),
        _ if key.is_object() => {
            let primitive = to_primitive(key, Some("string"))?;
            match primitive {
                Value::Symbol(id) => Ok(OwnedPropKey::Symbol(id)),
                _ => Ok(OwnedPropKey::Text(primitive.key_rc()?)),
            }
        }
        _ => Ok(OwnedPropKey::Text(key.key_rc()?)),
    }
}

pub fn define_literal_property(target: &Value, key: OwnedPropKey, value: Value, prototype_setter: bool) -> JsResult<()> {
    if prototype_setter && let OwnedPropKey::Text(text) = &key && text.iter().copied().eq("__proto__".encode_utf16()) {
        if value.is_object() || matches!(value, Value::Null) {
            set_prototype_of(target.clone(), value)?;
        }
        return Ok(());
    }
    let Value::Object(object) = target else { unreachable!("object literal target") };
    match key {
        OwnedPropKey::Text(key) => object.borrow_mut().define_data(key, value, PropertyAttributes::default()),
        OwnedPropKey::Symbol(id) => object.borrow_mut().symbols.get_or_insert_with(Default::default)
            .define_data(id, value, PropertyAttributes::default()),
    }
    Ok(())
}


pub fn define_literal_accessor(target: &Value, key: OwnedPropKey, method: Value, getter: bool) {
    let Value::Object(object) = target else { unreachable!("object literal target") };
    let mut storage = object.borrow_mut();
    match key {
        OwnedPropKey::Text(key) => {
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
        OwnedPropKey::Symbol(id) => {
            let symbols = storage.symbols.get_or_insert_with(Default::default);
            let mut accessor = symbols.accessor(id).cloned().unwrap_or(Accessor {
                getter: Value::Undefined, setter: Value::Undefined,
            });
            if getter {
                accessor.getter = method;
            } else {
                accessor.setter = method;
            }
            symbols.define_accessor(id, accessor, PropertyAttributes { writable: false, ..PropertyAttributes::default() });
        }
    }
}

pub fn set_property(target: &Value, key: &Value, value: Value, strict: bool) -> JsResult<Value> {
    if let (Value::TypedArray(array), Value::Number(number)) = (target, key) {
        if array.buffer.immutable {
            return reject_property_write(value, strict);
        }
        let index = if *number == 0.0 { 0.0 } else { *number };
        array.write_element(typed_array::element_index(index), &value)?;
        return Ok(value);
    }
    set_property_with_receiver(target, key, value, target, strict)
}

fn set_property_with_receiver(target: &Value, key: &Value, value: Value, receiver: &Value, strict: bool) -> JsResult<Value> {
    let key = property_key(key.clone())?;
    set_property_key_with_receiver(target, key, value, receiver, strict)
}

fn set_typed_array_index(target: &Value, key: PropKey<'_>, value: &Value, receiver: &Value) -> JsResult<Option<bool>> {
    let Some((array, index)) = typed_array_index(target, key) else { return Ok(None); };
    if array.buffer.immutable {
        return Ok(Some(false));
    }
    if same_value(target, receiver) {
        // Even an invalid index coerces the value. Recheck bounds after coercion in write_element.
        array.write_element(typed_array::element_index(index), value)?;
        return Ok(Some(true));
    }
    Ok(array.valid_index(index).is_none().then_some(true))
}

fn reflect_set(target: &Value, key: OwnedPropKey, value: Value, receiver: &Value) -> JsResult<Value> {
    if let Value::Proxy(proxy) = target {
        let key_val = key.into_value();
        let (inner, handler, trap) = proxy.trap("set")?;
        if let Some(trap) = trap {
            return Ok(Value::Bool(trap.call_with_receiver(handler, &[inner, key_val, value, receiver.clone()])?.truthy()));
        }
        return reflect_set(&inner, property_key(key_val)?, value, receiver);
    }
    if matches!(target, Value::Namespace(_)) {
        return Ok(Value::Bool(false));
    }
    if let Some(written) = set_typed_array_index(target, key.as_ref(), &value, receiver)? {
        return Ok(Value::Bool(written));
    }
    let property = own_property_key(target, key.as_ref())?;
    if property.is_none() {
        let parent = lookup_prototype(target)?;
        if !matches!(parent, Value::Null) {
            return reflect_set(&parent, key, value, receiver);
        }
    }
    if let Some(property) = property {
        if let Some(accessor) = property.accessor {
            if matches!(accessor.setter, Value::Undefined) {
                return Ok(Value::Bool(false));
            }
            accessor.setter.call_with_receiver(receiver.clone(), &[value])?;
            return Ok(Value::Bool(true));
        }
        if !property.writable {
            return Ok(Value::Bool(false));
        }
    }
    if !receiver.is_object() {
        return Ok(Value::Bool(false));
    }
    let existing = own_property_key(receiver, key.as_ref())?;
    if existing.as_ref().is_some_and(|property| property.accessor.is_some() || !property.writable) {
        return Ok(Value::Bool(false));
    }
    let new_attribute = existing.is_none().then_some(true);
    try_apply_property_update(receiver, key, PropertyUpdate {
        value: Some(value),
        writable: new_attribute,
        enumerable: new_attribute,
        configurable: new_attribute,
        getter: None,
        setter: None,
    }).map(Value::Bool)
}

pub fn set_property_key_with_receiver(target: &Value, key: OwnedPropKey, value: Value, receiver: &Value, strict: bool) -> JsResult<Value> {
    if let Value::Proxy(proxy) = target {
        let key_val = key.clone().into_value();
        let (inner, handler, trap) = proxy.trap("set")?;
        if let Some(trap) = trap {
            let ok = trap.call_with_receiver(handler, &[inner.clone(), key_val, value.clone(), receiver.clone()])?.truthy();
            if ok && let Some(target_desc) = own_property_key(&inner, key.as_ref())? && !target_desc.configurable {
                if target_desc.accessor.is_none() && !target_desc.writable && !same_value(&value, &target_desc.value) {
                    return Err(JsError::Thrown(Value::error("TypeError", "Proxy set trap invariant violation")));
                }
                if let Some(acc) = &target_desc.accessor && matches!(acc.setter, Value::Undefined) {
                    return Err(JsError::Thrown(Value::error("TypeError", "Proxy set trap invariant violation")));
                }
            }
            if !ok && strict {
                return Err(JsError::Thrown(Value::error("TypeError", "Proxy set trap returned falsy")));
            }
            return Ok(value);
        }
        return set_property_key_with_receiver(&inner, key, value, receiver, strict);
    }
    if matches!(target, Value::Namespace(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "module namespace properties are read-only")));
    }
    if let Some(written) = set_typed_array_index(target, key.as_ref(), &value, receiver)? {
        return if written { Ok(value) } else { reject_property_write(value, strict) };
    }
    let mut property = own_property_key(target, key.as_ref())?;
    if property.is_none() {
        let mut parent = lookup_prototype(target)?;
        while !matches!(parent, Value::Null) {
            if matches!(parent, Value::Proxy(_) | Value::TypedArray(_)) {
                return set_property_key_with_receiver(&parent, key, value, receiver, strict);
            }
            property = own_property_key(&parent, key.as_ref())?;
            if property.is_some() {
                break;
            }
            parent = lookup_prototype(&parent)?;
        }
    }
    if let Some(property) = property {
        if let Some(accessor) = property.accessor {
            if matches!(accessor.setter, Value::Undefined) {
                return reject_property_write(value, strict);
            }
            accessor.setter.call_with_receiver(receiver.clone(), &[value.clone()])?;
            return Ok(value);
        }
        if !property.writable {
            return reject_property_write(value, strict);
        }
    }
    if !receiver.equals(target) {
        if !receiver.is_object() {
            return reject_property_write(value, strict);
        }
        let existing = own_property_key(receiver, key.as_ref())?;
        if let Some(ref existing) = existing {
            if existing.accessor.is_some() || !existing.writable {
                return reject_property_write(value, strict);
            }
        }
        let is_new = existing.is_none();
        if !try_apply_property_update(receiver, key, PropertyUpdate {
            value: Some(value.clone()),
            writable: is_new.then_some(true),
            enumerable: is_new.then_some(true),
            configurable: is_new.then_some(true),
            getter: None,
            setter: None,
        })? {
            return reject_property_write(value, strict);
        }
        return Ok(value);
    }
    if !is_extensible(receiver)? && !owns_prop_key(receiver, key.as_ref())? {
        return reject_property_addition(value, strict);
    }
    match (target, key) {
        (Value::Object(object) | Value::Error(object), OwnedPropKey::Symbol(id)) => {
            object.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::Function(function), OwnedPropKey::Symbol(id)) => {
            function.ensure_prototype();
            function.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::Array(array), OwnedPropKey::Symbol(id)) => {
            array.0.named.borrow_mut().get_or_insert_with(Default::default)
                .symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::Array(array), OwnedPropKey::Text(key)) => {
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
        (Value::Object(object) | Value::Error(object), OwnedPropKey::Text(key)) => {
            let mut storage = object.borrow_mut();
            if let Some(binding) = storage.global_bindings.get(key.as_ref())
                .or_else(|| storage.mapped_arguments.as_ref()?.get(key.as_ref()))
            {
                binding.set(value.clone(), true)?;
            } else {
                storage.insert(key, value.clone());
            }
        }
        (Value::Function(function), OwnedPropKey::Text(key)) => {
            function.ensure_prototype();
            function.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::TypedArray(ta), OwnedPropKey::Text(key)) => {
            ta.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::Promise(promise), OwnedPropKey::Text(key)) => {
            promise.0.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::Promise(promise), OwnedPropKey::Symbol(id)) => {
            promise.0.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::ArrayBuffer(buf), OwnedPropKey::Text(key)) => {
            buf.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::DataView(dv), OwnedPropKey::Text(key)) => {
            dv.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::RegExp(re), OwnedPropKey::Text(key)) => {
            re.properties.borrow_mut().insert(key, value.clone());
        }
        (Value::RegExp(re), OwnedPropKey::Symbol(id)) => {
            re.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::TypedArray(ta), OwnedPropKey::Symbol(id)) => {
            ta.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::ArrayBuffer(buf), OwnedPropKey::Symbol(id)) => {
            buf.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (Value::DataView(dv), OwnedPropKey::Symbol(id)) => {
            dv.properties.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, value.clone());
        }
        (target, key) => {
            let is_new = !owns_prop_key(target, key.as_ref())?;
            if !try_apply_property_update(target, key, PropertyUpdate {
                value: Some(value.clone()),
                writable: is_new.then_some(true),
                enumerable: is_new.then_some(true),
                configurable: is_new.then_some(true),
                ..Default::default()
            })? {
                return reject_property_write(value, strict);
            }
        }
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
        && (array.0.prototype.borrow().is_some()
            || matches!(name, "push" | "pop" | "indexOf" | "includes" | "reverse" | "fill"))
    {
        let callee = get(&receiver, &Value::text_vec(name.encode_utf16().collect()))?;
        return Ok(MethodCall::Property { receiver, callee });
    }
    if let Value::Array(array) = &receiver
        && let Some(callee) = array.named_method(name)
    {
        return Ok(MethodCall::Property { receiver, callee });
    }
    let is_intrinsic = match receiver {
        _ if matches!(name, "toLocaleString" | "__defineGetter__" | "__defineSetter__"
            | "__lookupGetter__" | "__lookupSetter__") => false,
        Value::Array(_) => !matches!(name, "join" | "toString" | "propertyIsEnumerable"),
        _ => false,
    };
    if is_intrinsic {
        if let Value::Array(array) = &receiver
            && let Some(callee) = array.named_method(name)
        {
            return Ok(MethodCall::Property { receiver, callee });
        }
        Ok(MethodCall::Intrinsic { receiver, name })
    } else {
        let callee = get(&receiver, &Value::text_vec(name.encode_utf16().collect()))?;
        Ok(MethodCall::Property { receiver, callee })
    }
}

pub fn method(target: Value, key: &'static str, args: Vec<Value>) -> JsResult<Value> {
    if matches!(target, Value::Array(_)) && matches!(key, "slice" | "splice" | "map" | "filter" | "concat" | "push" | "pop" | "indexOf" | "includes" | "reverse" | "fill") {
        let callee = get(&target, &Value::text_vec(key.encode_utf16().collect()))?;
        return callee.call_with_receiver(target, &args);
    }
    if let Value::Array(array) = &target
        && key == "shift"
        && (array.has_indexed_metadata() || array.0.length_read_only.get() || array.0.non_extensible.get()
            || array.is_sparse())
    {
        return array_property_method(target, key, &args);
    }
    if matches!(target, Value::Promise(_)) {
        let callee = get(&target, &Value::text_vec(key.encode_utf16().collect()))?;
        return callee.call_with_receiver(target, &args);
    }
    match (target, key, args.as_slice()) {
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
        (Value::Text(text), "charCodeAt", args) => {
            let index = to_number(&argument(&args, 0))?.trunc();
            let index = if index.is_nan() { 0.0 } else { index };
            if index < 0.0 || index >= text.len() as f64 {
                return Ok(Value::Number(f64::NAN));
            }
            Ok(Value::Number(f64::from(text[index as usize])))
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
                Some(v) => to_string(v.clone())?.primitive_text()?,
                None => "undefined".encode_utf16().collect(),
            };
            let from = match args.get(1) {
                None | Some(Value::Undefined) => 0usize,
                Some(v) => (to_number(v)?.trunc().max(0.0) as usize).min(text.len()),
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
            let search = argument(&args, 0);
            if is_regexp(&search)? {
                return Err(JsError::Thrown(Value::error("TypeError", "String.prototype.startsWith requires a non-RegExp search string")));
            }
            let sub = to_string(search)?.primitive_text()?;
            let position = to_number(&argument(&args, 1))?.trunc();
            let start = position.clamp(0.0, text.len() as f64) as usize;
            Ok(Value::Bool(text[start..].starts_with(&sub)))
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
        (receiver @ Value::Array(_), key, args) => {
            let callee = get(&Value::Object(ARRAY_PROTOTYPE.with(Clone::clone)), &Value::text_vec(key.encode_utf16().collect()))?;
            callee.call_with_receiver(receiver, &args)
        }
        (receiver @ Value::Text(_), key, args) => {
            let proto = get(&string_function(), &Value::static_text(PROTOTYPE_KEY))?;
            let callee = get(&proto, &Value::text_vec(key.encode_utf16().collect()))?;
            callee.call_with_receiver(receiver, &args)
        }
        _ => Err(format!("unsupported receiver or arguments for {key}").into()),
    }
}

fn array_builtin(receiver: Value, method: &str, args: &[Value]) -> JsResult<Value> {
    let target = object_receiver(receiver)?;
    if let Value::Array(values) = &target
        && !values.has_indexed_metadata()
        && !values.is_sparse()
        && !values.0.length_read_only.get()
        && !values.0.non_extensible.get()
        && (method != "push" && matches!(*values.0.elements.borrow(), ArrayStorage::Packed(_))
            || !array_has_indexed_prototype(&target)?)
    {
        match method {
            "push" if values.len_int() as u64 + args.len() as u64 <= u32::MAX as u64 => {
                return Ok(values.push(args));
            }
            "pop" => return Ok(values.pop()),
            "fill" if args.len() <= 1 => {
                let val = args.first().cloned().unwrap_or(Value::Undefined);
                let mut storage = values.0.elements.borrow_mut();
                if let ArrayStorage::Packed(nums) = &mut *storage
                    && let Value::Number(n) = val
                {
                    nums.fill(n);
                } else {
                    storage.generalize().fill(val);
                }
                return Ok(Value::Array(values.clone()));
            }
            "indexOf" if args.len() <= 1 => {
                let target = args.first().cloned().unwrap_or(Value::Undefined);
                let storage = values.0.elements.borrow();
                let found = match &*storage {
                    ArrayStorage::Packed(nums) => match target {
                        Value::Number(n) => nums.iter().position(|x| *x == n),
                        _ => None,
                    },
                    ArrayStorage::General(vals) => vals.iter().position(|v| v.equals(&target)),
                };
                return Ok(Value::Number(found.map_or(-1.0, |i| i as f64)));
            }
            "includes" if args.len() <= 1 => {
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
                return Ok(Value::Bool(found));
            }
            "reverse" => {
                let mut storage = values.0.elements.borrow_mut();
                match &mut *storage {
                    ArrayStorage::Packed(nums) => nums.reverse(),
                    ArrayStorage::General(vals) => vals.reverse(),
                }
                return Ok(Value::Array(values.clone()));
            }
            _ => {}
        }
    }
    array_property_method(target, method, args)
}

fn array_has_indexed_prototype(target: &Value) -> JsResult<bool> {
    let mut parent = lookup_prototype(target)?;
    while !matches!(parent, Value::Null) {
        let (Value::Object(storage) | Value::Error(storage)) = &parent else {
            return Ok(true);
        };
        {
            let storage = storage.borrow();
            if matches!(storage.boxed_primitive, Some(Value::Text(_)))
                || storage.insertion_order.iter().any(|key| index(key).is_some())
            {
                return Ok(true);
            }
        }
        parent = lookup_prototype(&parent)?;
    }
    Ok(false)
}

fn array_property_method(target: Value, method: &str, args: &[Value]) -> JsResult<Value> {
    let length = length_of_array_like(&target)? as i64;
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
            let next = checked_array_like_growth(length as usize, args.len())?;
            for (offset, value) in args.iter().enumerate() {
                write(length + offset as i64, value.clone())?;
            }
            resize(next as i64)?;
            Ok(number_key(next as i64))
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
        "fill" => {
            let start = relative_index(&argument(args, 1))?;
            let end = match args.get(2) {
                None | Some(Value::Undefined) => length,
                Some(value) => relative_index(value)?,
            };
            let value = argument(args, 0);
            if let Value::Array(array) = &target
                && !array.has_indexed_metadata()
                && !array.0.non_extensible.get()
                && !array.0.length_read_only.get()
                && !array_has_indexed_prototype(&target)?
            {
                for index in start..end {
                    array.set(index as usize, value.clone())?;
                }
            } else {
                for index in start..end {
                    write(index, value.clone())?;
                }
            }
            Ok(target)
        }
        "indexOf" | "includes" => {
            if length == 0 {
                return Ok(if method == "indexOf" { Value::Number(-1.0) } else { Value::Bool(false) });
            }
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

pub fn parse_int_function() -> Value {
    thread_local! {
        static FN: Value = Value::compiled_function(false, |_, _, args| {
            Ok(Value::Number(parse_int(argument(args, 0), args.get(1).cloned())?))
        }).with_builtin_signature("parseInt", 2);
    }
    FN.with(Clone::clone)
}

pub fn parse_int(value: Value, radix: Option<Value>) -> JsResult<f64> {
    let text_u16 = to_string(value)?.primitive_text()?;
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
        Some(v) => to_i32(to_number(&v)?),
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
    let target = object_receiver(target)?;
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
        Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().keys(include_hidden)),
        Value::DataView(dv) => Ok(dv.properties.borrow().keys(include_hidden)),
        Value::RegExp(re) => Ok(re.properties.borrow().keys(include_hidden)),
        Value::TypedArray(ta) => {
            let mut keys: Vec<_> = (0..ta.len())
                .map(|i| Value::text_vec(i.to_string().encode_utf16().collect()))
                .collect();
            keys.extend(ta.properties.borrow().keys(include_hidden));
            Ok(keys)
        }
        Value::Proxy(_) => {
            let mut keys = Vec::new();
            for key in collect_all_own_keys(target)? {
                if let Value::Text(text) = &key
                    && (include_hidden || own_property(target, text)?.is_some_and(|desc| desc.enumerable))
                {
                    keys.push(key);
                }
            }
            Ok(keys)
        }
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
        Value::Map(m) => Ok(m.borrow().properties.borrow().keys(include_hidden)),
        Value::Set(s) => Ok(s.borrow().properties.borrow().keys(include_hidden)),
        Value::WeakMap(m) => Ok(m.borrow().properties.borrow().keys(include_hidden)),
        Value::WeakSet(s) => Ok(s.borrow().properties.borrow().keys(include_hidden)),
        Value::Bool(_) | Value::Number(_) | Value::BigInt(_) | Value::Symbol(_) => Ok(Vec::new()),
        other if let Some(storage) = ordinary_storage(other) => Ok(storage.borrow().keys(include_hidden)),
        _ => Err(JsError::Thrown(Value::error("TypeError", "cannot enumerate null or undefined"))),
    }
}

fn collect_own_symbol_keys(target: &Value) -> JsResult<Vec<u64>> {
    match target {
        Value::Object(map) | Value::Error(map) => Ok(map.borrow().symbol_keys(true)),
        Value::Function(function) => Ok(function.properties.borrow().symbol_keys(true)),
        Value::Array(arr) => Ok(arr.0.named.borrow().as_ref().map_or_else(Vec::new, |named| named.symbol_keys(true))),
        Value::ArrayBuffer(buf) => Ok(buf.properties.borrow().symbol_keys(true)),
        Value::TypedArray(ta) => Ok(ta.properties.borrow().symbol_keys(true)),
        Value::DataView(dv) => Ok(dv.properties.borrow().symbol_keys(true)),
        Value::RegExp(re) => Ok(re.properties.borrow().symbol_keys(true)),
        Value::Proxy(_) => Ok(collect_all_own_keys(target)?.into_iter()
            .filter_map(|key| if let Value::Symbol(id) = key { Some(id) } else { None })
            .collect()),
        Value::Namespace(_) => Ok(vec![SYM_TO_STRING_TAG]),
        Value::Undefined | Value::Null => Err(JsError::Thrown(Value::error("TypeError", "cannot enumerate null or undefined"))),
        Value::Map(m) => Ok(m.borrow().properties.borrow().symbol_keys(true)),
        Value::Set(s) => Ok(s.borrow().properties.borrow().symbol_keys(true)),
        Value::WeakMap(m) => Ok(m.borrow().properties.borrow().symbol_keys(true)),
        Value::WeakSet(s) => Ok(s.borrow().properties.borrow().symbol_keys(true)),
        _ => Ok(ordinary_storage(target).map_or_else(Vec::new, |storage| storage.borrow().symbol_keys(true))),
    }
}

fn collect_all_own_keys(target: &Value) -> JsResult<Vec<Value>> {
    let Value::Proxy(proxy) = target else {
        let mut keys = collect_own_property_keys(target, true)?;
        keys.extend(collect_own_symbol_keys(target)?.into_iter().map(Value::Symbol));
        return Ok(keys);
    };
    let (inner, handler, trap) = proxy.trap("ownKeys")?;
    let Some(trap) = trap else {
        return collect_all_own_keys(&inner);
    };
    let list = trap.call_with_receiver(handler, &[inner.clone()])?;
    let keys = create_list_from_array_like_with(list, |key| {
        if !matches!(key, Value::Text(_) | Value::Symbol(_)) {
            return Err(JsError::Thrown(Value::error("TypeError", "Proxy ownKeys entries must be strings or symbols")));
        }
        property_key(key)
    })?;
    let mut unchecked: std::collections::HashSet<_> = keys.iter().cloned().collect();
    if unchecked.len() != keys.len() {
        return Err(JsError::Thrown(Value::error("TypeError", "Proxy ownKeys trap returned duplicate keys")));
    }

    let extensible = is_extensible(&inner)?;
    let mut missing = false;
    for key in collect_all_own_keys(&inner)? {
        let key = property_key(key)?;
        let desc = own_property_key(&inner, key.as_ref())?;
        if !unchecked.remove(&key) && (!extensible || desc.is_some_and(|desc| !desc.configurable)) {
            missing = true;
        }
    }
    if missing || (!extensible && !unchecked.is_empty()) {
        return Err(proxy_invariant_error("ownKeys"));
    }
    Ok(keys.into_iter().map(OwnedPropKey::into_value).collect())
}

fn own_symbol_keys(target: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let symbols = collect_own_symbol_keys(&target)?;
    Ok(Value::array(symbols.into_iter().map(Value::Symbol).collect()))
}

fn object_from_entries(items: Value) -> JsResult<Value> {
    let mut iterator = get_iterator(&items)?;
    let object = Value::object();
    while let Some(entry) = iterator.step()? {
        let result = (|| {
            if !entry.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator value is not an entry object")));
            }
            let key = get(&entry, &Value::Number(0.0))?;
            let value = get(&entry, &Value::Number(1.0))?;
            define_literal_property(&object, property_key(key)?, value, false)
        })();
        if let Err(error) = result {
            let _ = iterator.close();
            return Err(error);
        }
    }
    Ok(object)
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
        for key in collect_all_own_keys(&source)? {
            let prop_key = property_key(key.clone())?;
            if own_property_key(&source, prop_key.as_ref())?.is_some_and(|property| property.enumerable) {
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
    for key in collect_all_own_keys(&descriptors)? {
        let prop_key = property_key(key.clone())?;
        if own_property_key(&descriptors, prop_key.as_ref())?.is_some_and(|property| property.enumerable) {
            let update = PropertyUpdate::read(get(&descriptors, &key)?)?;
            updates.push((prop_key, update));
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
    for key in collect_all_own_keys(&target)? {
        let key = property_key(key)?;
        if let Some(property) = own_property_key(&target, key.as_ref())? {
            match key {
                OwnedPropKey::Text(name) => storage.borrow_mut().insert(name, property.into_object()),
                OwnedPropKey::Symbol(id) =>
                    storage.borrow_mut().symbols.get_or_insert_with(Default::default).insert(id, property.into_object()),
            }
        }
    }
    Ok(result)
}

#[inline]
fn numeric_from_primitive(value: Value) -> JsResult<Value> {
    match value {
        Value::BigInt(_) | Value::Number(_) => Ok(value),
        _ => Ok(Value::Number(value.number()?)),
    }
}

fn to_numeric(value: Value) -> JsResult<Value> {
    numeric_from_primitive(to_primitive(value, Some("number"))?)
}

#[inline]
pub fn to_number(value: &Value) -> JsResult<f64> {
    value.number()
}

pub fn to_primitive(value: Value, hint: Option<&str>) -> JsResult<Value> {
    if !value.is_object() {
        return Ok(value);
    }
    let exotic = get(&value, &Value::Symbol(SYM_TO_PRIMITIVE))?;
    if !matches!(exotic, Value::Undefined | Value::Null) {
        if !exotic.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "Symbol.toPrimitive is not callable")));
        }
        let hint_str = hint.unwrap_or("default");
        let result = exotic.call_with_receiver(value, &[Value::text_vec(hint_str.encode_utf16().collect())])?;
        if result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Symbol.toPrimitive must return a primitive")));
        }
        return Ok(result);
    }
    let methods = if hint == Some("string") {
        [TOSTRING_KEY, VALUE_OF_KEY]
    } else {
        [VALUE_OF_KEY, TOSTRING_KEY]
    };
    ordinary_to_primitive(&value, methods)
}

fn ordinary_to_primitive(value: &Value, methods: [&'static [u16]; 2]) -> JsResult<Value> {
    for key in methods {
        let method = get(value, &Value::static_text(key))?;
        if method.is_callable() {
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
            to_primitive(value, Some("string"))?.primitive_text()?,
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
    let reviver = args.get(1).filter(|value| value.is_callable());
    let mut parser = JsonParser { text: &text, position: 0, track_sources: reviver.is_some() };
    let node = parser.value(0)?;
    parser.skip_space();
    if parser.position != text.len() {
        return Err(parser.syntax_error());
    }
    let Some(reviver) = reviver else { return Ok(node.value) };
    let key = JsText::Static(&[]);
    let holder = Value::object();
    define_literal_property(&holder, OwnedPropKey::Text(key.clone()), node.value, false)?;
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
        if is_array(&value)? {
            let length = length_of_array_like(&value)?;
            for index in 0..length {
                visit(JsText::Owned(Rc::new(index.to_string().encode_utf16().collect())))?;
            }
        } else {
            for key in collect_own_property_keys(&value, false)? {
                let Value::Text(key) = key else { unreachable!() };
                visit(key)?;
            }
        }
    } else if let Some(JsonSource { kind: JsonSourceKind::Primitive(span), .. }) = source {
        define_literal_property(
            &context,
            OwnedPropKey::Text(JsText::Static(&[115, 111, 117, 114, 99, 101])),
            Value::text(&text[span.clone()]),
            false,
        )?;
    }
    reviver.clone().call_with_receiver(holder.clone(), &[Value::Text(key), value, context])
}

fn json_replace_property(holder: &Value, key: JsText, value: Value) -> JsResult<()> {
    try_apply_property_update(holder, OwnedPropKey::Text(key), PropertyUpdate {
        value: Some(value),
        writable: Some(true),
        enumerable: Some(true),
        configurable: Some(true),
        ..Default::default()
    })?;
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
                define_literal_property(&object, OwnedPropKey::Text(key), node.value, false)?;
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
    let keys = if !replacer.is_callable() && is_array(&replacer)? {
        Some(json_property_list(&replacer)?)
    } else {
        None
    };
    let gap = json_gap(argument(args, 2))?;
    let mut writer = JsonWriter {
        replacer: replacer.is_callable().then_some(replacer),
        keys,
        gap,
        output: Vec::new(),
        ancestors: Vec::new(),
    };
    let holder = Value::object();
    let root = JsText::Static(&[]);
    define_literal_property(&holder, OwnedPropKey::Text(root.clone()), argument(args, 0), false)?;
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

fn json_property_list(array: &Value) -> JsResult<Vec<Value>> {
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let length = length_of_array_like(array)?;
    for index in 0..length {
        let value = get(array, &Value::Number(index as f64))?;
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
        if value.is_object() || matches!(value, Value::BigInt(_)) {
            let method = get(&value, &Value::static_text(&[116, 111, 74, 83, 79, 78]))?;
            if method.is_callable() {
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
                Value::Bool(_) | Value::BigInt(_) => primitive,
                _ => value,
            };
        }
        match &value {
            Value::Undefined | Value::Hole | Value::Symbol(_) => return Ok(false),
            Value::BigInt(_) => return Err(JsError::Thrown(Value::error("TypeError", "Cannot serialize a BigInt"))),
            _ if value.is_callable() => return Ok(false),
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
        if is_array(&value)? {
            self.output.push(91);
            let length = length_of_array_like(&value)?;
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
                None => collect_own_property_keys(&value, false)?,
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

fn require_object_arg(value: Value, name: &str) -> JsResult<Value> {
    if !value.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", format!("{name} requires an object"))));
    }
    Ok(value)
}

fn create_list_from_array_like(value: Value) -> JsResult<Vec<Value>> {
    create_list_from_array_like_with(value, Ok)
}

fn create_list_from_array_like_with<T>(value: Value, convert: impl Fn(Value) -> JsResult<T>) -> JsResult<Vec<T>> {
    if !value.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "CreateListFromArrayLike called on non-object")));
    }
    let len = to_length(&get(&value, &Value::static_text(LENGTH_KEY))?)?;
    let mut out = Vec::with_capacity(len.min(1024));
    for i in 0..len {
        out.push(convert(get(&value, &Value::Number(i as f64))?)?);
    }
    Ok(out)
}

fn to_length(value: &Value) -> JsResult<usize> {
    let n = to_number(value)?;
    if n.is_nan() || n <= 0.0 {
        return Ok(0);
    }
    Ok(n.trunc().min(9_007_199_254_740_991.0) as usize)
}

fn make_reflect_object() -> Value {
    let object = Value::object();
    if let Value::Object(storage) = &object {
        let mut storage = storage.borrow_mut();
        storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Reflect".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        type ReflectMethod = fn(&[Value]) -> JsResult<Value>;
        let methods: [(&str, u8, ReflectMethod); 13] = [
            ("apply", 3, |args| {
                let target = argument(args, 0);
                let this_arg = argument(args, 1);
                let arg_list = create_list_from_array_like(argument(args, 2))?;
                target.call_with_receiver(this_arg, &arg_list)
            }),
            ("construct", 2, |args| {
                let target = argument(args, 0);
                if !target.is_constructor() {
                    return Err(JsError::Thrown(Value::error("TypeError", "Reflect.construct target is not a constructor")));
                }
                let arg_list = create_list_from_array_like(argument(args, 1))?;
                let new_target = if args.len() >= 3 {
                    let nt = argument(args, 2);
                    if !nt.is_constructor() {
                        return Err(JsError::Thrown(Value::error("TypeError", "Reflect.construct newTarget is not a constructor")));
                    }
                    nt
                } else {
                    target.clone()
                };
                target.construct_with_target(&new_target, &arg_list)
            }),
            ("defineProperty", 3, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.defineProperty")?;
                let key = property_key(argument(args, 1))?;
                let update = PropertyUpdate::read(argument(args, 2))?;
                try_apply_property_update(&target, key, update).map(Value::Bool)
            }),
            ("deleteProperty", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.deleteProperty")?;
                delete_property(target, argument(args, 1), false)
            }),
            ("get", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.get")?;
                let key = argument(args, 1);
                let receiver = if args.len() >= 3 { argument(args, 2) } else { target.clone() };
                get_with_receiver(&target, &key, &receiver)
            }),
            ("getOwnPropertyDescriptor", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.getOwnPropertyDescriptor")?;
                get_own_property_descriptor(target, argument(args, 1))
            }),
            ("getPrototypeOf", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.getPrototypeOf")?;
                get_prototype_of(target)
            }),
            ("has", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.has")?;
                has_property(argument(args, 1), target)
            }),
            ("isExtensible", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.isExtensible")?;
                is_extensible(&target).map(Value::Bool)
            }),
            ("ownKeys", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.ownKeys")?;
                collect_all_own_keys(&target).map(Value::array)
            }),
            ("preventExtensions", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.preventExtensions")?;
                try_prevent_extensions(&target).map(Value::Bool)
            }),
            ("set", 3, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.set")?;
                let key = property_key(argument(args, 1))?;
                let value = argument(args, 2);
                let receiver = if args.len() >= 4 { argument(args, 3) } else { target.clone() };
                reflect_set(&target, key, value, &receiver)
            }),
            ("setPrototypeOf", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.setPrototypeOf")?;
                let proto = prototype_value(argument(args, 1))?;
                try_set_prototype_of(&target, proto).map(Value::Bool)
            }),
        ];
        for (name, length, method) in methods {
            storage.insert_hidden(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| method(args))
                    .with_builtin_signature(name, length),
            );
        }
    }
    object
}

pub fn require_object_coercible(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Undefined | Value::Null | Value::Hole) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert undefined or null to object")));
    }
    Ok(value)
}

fn iter_result(value: Value, done: bool) -> Value {
    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut storage = storage.borrow_mut();
        storage.insert(JsText::Static(&[118, 97, 108, 117, 101]), value);
        storage.insert(JsText::Static(&[100, 111, 110, 101]), Value::Bool(done));
    }
    obj
}

#[derive(Clone, Copy)]
enum ArrayIterationKind {
    Value,
    Key,
    Entry,
}

fn make_array_iterator(target: Value) -> Value {
    make_array_iterator_with_kind(target, ArrayIterationKind::Value)
}

fn make_array_iterator_with_kind(target: Value, kind: ArrayIterationKind) -> Value {
    let index = Cell::new(Some(0));
    let iter = Value::object();
    let next_fn = Value::compiled_function(false, move |_, _, _| {
        let Some(idx) = index.get() else { return Ok(iter_result(Value::Undefined, true)); };
        let len = match &target {
            Value::TypedArray(array) => array.validate()?,
            _ => length_of_array_like(&target)?,
        };
        if idx >= len {
            index.set(None);
            return Ok(iter_result(Value::Undefined, true));
        }
        index.set(Some(idx + 1));
        let key = Value::Number(idx as f64);
        let value = match kind {
            ArrayIterationKind::Key => key,
            ArrayIterationKind::Value => get(&target, &key)?,
            ArrayIterationKind::Entry => Value::array(vec![key.clone(), get(&target, &key)?]),
        };
        Ok(iter_result(value, false))
    }).with_builtin_signature("next", 0);
    thread_local! {
        static ARRAY_ITERATOR_PROTOTYPE: Value =
            extras::tagged_iterator_prototype("Array Iterator");
    }
    if let Value::Object(storage) = &iter {
        let mut s = storage.borrow_mut();
        s.prototype = Some(ARRAY_ITERATOR_PROTOTYPE.with(|p| p.clone()));
        s.insert_hidden(
            JsText::Owned(Rc::new("next".encode_utf16().collect())),
            next_fn,
        );
    }
    iter
}

fn make_string_iterator(string_val: Value) -> Value {
    let pos = Rc::new(std::cell::Cell::new(0usize));
    let iter = Value::object();
    let next_fn = Value::compiled_function(false, move |_, _, _| {
        let Value::Text(text) = &string_val else { unreachable!() };
        let i = pos.get();
        if i >= text.len() {
            return Ok(iter_result(Value::Undefined, true));
        }
        let first = text[i];
        let step = if (0xd800..=0xdbff).contains(&first)
            && i + 1 < text.len()
            && (0xdc00..=0xdfff).contains(&text[i + 1])
        {
            2
        } else {
            1
        };
        pos.set(i + step);
        Ok(iter_result(Value::text(&text[i..i + step]), false))
    }).with_builtin_signature("next", 0);
    thread_local! {
        static STRING_ITERATOR_PROTOTYPE: Value =
            extras::tagged_iterator_prototype("String Iterator");
    }
    if let Value::Object(storage) = &iter {
        let mut s = storage.borrow_mut();
        s.prototype = Some(STRING_ITERATOR_PROTOTYPE.with(|p| p.clone()));
        s.insert_hidden(
            JsText::Owned(Rc::new("next".encode_utf16().collect())),
            next_fn,
        );
    }
    iter
}

pub struct IteratorRecord {
    iterator: Value,
    next_method: Value,
    pub done: bool,
}

pub struct DestructuringIterator<'a>(pub &'a mut IteratorRecord);

impl Drop for DestructuringIterator<'_> {
    fn drop(&mut self) {
        let _ = self.0.close();
    }
}

impl IteratorRecord {
    pub fn from_parts(iterator: Value, next_method: Value) -> Self {
        Self { iterator, next_method, done: false }
    }

    pub fn step(&mut self) -> JsResult<Option<Value>> {
        let result = self.step_inner(true);
        if result.is_err() {
            self.done = true;
        }
        result
    }

    pub fn skip(&mut self) -> JsResult<()> {
        let result = self.step_inner(false);
        if result.is_err() {
            self.done = true;
        }
        result.map(|_| ())
    }

    fn step_inner(&mut self, read_value: bool) -> JsResult<Option<Value>> {
        if self.done {
            return Ok(None);
        }
        let result = self.next_method.clone().call_with_receiver(self.iterator.clone(), &[])?;
        if !result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
        }
        let done_key = Value::static_text(&[100, 111, 110, 101]); // "done"
        if get(&result, &done_key)?.truthy() {
            self.done = true;
            return Ok(None);
        }
        if !read_value {
            return Ok(Some(Value::Undefined));
        }
        let value_key = Value::static_text(&[118, 97, 108, 117, 101]); // "value"
        Ok(Some(get(&result, &value_key)?))
    }

    pub fn step_value(&mut self) -> JsResult<Value> {
        Ok(self.step()?.unwrap_or(Value::Undefined))
    }

    pub fn step_rest(&mut self) -> JsResult<Value> {
        let mut items = Vec::new();
        while let Some(value) = self.step()? {
            items.push(value);
        }
        Ok(Value::array(items))
    }

    pub fn close(&mut self) -> JsResult<()> {
        if self.done {
            return Ok(());
        }
        self.done = true;
        let ret_key = Value::text(&[114, 101, 116, 117, 114, 110]); // "return"
        let ret = get(&self.iterator, &ret_key)?;
        if !matches!(ret, Value::Undefined | Value::Null) {
            let res = ret.call_with_receiver(self.iterator.clone(), &[])?;
            if !res.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator return() did not return an object")));
            }
        }
        Ok(())
    }

    pub async fn close_async(&mut self) -> JsResult<()> {
        if self.done {
            return Ok(());
        }
        self.done = true;
        let ret_key = Value::text(&[114, 101, 116, 117, 114, 110]); // "return"
        let ret = get(&self.iterator, &ret_key)?;
        if !matches!(ret, Value::Undefined | Value::Null) {
            let res = promise::await_value(ret.call_with_receiver(self.iterator.clone(), &[])?).await?;
            if !res.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator return() did not return an object")));
            }
        }
        Ok(())
    }

    pub async fn step_async(&mut self) -> JsResult<Option<Value>> {
        if self.done {
            return Ok(None);
        }
        let result = promise::await_value(
            self.next_method.clone().call_with_receiver(self.iterator.clone(), &[])?,
        ).await?;
        if !result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
        }
        let done = get(&result, &Value::text(&[100, 111, 110, 101]))?.truthy();
        if done {
            self.done = true;
            return Ok(None);
        }
        Ok(Some(get(&result, &Value::static_text(VALUE_KEY))?))
    }
}

pub fn get_iterator(target: &Value) -> JsResult<IteratorRecord> {
    let method = get(target, &Value::Symbol(SYM_ITERATOR))?;
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "value is not iterable")));
    }
    get_iterator_from_method(target, method)
}

fn get_iterator_from_method(target: &Value, method: Value) -> JsResult<IteratorRecord> {
    let iterator = method.call_with_receiver(target.clone(), &[])?;
    if !iterator.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.iterator must return an object")));
    }
    let next_method = get(&iterator, &Value::text(&[110, 101, 120, 116]))?;
    Ok(IteratorRecord { iterator, next_method, done: false })
}

pub fn get_async_iterator(target: &Value) -> JsResult<IteratorRecord> {
    let method = get(target, &Value::Symbol(SYM_ASYNC_ITERATOR))?;
    if matches!(method, Value::Undefined | Value::Null) {
        return Ok(async_from_sync_iterator(get_iterator(target)?));
    }
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "value is not async iterable")));
    }
    let iterator = method.call_with_receiver(target.clone(), &[])?;
    if !iterator.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.asyncIterator must return an object")));
    }
    let next_method = get(&iterator, &Value::text(&[110, 101, 120, 116]))?;
    Ok(IteratorRecord { iterator, next_method, done: false })
}

fn async_from_sync_iterator(sync: IteratorRecord) -> IteratorRecord {
    let sync = Rc::new(sync);
    let next_sync = sync.clone();
    let next = Value::compiled_function(false, move |_, _, _| {
        let result = next_sync.next_method.clone().call_with_receiver(next_sync.iterator.clone(), &[]);
        Ok(async_from_sync_result(result, Some(next_sync.iterator.clone())))
    });
    let return_method = Value::compiled_function(false, move |_, _, _| {
        let result = (|| {
            let method = get(&sync.iterator, &Value::static_text(&[114, 101, 116, 117, 114, 110]))?;
            if matches!(method, Value::Undefined | Value::Null) {
                return Ok(None);
            }
            method.call_with_receiver(sync.iterator.clone(), &[]).map(Some)
        })();
        Ok(match result {
            Ok(None) => promise::resolved(iter_result(Value::Undefined, true)),
            Ok(Some(result)) => async_from_sync_result(Ok(result), None),
            Err(error) => async_from_sync_result(Err(error), None),
        })
    });
    let iterator = Value::object();
    if let Value::Object(storage) = &iterator {
        storage.borrow_mut().insert_hidden(JsText::Static(&[114, 101, 116, 117, 114, 110]), return_method);
    }
    IteratorRecord::from_parts(iterator, next)
}

fn async_from_sync_result(result: JsResult<Value>, close_on_rejection: Option<Value>) -> Value {
    let output = promise::PromiseHandle::default();
    let continuation = result.and_then(|result| {
        if !result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
        }
        let done = get(&result, &Value::static_text(&[100, 111, 110, 101]))?.truthy();
        let value = get(&result, &Value::static_text(VALUE_KEY))?;
        Ok((done, promise::intrinsic_resolve(value)))
    });
    let finish = {
        let output = output.clone();
        move |done: bool, outcome: JsResult<Value>| {
            if !done && outcome.is_err() && let Some(iterator) = close_on_rejection {
                let mut record = IteratorRecord::from_parts(iterator, Value::Undefined);
                let _ = record.close();
            }
            output.finish(outcome.map(|value| iter_result(value, done)));
        }
    };
    // Unwrap the value in its own reaction, before Await resumes the loop.
    match continuation {
        Ok((done, Ok(value))) => value.observe(move |outcome| finish(done, outcome)),
        Ok((done, Err(error))) => finish(done, Err(error)),
        Err(error) => output.finish(Err(error)),
    }
    Value::Promise(output)
}

pub fn copy_data_properties(target: &Value, source: &Value, excluded: &[Value]) -> JsResult<()> {
    if matches!(source, Value::Undefined | Value::Null | Value::Hole) {
        return Ok(());
    }
    let excluded_keys: Vec<OwnedPropKey> = excluded.iter().cloned().map(property_key).collect::<JsResult<_>>()?;
    let source = object_receiver(source.clone())?;
    for key in collect_all_own_keys(&source)? {
        let owned = property_key(key.clone())?;
        if !excluded_keys.contains(&owned)
            && own_property_key(&source, owned.as_ref())?.is_some_and(|property| property.enumerable)
        {
            let value = get(&source, &key)?;
            define_literal_property(target, owned, value, false)?;
        }
    }
    Ok(())
}

pub fn make_mapped_arguments_object(args: &[Value], callee: Value, parameters: &[(usize, Binding)]) -> Value {
    let object = make_arguments_object(args, false);
    if let Value::Object(storage) = &object {
        let mut storage = storage.borrow_mut();
        storage.insert_hidden(JsText::Static(&[99, 97, 108, 108, 101, 101]), callee);
        if !parameters.is_empty() {
            let mut mapped = HashMap::default();
            for (index, binding) in parameters.iter().filter(|(index, _)| *index < args.len()) {
                let key = JsText::Owned(Rc::new(index.to_string().encode_utf16().collect()));
                storage.insert(key.clone(), Value::Undefined);
                mapped.insert(key, binding.clone());
            }
            storage.mapped_arguments = Some(Box::new(mapped));
        }
    }
    object
}

pub fn make_arguments_object(args: &[Value], strict: bool) -> Value {
    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut storage = storage.borrow_mut();
        storage.is_arguments = true;
        storage.insert_hidden(JsText::Static(LENGTH_KEY), Value::Number(args.len() as f64));
        for (i, arg) in args.iter().enumerate() {
            let key = JsText::Owned(Rc::new(i.to_string().encode_utf16().collect()));
            storage.insert(key, arg.clone());
        }
        storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |receiver, _, _| {
                let receiver = object_receiver(receiver)?;
                Ok(make_array_iterator(receiver))
            }).with_builtin_signature("values", 0),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
        if strict {
            let throw_callee = Value::compiled_function(false, |_, _, _| {
                Err(JsError::Thrown(Value::error("TypeError", "'caller', 'callee', and 'arguments' properties may not be accessed on strict mode functions")))
            });
            storage.define_accessor(
                JsText::Owned(Rc::new("callee".encode_utf16().collect())),
                Accessor { getter: throw_callee.clone(), setter: throw_callee },
                PropertyAttributes { writable: false, enumerable: false, configurable: false },
            );
        }
    }
    obj
}

pub fn for_in_keys(target: Value) -> JsResult<Vec<Value>> {
    if matches!(target, Value::Undefined | Value::Null | Value::Hole) {
        return Ok(Vec::new());
    }
    let mut current = object_receiver(target)?;
    let mut seen = HashMap::<JsText, (), FxBuildHasher>::default();
    let mut result = Vec::new();
    while !matches!(current, Value::Null) {
        for key in collect_own_property_keys(&current, true)? {
            let Value::Text(name) = &key else { continue };
            if seen.contains_key(name.as_ref()) {
                continue;
            }
            seen.insert(name.clone(), ());
            if own_property(&current, name.as_ref())?.is_some_and(|p| p.enumerable) {
                result.push(key);
            }
        }
        current = lookup_prototype(&current)?;
    }
    Ok(result)
}

pub fn bigint_str(s: &str) -> Value {
    let n = s.parse::<num_bigint::BigInt>().unwrap_or_default();
    Value::BigInt(Rc::new(n))
}

fn parse_bigint_str(raw: &str) -> Option<num_bigint::BigInt> {
    let s = raw.trim();
    if s.is_empty() {
        return Some(num_bigint::BigInt::from(0));
    }
    if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return (!rest.is_empty()).then(|| num_bigint::BigInt::parse_bytes(rest.as_bytes(), 16)).flatten();
    }
    if let Some(rest) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        return (!rest.is_empty()).then(|| num_bigint::BigInt::parse_bytes(rest.as_bytes(), 2)).flatten();
    }
    if let Some(rest) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        return (!rest.is_empty()).then(|| num_bigint::BigInt::parse_bytes(rest.as_bytes(), 8)).flatten();
    }
    s.parse::<num_bigint::BigInt>().ok()
}

fn to_bigint(value: Value) -> JsResult<num_bigint::BigInt> {
    let prim = to_primitive(value, Some("number"))?;
    match prim {
        Value::BigInt(n) => Ok((*n).clone()),
        Value::Bool(b) => Ok(num_bigint::BigInt::from(u8::from(b))),
        Value::Text(t) => parse_bigint_str(&String::from_utf16_lossy(&t))
            .ok_or_else(|| JsError::Thrown(Value::error("SyntaxError", "Cannot convert string to a BigInt"))),
        _ => Err(JsError::Thrown(Value::error("TypeError", "Cannot convert value to a BigInt"))),
    }
}

fn this_bigint_value(value: &Value) -> JsResult<num_bigint::BigInt> {
    match value {
        Value::BigInt(n) => Ok((**n).clone()),
        Value::Object(object) => match &object.borrow().boxed_primitive {
            Some(Value::BigInt(n)) => Ok((**n).clone()),
            _ => Err(JsError::Thrown(Value::error("TypeError", "BigInt.prototype method requires a BigInt"))),
        },
        _ => Err(JsError::Thrown(Value::error("TypeError", "BigInt.prototype method requires a BigInt"))),
    }
}

fn to_index(value: &Value) -> JsResult<u64> {
    if matches!(value, Value::Undefined | Value::Hole) {
        return Ok(0);
    }
    let n = to_number(value)?;
    let int = if n.is_nan() || n == 0.0 { 0.0 } else { n.trunc() };
    if int < 0.0 || int > 9_007_199_254_740_991.0 {
        return Err(JsError::Thrown(Value::error("RangeError", "Invalid index")));
    }
    Ok(int as u64)
}

fn make_bigint_intrinsics() -> (ObjectHandle, Value) {
    let mut prototype_storage = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    prototype_storage.insert_hidden(
        JsText::Static(TOSTRING_KEY),
        Value::compiled_function(false, |receiver, _, args| {
            let n = this_bigint_value(&receiver)?;
            let radix = match args.first() {
                None | Some(Value::Undefined) => 10u32,
                Some(v) => {
                    let r = to_number(v)?.trunc();
                    if !(2.0..=36.0).contains(&r) {
                        return Err(JsError::Thrown(Value::error("RangeError", "toString() radix must be between 2 and 36")));
                    }
                    r as u32
                }
            };
            Ok(Value::text_vec(n.to_str_radix(radix).encode_utf16().collect()))
        }).with_builtin_signature("toString", 0),
    );
    prototype_storage.insert_hidden(
        JsText::Static(VALUE_OF_KEY),
        Value::compiled_function(false, |receiver, _, _| {
            Ok(Value::BigInt(Rc::new(this_bigint_value(&receiver)?)))
        }).with_builtin_signature("valueOf", 0),
    );
    prototype_storage.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec("BigInt".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let prototype = Rc::new(RefCell::new(prototype_storage));

    let mut constructor = Value::compiled_function(true, |_, new_target, args| {
        if !matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "BigInt is not a constructor")));
        }
        let arg = argument(args, 0);
        let prim = to_primitive(arg, Some("number"))?;
        if let Value::Number(n) = prim {
            if !n.is_finite() || n.trunc() != n {
                return Err(JsError::Thrown(Value::error("RangeError", "The number cannot be converted to a BigInt because it is not an integer")));
            }
            let s = format!("{n:.0}");
            return Ok(Value::BigInt(Rc::new(s.parse::<num_bigint::BigInt>().unwrap_or_default())));
        }
        Ok(Value::BigInt(Rc::new(to_bigint(prim)?)))
    }).with_builtin_signature("BigInt", 1);
    if let Value::Function(function) = &mut constructor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(PROTOTYPE_KEY),
            Value::Object(prototype.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("asIntN".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let bits = to_index(&argument(args, 0))?;
                let n = to_bigint(argument(args, 1))?;
                if bits == 0 {
                    return Ok(Value::BigInt(Rc::new(num_bigint::BigInt::from(0))));
                }
                let modulus = num_bigint::BigInt::from(1u8) << (bits as usize);
                let mut rem = ((&n % &modulus) + &modulus) % &modulus;
                let half = &modulus >> 1usize;
                if rem >= half {
                    rem -= &modulus;
                }
                Ok(Value::BigInt(Rc::new(rem)))
            }).with_builtin_signature("asIntN", 2),
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("asUintN".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let bits = to_index(&argument(args, 0))?;
                let n = to_bigint(argument(args, 1))?;
                if bits == 0 {
                    return Ok(Value::BigInt(Rc::new(num_bigint::BigInt::from(0))));
                }
                let modulus = num_bigint::BigInt::from(1u8) << (bits as usize);
                let rem = ((&n % &modulus) + &modulus) % &modulus;
                Ok(Value::BigInt(Rc::new(rem)))
            }).with_builtin_signature("asUintN", 2),
        );
    }
    prototype.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
    (prototype, constructor)
}

pub fn bit_op(op: u8, left: Value, right: Value) -> JsResult<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        let res = match op {
            0 => bit_and(*a, *b),
            1 => bit_or(*a, *b),
            2 => bit_xor(*a, *b),
            3 => shl(*a, *b),
            4 => shr(*a, *b),
            _ => ushr(*a, *b),
        };
        return Ok(Value::Number(res));
    }
    let left = to_numeric(left)?;
    let right = to_numeric(right)?;
    if let (Value::BigInt(a), Value::BigInt(b)) = (&left, &right) {
        let res = match op {
            0 => &**a & &**b,
            1 => &**a | &**b,
            2 => &**a ^ &**b,
            3 => {
                let shift: isize = (&**b).try_into().map_err(|_| JsError::Thrown(Value::error("RangeError", "BigInt shift too large")))?;
                if shift >= 0 { &**a << (shift as usize) } else { &**a >> ((-shift) as usize) }
            }
            4 => {
                let shift: isize = (&**b).try_into().map_err(|_| JsError::Thrown(Value::error("RangeError", "BigInt shift too large")))?;
                if shift >= 0 { &**a >> (shift as usize) } else { &**a << ((-shift) as usize) }
            }
            _ => return Err(JsError::Thrown(Value::error("TypeError", "BigInts have no unsigned right shift, use >> instead"))),
        };
        return Ok(Value::BigInt(Rc::new(res)));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot mix BigInt and other types")));
    }
    let (a, b) = (left.number()?, right.number()?);
    Ok(Value::Number(match op {
        0 => bit_and(a, b),
        1 => bit_or(a, b),
        2 => bit_xor(a, b),
        3 => shl(a, b),
        4 => shr(a, b),
        _ => ushr(a, b),
    }))
}

pub fn unary_neg(value: Value) -> JsResult<Value> {
    let prim = to_primitive(value, Some("number"))?;
    if let Value::BigInt(n) = prim {
        return Ok(Value::BigInt(Rc::new(-&*n)));
    }
    Ok(Value::Number(-prim.number()?))
}

pub fn unary_bitnot(value: Value) -> JsResult<Value> {
    let prim = to_primitive(value, Some("number"))?;
    if let Value::BigInt(n) = prim {
        return Ok(Value::BigInt(Rc::new(!&*n)));
    }
    Ok(Value::Number(f64::from(!(to_i32(prim.number()?)))))
}

pub fn array_function() -> Value {
    ARRAY_CONSTRUCTOR.with(Clone::clone)
}

fn f16_round(value: f64) -> f64 {
    let magnitude = value.abs();
    if !value.is_finite() {
        return value;
    }
    if magnitude >= 65520.0 {
        return f64::INFINITY.copysign(value);
    }
    // Binary16 subnormals use the same spacing as the smallest normal binade.
    let exponent = ((magnitude.to_bits() >> 52) as i32 - 1023).max(-14);
    let spacing = f64::from_bits(((exponent - 10 + 1023) as u64) << 52);
    ((magnitude / spacing).round_ties_even() * spacing).copysign(value)
}

fn math_sum_precise(args: &[Value]) -> JsResult<Value> {
    use num_bigint::{BigInt, Sign};

    let input = argument(args, 0);
    if matches!(input, Value::Undefined | Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "Math.sumPrecise requires an iterable")));
    }
    let mut iterator = get_iterator(&input)?;
    // Accumulate exactly in units of the smallest positive binary64 subnormal.
    let mut total = BigInt::default();
    let mut negative_zero = true;
    let mut nan = false;
    let mut positive_infinity = false;
    let mut negative_infinity = false;
    let mut count = 0u64;
    while let Some(value) = iterator.step()? {
        count += 1;
        if count >= 1 << 53 {
            let _ = iterator.close();
            return Err(JsError::Thrown(Value::error("RangeError", "Math.sumPrecise iterable is too long")));
        }
        let Value::Number(number) = value else {
            let _ = iterator.close();
            return Err(JsError::Thrown(Value::error("TypeError", "Math.sumPrecise requires numbers")));
        };
        if !number.is_finite() {
            nan |= number.is_nan();
            positive_infinity |= number == f64::INFINITY;
            negative_infinity |= number == f64::NEG_INFINITY;
        } else if number != 0.0 {
            negative_zero = false;
            let bits = number.abs().to_bits();
            let exponent = (bits >> 52) as usize;
            let fraction = bits & ((1 << 52) - 1);
            let significand = if exponent == 0 { fraction } else { fraction | (1 << 52) };
            let term = BigInt::from(significand) << exponent.saturating_sub(1);
            if number.is_sign_negative() { total -= term; } else { total += term; }
        } else if number.is_sign_positive() {
            negative_zero = false;
        }
    }
    if nan || (positive_infinity && negative_infinity) {
        return Ok(Value::Number(f64::NAN));
    }
    if positive_infinity || negative_infinity {
        return Ok(Value::Number(if positive_infinity { f64::INFINITY } else { f64::NEG_INFINITY }));
    }
    if negative_zero {
        return Ok(Value::Number(-0.0));
    }

    let magnitude = total.magnitude();
    // Sums above this bit length exceed binary64 even before rounding.
    if magnitude.bits() > 2098 {
        return Ok(Value::Number(if total.sign() == Sign::Minus { f64::NEG_INFINITY } else { f64::INFINITY }));
    }
    let shift = magnitude.bits().saturating_sub(53);
    let mut significand = (magnitude >> shift).iter_u64_digits().next().unwrap_or(0);
    if shift > 0 && magnitude.bit(shift - 1)
        && (significand & 1 != 0 || magnitude.trailing_zeros().unwrap() < shift - 1)
    {
        significand += 1;
    }
    // The leading significand bit contributes to the biased exponent, including
    // a carry when rounding moves the sum into the next binade.
    let bits = ((shift << 52) + significand).min(f64::INFINITY.to_bits());
    let sign = if total.sign() == Sign::Minus { 1 << 63 } else { 0 };
    Ok(Value::Number(f64::from_bits(sign | bits)))
}

pub fn math_object() -> Value {
    MATH_OBJECT.with(Clone::clone)
}

fn is_array(value: &Value) -> JsResult<bool> {
    match value {
        Value::Array(_) => Ok(true),
        Value::Proxy(proxy) => is_array(&proxy.parts()?.0),
        _ => Ok(false),
    }
}

fn array_species_create(original: &Value, length: usize) -> JsResult<Value> {
    let length = Value::Number(length as f64);
    if is_array(original)? {
        let mut constructor = get(original, &Value::static_text(CONSTRUCTOR_KEY))?;
        if constructor.is_object() {
            constructor = get(&constructor, &Value::Symbol(SYM_SPECIES))?;
            if matches!(constructor, Value::Null) {
                constructor = Value::Undefined;
            }
        }
        if !matches!(constructor, Value::Undefined) {
            if !constructor.is_constructor() {
                return Err(JsError::Thrown(Value::error("TypeError", "array species is not a constructor")));
            }
            return constructor.construct(&[length]);
        }
    }
    array_new(vec![length])
}

async fn array_from_async(constructor: Value, items: Value, mapfn: Value, this_arg: Value) -> JsResult<Value> {
    let mapping = !matches!(mapfn, Value::Undefined);
    if mapping && !mapfn.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "Array.fromAsync mapfn is not callable")));
    }
    let async_method = get(&items, &Value::Symbol(SYM_ASYNC_ITERATOR))?;
    let is_async = !matches!(async_method, Value::Undefined | Value::Null);
    let method = if is_async { async_method } else { get(&items, &Value::Symbol(SYM_ITERATOR))? };
    let map_value = async |value, index: usize| {
        if mapping {
            let mapped = mapfn.clone().call_with_receiver(this_arg.clone(), &[value, Value::Number(index as f64)])?;
            promise::await_value(mapped).await
        } else {
            Ok(value)
        }
    };

    if matches!(method, Value::Undefined | Value::Null) {
        let items = object_receiver(items)?;
        let length = length_of_array_like(&items)?;
        let length_value = Value::Number(length as f64);
        let result = if constructor.is_constructor() {
            constructor.construct(&[length_value.clone()])?
        } else {
            array_new(vec![length_value.clone()])?
        };
        for index in 0..length {
            let value = get(&items, &Value::Number(index as f64))?;
            let value = promise::await_value(value).await?;
            define_data_property_or_throw(&result, index, map_value(value, index).await?)?;
        }
        set_property(&result, &Value::static_text(LENGTH_KEY), length_value, true)?;
        return Ok(result);
    }
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "Array.fromAsync iterator method is not callable")));
    }

    let mut iterator = get_iterator_from_method(&items, method)?;
    let outcome = async {
        let result = if constructor.is_constructor() {
            constructor.construct(&[])?
        } else {
            Value::array(Vec::new())
        };
        let mut index = 0;
        loop {
            let next_index = checked_array_like_growth(index, 1)?;
            let next = iterator.next_method.clone().call_with_receiver(iterator.iterator.clone(), &[])?;
            let next = if is_async { promise::await_value(next).await? } else { next };
            if !next.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
            }
            let done = get(&next, &Value::static_text(&[100, 111, 110, 101]))?.truthy();
            if done {
                iterator.done = true;
            }
            // Async-from-sync iterators also unwrap the value of a completed result.
            let value = if !done || !is_async {
                let value = get(&next, &Value::static_text(&[118, 97, 108, 117, 101]))?;
                if !is_async || mapping { promise::await_value(value).await? } else { value }
            } else {
                Value::Undefined
            };
            if done {
                break;
            }
            define_data_property_or_throw(&result, index, map_value(value, index).await?)?;
            index = next_index;
        }
        set_property(&result, &Value::static_text(LENGTH_KEY), Value::Number(index as f64), true)?;
        Ok(result)
    }.await;
    if outcome.is_err() && !iterator.done {
        let _ = close_array_from_async_iterator(iterator, is_async).await;
    }
    outcome
}

async fn close_array_from_async_iterator(iterator: IteratorRecord, is_async: bool) -> JsResult<()> {
    let method = get(&iterator.iterator, &Value::static_text(&[114, 101, 116, 117, 114, 110]))?;
    if matches!(method, Value::Undefined | Value::Null) {
        return Ok(());
    }
    let result = method.call_with_receiver(iterator.iterator, &[])?;
    if is_async {
        promise::await_value(result).await?;
    } else if result.is_object() {
        get(&result, &Value::static_text(&[100, 111, 110, 101]))?;
        promise::await_value(get(&result, &Value::static_text(&[118, 97, 108, 117, 101]))?).await?;
    }
    Ok(())
}

fn make_array_constructor() -> Value {
    let mut constructor = Value::compiled_function(true, |_, new_target, args| {
        let prototype = if matches!(new_target, Value::Undefined) {
            array_prototype()
        } else {
            new_target_prototype(&new_target, array_prototype)?
        };
        let array = array_new(args.to_vec())?.array_handle()?;
        *array.0.prototype.borrow_mut() = Some(prototype);
        Ok(Value::Array(array))
    }).with_self_allocating_constructor().with_builtin_signature("Array", 1);
    if let Value::Function(function) = &mut constructor {
        Rc::get_mut(function).unwrap_or_else(|| unreachable!()).fixed_prototype = true;
        let proto = array_prototype();
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(PROTOTYPE_KEY),
            proto.clone(),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("isArray".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Bool(is_array(&argument(args, 0))?))
            }).with_builtin_signature("isArray", 1),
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
        props.insert_hidden(
            JsText::Owned(Rc::new("of".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, args| {
                let length = Value::Number(args.len() as f64);
                let result = if receiver.is_constructor() {
                    receiver.construct(&[length.clone()])?
                } else {
                    array_new(vec![length.clone()])?
                };
                for (index, item) in args.iter().enumerate() {
                    define_data_property_or_throw(&result, index, item.clone())?;
                }
                set_property(&result, &Value::static_text(LENGTH_KEY), length, true)?;
                Ok(result)
            }).with_builtin_signature("of", 0),
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("from".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, args| {
                let items = argument(args, 0);
                let mapfn = argument(args, 1);
                let has_map = !matches!(mapfn, Value::Undefined);
                if has_map && !mapfn.is_callable() {
                    return Err(JsError::Thrown(Value::error("TypeError", "Array.from mapfn is not callable")));
                }
                let this_arg = argument(args, 2);
                let map_value = |value, index: usize| {
                    if has_map {
                        mapfn.clone().call_with_receiver(this_arg.clone(), &[value, Value::Number(index as f64)])
                    } else {
                        Ok(value)
                    }
                };
                let method = get(&items, &Value::Symbol(SYM_ITERATOR))?;
                let (result, length) = if matches!(method, Value::Undefined | Value::Null) {
                    let obj = object_receiver(items)?;
                    let length = length_of_array_like(&obj)?;
                    let length_arg = Value::Number(length as f64);
                    let result = if receiver.is_constructor() {
                        receiver.construct(&[length_arg])?
                    } else {
                        array_new(vec![length_arg])?
                    };
                    for index in 0..length {
                        let value = get(&obj, &Value::Number(index as f64))?;
                        define_data_property_or_throw(&result, index, map_value(value, index)?)?;
                    }
                    (result, length)
                } else {
                    if !method.is_callable() {
                        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.iterator is not callable")));
                    }
                    let result = if receiver.is_constructor() {
                        receiver.construct(&[])?
                    } else {
                        Value::array(Vec::new())
                    };
                    let mut iter = get_iterator_from_method(&items, method)?;
                    let mut index = 0;
                    loop {
                        if index as u64 == 9_007_199_254_740_991 {
                            let _ = iter.close();
                            return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
                        }
                        let Some(value) = iter.step()? else { break };
                        if let Err(error) = map_value(value, index)
                            .and_then(|mapped| define_data_property_or_throw(&result, index, mapped))
                        {
                            let _ = iter.close();
                            return Err(error);
                        }
                        index += 1;
                    }
                    (result, index)
                };
                set_property(&result, &Value::static_text(LENGTH_KEY), Value::Number(length as f64), true)?;
                Ok(result)
            }).with_builtin_signature("from", 1),
        );
        props.insert_hidden(
            JsText::Owned(Rc::new("fromAsync".encode_utf16().collect())),
            Value::compiled_function(false, |receiver, _, args| {
                Ok(promise::spawn(array_from_async(receiver, argument(args, 0), argument(args, 1), argument(args, 2))))
            }).with_builtin_signature("fromAsync", 1),
        );
        if let Value::Object(proto_obj) = &proto {
            proto_obj.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), Value::Function(function.clone()));
        }
    }
    constructor
}

fn make_math_object() -> Value {
    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut storage = storage.borrow_mut();
        storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Math".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        for (name, val) in [
            ("E", std::f64::consts::E),
            ("LN10", std::f64::consts::LN_10),
            ("LN2", std::f64::consts::LN_2),
            ("LOG2E", std::f64::consts::LOG2_E),
            ("LOG10E", std::f64::consts::LOG10_E),
            ("PI", std::f64::consts::PI),
            ("SQRT1_2", std::f64::consts::FRAC_1_SQRT_2),
            ("SQRT2", std::f64::consts::SQRT_2),
        ] {
            storage.define_data(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::Number(val),
                PropertyAttributes { writable: false, enumerable: false, configurable: false },
            );
        }
        let unary: [(&str, fn(f64) -> f64); 19] = [
            ("abs", f64::abs),
            ("acos", f64::acos),
            ("acosh", f64::acosh),
            ("asin", f64::asin),
            ("asinh", f64::asinh),
            ("atan", f64::atan),
            ("atanh", f64::atanh),
            ("cbrt", f64::cbrt),
            ("ceil", f64::ceil),
            ("cos", f64::cos),
            ("cosh", f64::cosh),
            ("exp", f64::exp),
            ("expm1", f64::exp_m1),
            ("floor", f64::floor),
            ("fround", |x| f64::from(x as f32)),
            ("log", f64::ln),
            ("log1p", f64::ln_1p),
            ("log2", f64::log2),
            ("log10", f64::log10),
        ];
        for (name, f) in unary {
            storage.insert_hidden(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| {
                    Ok(Value::Number(f(to_number(&argument(args, 0))?)))
                }).with_builtin_signature(name, 1),
            );
        }
        let unary2: [(&str, fn(f64) -> f64); 9] = [
            ("round", number_round),
            ("sign", |x| if x.is_nan() || x == 0.0 { x } else { x.signum() }),
            ("sin", f64::sin),
            ("sinh", f64::sinh),
            ("sqrt", f64::sqrt),
            ("tan", f64::tan),
            ("tanh", f64::tanh),
            ("trunc", f64::trunc),
            ("f16round", f16_round),
        ];
        for (name, f) in unary2 {
            storage.insert_hidden(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| {
                    Ok(Value::Number(f(to_number(&argument(args, 0))?)))
                }).with_builtin_signature(name, 1),
            );
        }
        storage.insert_hidden(
            JsText::Owned(Rc::new("random".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, _| {
                thread_local! {
                    static RNG: Cell<u64> = Cell::new({
                        let ns = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos() as u64)
                            .unwrap_or(0x9e3779b97f4a7c15);
                        if ns == 0 { 0x9e3779b97f4a7c15 } else { ns }
                    });
                }
                let val = RNG.with(|cell| {
                    let mut x = cell.get();
                    x ^= x >> 12;
                    x ^= x << 25;
                    x ^= x >> 27;
                    cell.set(x);
                    let r = x.wrapping_mul(0x2545F4914F6CDD1D);
                    ((r >> 11) as f64) * (1.0 / 9007199254740992.0)
                });
                Ok(Value::Number(val))
            }).with_builtin_signature("random", 0),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("sumPrecise".encode_utf16().collect())),
            Value::function(math_sum_precise).with_builtin_signature("sumPrecise", 1),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("max".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let mut res = f64::NEG_INFINITY;
                for arg in args {
                    let n = to_number(arg)?;
                    if n.is_nan() { res = n; }
                    if n > res || (n == 0.0 && res == 0.0 && n.is_sign_positive()) { res = n; }
                }
                Ok(Value::Number(res))
            }).with_builtin_signature("max", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("min".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let mut res = f64::INFINITY;
                for arg in args {
                    let n = to_number(arg)?;
                    if n.is_nan() { res = n; }
                    if n < res || (n == 0.0 && res == 0.0 && n.is_sign_negative()) { res = n; }
                }
                Ok(Value::Number(res))
            }).with_builtin_signature("min", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("pow".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Number(number_pow(to_number(&argument(args, 0))?, to_number(&argument(args, 1))?)))
            }).with_builtin_signature("pow", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("atan2".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Number(to_number(&argument(args, 0))?.atan2(to_number(&argument(args, 1))?)))
            }).with_builtin_signature("atan2", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("imul".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let a = to_i32(to_number(&argument(args, 0))?);
                let b = to_i32(to_number(&argument(args, 1))?);
                Ok(Value::Number(f64::from(a.wrapping_mul(b))))
            }).with_builtin_signature("imul", 2),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("clz32".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                Ok(Value::Number(f64::from(to_u32(to_number(&argument(args, 0))?).leading_zeros())))
            }).with_builtin_signature("clz32", 1),
        );
        storage.insert_hidden(
            JsText::Owned(Rc::new("hypot".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let values = args.iter().map(to_number).collect::<JsResult<Vec<_>>>()?;
                let scale = values.iter().fold(0.0f64, |scale, n| scale.max(n.abs()));
                if scale.is_infinite() {
                    return Ok(Value::Number(f64::INFINITY));
                }
                if values.iter().any(|n| n.is_nan()) {
                    return Ok(Value::Number(f64::NAN));
                }
                if scale == 0.0 {
                    return Ok(Value::Number(0.0));
                }
                if let [a, b] = values.as_slice() {
                    return Ok(Value::Number(a.hypot(*b)));
                }
                let mut sum = 0.0;
                let mut correction = 0.0;
                for value in values {
                    let scaled = value / scale;
                    let term = scaled * scaled - correction;
                    let next = sum + term;
                    correction = (next - sum) - term;
                    sum = next;
                }
                Ok(Value::Number(scale * sum.sqrt()))
            }).with_builtin_signature("hypot", 2),
        );
    }
    obj
}

pub fn new_private_name() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_NAME: AtomicU64 = AtomicU64::new(1);
    NEXT_NAME.fetch_add(1, Ordering::Relaxed)
}

fn private_element_storage(target: &Value) -> Option<&RefCell<ObjectStorage>> {
    match target {
        Value::Proxy(proxy) => Some(&proxy.private_elements),
        _ => ordinary_storage(target),
    }
}

pub fn define_private_field(target: &Value, id: u64, value: Value) -> JsResult<()> {
    define_private_value(target, id, value, true)
}

pub fn define_private_method(target: &Value, id: u64, value: Value) -> JsResult<()> {
    define_private_value(target, id, value, false)
}

fn define_private_value(target: &Value, id: u64, value: Value, writable: bool) -> JsResult<()> {
    if let Some(storage) = private_element_storage(target) {
        let mut storage = storage.borrow_mut();
        let fields = storage.private_fields.get_or_insert_with(Default::default);
        if fields.contains_key(&id) {
            return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private field twice on the same object")));
        }
        fields.insert(id, (value, writable));
        return Ok(());
    }
    if let Value::Array(arr) = target {
        let mut named = arr.0.named.borrow_mut();
        let storage = named.get_or_insert_with(Default::default);
        let fields = storage.private_fields.get_or_insert_with(Default::default);
        if fields.contains_key(&id) {
            return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private field twice on the same object")));
        }
        fields.insert(id, (value, writable));
        return Ok(());
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot set private field on non-object")))
}

pub fn define_private_accessor(target: &Value, id: u64, method: Value, is_getter: bool) -> JsResult<()> {
    let mut apply = |storage: &mut ObjectStorage| -> JsResult<()> {
        if storage.private_fields.as_ref().is_some_and(|f| f.contains_key(&id)) {
            return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private field twice on the same object")));
        }
        let accessors = storage.private_accessors.get_or_insert_with(Default::default);
        let entry = accessors.entry(id).or_insert((None, None));
        if is_getter {
            if entry.0.is_some() {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private getter twice on the same object")));
            }
            entry.0 = Some(method);
        } else {
            if entry.1.is_some() {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private setter twice on the same object")));
            }
            entry.1 = Some(method);
        }
        Ok(())
    };
    if let Some(storage) = private_element_storage(target) {
        return apply(&mut storage.borrow_mut());
    }
    if let Value::Array(arr) = target {
        let mut named = arr.0.named.borrow_mut();
        return apply(named.get_or_insert_with(Default::default));
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot set private accessor on non-object")))
}

pub fn get_private_field(target: &Value, id: u64) -> JsResult<Value> {
    if let Some(storage) = private_element_storage(target) {
        let s = storage.borrow();
        if let Some((val, _)) = s.private_fields.as_ref().and_then(|f| f.get(&id)).cloned() {
            return Ok(val);
        }
        if let Some((getter, _)) = s.private_accessors.as_ref().and_then(|a| a.get(&id)).cloned() {
            drop(s);
            let Some(g) = getter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a getter")));
            };
            return g.call_with_receiver(target.clone(), &[]);
        }
    }
    if let Value::Array(arr) = target {
        let n = arr.0.named.borrow();
        if let Some((val, _)) = n.as_ref().and_then(|n| n.private_fields.as_ref()).and_then(|f| f.get(&id)).cloned() {
            return Ok(val);
        }
        if let Some((getter, _)) = n.as_ref().and_then(|n| n.private_accessors.as_ref()).and_then(|a| a.get(&id)).cloned() {
            drop(n);
            let Some(g) = getter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a getter")));
            };
            return g.call_with_receiver(target.clone(), &[]);
        }
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot read private member from an object whose class did not declare it")))
}

pub fn set_private_field(target: &Value, id: u64, value: Value) -> JsResult<Value> {
    if let Some(storage) = private_element_storage(target) {
        let mut s = storage.borrow_mut();
        if let Some((slot, writable)) = s.private_fields.as_mut().and_then(|f| f.get_mut(&id)) {
            if !*writable {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot write to a private method")));
            }
            *slot = value.clone();
            return Ok(value);
        }
        if let Some((_, setter)) = s.private_accessors.as_ref().and_then(|a| a.get(&id)).cloned() {
            drop(s);
            let Some(setter) = setter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a setter")));
            };
            setter.call_with_receiver(target.clone(), &[value.clone()])?;
            return Ok(value);
        }
    }
    if let Value::Array(arr) = target {
        let mut n = arr.0.named.borrow_mut();
        if let Some((slot, writable)) = n.as_mut().and_then(|n| n.private_fields.as_mut()).and_then(|f| f.get_mut(&id)) {
            if !*writable {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot write to a private method")));
            }
            *slot = value.clone();
            return Ok(value);
        }
        if let Some((_, setter)) = n.as_ref().and_then(|n| n.private_accessors.as_ref()).and_then(|a| a.get(&id)).cloned() {
            drop(n);
            let Some(setter) = setter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a setter")));
            };
            setter.call_with_receiver(target.clone(), &[value.clone()])?;
            return Ok(value);
        }
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot write private member to an object whose class did not declare it")))
}

pub fn has_private_field(target: &Value, id: u64) -> JsResult<bool> {
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot use 'in' operator to search for private field in non-object")));
    }
    if let Some(storage) = private_element_storage(target) {
        let s = storage.borrow();
        return Ok(s.private_fields.as_ref().is_some_and(|f| f.contains_key(&id))
            || s.private_accessors.as_ref().is_some_and(|a| a.contains_key(&id)));
    }
    if let Value::Array(arr) = target {
        let n = arr.0.named.borrow();
        return Ok(n.as_ref().and_then(|n| n.private_fields.as_ref()).is_some_and(|f| f.contains_key(&id))
            || n.as_ref().and_then(|n| n.private_accessors.as_ref()).is_some_and(|a| a.contains_key(&id)));
    }
    Ok(false)
}

pub fn concat_strings(parts: &[Value]) -> JsResult<Value> {
    let mut out = Vec::new();
    for p in parts {
        out.extend_from_slice(&p.primitive_text()?);
    }
    Ok(Value::text(&out))
}

pub fn freeze_array(arr: &Value) -> JsResult<()> {
    let _ = set_integrity_level(arr.clone(), true)?;
    Ok(())
}

pub fn set_template_raw(tmpl: &Value, raw: Value) -> JsResult<()> {
    apply_property_update(tmpl, OwnedPropKey::Text(JsText::Static(RAW_KEY)), PropertyUpdate {
        value: Some(raw),
        ..Default::default()
    })?;
    let _ = set_integrity_level(tmpl.clone(), true)?;
    Ok(())
}

pub fn validate_super_constructor(super_ctor: &Value) -> JsResult<Value> {
    if matches!(super_ctor, Value::Null) {
        return Ok(Value::Null);
    }
    if !super_ctor.is_constructor() {
        return Err(JsError::Thrown(Value::error("TypeError", "Class extends value is not a constructor or null")));
    }
    let proto_parent = get(super_ctor, &Value::static_text(PROTOTYPE_KEY))?;
    if !proto_parent.is_object() && !matches!(proto_parent, Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "Class extends value has non-object prototype")));
    }
    Ok(proto_parent)
}

pub struct DerivedThis {
    constructor: Value,
    new_target: Value,
    receiver: RefCell<Option<Value>>,
    init_fields: Rc<dyn Fn(&Value) -> JsResult<()>>,
}

impl DerivedThis {
    pub fn new(
        constructor: Value,
        new_target: Value,
        init_fields: Rc<dyn Fn(&Value) -> JsResult<()>>,
    ) -> Rc<Self> {
        Rc::new(Self { constructor, new_target, receiver: RefCell::new(None), init_fields })
    }

    pub fn super_constructor(&self) -> JsResult<Value> {
        get_prototype_of(self.constructor.clone())
    }

    pub fn construct(&self, super_constructor: Value, args: &[Value]) -> JsResult<Value> {
        let receiver = super_constructor.construct_with_target(&self.new_target, args)?;
        {
            let mut slot = self.receiver.borrow_mut();
            if slot.is_some() {
                return Err(JsError::Thrown(Value::error("ReferenceError", "super constructor may only be called once")));
            }
            *slot = Some(receiver.clone());
        }
        (self.init_fields)(&receiver)?;
        Ok(receiver)
    }

    pub fn get(&self) -> JsResult<Value> {
        self.receiver.borrow().clone().ok_or_else(|| {
            JsError::Thrown(Value::error("ReferenceError", "Must call super constructor in derived class"))
        })
    }

    pub fn finish(&self, value: Value) -> JsResult<Value> {
        if value.is_object() {
            return Ok(value);
        }
        if !matches!(value, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Derived constructor must return an object or undefined")));
        }
        self.get()
    }
}

pub fn class_constructor(
    parent: Option<Value>,
    proto: Value,
    length: usize,
    derived: bool,
    body: impl Fn(Value, Value, Value, &[Value]) -> JsResult<Value> + 'static,
) -> Value {
    let ctor = Value::Function(Rc::new_cyclic(|constructor: &std::rc::Weak<Callable>| {
        let constructor = constructor.clone();
        Callable {
            body: Box::new(move |receiver, new_target, args| {
                body(Value::Function(constructor.upgrade().expect("active class constructor")), receiver, new_target, args)
            }),
            properties: RefCell::default(),
            constructable: true,
            parent: RefCell::new(parent),
            fixed_prototype: true,
            no_prototype: false,
            allocates_receiver: derived,
            generator_kind: None,
            bound_target: None,
            error_realm: None,
        }
    })).with_function_length(length).with_function_name(Value::static_text(&[]));
    if let Value::Function(f) = &ctor {
        f.properties.borrow_mut().define_data(
            JsText::Static(PROTOTYPE_KEY),
            proto.clone(),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    if let Value::Object(p) = &proto {
        p.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), ctor.clone());
    }
    ctor
}

pub fn super_get(home_object: &Value, key: &Value, receiver: &Value) -> JsResult<Value> {
    let proto = get_prototype_of(home_object.clone())?;
    get_with_receiver(&proto, key, receiver)
}

pub fn super_set(home_object: &Value, key: &Value, value: Value, receiver: &Value, strict: bool) -> JsResult<Value> {
    let proto = get_prototype_of(home_object.clone())?;
    set_property_with_receiver(&proto, key, value, receiver, strict)
}

pub fn function_name_for_key(key: &OwnedPropKey, prefix: Option<&str>) -> Value {
    let mut units: Vec<u16> = Vec::new();
    if let Some(p) = prefix {
        units.extend(p.encode_utf16());
    }
    match key {
        OwnedPropKey::Text(s) => units.extend_from_slice(s),
        OwnedPropKey::Symbol(id) => {
            if let Some(desc) = symbol_description(*id) {
                units.push(b'[' as u16);
                units.extend_from_slice(&desc);
                units.push(b']' as u16);
            }
        }
    }
    Value::text(&units)
}

pub fn check_static_class_key(key: &OwnedPropKey) -> JsResult<()> {
    if matches!(key, OwnedPropKey::Text(name) if name.as_ref() == PROTOTYPE_KEY) {
        return Err(JsError::Thrown(Value::error("TypeError", "Static class elements cannot be named prototype")));
    }
    Ok(())
}

pub fn define_class_method(target: &Value, key: OwnedPropKey, method: Value, accessor: Option<bool>) -> JsResult<()> {
    let prefix = accessor.map(|getter| if getter { "get " } else { "set " });
    let method = method.with_function_name_for_key(&key, prefix);
    let update = match accessor {
        Some(true) => PropertyUpdate {
            value: None, writable: None, enumerable: Some(false), configurable: Some(true),
            getter: Some(method), setter: None,
        },
        Some(false) => PropertyUpdate {
            value: None, writable: None, enumerable: Some(false), configurable: Some(true),
            getter: None, setter: Some(method),
        },
        None => PropertyUpdate {
            value: Some(method), writable: Some(true), enumerable: Some(false), configurable: Some(true),
            getter: None, setter: None,
        },
    };
    apply_property_update(target, key, update)
}

pub fn define_class_field(target: &Value, key: OwnedPropKey, value: Value) -> JsResult<()> {
    create_data_property_or_throw(target, key, value)
}

pub fn test262_object() -> Value {
    let obj = Value::object();
    if let Value::Object(s) = &obj {
        let mut s = s.borrow_mut();
        let js = |k: &str| JsText::Owned(Rc::new(k.encode_utf16().collect()));
        s.insert_hidden(js("detachArrayBuffer"), Value::compiled_function(false, |_, _, args| {
            typed_array::detach_array_buffer(&argument(args, 0))?;
            Ok(Value::Undefined)
        }));
        s.insert_hidden(js("gc"), Value::compiled_function(false, |_, _, _| {
            gc::collect();
            Ok(Value::Undefined)
        }));
        s.insert_hidden(js("global"), global_this());
        s.insert_hidden(js("createRealm"), Value::compiled_function(false, |_, _, _| {
            let g = Value::object();
            if let Value::Object(gs) = &g {
                let mut gs = gs.borrow_mut();
                let js_k = |k: &str| JsText::Owned(Rc::new(k.encode_utf16().collect()));
                gs.insert_hidden(js_k("globalThis"), g.clone());
                gs.insert_hidden(js_k("Object"), object_function());
                gs.insert_hidden(js_k("Array"), array_function());
                let (errors, error_realm) = make_error_intrinsics();
                gs.insert_hidden(js_k("Function"), make_function_intrinsics(Some(error_realm)).0);
                gs.insert_hidden(js_k("Proxy"), proxy_function());
                gs.insert_hidden(js_k("Reflect"), reflect_object());
                gs.insert_hidden(js_k("Number"), number_function());
                gs.insert_hidden(js_k("String"), string_function());
                gs.insert_hidden(js_k("Boolean"), boolean_function());
                gs.insert_hidden(js_k("Symbol"), symbol_function());
                gs.insert_hidden(js_k("BigInt"), bigint_function());
                gs.insert_hidden(js_k("Math"), math_object());
                gs.insert_hidden(js_k("JSON"), json_object());
                gs.insert_hidden(js_k("Map"), collections::map_function());
                gs.insert_hidden(js_k("Set"), collections::set_function());
                gs.insert_hidden(js_k("WeakMap"), collections::weakmap_function());
                gs.insert_hidden(js_k("WeakSet"), collections::weakset_function());
                gs.insert_hidden(js_k("WeakRef"), collections::weakref_function());
                gs.insert_hidden(js_k("FinalizationRegistry"), collections::finalization_registry_function());
                gs.insert_hidden(js_k("DisposableStack"), extras::disposable_stack_function());
                gs.insert_hidden(js_k("AsyncDisposableStack"), extras::async_disposable_stack_function());
                gs.insert_hidden(js_k("Promise"), promise::promise_function());
                gs.insert_hidden(js_k("RegExp"), regexp::regexp_function());
                gs.insert_hidden(js_k("Date"), date::date_function());
                gs.insert_hidden(js_k("Iterator"), extras::iterator_function());
                gs.insert_hidden(js_k("Temporal"), temporal::temporal_object());
                use typed_array::TypedArrayKind::*;
                for kind in [Int8, Uint8, Uint8Clamped, Int16, Uint16, Int32, Uint32,
                    Float16, Float32, Float64, BigInt64, BigUint64]
                {
                    gs.insert_hidden(js_k(kind.name()), typed_array::typed_array_function(kind));
                }
                gs.insert_hidden(js_k("ArrayBuffer"), typed_array::array_buffer_function());
                gs.insert_hidden(js_k("SharedArrayBuffer"), typed_array::shared_array_buffer_function());
                gs.insert_hidden(js_k("DataView"), typed_array::data_view_function());
                for name in ERROR_NAMES {
                    gs.insert_hidden(js_k(name), errors[name].clone());
                }
                gs.insert_hidden(js_k("AggregateError"), date::aggregate_error_constructor());
                gs.insert_hidden(js_k("SuppressedError"), date::suppressed_error_constructor());
            }
            let realm = Value::object();
            if let Value::Object(rs) = &realm {
                rs.borrow_mut().insert_hidden(JsText::Owned(Rc::new("global".encode_utf16().collect())), g);
            }
            Ok(realm)
        }));
    }
    obj
}

pub fn proxy_function() -> Value {
    PROXY_CONSTRUCTOR.with(Clone::clone)
}

fn create_proxy(target: Value, handler: Value) -> JsResult<Rc<ProxyData>> {
    if !target.is_object() || !handler.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot create proxy with a non-object as target or handler")));
    }
    let callable = target.is_callable();
    let constructable = target.is_constructor();
    let proxy = Rc::new(ProxyData {
        target: RefCell::new(Some(target)),
        handler: RefCell::new(Some(handler)),
        private_elements: RefCell::default(),
        callable,
        constructable,
    });
    gc::register_proxy(&proxy);
    Ok(proxy)
}

fn make_proxy_constructor() -> Value {
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor Proxy requires 'new'")));
        }
        Ok(Value::Proxy(create_proxy(argument(args, 0), argument(args, 1))?))
    }).with_self_allocating_constructor().with_builtin_signature("Proxy", 2);
    if let Value::Function(function) = &mut ctor {
        Rc::get_mut(function).unwrap().no_prototype = true;
        let mut props = function.properties.borrow_mut();
        props.insert_hidden(
            JsText::Owned(Rc::new("revocable".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let proxy = create_proxy(argument(args, 0), argument(args, 1))?;
                let proxy_revoke = proxy.clone();
                let revoke = Value::compiled_function(false, move |_, _, _| {
                    *proxy_revoke.target.borrow_mut() = None;
                    *proxy_revoke.handler.borrow_mut() = None;
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 0);
                let result = Value::object();
                if let Value::Object(storage) = &result {
                    let mut storage = storage.borrow_mut();
                    storage.insert(JsText::Owned(Rc::new("proxy".encode_utf16().collect())), Value::Proxy(proxy));
                    storage.insert(JsText::Owned(Rc::new("revoke".encode_utf16().collect())), revoke);
                }
                Ok(result)
            }).with_builtin_signature("revocable", 2),
        );
    }
    ctor
}

fn array_like_len(receiver: &Value) -> JsResult<usize> {
    Ok(length_of_array_like(receiver)?.min(u32::MAX as usize))
}

const MAX_ARRAY_LIKE_LENGTH: u64 = 9_007_199_254_740_991;

fn checked_array_like_growth(length: usize, count: usize) -> JsResult<usize> {
    length.checked_add(count)
        .filter(|&length| length as u64 <= MAX_ARRAY_LIKE_LENGTH)
        .ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Invalid array length")))
}

fn length_of_array_like(receiver: &Value) -> JsResult<usize> {
    to_length(&get(receiver, &Value::static_text(LENGTH_KEY))?)
}

fn rel_index(raw: &Value, len: usize) -> JsResult<usize> {
    let n = to_number(raw)?.trunc();
    if n.is_nan() || n == 0.0 {
        return Ok(0);
    }
    if n < 0.0 {
        Ok((len as f64 + n).max(0.0) as usize)
    } else {
        Ok(n.min(len as f64) as usize)
    }
}

fn flatten_into_array(
    target: &Value,
    target_index: &mut usize,
    source: &Value,
    length: usize,
    depth: f64,
    mapper: Option<(&Value, &Value)>,
) -> JsResult<()> {
    let mut cursor = 0;
    while let Some(index) = next_array_iteration_index(source, cursor, length as u64)? {
        cursor = index + 1;
        let key = Value::Number(index as f64);
        if !has_property(key.clone(), source.clone())?.truthy() {
            continue;
        }
        let mut element = get(source, &key)?;
        if let Some((callback, this_arg)) = mapper {
            element = callback.clone().call_with_receiver(this_arg.clone(), &[element, key, source.clone()])?;
        }
        if depth > 0.0 && is_array(&element)? {
            let length = length_of_array_like(&element)?;
            flatten_into_array(target, target_index, &element, length, depth - 1.0, None)?;
        } else {
            if *target_index as u64 >= 9_007_199_254_740_991 {
                return Err(JsError::Thrown(Value::error("TypeError", "flattened array is too long")));
            }
            define_data_property_or_throw(target, *target_index, element)?;
            *target_index += 1;
        }
    }
    Ok(())
}

fn check_array_result_length(length: usize) -> JsResult<()> {
    if length > u32::MAX as usize {
        return Err(JsError::Thrown(Value::error("RangeError", "invalid array length")));
    }
    Ok(())
}

fn install_extra_array_methods(proto: &ObjectHandle) {
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    let mut p = proto.borrow_mut();

    p.insert_hidden(js("at"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let n = to_number(&argument(args, 0))?.trunc();
        let k = if n.is_nan() { 0.0 } else if n < 0.0 { len as f64 + n } else { n };
        if k < 0.0 || k >= len as f64 {
            Ok(Value::Undefined)
        } else {
            get(&o, &Value::Number(k))
        }
    }).with_builtin_signature("at", 1));

    p.insert_hidden(js("slice"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let start = rel_index(&argument(args, 0), len)?;
        let end = match args.get(1) {
            None | Some(Value::Undefined) => len,
            Some(value) => rel_index(value, len)?,
        };
        let count = end.saturating_sub(start);
        let out = array_species_create(&o, count)?;
        let mut cursor = start as u64;
        while let Some(index) = next_array_iteration_index(&o, cursor, end as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                define_data_property_or_throw(&out, index as usize - start, get(&o, &key)?)?;
            }
        }
        set_property(&out, &Value::static_text(LENGTH_KEY), Value::Number(count as f64), true)?;
        Ok(out)
    }).with_builtin_signature("slice", 2));

    p.insert_hidden(js("concat"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let out = array_species_create(&o, 0)?;
        let mut next = 0usize;
        for item in std::iter::once(&o).chain(args) {
            let spreadable = if item.is_object() {
                let spread = get(item, &Value::Symbol(SYM_IS_CONCAT_SPREADABLE))?;
                if matches!(spread, Value::Undefined) { is_array(item)? } else { spread.truthy() }
            } else { false };
            if spreadable {
                let len = length_of_array_like(item)?;
                if next as u64 + len as u64 > 9_007_199_254_740_991 {
                    return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
                }
                let mut cursor = 0;
                while let Some(index) = next_array_iteration_index(item, cursor, len as u64)? {
                    cursor = index + 1;
                    let key = Value::Number(index as f64);
                    if has_property(key.clone(), item.clone())?.truthy() {
                        define_data_property_or_throw(&out, next + index as usize, get(item, &key)?)?;
                    }
                }
                next += len;
            } else {
                if next as u64 == 9_007_199_254_740_991 {
                    return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
                }
                define_data_property_or_throw(&out, next, item.clone())?;
                next += 1;
            }
        }
        set_property(&out, &Value::static_text(LENGTH_KEY), Value::Number(next as f64), true)?;
        Ok(out)
    }).with_builtin_signature("concat", 1));

    p.insert_hidden(js("every"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "every callback must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                if !cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                    return Ok(Value::Bool(false));
                }
            }
        }
        Ok(Value::Bool(true))
    }).with_builtin_signature("every", 1));

    p.insert_hidden(js("some"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "some callback must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                if cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                    return Ok(Value::Bool(true));
                }
            }
        }
        Ok(Value::Bool(false))
    }).with_builtin_signature("some", 1));

    p.insert_hidden(js("filter"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "filter callback must be callable"))); }
        let this_arg = argument(args, 1);
        let out = array_species_create(&o, 0)?;
        let mut next = 0;
        let mut cursor = 0;
        while let Some(index) = next_array_iteration_index(&o, cursor, len as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                if cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), key, o.clone()])?.truthy() {
                    define_data_property_or_throw(&out, next, v)?;
                    next += 1;
                }
            }
        }
        Ok(out)
    }).with_builtin_signature("filter", 1));

    p.insert_hidden(js("reduce"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "reduce callback must be callable"))); }
        let mut k = 0usize;
        let mut acc = if args.len() >= 2 {
            args[1].clone()
        } else {
            let mut found = None;
            while k < len {
                let key = Value::Number(k as f64);
                k += 1;
                if has_property(key.clone(), o.clone())?.truthy() {
                    found = Some(get(&o, &key)?);
                    break;
                }
            }
            found.ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Reduce of empty array with no initial value")))?
        };
        while k < len {
            let key = Value::Number(k as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let v = get(&o, &key)?;
                acc = cb.clone().call(&[acc, v, key, o.clone()])?;
            }
            k += 1;
        }
        Ok(acc)
    }).with_builtin_signature("reduce", 1));

    p.insert_hidden(js("reduceRight"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let mut end = length_of_array_like(&o)?;
        let sparse_scan = end > 1_000_000;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "reduceRight callback must be callable"))); }
        let mut acc = args.get(1).cloned();
        while let Some(index) = previous_array_iteration_index(&o, end, sparse_scan)? {
            end = index;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                let value = get(&o, &key)?;
                acc = Some(match acc {
                    Some(acc) => cb.clone().call(&[acc, value, key, o.clone()])?,
                    None => value,
                });
            }
        }
        acc.ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Reduce of empty array with no initial value")))
    }).with_builtin_signature("reduceRight", 1));

    p.insert_hidden(js("find"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "find predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), key, o.clone()])?.truthy() {
                return Ok(v);
            }
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("find", 1));

    p.insert_hidden(js("findIndex"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "findIndex predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in 0..len {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                return Ok(Value::Number(i as f64));
            }
        }
        Ok(Value::Number(-1.0))
    }).with_builtin_signature("findIndex", 1));

    p.insert_hidden(js("findLast"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "findLast predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in (0..len).rev() {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v.clone(), key, o.clone()])?.truthy() {
                return Ok(v);
            }
        }
        Ok(Value::Undefined)
    }).with_builtin_signature("findLast", 1));

    p.insert_hidden(js("findLastIndex"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "findLastIndex predicate must be callable"))); }
        let this_arg = argument(args, 1);
        for i in (0..len).rev() {
            let key = Value::Number(i as f64);
            let v = get(&o, &key)?;
            if cb.clone().call_with_receiver(this_arg.clone(), &[v, key, o.clone()])?.truthy() {
                return Ok(Value::Number(i as f64));
            }
        }
        Ok(Value::Number(-1.0))
    }).with_builtin_signature("findLastIndex", 1));

    p.insert_hidden(js("flat"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let depth = match args.first() {
            None | Some(Value::Undefined) => 1.0,
            Some(v) => to_number(v)?.trunc(),
        };
        let result = array_species_create(&o, 0)?;
        let mut target_index = 0;
        flatten_into_array(&result, &mut target_index, &o, len, depth, None)?;
        Ok(result)
    }).with_builtin_signature("flat", 0));

    p.insert_hidden(js("flatMap"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let cb = argument(args, 0);
        if !cb.is_callable() { return Err(JsError::Thrown(Value::error("TypeError", "flatMap callback must be callable"))); }
        let this_arg = argument(args, 1);
        let result = array_species_create(&o, 0)?;
        let mut target_index = 0;
        flatten_into_array(&result, &mut target_index, &o, len, 1.0, Some((&cb, &this_arg)))?;
        Ok(result)
    }).with_builtin_signature("flatMap", 1));

    p.insert_hidden(js("shift"), Value::compiled_function(false, |r, _, _| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        if len == 0 {
            set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number(0.0), true)?;
            return Ok(Value::Undefined);
        }
        let first = get(&o, &Value::Number(0.0))?;
        for k in 1..len {
            let from = Value::Number(k as f64);
            let to = Value::Number((k - 1) as f64);
            if has_property(from.clone(), o.clone())?.truthy() {
                set_property(&o, &to, get(&o, &from)?, true)?;
            } else {
                delete_property(o.clone(), to, true)?;
            }
        }
        delete_property(o.clone(), Value::Number((len - 1) as f64), true)?;
        set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number((len - 1) as f64), true)?;
        Ok(first)
    }).with_builtin_signature("shift", 0));

    p.insert_hidden(js("unshift"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let ac = args.len();
        let new_len = checked_array_like_growth(len, ac)? as f64;
        if ac > 0 {
            for k in (0..len).rev() {
                let from = Value::Number(k as f64);
                let to = Value::Number((k + ac) as f64);
                if has_property(from.clone(), o.clone())?.truthy() {
                    set_property(&o, &to, get(&o, &from)?, true)?;
                } else {
                    delete_property(o.clone(), to, true)?;
                }
            }
            for (j, val) in args.iter().enumerate() {
                set_property(&o, &Value::Number(j as f64), val.clone(), true)?;
            }
        }
        set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number(new_len), true)?;
        Ok(Value::Number(new_len))
    }).with_builtin_signature("unshift", 1));

    p.insert_hidden(js("splice"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let actual_start = if args.is_empty() { 0 } else { rel_index(&args[0], len)? };
        let (insert_items, actual_delete) = if args.is_empty() {
            (&[][..], 0)
        } else if args.len() == 1 {
            (&[][..], len - actual_start)
        } else {
            let dc = to_number(&args[1])?.trunc();
            let dc = if dc.is_nan() || dc <= 0.0 { 0 } else { (dc as usize).min(len - actual_start) };
            (&args[2..], dc)
        };
        let item_count = insert_items.len();
        if (len as u64).saturating_add(item_count as u64).saturating_sub(actual_delete as u64) > 9_007_199_254_740_991 {
            return Err(JsError::Thrown(Value::error("TypeError", "Invalid array length")));
        }
        let removed = array_species_create(&o, actual_delete)?;
        let mut cursor = actual_start as u64;
        while let Some(index) = next_array_iteration_index(&o, cursor, (actual_start + actual_delete) as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                define_data_property_or_throw(&removed, index as usize - actual_start, get(&o, &key)?)?;
            }
        }
        set_property(&removed, &Value::static_text(LENGTH_KEY), Value::Number(actual_delete as f64), true)?;
        if item_count < actual_delete {
            for k in actual_start..(len - actual_delete) {
                let from = Value::Number((k + actual_delete) as f64);
                let to = Value::Number((k + item_count) as f64);
                if has_property(from.clone(), o.clone())?.truthy() {
                    set_property(&o, &to, get(&o, &from)?, true)?;
                } else {
                    delete_property(o.clone(), to, true)?;
                }
            }
            for k in (len - actual_delete + item_count)..len {
                delete_property(o.clone(), Value::Number(k as f64), true)?;
            }
        } else if item_count > actual_delete {
            for k in (actual_start..(len - actual_delete)).rev() {
                let from = Value::Number((k + actual_delete) as f64);
                let to = Value::Number((k + item_count) as f64);
                if has_property(from.clone(), o.clone())?.truthy() {
                    set_property(&o, &to, get(&o, &from)?, true)?;
                } else {
                    delete_property(o.clone(), to, true)?;
                }
            }
        }
        for (j, item) in insert_items.iter().enumerate() {
            set_property(&o, &Value::Number((actual_start + j) as f64), item.clone(), true)?;
        }
        set_property(&o, &Value::static_text(LENGTH_KEY), Value::Number((len - actual_delete + item_count) as f64), true)?;
        Ok(removed)
    }).with_builtin_signature("splice", 2));

    p.insert_hidden(js("copyWithin"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let mut to = rel_index(&argument(args, 0), len)? as isize;
        let mut from = rel_index(&argument(args, 1), len)? as isize;
        let fin = match args.get(2) {
            None | Some(Value::Undefined) => len,
            Some(v) => rel_index(v, len)?,
        } as isize;
        let mut count = (fin - from).min(len as isize - to);
        let dir: isize = if from < to && to < from + count {
            from += count - 1;
            to += count - 1;
            -1
        } else {
            1
        };
        while count > 0 {
            let fk = Value::Number(from as f64);
            let tk = Value::Number(to as f64);
            if has_property(fk.clone(), o.clone())?.truthy() {
                set_property(&o, &tk, get(&o, &fk)?, true)?;
            } else {
                delete_property(o.clone(), tk, true)?;
            }
            from += dir;
            to += dir;
            count -= 1;
        }
        Ok(o)
    }).with_builtin_signature("copyWithin", 2));

    p.insert_hidden(js("sort"), Value::compiled_function(false, |r, _, args| {
        let comparator = extras::array_sort_comparator(argument(args, 0))?;
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let mut items = Vec::new();
        let mut cursor = 0;
        while let Some(index) = next_array_iteration_index(&o, cursor, len as u64)? {
            cursor = index + 1;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() {
                items.push(get(&o, &key)?);
            }
        }
        extras::sort_array_items(&mut items, &comparator)?;
        for (i, v) in items.iter().enumerate() {
            set_property(&o, &Value::Number(i as f64), v.clone(), true)?;
        }
        if matches!(o, Value::Array(_)) && len - items.len() > MAX_DENSE_ARRAY_GAP {
            // Deleting absent own indices from a plain array has no effect.
            for key in collect_own_property_keys(&o, true)? {
                if let Value::Text(text) = &key
                    && index(text).is_some_and(|index| (items.len()..len).contains(&index))
                {
                    delete_property(o.clone(), key, true)?;
                }
            }
        } else {
            for i in items.len()..len {
                delete_property(o.clone(), Value::Number(i as f64), true)?;
            }
        }
        Ok(o)
    }).with_builtin_signature("sort", 1));

    p.insert_hidden(js("lastIndexOf"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        if len == 0 { return Ok(Value::Number(-1.0)); }
        let search = argument(args, 0);
        let mut end = match args.get(1) {
            None => len,
            Some(from) => {
                let n = to_number(from)?.trunc();
                if n.is_nan() { 1 }
                else if n < 0.0 { ((len as f64 + n) + 1.0).max(0.0) as usize }
                else { (n as usize).min(len - 1) + 1 }
            }
        };
        while let Some(index) = previous_array_iteration_index(&o, end, len > 1_000_000)? {
            end = index;
            let key = Value::Number(index as f64);
            if has_property(key.clone(), o.clone())?.truthy() && get(&o, &key)?.equals(&search) {
                return Ok(key);
            }
        }
        Ok(Value::Number(-1.0))
    }).with_builtin_signature("lastIndexOf", 1));

    p.insert_hidden(js("toReversed"), Value::compiled_function(false, |r, _, _| {
        let o = object_receiver(r)?;
        let len = array_like_len(&o)?;
        let mut out = Vec::with_capacity(len);
        for i in (0..len).rev() {
            out.push(get(&o, &Value::Number(i as f64))?);
        }
        Ok(Value::array(out))
    }).with_builtin_signature("toReversed", 0));

    p.insert_hidden(js("toSorted"), Value::compiled_function(false, |r, _, args| {
        let comparator = extras::array_sort_comparator(argument(args, 0))?;
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        check_array_result_length(len)?;
        let mut out = Vec::new();
        for i in 0..len {
            out.push(get(&o, &Value::Number(i as f64))?);
        }
        extras::sort_array_items(&mut out, &comparator)?;
        Ok(Value::array(out))
    }).with_builtin_signature("toSorted", 1));

    p.insert_hidden(js("toSpliced"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let actual_start = if args.is_empty() { 0 } else { rel_index(&args[0], len)? };
        let (insert_items, actual_delete) = if args.is_empty() {
            (&[][..], 0)
        } else if args.len() == 1 {
            (&[][..], len - actual_start)
        } else {
            let dc = to_number(&args[1])?.trunc();
            let dc = if dc.is_nan() || dc <= 0.0 { 0 } else { (dc as usize).min(len - actual_start) };
            (&args[2..], dc)
        };
        let new_len = len - actual_delete + insert_items.len();
        if new_len as u64 > 9_007_199_254_740_991 {
            return Err(JsError::Thrown(Value::error("TypeError", "spliced array is too long")));
        }
        check_array_result_length(new_len)?;
        let mut out = Vec::new();
        for i in 0..actual_start { out.push(get(&o, &Value::Number(i as f64))?); }
        out.extend_from_slice(insert_items);
        for i in (actual_start + actual_delete)..len { out.push(get(&o, &Value::Number(i as f64))?); }
        Ok(Value::array(out))
    }).with_builtin_signature("toSpliced", 2));

    p.insert_hidden(js("with"), Value::compiled_function(false, |r, _, args| {
        let o = object_receiver(r)?;
        let len = length_of_array_like(&o)?;
        let n = to_number(&argument(args, 0))?.trunc();
        let idx = if n.is_nan() { 0.0 } else if n < 0.0 { len as f64 + n } else { n };
        if idx < 0.0 || idx >= len as f64 {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid index in Array.prototype.with")));
        }
        let idx = idx as usize;
        check_array_result_length(len)?;
        let mut out = Vec::new();
        for i in 0..len {
            out.push(if i == idx { argument(args, 1) } else { get(&o, &Value::Number(i as f64))? });
        }
        Ok(Value::array(out))
    }).with_builtin_signature("with", 2));

    for (name, kind) in [("values", 0u8), ("keys", 1), ("entries", 2)] {
        p.insert_hidden(js(name), Value::compiled_function(false, move |r, _, _| {
            let o = object_receiver(r)?;
            if kind == 0 {
                return Ok(make_array_iterator(o));
            }
            let len = array_like_len(&o)?;
            let mut items = Vec::with_capacity(len);
            for i in 0..len {
                if kind == 1 {
                    items.push(Value::Number(i as f64));
                } else {
                    let v = get(&o, &Value::Number(i as f64))?;
                    items.push(Value::array(vec![Value::Number(i as f64), v]));
                }
            }
            Ok(make_array_iterator(Value::array(items)))
        }).with_builtin_signature(name, 0));
    }
}

fn install_string_statics(properties: &mut ObjectStorage) {
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    properties.insert_hidden(js("fromCharCode"), Value::compiled_function(false, |_, _, args| {
        let units = args.iter().map(|arg| Ok(to_u32(to_number(arg)?) as u16))
            .collect::<JsResult<Vec<_>>>()?;
        Ok(Value::text_vec(units))
    }).with_builtin_signature("fromCharCode", 1));

    properties.insert_hidden(js("fromCodePoint"), Value::compiled_function(false, |_, _, args| {
        let mut units = Vec::new();
        for arg in args {
            let point = to_number(arg)?;
            if !(0.0..=0x10FFFF as f64).contains(&point) || point.trunc() != point {
                return Err(JsError::Thrown(Value::error("RangeError", "Invalid code point")));
            }
            let point = point as u32;
            if point <= 0xFFFF {
                units.push(point as u16);
            } else {
                let offset = point - 0x10000;
                units.push(0xD800 | (offset >> 10) as u16);
                units.push(0xDC00 | (offset & 0x3FF) as u16);
            }
        }
        Ok(Value::text_vec(units))
    }).with_builtin_signature("fromCodePoint", 1));

    properties.insert_hidden(js("raw"), Value::compiled_function(false, |_, _, args| {
        let template = to_with_object(argument(args, 0))?;
        let raw = to_with_object(get(&template, &Value::static_text(RAW_KEY))?)?;
        let length = length_of_array_like(&raw)?;
        let mut units = Vec::new();
        for index in 0..length {
            let segment = get(&raw, &Value::Number(index as f64))?;
            units.extend(to_string(segment)?.primitive_text()?);
            if index + 1 < length && let Some(substitution) = args.get(index + 1) {
                units.extend(to_string(substitution.clone())?.primitive_text()?);
            }
        }
        Ok(Value::text_vec(units))
    }).with_builtin_signature("raw", 1));
}

fn normalize_utf16(input: &[u16], normalize: impl for<'a> Fn(&'a [u16]) -> std::borrow::Cow<'a, [u16]>) -> Vec<u16> {
    // Unpaired surrogates are preserved and separate normalization runs.
    let mut output = Vec::with_capacity(input.len());
    let mut start = 0;
    let mut index = 0;
    while index < input.len() {
        let unit = input[index];
        if matches!(unit, 0xd800..=0xdbff) && matches!(input.get(index + 1), Some(0xdc00..=0xdfff)) {
            index += 2;
            continue;
        }
        if matches!(unit, 0xd800..=0xdfff) {
            output.extend_from_slice(&normalize(&input[start..index]));
            output.push(unit);
            start = index + 1;
        }
        index += 1;
    }
    output.extend_from_slice(&normalize(&input[start..]));
    output
}

fn is_regexp(value: &Value) -> JsResult<bool> {
    if !value.is_object() {
        return Ok(false);
    }
    let matcher = get(value, &Value::Symbol(SYM_MATCH))?;
    Ok(if matches!(matcher, Value::Undefined) {
        matches!(value, Value::RegExp(_))
    } else {
        matcher.truthy()
    })
}

fn string_symbol_method(value: &Value, symbol: u64) -> JsResult<Option<Value>> {
    if !value.is_object() {
        return Ok(None);
    }
    let method = get(value, &Value::Symbol(symbol))?;
    if matches!(method, Value::Undefined | Value::Null) {
        return Ok(None);
    }
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "String protocol method is not callable")));
    }
    Ok(Some(method))
}

fn append_string_replacement(out: &mut Vec<u16>, replacement: &[u16], input: &[u16], start: usize, end: usize) {
    let mut units = replacement.iter().copied().peekable();
    while let Some(unit) = units.next() {
        if unit != u16::from(b'$') {
            out.push(unit);
            continue;
        }
        match units.peek().copied() {
            Some(0x24) => out.push(unit),
            Some(0x26) => out.extend_from_slice(&input[start..end]),
            Some(0x60) => out.extend_from_slice(&input[..start]),
            Some(0x27) => out.extend_from_slice(&input[end..]),
            _ => {
                out.push(unit);
                continue;
            }
        }
        units.next();
    }
}

fn append_case_mapped(result: &mut Vec<u16>, units: &[u16], uppercase: bool) {
    let text = String::from_utf16(units).expect("case mapping receives valid UTF-16");
    let mapped = if uppercase { text.to_uppercase() } else { text.to_lowercase() };
    result.extend(mapped.encode_utf16());
}

fn install_extra_string_methods(p: &mut ObjectStorage) {
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    let str_this = |r: Value| -> JsResult<Vec<u16>> {
        to_string(require_object_coercible(r)?)?.primitive_text()
    };

    for (name, len) in [("charCodeAt", 1u8), ("indexOf", 1), ("startsWith", 1), ("slice", 2), ("substring", 2), ("trim", 0)] {
        p.insert_hidden(js(name), Value::compiled_function(false, move |r, _, args| {
            let s = str_this(r)?;
            MethodCall::Intrinsic { receiver: Value::text(&s), name }.invoke(args.to_vec())
        }).with_builtin_signature(name, len));
    }

    p.insert_hidden(js("charAt"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let index = to_number(&argument(args, 0))?.trunc();
        let index = if index.is_nan() { 0.0 } else { index };
        if index < 0.0 || index >= s.len() as f64 {
            return Ok(Value::text(&[]));
        }
        Ok(Value::text(&[s[index as usize]]))
    }).with_builtin_signature("charAt", 1));

    p.insert_hidden(js("lastIndexOf"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let search = to_string(argument(args, 0))?.primitive_text()?;
        let position = to_number(&argument(args, 1))?;
        let position = if position.is_nan() { f64::INFINITY } else { position.trunc() };
        let start = position.clamp(0.0, s.len() as f64) as usize;
        if search.is_empty() {
            return Ok(Value::Number(start as f64));
        }
        let end = start.saturating_add(search.len()).min(s.len());
        let found = s[..end].windows(search.len()).rposition(|part| part == search);
        Ok(Value::Number(found.map_or(-1.0, |index| index as f64)))
    }).with_builtin_signature("lastIndexOf", 1));

    for (name, ends_with) in [("endsWith", true), ("includes", false)] {
        p.insert_hidden(js(name), Value::compiled_function(false, move |r, _, args| {
            let s = str_this(r)?;
            let search = argument(args, 0);
            if is_regexp(&search)? {
                return Err(JsError::Thrown(Value::error("TypeError", "Expected a non-RegExp search string")));
            }
            let search = to_string(search)?.primitive_text()?;
            let position = argument(args, 1);
            let position = if ends_with && matches!(position, Value::Undefined) {
                s.len()
            } else {
                to_number(&position)?.trunc().max(0.0).min(s.len() as f64) as usize
            };
            Ok(Value::Bool(if ends_with {
                s[..position].ends_with(&search)
            } else {
                search.is_empty() || s[position..].windows(search.len()).any(|part| part == search)
            }))
        }).with_builtin_signature(name, 1));
    }

    p.insert_hidden(js("at"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let n = to_number(&argument(args, 0))?.trunc();
        let k = if n.is_nan() { 0.0 } else if n < 0.0 { s.len() as f64 + n } else { n };
        if k < 0.0 || k >= s.len() as f64 {
            Ok(Value::Undefined)
        } else {
            Ok(Value::text(&[s[k as usize]]))
        }
    }).with_builtin_signature("at", 1));

    p.insert_hidden(js("codePointAt"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let pos = to_number(&argument(args, 0))?.trunc();
        let pos = if pos.is_nan() { 0.0 } else { pos };
        if pos < 0.0 || pos >= s.len() as f64 {
            return Ok(Value::Undefined);
        }
        let i = pos as usize;
        let first = s[i];
        if (0xD800..=0xDBFF).contains(&first) && i + 1 < s.len() {
            let second = s[i + 1];
            if (0xDC00..=0xDFFF).contains(&second) {
                let cp = ((first as u32 - 0xD800) << 10) + (second as u32 - 0xDC00) + 0x10000;
                return Ok(Value::Number(cp as f64));
            }
        }
        Ok(Value::Number(first as f64))
    }).with_builtin_signature("codePointAt", 1));

    p.insert_hidden(js("concat"), Value::compiled_function(false, move |r, _, args| {
        let mut s = str_this(r)?;
        for a in args {
            s.extend_from_slice(&to_string(a.clone())?.primitive_text()?);
        }
        Ok(Value::text(&s))
    }).with_builtin_signature("concat", 1));

    p.insert_hidden(js("repeat"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let n = to_number(&argument(args, 0))?.trunc();
        if n < 0.0 || n.is_infinite() {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid count value in String.prototype.repeat")));
        }
        let count = if n.is_nan() { 0 } else { n as usize };
        if s.is_empty() || count == 0 {
            return Ok(Value::text(&[]));
        }
        let mut out = Vec::with_capacity(s.len().saturating_mul(count));
        for _ in 0..count { out.extend_from_slice(&s); }
        Ok(Value::text(&out))
    }).with_builtin_signature("repeat", 1));

    for (name, uppercase) in [
        ("toLowerCase", false), ("toLocaleLowerCase", false),
        ("toUpperCase", true), ("toLocaleUpperCase", true),
    ] {
        p.insert_hidden(js(name), Value::compiled_function(false, move |r, _, _| {
            let units = str_this(r)?;
            let mut result = Vec::new();
            // Apply Unicode casing to runs of valid UTF-16, preserving lone surrogates.
            let mut start = 0;
            let mut end = 0;
            for decoded in char::decode_utf16(units.iter().copied()) {
                match decoded {
                    Ok(ch) => end += ch.len_utf16(),
                    Err(err) => {
                        append_case_mapped(&mut result, &units[start..end], uppercase);
                        result.push(err.unpaired_surrogate());
                        end += 1;
                        start = end;
                    }
                }
            }
            append_case_mapped(&mut result, &units[start..], uppercase);
            Ok(Value::text_vec(result))
        }).with_builtin_signature(name, 0));
    }

    p.insert_hidden(js("localeCompare"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let other = to_string(argument(args, 0))?.primitive_text()?;
        use icu_normalizer::ComposingNormalizerBorrowed;
        let normalize: for<'a> fn(&'a [u16]) -> std::borrow::Cow<'a, [u16]> =
            |input| ComposingNormalizerBorrowed::new_nfc().normalize_utf16(input);
        let result = match normalize_utf16(&s, normalize).cmp(&normalize_utf16(&other, normalize)) {
            std::cmp::Ordering::Less => -1.0,
            std::cmp::Ordering::Equal => 0.0,
            std::cmp::Ordering::Greater => 1.0,
        };
        Ok(Value::Number(result))
    }).with_builtin_signature("localeCompare", 1));

    let trim_start_fn = Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        let start = s.iter().position(|&c| !char::from_u32(u32::from(c)).is_some_and(is_js_whitespace)).unwrap_or(s.len());
        Ok(Value::text(&s[start..]))
    }).with_builtin_signature("trimStart", 0);
    p.insert_hidden(js("trimStart"), trim_start_fn.clone());
    p.insert_hidden(js("trimLeft"), trim_start_fn);

    let trim_end_fn = Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        let end = s.iter().rposition(|&c| !char::from_u32(u32::from(c)).is_some_and(is_js_whitespace)).map_or(0, |i| i + 1);
        Ok(Value::text(&s[..end]))
    }).with_builtin_signature("trimEnd", 0);
    p.insert_hidden(js("trimEnd"), trim_end_fn.clone());
    p.insert_hidden(js("trimRight"), trim_end_fn);

    for (name, is_start) in [("padStart", true), ("padEnd", false)] {
        p.insert_hidden(js(name), Value::compiled_function(false, move |r, _, args| {
            let s = str_this(r)?;
            let max_len = to_number(&argument(args, 0))?.trunc();
            if max_len.is_nan() || max_len <= s.len() as f64 {
                return Ok(Value::text(&s));
            }
            let max_len = max_len as usize;
            let fill = match args.get(1) {
                None | Some(Value::Undefined) => vec![32u16],
                Some(v) => to_string(v.clone())?.primitive_text()?,
            };
            if fill.is_empty() {
                return Ok(Value::text(&s));
            }
            let pad_len = max_len - s.len();
            let mut pad = Vec::with_capacity(pad_len);
            while pad.len() < pad_len {
                let take = (pad_len - pad.len()).min(fill.len());
                pad.extend_from_slice(&fill[..take]);
            }
            let mut out = Vec::with_capacity(max_len);
            if is_start {
                out.extend_from_slice(&pad);
                out.extend_from_slice(&s);
            } else {
                out.extend_from_slice(&s);
                out.extend_from_slice(&pad);
            }
            Ok(Value::text(&out))
        }).with_builtin_signature(name, 1));
    }

    p.insert_hidden(js("isWellFormed"), Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        Ok(Value::Bool(std::char::decode_utf16(s.iter().copied()).all(|c| c.is_ok())))
    }).with_builtin_signature("isWellFormed", 0));

    p.insert_hidden(js("toWellFormed"), Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        let mut out = Vec::with_capacity(s.len());
        for c in std::char::decode_utf16(s.iter().copied()) {
            let ch = c.unwrap_or('\u{FFFD}');
            let mut buf = [0u16; 2];
            out.extend_from_slice(ch.encode_utf16(&mut buf));
        }
        Ok(Value::text(&out))
    }).with_builtin_signature("toWellFormed", 0));

    p.insert_hidden(js("normalize"), Value::compiled_function(false, move |r, _, args| {
        use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

        let input = str_this(r)?;
        let form = match argument(args, 0) {
            Value::Undefined => "NFC".to_owned(),
            value => String::from_utf16_lossy(&to_string(value)?.primitive_text()?),
        };
        let normalize: for<'a> fn(&'a [u16]) -> std::borrow::Cow<'a, [u16]> = match form.as_str() {
            "NFC" => |input| ComposingNormalizerBorrowed::new_nfc().normalize_utf16(input),
            "NFKC" => |input| ComposingNormalizerBorrowed::new_nfkc().normalize_utf16(input),
            "NFD" => |input| DecomposingNormalizerBorrowed::new_nfd().normalize_utf16(input),
            "NFKD" => |input| DecomposingNormalizerBorrowed::new_nfkd().normalize_utf16(input),
            _ => return Err(JsError::Thrown(Value::error("RangeError", "Invalid Unicode normalization form"))),
        };
        Ok(Value::text_vec(normalize_utf16(&input, normalize)))
    }).with_builtin_signature("normalize", 0));

    p.insert_hidden(js("match"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let re_arg = argument(args, 0);
        if let Some(matcher) = string_symbol_method(&re_arg, SYM_MATCH)? {
            return matcher.call_with_receiver(re_arg, &[r]);
        }
        let s = to_string(r)?;
        let re = regexp::regexp_create(re_arg)?;
        let sym_match = get(&re, &Value::Symbol(SYM_MATCH))?;
        sym_match.call_with_receiver(re, &[s])
    }).with_builtin_signature("match", 1));

    p.insert_hidden(js("matchAll"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let re_arg = argument(args, 0);
        if is_regexp(&re_arg)? {
            let flags = get(&re_arg, &Value::text_vec("flags".encode_utf16().collect()))?;
            let flags = to_string(require_object_coercible(flags)?)?.primitive_text()?;
            if !flags.contains(&(b'g' as u16)) {
                return Err(JsError::Thrown(Value::error("TypeError", "String.prototype.matchAll called with a non-global RegExp argument")));
            }
        }
        if let Some(matcher) = string_symbol_method(&re_arg, SYM_MATCH_ALL)? {
            return matcher.call_with_receiver(re_arg, &[r]);
        }
        let s = to_string(r)?;
        let pattern = if matches!(re_arg, Value::Undefined) { re_arg } else { to_string(re_arg)? };
        let re = regexp::regexp_function().construct(&[pattern, Value::static_text(&[b'g' as u16])])?;
        let sym_ma = get(&re, &Value::Symbol(SYM_MATCH_ALL))?;
        sym_ma.call_with_receiver(re, &[s])
    }).with_builtin_signature("matchAll", 1));

    p.insert_hidden(js("split"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let sep = argument(args, 0);
        let limit_arg = argument(args, 1);
        if let Some(splitter) = string_symbol_method(&sep, SYM_SPLIT)? {
            return splitter.call_with_receiver(sep, &[r, limit_arg]);
        }
        let s = to_string(r)?.primitive_text()?;
        let lim = if matches!(limit_arg, Value::Undefined) {
            u32::MAX
        } else {
            to_u32(to_number(&limit_arg)?)
        } as usize;
        if matches!(sep, Value::Undefined) {
            return Ok(Value::array(if lim == 0 { Vec::new() } else { vec![Value::text(&s)] }));
        }
        let pat = to_string(sep)?.primitive_text()?;
        if lim == 0 {
            return Ok(Value::array(Vec::new()));
        }
        if pat.is_empty() {
            let parts: Vec<Value> = s.iter().take(lim).map(|u| Value::text(&[*u])).collect();
            return Ok(Value::array(parts));
        }
        let mut parts = Vec::new();
        let mut pos = 0usize;
        while parts.len() < lim && pos + pat.len() <= s.len() {
            if let Some(rel) = s[pos..].windows(pat.len()).position(|w| w == pat.as_slice()) {
                parts.push(Value::text(&s[pos..pos + rel]));
                pos += rel + pat.len();
            } else {
                break;
            }
        }
        if parts.len() < lim {
            parts.push(Value::text(&s[pos..]));
        }
        Ok(Value::array(parts))
    }).with_builtin_signature("split", 2));

    p.insert_hidden(js("replaceAll"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let search = argument(args, 0);
        let replace_val = argument(args, 1);
        if is_regexp(&search)? {
            let flags = get(&search, &Value::text_vec("flags".encode_utf16().collect()))?;
            let flags = to_string(require_object_coercible(flags)?)?.primitive_text()?;
            if !flags.contains(&(b'g' as u16)) {
                return Err(JsError::Thrown(Value::error("TypeError", "String.prototype.replaceAll called with a non-global RegExp argument")));
            }
        }
        if let Some(replacer) = string_symbol_method(&search, SYM_REPLACE)? {
            return replacer.call_with_receiver(search, &[r, replace_val]);
        }
        let input = to_string(r)?;
        let s = input.primitive_text()?;
        let search = to_string(search)?;
        let pat = search.primitive_text()?;
        let replacement = if replace_val.is_callable() {
            None
        } else {
            Some(to_string(replace_val.clone())?.primitive_text()?)
        };
        let mut out = Vec::new();
        let mut end = 0;
        let mut next = 0;
        while next <= s.len() {
            let start = if pat.is_empty() {
                next
            } else if let Some(offset) = s[next..].windows(pat.len()).position(|part| part == pat) {
                next + offset
            } else {
                break;
            };
            out.extend_from_slice(&s[end..start]);
            end = start + pat.len();
            if let Some(replacement) = &replacement {
                append_string_replacement(&mut out, replacement, &s, start, end);
            } else {
                let result = replace_val.clone().call(&[search.clone(), Value::Number(start as f64), input.clone()])?;
                out.extend(to_string(result)?.primitive_text()?);
            }
            next = start + pat.len().max(1);
        }
        out.extend_from_slice(&s[end..]);
        Ok(Value::text_vec(out))
    }).with_builtin_signature("replaceAll", 2));

    p.insert_hidden(js("search"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let re_arg = argument(args, 0);
        if let Some(searcher) = string_symbol_method(&re_arg, SYM_SEARCH)? {
            return searcher.call_with_receiver(re_arg, &[r]);
        }
        let s = to_string(r)?;
        let re = regexp::regexp_create(re_arg)?;
        let sym_search = get(&re, &Value::Symbol(SYM_SEARCH))?;
        sym_search.call_with_receiver(re, &[s])
    }).with_builtin_signature("search", 1));

    p.insert_hidden(js("replace"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let search = argument(args, 0);
        let replace_val = argument(args, 1);
        if let Some(replacer) = string_symbol_method(&search, SYM_REPLACE)? {
            return replacer.call_with_receiver(search, &[r, replace_val]);
        }
        let input = to_string(r)?;
        let s = input.primitive_text()?;
        let search = to_string(search)?;
        let pat = search.primitive_text()?;
        let replacement = if replace_val.is_callable() {
            None
        } else {
            Some(to_string(replace_val.clone())?.primitive_text()?)
        };
        let position = if pat.is_empty() { Some(0) } else { s.windows(pat.len()).position(|w| w == pat.as_slice()) };
        let Some(start) = position else { return Ok(input); };
        let end = start + pat.len();
        let mut out = s[..start].to_vec();
        if let Some(replacement) = &replacement {
            append_string_replacement(&mut out, replacement, &s, start, end);
        } else {
            let result = replace_val.call(&[search, Value::Number(start as f64), input])?;
            out.extend(to_string(result)?.primitive_text()?);
        }
        out.extend_from_slice(&s[end..]);
        Ok(Value::text_vec(out))
    }).with_builtin_signature("replace", 2));
}
