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

fn js_text(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

fn parse_flags(flags: &str) -> JsResult<regress::Flags> {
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
        prototype: Some(regexp_prototype()),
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

const FLAG_PROPERTIES: [(&str, u8); 8] = [
    ("hasIndices", b'd'),
    ("global", b'g'),
    ("ignoreCase", b'i'),
    ("multiline", b'm'),
    ("dotAll", b's'),
    ("unicode", b'u'),
    ("unicodeSets", b'v'),
    ("sticky", b'y'),
];

fn text_value(s: &str) -> Value {
    Value::Text(js_text(s))
}

fn require_object(receiver: &Value) -> JsResult<()> {
    if receiver.is_object() {
        Ok(())
    } else {
        Err(JsError::Thrown(Value::error("TypeError", "RegExp method requires an object")))
    }
}

fn regexp_exec(receiver: &Value, input: &Value) -> JsResult<Value> {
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

fn is_surrogate_pair(input: &[u16], index: usize) -> bool {
    matches!(input.get(index), Some(0xd800..=0xdbff))
        && matches!(input.get(index + 1), Some(0xdc00..=0xdfff))
}

fn advance_string_index(input: &[u16], index: usize, full_unicode: bool) -> usize {
    index + if full_unicode && is_surrogate_pair(input, index) { 2 } else { 1 }
}

fn exec_regexp(re_val: &Value, input: &[u16]) -> JsResult<Value> {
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
    Ok(arr)
}

fn regexp_source(re: &RegExpData) -> Value {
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

fn define_regexp_getter(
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

fn make_regexp_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.insert_hidden(js_text("exec"), Value::compiled_function(false, |r, _, args| {
        let s = to_string(argument(args, 0))?.primitive_text()?;
        exec_regexp(&r, &s)
    }).with_builtin_signature("exec", 1));
    proto.insert_hidden(js_text("test"), Value::compiled_function(false, |r, _, args| {
        let s = to_string(argument(args, 0))?.primitive_text()?;
        let res = exec_regexp(&r, &s)?;
        Ok(Value::Bool(!matches!(res, Value::Null)))
    }).with_builtin_signature("test", 1));
    proto.insert_hidden(js_text("toString"), Value::compiled_function(false, |r, _, _| {
        let src = String::from_utf16_lossy(&to_string(get(&r, &Value::text_vec("source".encode_utf16().collect()))?)?.primitive_text()?);
        let flg = String::from_utf16_lossy(&to_string(get(&r, &Value::text_vec("flags".encode_utf16().collect()))?)?.primitive_text()?);
        Ok(Value::text_vec(format!("/{src}/{flg}").encode_utf16().collect()))
    }).with_builtin_signature("toString", 0));

    define_regexp_getter(&mut proto, "flags", |receiver| {
        require_object(&receiver)?;
        let mut flags = Vec::new();
        for (property, flag) in FLAG_PROPERTIES {
            if get(&receiver, &text_value(property))?.truthy() {
                flags.push(u16::from(flag));
            }
        }
        Ok(Value::text_vec(flags))
    });
    for (property, flag) in FLAG_PROPERTIES {
        define_regexp_getter(&mut proto, property, move |receiver| {
            if let Value::RegExp(re) = &receiver {
                Ok(Value::Bool(re.flags.contains(char::from(flag))))
            } else if same_value(&receiver, &regexp_prototype()) {
                Ok(Value::Undefined)
            } else {
                Err(JsError::Thrown(Value::error("TypeError", "RegExp flag getter requires a RegExp")))
            }
        });
    }
    define_regexp_getter(&mut proto, "source", |receiver| {
        if let Value::RegExp(re) = &receiver {
            Ok(regexp_source(re))
        } else if same_value(&receiver, &regexp_prototype()) {
            Ok(text_value("(?:)"))
        } else {
            Err(JsError::Thrown(Value::error("TypeError", "RegExp source getter requires a RegExp")))
        }
    });

    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_MATCH,
        Value::compiled_function(false, |r, _, args| {
            require_object(&r)?;
            let input = to_string(argument(args, 0))?;
            let flags = to_string(get(&r, &text_value("flags"))?)?.primitive_text()?;
            if !flags.contains(&u16::from(b'g')) {
                return regexp_exec(&r, &input);
            }
            let full_unicode = flags.contains(&u16::from(b'u')) || flags.contains(&u16::from(b'v'));
            let last_index_key = text_value("lastIndex");
            set_property(&r, &last_index_key, Value::Number(0.0), true)?;
            let units = input.primitive_text()?;
            let mut results = Vec::new();
            loop {
                let result = regexp_exec(&r, &input)?;
                if matches!(result, Value::Null) {
                    break;
                }
                let matched = to_string(get(&result, &text_value("0"))?)?;
                let empty = matches!(&matched, Value::Text(text) if text.is_empty());
                results.push(matched);
                if empty {
                    let index = to_length(&get(&r, &last_index_key)?)?;
                    let next_index = advance_string_index(&units, index, full_unicode);
                    set_property(&r, &last_index_key, Value::Number(next_index as f64), true)?;
                }
            }
            Ok(if results.is_empty() { Value::Null } else { Value::array(results) })
        }).with_builtin_signature("[Symbol.match]", 1),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_SEARCH,
        Value::compiled_function(false, |r, _, args| {
            require_object(&r)?;
            let input = to_string(argument(args, 0))?;
            let last_index_key = text_value("lastIndex");
            let previous = get(&r, &last_index_key)?;
            let zero = Value::Number(0.0);
            if !same_value(&previous, &zero) {
                set_property(&r, &last_index_key, zero, true)?;
            }
            let result = regexp_exec(&r, &input)?;
            let current = get(&r, &last_index_key)?;
            if !same_value(&current, &previous) {
                set_property(&r, &last_index_key, previous, true)?;
            }
            if matches!(result, Value::Null) {
                Ok(Value::Number(-1.0))
            } else {
                get(&result, &text_value("index"))
            }
        }).with_builtin_signature("[Symbol.search]", 1),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
fn expand_replacement(
    rs: &str,
    s: &str,
    m_start: usize,
    m_end: usize,
    captures: &[Option<std::ops::Range<usize>>],
) -> String {
    let mut out = String::with_capacity(rs.len());
    let bytes = rs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'$' => { out.push('$'); i += 2; continue; }
                b'&' => { out.push_str(&s[m_start..m_end]); i += 2; continue; }
                b'`' => { out.push_str(&s[..m_start]); i += 2; continue; }
                b'\'' => { out.push_str(&s[m_end..]); i += 2; continue; }
                d @ b'0'..=b'9' => {
                    let d1 = (d - b'0') as usize;
                    if i + 2 < bytes.len() && bytes[i + 2].is_ascii_digit() {
                        let d2 = d1 * 10 + (bytes[i + 2] - b'0') as usize;
                        if d2 >= 1 && d2 <= captures.len() {
                            if let Some(Some(r)) = captures.get(d2 - 1) {
                                out.push_str(&s[r.clone()]);
                            }
                            i += 3;
                            continue;
                        }
                    }
                    if d1 >= 1 && d1 <= captures.len() {
                        if let Some(Some(r)) = captures.get(d1 - 1) {
                            out.push_str(&s[r.clone()]);
                        }
                        i += 2;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = rs[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_REPLACE,
        Value::compiled_function(false, |r, _, args| {
            let s = String::from_utf16_lossy(&to_string(argument(args, 0))?.primitive_text()?);
            let replacer = argument(args, 1);
            let Value::RegExp(re) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "requires RegExp"))); };
            let global = re.flags.contains('g');
            let repl_str = if replacer.is_callable() { None } else { Some(String::from_utf16_lossy(&to_string(replacer.clone())?.primitive_text()?)) };
            let mut out = String::new();
            let mut last_end = 0usize;
            for m in re.regex.find_iter(&s) {
                out.push_str(&s[last_end..m.start()]);
                if let Some(ref rs) = repl_str {
                    out.push_str(&expand_replacement(rs, &s, m.start(), m.end(), &m.captures));
                } else {
                    let mut cb_args = vec![Value::text_vec(s[m.range()].encode_utf16().collect())];
                    for g in &m.captures {
                        cb_args.push(g.as_ref().map_or(Value::Undefined, |gr| Value::text_vec(s[gr.clone()].encode_utf16().collect())));
                    }
                    cb_args.push(Value::Number(s[..m.start()].encode_utf16().count() as f64));
                    cb_args.push(Value::text_vec(s.encode_utf16().collect()));
                    let rep = replacer.clone().call(&cb_args)?;
                    out.push_str(&String::from_utf16_lossy(&to_string(rep)?.primitive_text()?));
                }
                last_end = m.end();
                if !global { break; }
            }
            out.push_str(&s[last_end..]);
            Ok(Value::text_vec(out.encode_utf16().collect()))
        }).with_builtin_signature("[Symbol.replace]", 2),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_SPLIT,
        Value::compiled_function(false, |r, _, args| {
            let s = String::from_utf16_lossy(&to_string(argument(args, 0))?.primitive_text()?);
            let limit_arg = argument(args, 1);
            let lim: usize = if matches!(limit_arg, Value::Undefined) {
                usize::MAX
            } else {
                let n = to_number(&limit_arg)?;
                if n.is_nan() || n.is_infinite() || n == 0.0 {
                    0
                } else {
                    (n.trunc().rem_euclid(4294967296.0)) as usize
                }
            };
            let Value::RegExp(re) = &r else { return Err(JsError::Thrown(Value::error("TypeError", "requires RegExp"))); };
            if lim == 0 {
                return Ok(Value::array(Vec::new()));
            }
            if s.is_empty() {
                return Ok(Value::array(if re.regex.find(&s).is_some() { Vec::new() } else { vec![Value::text(&[])] }));
            }
            let mut parts = Vec::new();
            let mut last_end = 0usize;
            for m in re.regex.find_iter(&s) {
                if m.start() == m.end() && m.end() == last_end {
                    continue;
                }
                if parts.len() >= lim { break; }
                parts.push(Value::text_vec(s[last_end..m.start()].encode_utf16().collect()));
                last_end = m.end();
                if parts.len() >= lim { break; }
                for g in &m.captures {
                    parts.push(g.as_ref().map_or(Value::Undefined, |gr| Value::text_vec(s[gr.clone()].encode_utf16().collect())));
                    if parts.len() >= lim { break; }
                }
                if parts.len() >= lim { break; }
            }
            if parts.len() < lim {
                parts.push(Value::text_vec(s[last_end..].encode_utf16().collect()));
            }
            Ok(Value::array(parts))
        }).with_builtin_signature("[Symbol.split]", 2),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_MATCH_ALL,
        Value::compiled_function(false, |r, _, args| {
            if !r.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "RegExp.prototype[Symbol.matchAll] requires an object")));
            }
            let s_val = to_string(argument(args, 0))?;
            let (pat, flags, last_idx) = if let Value::RegExp(re) = &r {
                (re.pattern.clone(), re.flags.clone(), get(&r, &Value::text_vec("lastIndex".encode_utf16().collect()))?)
            } else {
                let src = String::from_utf16_lossy(&to_string(get(&r, &Value::text_vec("source".encode_utf16().collect()))?)?.primitive_text()?);
                let fl = String::from_utf16_lossy(&to_string(get(&r, &Value::text_vec("flags".encode_utf16().collect()))?)?.primitive_text()?);
                (src, fl, get(&r, &Value::text_vec("lastIndex".encode_utf16().collect()))?)
            };
            let global = flags.contains('g');
            let matcher = make_regexp(&pat, &flags)?;
            let _ = set_property(&matcher, &Value::text_vec("lastIndex".encode_utf16().collect()), last_idx, true);
            let done = Rc::new(std::cell::Cell::new(false));
            let iter = Value::object();
            let next_fn = Value::compiled_function(false, move |_, _, _| {
                if done.get() {
                    return Ok(iter_result(Value::Undefined, true));
                }
                let exec_fn = get(&matcher, &Value::text_vec("exec".encode_utf16().collect()))?;
                let res = exec_fn.call_with_receiver(matcher.clone(), &[s_val.clone()])?;
                if matches!(res, Value::Null) {
                    done.set(true);
                    return Ok(iter_result(Value::Undefined, true));
                }
                if !global {
                    done.set(true);
                } else {
                    let match_str = to_string(get(&res, &Value::Number(0.0))?)?.primitive_text()?;
                    if match_str.is_empty() {
                        let li = to_number(&get(&matcher, &Value::text_vec("lastIndex".encode_utf16().collect()))?)?;
                        let _ = set_property(&matcher, &Value::text_vec("lastIndex".encode_utf16().collect()), Value::Number(li + 1.0), true);
                    }
                }
                Ok(iter_result(res, false))
            }).with_builtin_signature("next", 0);
            if let Value::Object(st) = &iter {
                let mut st = st.borrow_mut();
                st.prototype = Some(super::extras::iterator_prototype());
                st.insert_hidden(JsText::Owned(Rc::new("next".encode_utf16().collect())), next_fn);
                st.symbols.get_or_insert_with(Default::default).define_data(
                    SYM_ITERATOR,
                    Value::compiled_function(false, |r, _, _| Ok(r)),
                    PropertyAttributes { writable: true, enumerable: false, configurable: true },
                );
            }
            Ok(iter)
        }).with_builtin_signature("[Symbol.matchAll]", 1),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );

    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, _, args| {
        let pat_arg = argument(args, 0);
        let flags_arg = argument(args, 1);
        let pattern = if matches!(pat_arg, Value::Undefined) {
            String::new()
        } else if let Value::RegExp(re) = &pat_arg {
            if matches!(flags_arg, Value::Undefined) {
                return make_regexp(&re.pattern, &re.flags);
            }
            re.pattern.clone()
        } else {
            String::from_utf16_lossy(&to_string(pat_arg)?.primitive_text()?)
        };
        let flags = if matches!(flags_arg, Value::Undefined) {
            String::new()
        } else {
            String::from_utf16_lossy(&to_string(flags_arg)?.primitive_text()?)
        };
        make_regexp(&pattern, &flags)
    }).with_builtin_signature("RegExp", 2);
    if let Value::Function(f) = &mut ctor {
        f.properties.borrow_mut().define_data(JsText::Static(super::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}
