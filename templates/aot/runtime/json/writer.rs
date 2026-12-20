use crate::runtime::*;

pub fn json_stringify(args: &[Value]) -> JsResult<Value> {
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

pub fn json_boxed_value(value: &Value) -> Option<Value> {
    match value {
        Value::Object(object) => object.borrow().boxed_primitive.clone(),
        _ => None,
    }
}

pub fn json_property_list(array: &Value) -> JsResult<Vec<Value>> {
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

pub fn json_gap(value: Value) -> JsResult<Vec<u16>> {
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

pub struct JsonWriter {
    pub replacer: Option<Value>,
    pub keys: Option<Vec<Value>>,
    pub gap: Vec<u16>,
    pub output: Vec<u16>,
    pub ancestors: Vec<Value>,
}

impl JsonWriter {
    pub fn indent(&mut self, depth: usize) {
        if !self.gap.is_empty() {
            self.output.push(10);
            for _ in 0..depth {
                self.output.extend_from_slice(&self.gap);
            }
        }
    }

    pub fn write(&mut self, holder: &Value, key: &Value) -> JsResult<bool> {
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

    pub fn container(&mut self, value: Value) -> JsResult<()> {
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

pub fn json_quote(text: &[u16], output: &mut Vec<u16>) {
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

