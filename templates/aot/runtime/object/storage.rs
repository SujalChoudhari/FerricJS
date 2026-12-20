use crate::runtime::*;

impl ObjectStorage {
    pub fn set_to_string_tag(&mut self, tag: &str) {
        self.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec(tag.encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
    }

    pub fn get(&self, key: &[u16]) -> Option<&Value> {
        self.values.get(key)
    }

    pub fn insert(&mut self, key: JsText, value: Value) {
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

    pub fn attributes(&self, key: &[u16]) -> PropertyAttributes {
        self.attributes.as_ref().and_then(|attributes| attributes.get(key)).copied().unwrap_or_default()
    }

    pub fn set_attributes(&mut self, key: JsText, attributes: PropertyAttributes) {
        if attributes == PropertyAttributes::default() {
            if let Some(existing) = &mut self.attributes {
                existing.remove(key.as_ref());
            }
        } else {
            self.attributes.get_or_insert_with(Default::default).insert(key, attributes);
        }
    }

    pub fn define_data(&mut self, key: JsText, value: Value, attributes: PropertyAttributes) {
        if let Some(accessors) = &mut self.accessors {
            accessors.remove(key.as_ref());
        }
        self.set_attributes(key.clone(), attributes);
        self.insert(key, value);
    }

    pub fn define_accessor(&mut self, key: JsText, accessor: Accessor, attributes: PropertyAttributes) {
        self.accessors.get_or_insert_with(Default::default).insert(key.clone(), accessor);
        self.set_attributes(key.clone(), attributes);
        self.insert(key, Value::Undefined);
    }

    pub fn accessor(&self, key: &[u16]) -> Option<&Accessor> {
        self.accessors.as_ref()?.get(key)
    }

    pub fn insert_hidden(&mut self, key: JsText, value: Value) {
        self.define_data(key, value, PropertyAttributes { enumerable: false, ..PropertyAttributes::default() });
    }

    pub fn insert_read_only(&mut self, key: JsText, value: Value) {
        self.define_data(key, value, PropertyAttributes {
            writable: false, enumerable: false, configurable: true,
        });
    }

    pub fn is_read_only(&self, key: &[u16]) -> bool {
        !self.attributes(key).writable
    }

    pub fn delete(&mut self, key: &[u16]) -> bool {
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

    pub fn boxed_string_key(&self, key: &[u16]) -> bool {
        match &self.boxed_primitive {
            Some(Value::Text(text)) => length_key(key) || index(key).is_some_and(|index| index < text.len()),
            _ => false,
        }
    }

    pub fn keys(&self, include_hidden: bool) -> Vec<Value> {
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

    pub fn symbol_keys(&self, include_hidden: bool) -> Vec<u64> {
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


#[derive(Default)]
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

pub fn object_to_string(value: &Value) -> JsResult<Value> {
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

pub fn define_legacy_accessor(receiver: Value, args: &[Value], getter: bool) -> JsResult<Value> {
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

pub fn lookup_legacy_accessor(receiver: Value, key: Value, getter: bool) -> JsResult<Value> {
    let object = object_receiver(receiver)?;
    let key = property_key(key)?;
    Ok(lookup_property_key(&object, key.as_ref())?
        .and_then(|property| property.accessor)
        .map_or(Value::Undefined, |accessor| if getter { accessor.getter } else { accessor.setter }))
}


