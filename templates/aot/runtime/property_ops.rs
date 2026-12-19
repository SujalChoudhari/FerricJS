use super::*;

pub(super) fn index(key: &[u16]) -> Option<usize> {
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
pub(super) fn canonical_numeric_index(key: &[u16]) -> Option<f64> {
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

pub(super) fn typed_array_index<'a>(target: &'a Value, key: PropKey<'_>) -> Option<(&'a TypedArrayHandle, f64)> {
    match (target, key) {
        (Value::TypedArray(array), PropKey::Text(key)) => Some((array, canonical_numeric_index(key)?)),
        _ => None,
    }
}

pub(super) fn length_key(key: &[u16]) -> bool {
    key == LENGTH_KEY
}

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

pub(super) fn lookup_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    lookup_property_key(target, PropKey::Text(key))
}

pub(super) fn lookup_property_key(target: &Value, key: PropKey<'_>) -> JsResult<Option<OwnProperty>> {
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

pub(super) fn lookup_prototype(target: &Value) -> JsResult<Value> {
    get_prototype_of(target.clone())
}


#[derive(Clone)]
pub(super) struct Accessor {
    pub(super) getter: Value,
    pub(super) setter: Value,
}

pub(super) struct OwnProperty {
    pub(super) value: Value,
    pub(super) accessor: Option<Accessor>,
    pub(super) writable: bool,
    pub(super) enumerable: bool,
    pub(super) configurable: bool,
}

impl OwnProperty {
    pub(super) fn new(value: Value, writable: bool, enumerable: bool, configurable: bool) -> Self {
        Self { value, accessor: None, writable, enumerable, configurable }
    }

    pub(super) fn into_object(self) -> Value {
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

pub(super) fn stored_property(storage: &ObjectStorage, key: &[u16]) -> JsResult<Option<OwnProperty>> {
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

pub(super) fn string_data_property(text: &JsText, key: &[u16]) -> Option<OwnProperty> {
    if length_key(key) {
        return Some(OwnProperty::new(Value::Number(text.len() as f64), false, false, false));
    }
    index(key).and_then(|index| text.get(index))
        .map(|unit| OwnProperty::new(Value::text(&[*unit]), false, true, false))
}

pub(super) fn stored_symbol_property(storage: &ObjectStorage, id: u64) -> Option<OwnProperty> {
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

pub(super) fn own_property(target: &Value, key: &[u16]) -> JsResult<Option<OwnProperty>> {
    own_property_key(target, PropKey::Text(key))
}

pub(super) fn own_property_key(target: &Value, key: PropKey<'_>) -> JsResult<Option<OwnProperty>> {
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

pub(super) fn get_own_property_descriptor(target: Value, key: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let key = property_key(key)?;
    Ok(own_property_key(&target, key.as_ref())?.map_or(Value::Undefined, OwnProperty::into_object))
}

pub(super) fn property_is_protected(target: &Value, current: Option<&OwnProperty>) -> JsResult<bool> {
    match current {
        Some(property) => Ok(!property.configurable || !is_extensible(target)?),
        None => Ok(false),
    }
}

pub(super) fn descriptor_compatible(current: &OwnProperty, next: &OwnProperty) -> bool {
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

pub(super) fn proxy_descriptor_compatible(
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
pub(super) struct PropertyUpdate {
    pub(super) value: Option<Value>,
    pub(super) getter: Option<Value>,
    pub(super) setter: Option<Value>,
    pub(super) writable: Option<bool>,
    pub(super) enumerable: Option<bool>,
    pub(super) configurable: Option<bool>,
}

impl PropertyUpdate {
    pub(super) fn read(descriptor: Value) -> JsResult<Self> {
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

    pub(super) fn to_object(&self) -> Value {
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

    pub(super) fn complete(self, current: Option<&OwnProperty>) -> OwnProperty {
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


pub(super) fn define_property(target: Value, key: Value, descriptor: Value) -> JsResult<Value> {
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "property target must be an object")));
    }
    let key = property_key(key)?;
    let update = PropertyUpdate::read(descriptor)?;
    apply_property_update(&target, key, update)?;
    Ok(target)
}

pub(super) fn define_data_property_or_throw(target: &Value, index: usize, value: Value) -> JsResult<()> {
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

pub(super) fn create_data_property_or_throw(target: &Value, key: OwnedPropKey, value: Value) -> JsResult<()> {
    apply_property_update(target, key, PropertyUpdate {
        value: Some(value),
        writable: Some(true),
        enumerable: Some(true),
        configurable: Some(true),
        ..Default::default()
    })
}

pub(super) fn apply_property_update(target: &Value, key: OwnedPropKey, update: PropertyUpdate) -> JsResult<()> {
    if !try_apply_property_update(target, key, update)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot define property")));
    }
    Ok(())
}

pub(super) fn try_apply_property_update(target: &Value, key: OwnedPropKey, update: PropertyUpdate) -> JsResult<bool> {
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

pub(super) fn set_property_with_receiver(target: &Value, key: &Value, value: Value, receiver: &Value, strict: bool) -> JsResult<Value> {
    let key = property_key(key.clone())?;
    set_property_key_with_receiver(target, key, value, receiver, strict)
}

pub(super) fn set_typed_array_index(target: &Value, key: PropKey<'_>, value: &Value, receiver: &Value) -> JsResult<Option<bool>> {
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

pub(super) fn reflect_set(target: &Value, key: OwnedPropKey, value: Value, receiver: &Value) -> JsResult<Value> {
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

pub(super) fn reject_property_write(value: Value, strict: bool) -> JsResult<Value> {
    if strict {
        Err(JsError::Thrown(Value::error("TypeError", "property is read-only")))
    } else {
        Ok(value)
    }
}

pub(super) fn reject_property_addition(value: Value, strict: bool) -> JsResult<Value> {
    if strict {
        Err(JsError::Thrown(Value::error("TypeError", "cannot add a property to a non-extensible object")))
    } else {
        Ok(value)
    }
}

