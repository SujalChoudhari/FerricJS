use super::*;

thread_local! {
    pub(super) static ARRAY_CONSTRUCTOR: Value = make_array_constructor();
    pub(super) static ARRAY_PROTOTYPE: ObjectHandle = {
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
    pub(super) static ARRAY_TO_STRING: Value = Value::compiled_function(false, |receiver, _, _| {
        let receiver = object_receiver(receiver)?;
        let join = get(&receiver, &Value::static_text(JOIN_KEY))?;
        if join.is_callable() {
            join.call_with_receiver(receiver, &[])
        } else {
            object_to_string(&receiver)
        }
    }).with_builtin_signature("toString", 0);
    pub(super) static ARRAYS_JOINING: RefCell<Vec<ArrayHandle>> = const { RefCell::new(Vec::new()) };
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


#[derive(Clone)]
pub struct ArrayHandle(pub(super) Rc<ArrayData>);

pub struct ArrayData {
    pub(super) elements: RefCell<ArrayStorage>,
    // None uses the intrinsic Array prototype. An explicit null is stored as a value.
    pub(super) prototype: RefCell<Option<Value>>,
    pub(super) named: RefCell<Option<Box<ObjectStorage>>>,
    pub(super) indexed: RefCell<Option<Box<BTreeMap<usize, ElementMetadata>>>>,
    pub(super) length_read_only: Cell<bool>,
    pub(super) non_extensible: Cell<bool>,
    pub(super) sparse: RefCell<Option<Box<SparseElements>>>,
}

pub(super) struct SparseElements {
    pub(super) length: usize,
    pub(super) values: BTreeMap<usize, Value>,
}

pub(super) const MAX_DENSE_ARRAY_GAP: usize = 1024;

pub(super) struct ElementMetadata {
    pub(super) attributes: PropertyAttributes,
    pub(super) accessor: Option<Accessor>,
}

impl ArrayHandle {
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

pub(super) enum ArrayStorage {
    Packed(Vec<f64>),
    General(Vec<Value>),
}

impl ArrayStorage {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Packed(values) => values.len(),
            Self::General(values) => values.len(),
        }
    }

    pub(super) fn generalize(&mut self) -> &mut Vec<Value> {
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
pub(super) fn numeric_index(number: f64) -> Option<usize> {
    let idx = number as u32;
    if f64::from(idx) == number && idx < u32::MAX {
        Some(idx as usize)
    } else {
        None
    }
}

pub(super) fn array_length_number(value: &Value) -> JsResult<usize> {
    // Both conversions are observable and may mutate the array.
    let length = to_u32(to_number(value)?);
    if f64::from(length) != to_number(value)? {
        return Err(JsError::Thrown(Value::error("RangeError", "invalid array length")));
    }
    Ok(length as usize)
}

impl ArrayHandle {
    pub(super) fn new(storage: ArrayStorage) -> Self {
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

    pub(super) fn named(&self, key: &[u16]) -> Option<Value> {
        self.0.named.borrow().as_ref()?.get(key).cloned()
    }

    pub(super) fn has_indexed_metadata(&self) -> bool {
        self.0.indexed.borrow().is_some()
    }

    pub(super) fn is_sparse(&self) -> bool {
        self.0.sparse.borrow().is_some()
    }

    pub(super) fn set_named(&self, key: JsText, value: Value) {
        self.0.named.borrow_mut().get_or_insert_with(Default::default).insert(key, value);
    }

    pub(super) fn set_length(&self, value: &Value) -> JsResult<bool> {
        self.resize(array_length_number(value)?)
    }

    pub(super) fn resize(&self, requested: usize) -> JsResult<bool> {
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

    pub(super) fn define_index(&self, index: usize, next: OwnProperty, attributes: PropertyAttributes) -> JsResult<()> {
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

    pub(super) fn can_write_index(&self, index: usize) -> bool {
        !self.0.length_read_only.get() || index < self.len_int() as usize
    }

    pub(super) fn define_length(&self, update: PropertyUpdate) -> JsResult<bool> {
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

    pub(super) fn delete_index(&self, index: usize) -> bool {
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

    pub(super) fn named_method(&self, name: &str) -> Option<Value> {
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

    pub(super) fn number_element(value: Value) -> JsResult<Option<f64>> {
        match value {
            Value::Undefined => Ok(None),
            Value::Number(number) => Ok(Some(number)),
            _ => Err("expected numeric array element".into()),
        }
    }

    pub(super) fn own_element(&self, index: usize) -> Option<Value> {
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

    pub(super) fn set(&self, index: usize, value: Value) -> JsResult<Value> {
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

    pub(super) fn push(&self, args: &[Value]) -> Value {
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

    pub(super) fn pop(&self) -> Value {
        match &mut *self.0.elements.borrow_mut() {
            ArrayStorage::Packed(values) => values.pop().map(Value::Number),
            ArrayStorage::General(values) => values.pop(),
        }
        .unwrap_or(Value::Undefined)
        .materialize()
    }
}

#[inline]

pub fn array_prototype() -> Value {
    ARRAY_PROTOTYPE.with(|prototype| Value::Object(prototype.clone()))
}


pub(super) fn map_array_like(receiver: Value, args: &[Value]) -> JsResult<Value> {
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

pub(super) fn next_array_iteration_index(target: &Value, start: u64, end: u64) -> JsResult<Option<u64>> {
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
pub(super) fn previous_array_iteration_index(target: &Value, end: usize, sparse_scan: bool) -> JsResult<Option<usize>> {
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

pub(super) fn array_like_index(key: &[u16]) -> Option<usize> {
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


pub(super) fn array_join(receiver: Value, separator: Value) -> JsResult<Value> {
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

pub(super) fn join_elements(receiver: &Value, length: u64, separator: &[u16]) -> JsResult<Value> {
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

pub(super) fn array_builtin(receiver: Value, method: &str, args: &[Value]) -> JsResult<Value> {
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

pub(super) fn array_has_indexed_prototype(target: &Value) -> JsResult<bool> {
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

pub(super) fn array_property_method(target: Value, method: &str, args: &[Value]) -> JsResult<Value> {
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

pub fn array_new(args: Vec<Value>) -> JsResult<Value> {
    if let [Value::Number(n)] = args.as_slice() {
        let length = array_length_number(&Value::Number(*n))?;
        let array = ArrayHandle::packed(Vec::new());
        array.resize(length)?;
        return Ok(Value::Array(array));
    }
    Ok(Value::array(args))
}


#[derive(Clone, Copy)]
pub(super) enum ArrayIterationKind {
    Value,
    Key,
    Entry,
}

pub(super) fn make_array_iterator(target: Value) -> Value {
    make_array_iterator_with_kind(target, ArrayIterationKind::Value)
}

pub(super) fn make_array_iterator_with_kind(target: Value, kind: ArrayIterationKind) -> Value {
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


pub fn array_function() -> Value {
    ARRAY_CONSTRUCTOR.with(Clone::clone)
}


pub(super) fn is_array(value: &Value) -> JsResult<bool> {
    match value {
        Value::Array(_) => Ok(true),
        Value::Proxy(proxy) => is_array(&proxy.parts()?.0),
        _ => Ok(false),
    }
}

pub(super) fn array_species_create(original: &Value, length: usize) -> JsResult<Value> {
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

pub(super) fn make_array_constructor() -> Value {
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


pub(super) fn array_like_len(receiver: &Value) -> JsResult<usize> {
    Ok(length_of_array_like(receiver)?.min(u32::MAX as usize))
}

pub(super) const MAX_ARRAY_LIKE_LENGTH: u64 = 9_007_199_254_740_991;

pub(super) fn checked_array_like_growth(length: usize, count: usize) -> JsResult<usize> {
    length.checked_add(count)
        .filter(|&length| length as u64 <= MAX_ARRAY_LIKE_LENGTH)
        .ok_or_else(|| JsError::Thrown(Value::error("TypeError", "Invalid array length")))
}

pub(super) fn length_of_array_like(receiver: &Value) -> JsResult<usize> {
    to_length(&get(receiver, &Value::static_text(LENGTH_KEY))?)
}

pub(super) fn rel_index(raw: &Value, len: usize) -> JsResult<usize> {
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

pub(super) fn flatten_into_array(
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

pub(super) fn check_array_result_length(length: usize) -> JsResult<()> {
    if length > u32::MAX as usize {
        return Err(JsError::Thrown(Value::error("RangeError", "invalid array length")));
    }
    Ok(())
}

pub(super) fn install_extra_array_methods(proto: &ObjectHandle) {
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

