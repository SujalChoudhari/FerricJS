use crate::runtime::*;

#[derive(Clone)]
pub struct ArrayHandle(pub Rc<ArrayData>);

pub struct ArrayData {
    pub elements: RefCell<ArrayStorage>,
    // None uses the intrinsic Array prototype. An explicit null is stored as a value.
    pub prototype: RefCell<Option<Value>>,
    pub named: RefCell<Option<Box<ObjectStorage>>>,
    pub indexed: RefCell<Option<Box<BTreeMap<usize, ElementMetadata>>>>,
    pub length_read_only: Cell<bool>,
    pub non_extensible: Cell<bool>,
    pub sparse: RefCell<Option<Box<SparseElements>>>,
}

pub struct SparseElements {
    pub length: usize,
    pub values: BTreeMap<usize, Value>,
}

pub const MAX_DENSE_ARRAY_GAP: usize = 1024;

pub struct ElementMetadata {
    pub attributes: PropertyAttributes,
    pub accessor: Option<Accessor>,
}

impl ArrayHandle {
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

pub enum ArrayStorage {
    Packed(Vec<f64>),
    General(Vec<Value>),
}

impl ArrayStorage {
    pub fn len(&self) -> usize {
        match self {
            Self::Packed(values) => values.len(),
            Self::General(values) => values.len(),
        }
    }

    pub fn generalize(&mut self) -> &mut Vec<Value> {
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
pub fn numeric_index(number: f64) -> Option<usize> {
    let idx = number as u32;
    if f64::from(idx) == number && idx < u32::MAX {
        Some(idx as usize)
    } else {
        None
    }
}

pub fn array_length_number(value: &Value) -> JsResult<usize> {
    // Both conversions are observable and may mutate the array.
    let length = to_u32(to_number(value)?);
    if f64::from(length) != to_number(value)? {
        return Err(JsError::Thrown(Value::error("RangeError", "invalid array length")));
    }
    Ok(length as usize)
}

impl ArrayHandle {
    pub fn new(storage: ArrayStorage) -> Self {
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

    pub fn named(&self, key: &[u16]) -> Option<Value> {
        self.0.named.borrow().as_ref()?.get(key).cloned()
    }

    pub fn has_indexed_metadata(&self) -> bool {
        self.0.indexed.borrow().is_some()
    }

    pub fn is_sparse(&self) -> bool {
        self.0.sparse.borrow().is_some()
    }

    pub fn set_named(&self, key: JsText, value: Value) {
        self.0.named.borrow_mut().get_or_insert_with(Default::default).insert(key, value);
    }

    pub fn set_length(&self, value: &Value) -> JsResult<bool> {
        self.resize(array_length_number(value)?)
    }

    pub fn resize(&self, requested: usize) -> JsResult<bool> {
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

    pub fn define_index(&self, index: usize, next: OwnProperty, attributes: PropertyAttributes) -> JsResult<()> {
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

    pub fn can_write_index(&self, index: usize) -> bool {
        !self.0.length_read_only.get() || index < self.len_int() as usize
    }

    pub fn define_length(&self, update: PropertyUpdate) -> JsResult<bool> {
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

    pub fn delete_index(&self, index: usize) -> bool {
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

    pub fn named_method(&self, name: &str) -> Option<Value> {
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

    pub fn number_element(value: Value) -> JsResult<Option<f64>> {
        match value {
            Value::Undefined => Ok(None),
            Value::Number(number) => Ok(Some(number)),
            _ => Err("expected numeric array element".into()),
        }
    }

    pub fn own_element(&self, index: usize) -> Option<Value> {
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

    pub fn set(&self, index: usize, value: Value) -> JsResult<Value> {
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

    pub fn push(&self, args: &[Value]) -> Value {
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

    pub fn pop(&self) -> Value {
        match &mut *self.0.elements.borrow_mut() {
            ArrayStorage::Packed(values) => values.pop().map(Value::Number),
            ArrayStorage::General(values) => values.pop(),
        }
        .unwrap_or(Value::Undefined)
        .materialize()
    }
}

