use super::*;

thread_local! {
    pub(super) static OBJECT_INTRINSICS: (ObjectHandle, Value) = {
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

pub(super) const PROTOTYPE_KEY: &[u16] = &[112, 114, 111, 116, 111, 116, 121, 112, 101];
pub(super) const MESSAGE_KEY: &[u16] = &[109, 101, 115, 115, 97, 103, 101];
pub(super) const CAUSE_KEY: &[u16] = &[99, 97, 117, 115, 101];
pub(super) const TOSTRING_KEY: &[u16] = &[116, 111, 83, 116, 114, 105, 110, 103];
pub(super) const VALUE_KEY: &[u16] = &[118, 97, 108, 117, 101];
pub(super) const VALUE_OF_KEY: &[u16] = &[118, 97, 108, 117, 101, 79, 102];
pub(super) const JOIN_KEY: &[u16] = &[106, 111, 105, 110];
pub(super) const NAME_KEY: &[u16] = &[110, 97, 109, 101];
pub(super) const RAW_KEY: &[u16] = &[114, 97, 119];
pub(super) const STACK_KEY: &[u16] = &[115, 116, 97, 99, 107];
pub(super) const LENGTH_KEY: &[u16] = &[108, 101, 110, 103, 116, 104];
pub(super) const CONSTRUCTOR_KEY: &[u16] = &[99, 111, 110, 115, 116, 114, 117, 99, 116, 111, 114];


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
pub(super) struct PropertyAttributes {
    pub(super) writable: bool,
    pub(super) enumerable: bool,
    pub(super) configurable: bool,
}

impl Default for PropertyAttributes {
    fn default() -> Self {
        Self { writable: true, enumerable: true, configurable: true }
    }
}

#[derive(Default)]
pub(super) struct SymbolStorage {
    pub(super) values: HashMap<u64, Value, FxBuildHasher>,
    pub(super) insertion_order: Vec<u64>,
    pub(super) attributes: HashMap<u64, PropertyAttributes, FxBuildHasher>,
    pub(super) accessors: HashMap<u64, Accessor, FxBuildHasher>,
}

impl SymbolStorage {
    pub(super) fn get(&self, key: u64) -> Option<&Value> {
        self.values.get(&key)
    }

    pub(super) fn insert(&mut self, key: u64, value: Value) {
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

    pub(super) fn attributes(&self, key: u64) -> PropertyAttributes {
        self.attributes.get(&key).copied().unwrap_or_default()
    }

    pub(super) fn set_attributes(&mut self, key: u64, attributes: PropertyAttributes) {
        if attributes == PropertyAttributes::default() {
            self.attributes.remove(&key);
        } else {
            self.attributes.insert(key, attributes);
        }
    }

    pub(super) fn define_data(&mut self, key: u64, value: Value, attributes: PropertyAttributes) {
        self.accessors.remove(&key);
        self.set_attributes(key, attributes);
        self.insert(key, value);
    }

    pub(super) fn define_accessor(&mut self, key: u64, accessor: Accessor, attributes: PropertyAttributes) {
        self.accessors.insert(key, accessor);
        self.set_attributes(key, attributes);
        self.insert(key, Value::Undefined);
    }

    pub(super) fn accessor(&self, key: u64) -> Option<&Accessor> {
        self.accessors.get(&key)
    }

    pub(super) fn delete(&mut self, key: u64) -> bool {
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
    pub(super) values: HashMap<JsText, Value, FxBuildHasher>,
    pub(super) insertion_order: Vec<JsText>,
    pub(super) attributes: Option<Box<HashMap<JsText, PropertyAttributes, FxBuildHasher>>>,
    pub(super) accessors: Option<Box<HashMap<JsText, Accessor, FxBuildHasher>>>,
    pub(super) symbols: Option<Box<SymbolStorage>>,
    pub(super) private_fields: Option<Box<HashMap<u64, (Value, bool), FxBuildHasher>>>,
    pub(super) private_accessors: Option<Box<HashMap<u64, (Option<Value>, Option<Value>), FxBuildHasher>>>,
    pub(super) global_bindings: HashMap<JsText, Binding, FxBuildHasher>,
    pub(super) prototype: Option<Value>,
    pub(super) boxed_primitive: Option<Value>,
    pub(super) error_stack: Option<JsText>,
    pub(super) raw_json: Option<Box<JsText>>,
    pub(super) wrapped_iterator: Option<Box<IteratorRecord>>,
    pub(super) iterator_helper: Option<Rc<extras::IteratorHelper>>,
    pub(super) disposable_stack: Option<Box<extras::DisposableStackState>>,
    pub(super) generator_step: Option<(bool, generator::GeneratorStep)>,
    pub(super) non_extensible: bool,
    pub(super) is_arguments: bool,
    pub(super) mapped_arguments: Option<Box<HashMap<JsText, Binding, FxBuildHasher>>>,
}

pub(super) type ObjectHandle = Rc<RefCell<ObjectStorage>>;


impl ObjectStorage {
    pub(super) fn set_to_string_tag(&mut self, tag: &str) {
        self.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec(tag.encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
    }

    pub(super) fn get(&self, key: &[u16]) -> Option<&Value> {
        self.values.get(key)
    }

    pub(super) fn insert(&mut self, key: JsText, value: Value) {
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

    pub(super) fn attributes(&self, key: &[u16]) -> PropertyAttributes {
        self.attributes.as_ref().and_then(|attributes| attributes.get(key)).copied().unwrap_or_default()
    }

    pub(super) fn set_attributes(&mut self, key: JsText, attributes: PropertyAttributes) {
        if attributes == PropertyAttributes::default() {
            if let Some(existing) = &mut self.attributes {
                existing.remove(key.as_ref());
            }
        } else {
            self.attributes.get_or_insert_with(Default::default).insert(key, attributes);
        }
    }

    pub(super) fn define_data(&mut self, key: JsText, value: Value, attributes: PropertyAttributes) {
        if let Some(accessors) = &mut self.accessors {
            accessors.remove(key.as_ref());
        }
        self.set_attributes(key.clone(), attributes);
        self.insert(key, value);
    }

    pub(super) fn define_accessor(&mut self, key: JsText, accessor: Accessor, attributes: PropertyAttributes) {
        self.accessors.get_or_insert_with(Default::default).insert(key.clone(), accessor);
        self.set_attributes(key.clone(), attributes);
        self.insert(key, Value::Undefined);
    }

    pub(super) fn accessor(&self, key: &[u16]) -> Option<&Accessor> {
        self.accessors.as_ref()?.get(key)
    }

    pub(super) fn insert_hidden(&mut self, key: JsText, value: Value) {
        self.define_data(key, value, PropertyAttributes { enumerable: false, ..PropertyAttributes::default() });
    }

    pub(super) fn insert_read_only(&mut self, key: JsText, value: Value) {
        self.define_data(key, value, PropertyAttributes {
            writable: false, enumerable: false, configurable: true,
        });
    }

    pub(super) fn is_read_only(&self, key: &[u16]) -> bool {
        !self.attributes(key).writable
    }

    pub(super) fn delete(&mut self, key: &[u16]) -> bool {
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

    pub(super) fn boxed_string_key(&self, key: &[u16]) -> bool {
        match &self.boxed_primitive {
            Some(Value::Text(text)) => length_key(key) || index(key).is_some_and(|index| index < text.len()),
            _ => false,
        }
    }

    pub(super) fn keys(&self, include_hidden: bool) -> Vec<Value> {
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

    pub(super) fn symbol_keys(&self, include_hidden: bool) -> Vec<u64> {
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

pub(super) fn object_to_string(value: &Value) -> JsResult<Value> {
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

pub(super) fn define_legacy_accessor(receiver: Value, args: &[Value], getter: bool) -> JsResult<Value> {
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

pub(super) fn lookup_legacy_accessor(receiver: Value, key: Value, getter: bool) -> JsResult<Value> {
    let object = object_receiver(receiver)?;
    let key = property_key(key)?;
    Ok(lookup_property_key(&object, key.as_ref())?
        .and_then(|property| property.accessor)
        .map_or(Value::Undefined, |accessor| if getter { accessor.getter } else { accessor.setter }))
}


pub fn object_prototype() -> Value {
    OBJECT_INTRINSICS.with(|(prototype, _)| Value::Object(prototype.clone()))
}

pub fn object_function() -> Value {
    OBJECT_INTRINSICS.with(|(_, constructor)| constructor.clone())
}

pub(super) fn make_object_constructor(prototype: &ObjectHandle) -> Value {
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

pub(super) fn argument(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or(Value::Undefined)
}

pub(super) fn ordinary_storage(target: &Value) -> Option<&RefCell<ObjectStorage>> {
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

pub(super) fn proxy_invariant_error(trap: &str) -> JsError {
    JsError::Thrown(Value::error("TypeError", format!("Proxy {trap} trap invariant violation")))
}

pub(super) fn prevent_extensions(target: Value) -> JsResult<Value> {
    if !try_prevent_extensions(&target)? {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot prevent extensions")));
    }
    Ok(target)
}

pub(super) fn try_prevent_extensions(target: &Value) -> JsResult<bool> {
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

pub(super) fn set_integrity_level(target: Value, frozen: bool) -> JsResult<Value> {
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

pub(super) fn test_integrity_level(target: Value, frozen: bool) -> JsResult<bool> {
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

pub(super) fn try_set_prototype_of(target: &Value, prototype: Option<Value>) -> JsResult<bool> {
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

pub(super) fn ordinary_has_instance(constructor: &Value, value: Value) -> JsResult<Value> {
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

pub(super) fn owns_key(target: &Value, key: &[u16]) -> JsResult<bool> {
    owns_prop_key(target, PropKey::Text(key))
}

pub(super) fn owns_prop_key(target: &Value, key: PropKey<'_>) -> JsResult<bool> {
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

pub fn object_keys(target: Value) -> JsResult<Value> {
    own_property_keys(target, false)
}

pub(super) fn own_property_keys(target: Value, include_hidden: bool) -> JsResult<Value> {
    let target = object_receiver(target)?;
    collect_own_property_keys(&target, include_hidden).map(Value::array)
}

pub(super) fn collect_own_property_keys(target: &Value, include_hidden: bool) -> JsResult<Vec<Value>> {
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

pub(super) fn collect_own_symbol_keys(target: &Value) -> JsResult<Vec<u64>> {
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

pub(super) fn collect_all_own_keys(target: &Value) -> JsResult<Vec<Value>> {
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

pub(super) fn own_symbol_keys(target: Value) -> JsResult<Value> {
    let target = object_receiver(target)?;
    let symbols = collect_own_symbol_keys(&target)?;
    Ok(Value::array(symbols.into_iter().map(Value::Symbol).collect()))
}

pub(super) fn object_from_entries(items: Value) -> JsResult<Value> {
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

pub(super) fn object_enumerate(target: Value, entries: bool) -> JsResult<Value> {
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

pub(super) fn object_assign(args: &[Value]) -> JsResult<Value> {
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

pub(super) fn define_properties(target: Value, descriptors: Value) -> JsResult<Value> {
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

pub(super) fn get_own_property_descriptors(target: Value) -> JsResult<Value> {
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
