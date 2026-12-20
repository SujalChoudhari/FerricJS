use crate::runtime::*;

pub struct JsonParser<'a> {
    pub text: &'a [u16],
    pub position: usize,
    pub track_sources: bool,
}

impl JsonParser<'_> {
    pub fn node(&self, value: Value, kind: impl FnOnce() -> JsonSourceKind) -> JsonNode {
        let source = self.track_sources.then(|| JsonSource { original: value.clone(), kind: kind() });
        JsonNode { value, source }
    }

    pub fn peek(&self) -> Option<u16> {
        self.text.get(self.position).copied()
    }

    pub fn take(&mut self, unit: u16) -> bool {
        if self.peek() == Some(unit) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    pub fn skip_space(&mut self) {
        while matches!(self.peek(), Some(9 | 10 | 13 | 32)) {
            self.position += 1;
        }
    }

    pub fn syntax_error(&self) -> JsError {
        JsError::Thrown(Value::error("SyntaxError", format!("invalid JSON at UTF-16 offset {}", self.position)))
    }

    pub fn value(&mut self, depth: usize) -> JsResult<JsonNode> {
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

    pub fn literal(&mut self, word: &[u8], value: Value) -> JsResult<Value> {
        for &byte in word {
            if !self.take(u16::from(byte)) {
                return Err(self.syntax_error());
            }
        }
        Ok(value)
    }

    pub fn string(&mut self) -> JsResult<Vec<u16>> {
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

    pub fn hex_unit(&mut self) -> JsResult<u16> {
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

    pub fn digits(&mut self) -> bool {
        let start = self.position;
        while matches!(self.peek(), Some(48..=57)) {
            self.position += 1;
        }
        self.position != start
    }

    pub fn number(&mut self) -> JsResult<f64> {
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

    pub fn array(&mut self, depth: usize) -> JsResult<JsonNode> {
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

    pub fn object(&mut self, depth: usize) -> JsResult<JsonNode> {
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

