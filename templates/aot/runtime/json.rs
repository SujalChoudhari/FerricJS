use super::*;

thread_local! {
    pub(super) static JSON: Value = {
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
}

pub fn json_object() -> Value {
    JSON.with(Clone::clone)
}


pub(super) fn json_parse(args: &[Value]) -> JsResult<Value> {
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

pub(super) fn json_raw(args: &[Value]) -> JsResult<Value> {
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

pub(super) type JsonChildren = HashMap<JsText, JsonSource, FxBuildHasher>;

pub(super) struct JsonSource {
    pub(super) original: Value,
    pub(super) kind: JsonSourceKind,
}

pub(super) enum JsonSourceKind {
    Primitive(std::ops::Range<usize>),
    Children(JsonChildren),
}

pub(super) struct JsonNode {
    pub(super) value: Value,
    pub(super) source: Option<JsonSource>,
}

pub(super) fn json_revive(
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

pub(super) fn json_replace_property(holder: &Value, key: JsText, value: Value) -> JsResult<()> {
    try_apply_property_update(holder, OwnedPropKey::Text(key), PropertyUpdate {
        value: Some(value),
        writable: Some(true),
        enumerable: Some(true),
        configurable: Some(true),
        ..Default::default()
    })?;
    Ok(())
}


pub(super) struct JsonParser<'a> {
    pub(super) text: &'a [u16],
    pub(super) position: usize,
    pub(super) track_sources: bool,
}

impl JsonParser<'_> {
    pub(super) fn node(&self, value: Value, kind: impl FnOnce() -> JsonSourceKind) -> JsonNode {
        let source = self.track_sources.then(|| JsonSource { original: value.clone(), kind: kind() });
        JsonNode { value, source }
    }

    pub(super) fn peek(&self) -> Option<u16> {
        self.text.get(self.position).copied()
    }

    pub(super) fn take(&mut self, unit: u16) -> bool {
        if self.peek() == Some(unit) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn skip_space(&mut self) {
        while matches!(self.peek(), Some(9 | 10 | 13 | 32)) {
            self.position += 1;
        }
    }

    pub(super) fn syntax_error(&self) -> JsError {
        JsError::Thrown(Value::error("SyntaxError", format!("invalid JSON at UTF-16 offset {}", self.position)))
    }

    pub(super) fn value(&mut self, depth: usize) -> JsResult<JsonNode> {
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

    pub(super) fn literal(&mut self, word: &[u8], value: Value) -> JsResult<Value> {
        for &byte in word {
            if !self.take(u16::from(byte)) {
                return Err(self.syntax_error());
            }
        }
        Ok(value)
    }

    pub(super) fn string(&mut self) -> JsResult<Vec<u16>> {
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

    pub(super) fn hex_unit(&mut self) -> JsResult<u16> {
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

    pub(super) fn digits(&mut self) -> bool {
        let start = self.position;
        while matches!(self.peek(), Some(48..=57)) {
            self.position += 1;
        }
        self.position != start
    }

    pub(super) fn number(&mut self) -> JsResult<f64> {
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

    pub(super) fn array(&mut self, depth: usize) -> JsResult<JsonNode> {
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

    pub(super) fn object(&mut self, depth: usize) -> JsResult<JsonNode> {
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

pub(super) fn json_stringify(args: &[Value]) -> JsResult<Value> {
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

pub(super) fn json_boxed_value(value: &Value) -> Option<Value> {
    match value {
        Value::Object(object) => object.borrow().boxed_primitive.clone(),
        _ => None,
    }
}

pub(super) fn json_property_list(array: &Value) -> JsResult<Vec<Value>> {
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

pub(super) fn json_gap(value: Value) -> JsResult<Vec<u16>> {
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

pub(super) struct JsonWriter {
    pub(super) replacer: Option<Value>,
    pub(super) keys: Option<Vec<Value>>,
    pub(super) gap: Vec<u16>,
    pub(super) output: Vec<u16>,
    pub(super) ancestors: Vec<Value>,
}

impl JsonWriter {
    pub(super) fn indent(&mut self, depth: usize) {
        if !self.gap.is_empty() {
            self.output.push(10);
            for _ in 0..depth {
                self.output.extend_from_slice(&self.gap);
            }
        }
    }

    pub(super) fn write(&mut self, holder: &Value, key: &Value) -> JsResult<bool> {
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

    pub(super) fn container(&mut self, value: Value) -> JsResult<()> {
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

pub(super) fn json_quote(text: &[u16], output: &mut Vec<u16>) {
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

