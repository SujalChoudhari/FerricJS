use std::{cell::RefCell, rc::Rc};

use super::{
    Accessor, JsError, JsResult, JsText, ObjectHandle, ObjectStorage, PropertyAttributes,
    SYM_ITERATOR, SYM_MATCH, SYM_MATCH_ALL, SYM_REPLACE, SYM_SEARCH, SYM_SPLIT, Value, argument,
    get, iter_result, object_prototype, same_value, set_property, to_length, to_number, to_string,
};

pub struct RegExpData {
    pub pattern: String,
    pub flags: String,
    pub regex: regress::Regex,
    code_unit_regex: Option<regress::Regex>,
    pub properties: RefCell<ObjectStorage>,
}

pub fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

pub fn parse_flags(flags: &str) -> JsResult<regress::Flags> {
    let mut f = regress::Flags::default();
    let mut seen = [false; 128];
    for b in flags.bytes() {
        if b >= 128 || seen[b as usize] {
            return Err(JsError::Thrown(Value::error("SyntaxError", "Invalid regular expression flags")));
        }
        seen[b as usize] = true;
        match b {
            b'i' => f.icase = true,
            b'm' => f.multiline = true,
            b's' => f.dot_all = true,
            b'u' => f.unicode = true,
            b'v' => f.unicode_sets = true,
            b'g' | b'y' | b'd' => {}
            _ => return Err(JsError::Thrown(Value::error("SyntaxError", "Invalid regular expression flags"))),
        }
    }
    if f.unicode && f.unicode_sets {
        return Err(JsError::Thrown(Value::error("SyntaxError", "Invalid regular expression flags")));
    }
    f.unicode |= f.unicode_sets;
    Ok(f)
}

pub fn make_regexp(pattern: &str, flags: &str) -> JsResult<Value> {
    make_regexp_with_prototype(pattern, flags, regexp_prototype())
}

pub fn regexp_create(pattern: Value) -> JsResult<Value> {
    let pattern = regexp_pattern(pattern)?;
    make_regexp(&pattern, "")
}

pub fn regexp_pattern(pattern: Value) -> JsResult<String> {
    if matches!(pattern, Value::Undefined) {
        return Ok(String::new());
    }
    let units = to_string(pattern)?.primitive_text()?;
    let mut result = String::new();
    for item in char::decode_utf16(units) {
        match item {
            Ok(ch) => result.push(ch),
            Err(error) => {
                use std::fmt::Write;
                write!(result, "\\u{:04x}", error.unpaired_surrogate()).unwrap();
            }
        }
    }
    Ok(result)
}

pub fn make_regexp_with_prototype(pattern: &str, flags: &str, prototype: Value) -> JsResult<Value> {
    let parsed_flags = parse_flags(flags)?;
    let invalid_pattern = |error| JsError::Thrown(Value::error("SyntaxError", format!("Invalid regular expression: {error}")));
    let regex = regress::Regex::with_flags(pattern, parsed_flags).map_err(invalid_pattern)?;
    // Non-Unicode execution matches code units, so astral literals must be parsed as surrogate pairs.
    let code_unit_regex = if !parsed_flags.unicode
        && pattern.chars().any(|ch| ch.len_utf16() == 2)
    {
        Some(regress::Regex::from_unicode(pattern.encode_utf16().map(u32::from), parsed_flags)
            .map_err(invalid_pattern)?)
    } else {
        None
    };
    let mut props = ObjectStorage {
        prototype: Some(prototype),
        ..ObjectStorage::default()
    };
    props.insert_hidden(js_text("lastIndex"), Value::Number(0.0));
    props.set_attributes(js_text("lastIndex"), PropertyAttributes { writable: true, enumerable: false, configurable: false });
    let mut canonical_flags = String::new();
    for (_, flag) in FLAG_PROPERTIES {
        let flag = char::from(flag);
        if flags.contains(flag) {
            canonical_flags.push(flag);
        }
    }
    Ok(Value::RegExp(Rc::new(RegExpData {
        pattern: if pattern.is_empty() { "(?:)".to_string() } else { pattern.to_string() },
        flags: canonical_flags,
        regex,
        code_unit_regex,
        properties: RefCell::new(props),
    })))
}

thread_local! {
    static REGEXP_INTRINSICS: (ObjectHandle, Value) = make_regexp_intrinsics();
}

pub fn regexp_function() -> Value { REGEXP_INTRINSICS.with(|(_, c)| c.clone()) }
pub fn regexp_prototype() -> Value { REGEXP_INTRINSICS.with(|(p, _)| Value::Object(p.clone())) }

pub const FLAG_PROPERTIES: [(&str, u8); 8] = [
    ("hasIndices", b'd'),
    ("global", b'g'),
    ("ignoreCase", b'i'),
    ("multiline", b'm'),
    ("dotAll", b's'),
    ("unicode", b'u'),
    ("unicodeSets", b'v'),
    ("sticky", b'y'),
];

pub fn text_value(s: &str) -> Value {
    Value::Text(js_text(s))
}

pub fn require_object(receiver: &Value) -> JsResult<()> {
    if receiver.is_object() {
        Ok(())
    } else {
        Err(JsError::Thrown(Value::error("TypeError", "RegExp method requires an object")))
    }
}

pub fn regexp_exec(receiver: &Value, input: &Value) -> JsResult<Value> {
    let exec = get(receiver, &text_value("exec"))?;
    if exec.is_callable() {
        let result = exec.call_with_receiver(receiver.clone(), std::slice::from_ref(input))?;
        if matches!(result, Value::Null) || result.is_object() {
            return Ok(result);
        }
        return Err(JsError::Thrown(Value::error("TypeError", "RegExp exec must return an object or null")));
    }
    exec_regexp(receiver, &input.primitive_text()?)
}

pub fn is_surrogate_pair(input: &[u16], index: usize) -> bool {
    matches!(input.get(index), Some(0xd800..=0xdbff))
        && matches!(input.get(index + 1), Some(0xdc00..=0xdfff))
}

pub fn advance_string_index(input: &[u16], index: usize, full_unicode: bool) -> usize {
    index + if full_unicode && is_surrogate_pair(input, index) { 2 } else { 1 }
}

pub fn exec_regexp(re_val: &Value, input: &[u16]) -> JsResult<Value> {
    let Value::RegExp(re) = re_val else {
        return Err(JsError::Thrown(Value::error("TypeError", "RegExp.prototype.exec requires a RegExp")));
    };
    let global = re.flags.contains('g');
    let sticky = re.flags.contains('y');
    let full_unicode = re.flags.contains(['u', 'v']);
    let last_index_key = text_value("lastIndex");
    let mut last_index = to_length(&get(re_val, &last_index_key)?)?;
    if !global && !sticky {
        last_index = 0;
    }
    if full_unicode && last_index > 0 && is_surrogate_pair(input, last_index - 1) {
        last_index -= 1;
    }
    let found = if last_index > input.len() {
        None
    } else if full_unicode {
        re.regex.find_from_utf16(input, last_index).next()
    } else {
        re.code_unit_regex.as_ref().unwrap_or(&re.regex).find_from_ucs2(input, last_index).next()
    };
    let Some(m) = found.filter(|m| !sticky || m.start() == last_index) else {
        if global || sticky {
            set_property(re_val, &last_index_key, Value::Number(0.0), true)?;
        }
        return Ok(Value::Null);
    };
    if global || sticky {
        set_property(re_val, &last_index_key, Value::Number(m.end() as f64), true)?;
    }
    let mut items = vec![Value::text_vec(input[m.range()].to_vec())];
    for group in &m.captures {
        match group {
            Some(r) => items.push(Value::text_vec(input[r.clone()].to_vec())),
            None => items.push(Value::Undefined),
        }
    }
    let arr = Value::array(items);
    set_property(&arr, &text_value("index"), Value::Number(m.start() as f64), false)?;
    set_property(&arr, &text_value("input"), Value::text_vec(input.to_vec()), false)?;
    let named: Vec<_> = m.named_groups().collect();
    let groups = if named.is_empty() {
        Value::Undefined
    } else {
        let groups = super::object_create(Value::Null)?;
        for (name, range) in &named {
            let value = range.as_ref().map_or(Value::Undefined, |range| Value::text(&input[range.clone()]));
            set_property(&groups, &text_value(name), value, true)?;
        }
        groups
    };
    set_property(&arr, &text_value("groups"), groups, true)?;
    if re.flags.contains('d') {
        let pair = |range: std::ops::Range<usize>| {
            Value::array(vec![Value::Number(range.start as f64), Value::Number(range.end as f64)])
        };
        let mut values = vec![pair(m.range())];
        values.extend(m.captures.iter().map(|range| range.clone().map_or(Value::Undefined, pair)));
        let groups = if named.is_empty() {
            Value::Undefined
        } else {
            let groups = super::object_create(Value::Null)?;
            // Ask the matcher which capture each name selected, even when
            // several captures have identical input ranges.
            let mut indexed = m.clone();
            for (index, capture) in indexed.captures.iter_mut().enumerate() {
                if capture.is_some() {
                    *capture = Some(index..index + 1);
                }
            }
            for (name, capture) in indexed.named_groups() {
                let value = capture.map_or(Value::Undefined, |capture| values[capture.start + 1].clone());
                set_property(&groups, &text_value(name), value, true)?;
            }
            groups
        };
        let indices = Value::array(values);
        set_property(&indices, &text_value("groups"), groups, true)?;
        set_property(&arr, &text_value("indices"), indices, true)?;
    }
    Ok(arr)
}

pub fn regexp_source(re: &RegExpData) -> Value {
    let mut source = String::with_capacity(re.pattern.len());
    let mut escaped = false;
    let mut class_depth = 0;
    for ch in re.pattern.chars() {
        let line_escape = match ch {
            '\n' => Some(r"\n"),
            '\r' => Some(r"\r"),
            '\u{2028}' => Some(r"\u2028"),
            '\u{2029}' => Some(r"\u2029"),
            _ => None,
        };
        if let Some(line_escape) = line_escape {
            if escaped {
                source.pop();
            }
            source.push_str(line_escape);
            escaped = false;
            continue;
        }
        if !escaped {
            match ch {
                '[' if class_depth == 0 || re.flags.contains('v') => class_depth += 1,
                ']' if class_depth > 0 => class_depth -= 1,
                '/' if class_depth == 0 => source.push('\\'),
                _ => {}
            }
        }
        source.push(ch);
        escaped = !escaped && ch == '\\';
    }
    text_value(&source)
}

pub fn define_regexp_getter(
    proto: &mut ObjectStorage,
    name: &str,
    getter: impl Fn(Value) -> JsResult<Value> + 'static,
) {
    proto.define_accessor(
        js_text(name),
        Accessor {
            getter: Value::compiled_function(false, move |receiver, _, _| getter(receiver))
                .with_builtin_signature(&format!("get {name}"), 0),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
}


mod intrinsics;
pub use intrinsics::*;
