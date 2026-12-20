use crate::runtime::*;

#[derive(Clone)]
pub struct Accessor {
    pub getter: Value,
    pub setter: Value,
}

pub struct OwnProperty {
    pub value: Value,
    pub accessor: Option<Accessor>,
    pub writable: bool,
    pub enumerable: bool,
    pub configurable: bool,
}

impl OwnProperty {
    pub fn new(value: Value, writable: bool, enumerable: bool, configurable: bool) -> Self {
        Self { value, accessor: None, writable, enumerable, configurable }
    }

    pub fn into_object(self) -> Value {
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

pub fn stored_property(storage: &ObjectStorage, key: &[u16]) -> JsResult<Option<OwnProperty>> {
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

pub fn string_data_property(text: &JsText, key: &[u16]) -> Option<OwnProperty> {
    if length_key(key) {
        return Some(OwnProperty::new(Value::Number(text.len() as f64), false, false, false));
    }
    index(key).and_then(|index| text.get(index))
        .map(|unit| OwnProperty::new(Value::text(&[*unit]), false, true, false))
}

pub fn stored_symbol_property(storage: &ObjectStorage, id: u64) -> Option<OwnProperty> {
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

pub fn own_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    own_property_key(target, PropKey::Text(key))
}

pub fn own_property_key(target: &Value, key: PropKey<'_>) -> JsResult<Option<OwnProperty>> {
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
        PropKey::Text(key) => own_property_text_key(target, key),
    }
}

fn own_property_text_key(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    match target {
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
        }
}

pub fn get_own_property_descriptor(target: Value, key: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let key = property_key(key)?;
    Ok(own_property_key(&target, key.as_ref())?.map_or(Value::Undefined, OwnProperty::into_object))
}

pub fn property_is_protected(target: &Value, current: Option<&OwnProperty>) -> JsResult<bool> {
    match current {
        Some(property) => Ok(!property.configurable || !is_extensible(target)?),
        None => Ok(false),
    }
}

pub fn descriptor_compatible(current: &OwnProperty, next: &OwnProperty) -> bool {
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

pub fn proxy_descriptor_compatible(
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
pub struct PropertyUpdate {
    pub value: Option<Value>,
    pub getter: Option<Value>,
    pub setter: Option<Value>,
    pub writable: Option<bool>,
    pub enumerable: Option<bool>,
    pub configurable: Option<bool>,
}

impl PropertyUpdate {
    pub fn read(descriptor: Value) -> JsResult<Self> {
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

    pub fn to_object(&self) -> Value {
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

    pub fn complete(self, current: Option<&OwnProperty>) -> OwnProperty {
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


