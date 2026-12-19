use super::*;

thread_local! {
    pub(super) static SYMBOL_REGISTRY: RefCell<SymbolRegistry> = RefCell::new(SymbolRegistry::default());
    pub(super) static SYMBOL_INTRINSICS: (ObjectHandle, Value) = {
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
}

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
pub(super) const FIRST_DYNAMIC_SYMBOL: u64 = 16;

#[derive(Clone, Copy)]
pub(super) enum PropKey<'a> {
    Text(&'a [u16]),
    Symbol(u64),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum OwnedPropKey {
    Text(JsText),
    Symbol(u64),
}

impl OwnedPropKey {
    pub(super) fn as_ref(&self) -> PropKey<'_> {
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

pub(super) fn is_registered_symbol(id: u64) -> bool {
    SYMBOL_REGISTRY.with(|registry| registry.borrow().global_key.contains_key(&id))
}

pub(super) struct SymbolRegistry {
    pub(super) descriptions: HashMap<u64, JsText, FxBuildHasher>,
    pub(super) global_for: HashMap<JsText, u64, FxBuildHasher>,
    pub(super) global_key: HashMap<u64, JsText, FxBuildHasher>,
    pub(super) next_id: u64,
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

pub(super) fn new_symbol(description: Option<JsText>) -> u64 {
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

pub(super) fn symbol_description(id: u64) -> Option<JsText> {
    SYMBOL_REGISTRY.with(|registry| registry.borrow().descriptions.get(&id).cloned())
}

pub(super) fn symbol_descriptive_string(id: u64) -> Vec<u16> {
    let mut out: Vec<u16> = "Symbol(".encode_utf16().collect();
    if let Some(desc) = symbol_description(id) {
        out.extend_from_slice(&desc);
    }
    out.push(b')' as u16);
    out
}

pub(super) fn this_symbol_value(value: &Value) -> JsResult<u64> {
    match value {
        Value::Symbol(id) => Ok(*id),
        Value::Object(object) => match object.borrow().boxed_primitive {
            Some(Value::Symbol(id)) => Ok(id),
            _ => Err(JsError::Thrown(Value::error("TypeError", "Symbol.prototype method requires a Symbol"))),
        },
        _ => Err(JsError::Thrown(Value::error("TypeError", "Symbol.prototype method requires a Symbol"))),
    }
}


pub fn symbol_function() -> Value {
    SYMBOL_INTRINSICS.with(|(_, constructor)| constructor.clone())
}

