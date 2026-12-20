use crate::runtime::*;

use super::*;

thread_local! {
    pub static OBJECT_INTRINSICS: (ObjectHandle, Value) = {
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
}

pub const PROTOTYPE_KEY: &[u16] = &[112, 114, 111, 116, 111, 116, 121, 112, 101];
pub const MESSAGE_KEY: &[u16] = &[109, 101, 115, 115, 97, 103, 101];
pub const CAUSE_KEY: &[u16] = &[99, 97, 117, 115, 101];
pub const TOSTRING_KEY: &[u16] = &[116, 111, 83, 116, 114, 105, 110, 103];
pub const VALUE_KEY: &[u16] = &[118, 97, 108, 117, 101];
pub const VALUE_OF_KEY: &[u16] = &[118, 97, 108, 117, 101, 79, 102];
pub const JOIN_KEY: &[u16] = &[106, 111, 105, 110];
pub const NAME_KEY: &[u16] = &[110, 97, 109, 101];
pub const RAW_KEY: &[u16] = &[114, 97, 119];
pub const STACK_KEY: &[u16] = &[115, 116, 97, 99, 107];
pub const LENGTH_KEY: &[u16] = &[108, 101, 110, 103, 116, 104];
pub const CONSTRUCTOR_KEY: &[u16] = &[99, 111, 110, 115, 116, 114, 117, 99, 116, 111, 114];


#[derive(Clone, Default)]
pub struct FxBuildHasher;

impl BuildHasher for FxBuildHasher {
    type Hasher = FxHasher;
    #[inline]
    fn build_hasher(&self) -> FxHasher {
        FxHasher::default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PropertyAttributes {
    pub writable: bool,
    pub enumerable: bool,
    pub configurable: bool,
}

impl Default for PropertyAttributes {
    fn default() -> Self {
        Self { writable: true, enumerable: true, configurable: true }
    }
}

#[derive(Default)]
pub struct SymbolStorage {
    pub values: HashMap<u64, Value, FxBuildHasher>,
    pub insertion_order: Vec<u64>,
    pub attributes: HashMap<u64, PropertyAttributes, FxBuildHasher>,
    pub accessors: HashMap<u64, Accessor, FxBuildHasher>,
}

impl SymbolStorage {
    pub fn get(&self, key: u64) -> Option<&Value> {
        self.values.get(&key)
    }

    pub fn insert(&mut self, key: u64, value: Value) {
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

    pub fn attributes(&self, key: u64) -> PropertyAttributes {
        self.attributes.get(&key).copied().unwrap_or_default()
    }

    pub fn set_attributes(&mut self, key: u64, attributes: PropertyAttributes) {
        if attributes == PropertyAttributes::default() {
            self.attributes.remove(&key);
        } else {
            self.attributes.insert(key, attributes);
        }
    }

    pub fn define_data(&mut self, key: u64, value: Value, attributes: PropertyAttributes) {
        self.accessors.remove(&key);
        self.set_attributes(key, attributes);
        self.insert(key, value);
    }

    pub fn define_accessor(&mut self, key: u64, accessor: Accessor, attributes: PropertyAttributes) {
        self.accessors.insert(key, accessor);
        self.set_attributes(key, attributes);
        self.insert(key, Value::Undefined);
    }

    pub fn accessor(&self, key: u64) -> Option<&Accessor> {
        self.accessors.get(&key)
    }

    pub fn delete(&mut self, key: u64) -> bool {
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
    pub values: HashMap<JsText, Value, FxBuildHasher>,
    pub insertion_order: Vec<JsText>,
    pub attributes: Option<Box<HashMap<JsText, PropertyAttributes, FxBuildHasher>>>,
    pub accessors: Option<Box<HashMap<JsText, Accessor, FxBuildHasher>>>,
    pub symbols: Option<Box<SymbolStorage>>,
    pub private_fields: Option<Box<HashMap<u64, (Value, bool), FxBuildHasher>>>,
    pub private_accessors: Option<Box<HashMap<u64, (Option<Value>, Option<Value>), FxBuildHasher>>>,
    pub global_bindings: HashMap<JsText, Binding, FxBuildHasher>,
    pub prototype: Option<Value>,
    pub boxed_primitive: Option<Value>,
    pub error_stack: Option<JsText>,
    pub raw_json: Option<Box<JsText>>,
    pub wrapped_iterator: Option<Box<IteratorRecord>>,
    pub iterator_helper: Option<Rc<extras::IteratorHelper>>,
    pub disposable_stack: Option<Box<extras::DisposableStackState>>,
    pub generator_step: Option<(bool, generator::GeneratorStep)>,
    pub non_extensible: bool,
    pub is_arguments: bool,
    pub mapped_arguments: Option<Box<HashMap<JsText, Binding, FxBuildHasher>>>,
}

pub type ObjectHandle = Rc<RefCell<ObjectStorage>>;



mod keys;
mod operations;
mod storage;

pub use keys::*;
pub use operations::*;
pub use storage::*;
