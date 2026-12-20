use crate::runtime::*;

use super::*;

thread_local! {
    pub static JSON: Value = {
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


pub fn json_parse(args: &[Value]) -> JsResult<Value> {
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

pub fn json_raw(args: &[Value]) -> JsResult<Value> {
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

pub type JsonChildren = HashMap<JsText, JsonSource, FxBuildHasher>;

pub struct JsonSource {
    pub original: Value,
    pub kind: JsonSourceKind,
}

pub enum JsonSourceKind {
    Primitive(std::ops::Range<usize>),
    Children(JsonChildren),
}

pub struct JsonNode {
    pub value: Value,
    pub source: Option<JsonSource>,
}

pub fn json_revive(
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

pub fn json_replace_property(holder: &Value, key: JsText, value: Value) -> JsResult<()> {
    try_apply_property_update(holder, OwnedPropKey::Text(key), PropertyUpdate {
        value: Some(value),
        writable: Some(true),
        enumerable: Some(true),
        configurable: Some(true),
        ..Default::default()
    })?;
    Ok(())
}



mod parser;
mod writer;

use parser::*;
use writer::*;
