use super::*;

pub fn make_regexp_intrinsics() -> (ObjectHandle, Value) {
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

    install_regexp_proto_1(&mut proto);
    install_regexp_proto_2(&mut proto);
    install_regexp_proto_3(&mut proto);
    install_regexp_proto_4(&mut proto);
    build_regexp_ctor(proto)
}

fn build_regexp_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let ctor = Value::compiled_function(true, |_, new_target, args| {
        let mut pattern = argument(args, 0);
        let mut flags = argument(args, 1);
        let is_regexp = crate::runtime::is_regexp(&pattern)?;
        if matches!(new_target, Value::Undefined) && is_regexp && matches!(flags, Value::Undefined)
            && same_value(&get(&pattern, &Value::static_text(crate::runtime::CONSTRUCTOR_KEY))?, &regexp_function())
        {
            return Ok(pattern);
        }
        if let Value::RegExp(re) = &pattern {
            if matches!(flags, Value::Undefined) {
                flags = text_value(&re.flags);
            }
            pattern = text_value(&re.pattern);
        } else if is_regexp {
            let source = get(&pattern, &text_value("source"))?;
            if matches!(flags, Value::Undefined) {
                flags = get(&pattern, &text_value("flags"))?;
            }
            pattern = source;
        }
        let prototype = if matches!(new_target, Value::Undefined) {
            regexp_prototype()
        } else {
            crate::runtime::new_target_prototype(&new_target, regexp_prototype)?
        };
        let pattern = regexp_pattern(pattern)?;
        let flags = if matches!(flags, Value::Undefined) {
            String::new()
        } else {
            String::from_utf16_lossy(&to_string(flags)?.primitive_text()?)
        };
        make_regexp_with_prototype(&pattern, &flags, prototype)
    }).with_self_allocating_constructor().with_builtin_signature("RegExp", 2);
    if let Value::Function(f) = &ctor {
        f.properties.borrow_mut().define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
    }
    if let Value::Function(f) = &ctor {
        f.properties.borrow_mut().symbols.get_or_insert_with(Default::default).define_accessor(
            crate::runtime::SYM_SPECIES,
            Accessor {
                getter: Value::compiled_function(false, |receiver, _, _| Ok(receiver))
                    .with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub fn expand_replacement(
    replacement: &[u16], input: &[u16], matched: &[u16], start: usize,
    captures: &[Value], groups: Value,
) -> JsResult<Vec<u16>> {
    let groups = if matches!(groups, Value::Undefined) { None } else { Some(crate::runtime::object_receiver(groups)?) };
    let mut output = Vec::new();
    let mut index = 0;
    while index < replacement.len() {
        if replacement[index] == 36 {
            let tail = &replacement[index + 1..];
            match tail.first() {
                Some(36) => output.push(36),
                Some(38) => output.extend_from_slice(matched),
                Some(96) => output.extend_from_slice(&input[..start]),
                Some(39) => output.extend_from_slice(&input[(start + matched.len()).min(input.len())..]),
                Some(digit @ 48..=57) => {
                    let mut number = usize::from(digit - 48);
                    let mut width = 1;
                    if let Some(second @ 48..=57) = tail.get(1) {
                        let candidate = number * 10 + usize::from(second - 48);
                        if candidate > 0 && candidate <= captures.len() {
                            number = candidate;
                            width = 2;
                        }
                    }
                    if number > 0 && number <= captures.len() {
                        if let Value::Text(text) = &captures[number - 1] {
                            output.extend_from_slice(text);
                        }
                        index += 1 + width;
                        continue;
                    }
                    output.push(36);
                    index += 1;
                    continue;
                }
                Some(60) if groups.is_some() && tail.contains(&62) => {
                    let end = tail.iter().position(|&unit| unit == 62).unwrap();
                    let capture = get(groups.as_ref().unwrap(), &Value::text(&tail[1..end]))?;
                    if !matches!(capture, Value::Undefined) {
                        output.extend(to_string(capture)?.primitive_text()?);
                    }
                    index += end + 2;
                    continue;
                }
                _ => {
                    output.push(36);
                    index += 1;
                    continue;
                }
            }
            index += 2;
        } else {
            output.push(replacement[index]);
            index += 1;
        }
    }
    Ok(output)
}

fn install_regexp_proto_1(proto: &mut ObjectStorage) {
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
}

fn install_regexp_proto_2(proto: &mut ObjectStorage) {
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_REPLACE,
        Value::compiled_function(false, |r, _, args| {
            require_object(&r)?;
            let input = to_string(argument(args, 0))?;
            let units = input.primitive_text()?;
            let replacer = argument(args, 1);
            let replacement = if replacer.is_callable() {
                None
            } else {
                Some(to_string(replacer.clone())?.primitive_text()?)
            };
            let flags = to_string(get(&r, &text_value("flags"))?)?.primitive_text()?;
            let global = flags.contains(&u16::from(b'g'));
            let unicode = flags.contains(&u16::from(b'u')) || flags.contains(&u16::from(b'v'));
            let last_index = text_value("lastIndex");
            if global {
                set_property(&r, &last_index, Value::Number(0.0), true)?;
            }
            let mut matches = Vec::new();
            loop {
                let result = regexp_exec(&r, &input)?;
                if matches!(result, Value::Null) {
                    break;
                }
                if global && to_string(get(&result, &text_value("0"))?)?.primitive_text()?.is_empty() {
                    let index = to_length(&get(&r, &last_index)?)?;
                    set_property(&r, &last_index, Value::Number(advance_string_index(&units, index, unicode) as f64), true)?;
                }
                matches.push(result);
                if !global {
                    break;
                }
            }
            let mut output = Vec::new();
            let mut end = 0;
            for result in matches {
                let length = crate::runtime::length_of_array_like(&result)?;
                let matched = to_string(get(&result, &text_value("0"))?)?;
                let matched_units = matched.primitive_text()?;
                let index = to_number(&get(&result, &text_value("index"))?)?.trunc();
                let start = index.clamp(0.0, units.len() as f64) as usize;
                let mut captures = Vec::new();
                for index in 1..length {
                    let capture = get(&result, &Value::Number(index as f64))?;
                    captures.push(if matches!(capture, Value::Undefined) { capture } else { to_string(capture)? });
                }
                let groups = get(&result, &text_value("groups"))?;
                let substitution = if let Some(replacement) = &replacement {
                    expand_replacement(replacement, &units, &matched_units, start, &captures, groups)?
                } else {
                    let mut args = vec![matched];
                    args.extend(captures);
                    args.push(Value::Number(start as f64));
                    args.push(input.clone());
                    if !matches!(groups, Value::Undefined) {
                        args.push(groups);
                    }
                    to_string(replacer.clone().call(&args)?)?.primitive_text()?
                };
                if start >= end {
                    output.extend_from_slice(&units[end..start]);
                    output.extend(substitution);
                    end = (start + matched_units.len()).min(units.len());
                }
            }
            output.extend_from_slice(&units[end..]);
            Ok(Value::text_vec(output))
        }).with_builtin_signature("[Symbol.replace]", 2),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
}

fn install_regexp_proto_3(proto: &mut ObjectStorage) {
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_SPLIT,
        Value::compiled_function(false, |r, _, args| {
            require_object(&r)?;
            let input = to_string(argument(args, 0))?;
            let units = input.primitive_text()?;
            let constructor = crate::runtime::promise::species_constructor(&r, regexp_function())?;
            let mut flags = to_string(get(&r, &text_value("flags"))?)?.primitive_text()?;
            let unicode = flags.contains(&u16::from(b'u')) || flags.contains(&u16::from(b'v'));
            if !flags.contains(&u16::from(b'y')) {
                flags.push(u16::from(b'y'));
            }
            let limit = match argument(args, 1) {
                Value::Undefined => u32::MAX,
                limit => crate::runtime::to_u32(to_number(&limit)?),
            } as usize;
            if limit == 0 {
                return Ok(Value::array(Vec::new()));
            }
            if !units.is_empty()
                && let Value::RegExp(re) = &r
                && crate::runtime::same_value(&constructor, &regexp_function())
                && !re.properties.borrow().values.contains_key(&text_value("exec").key_rc()?)
            {
                let regex = if unicode {
                    &re.regex
                } else {
                    re.code_unit_regex.as_ref().unwrap_or(&re.regex)
                };
                let mut parts = Vec::new();
                let mut end = 0usize;
                let mut cursor = 0usize;
                while cursor < units.len() {
                    let found = if unicode {
                        regex.find_from_utf16(&units, cursor).next()
                    } else {
                        regex.find_from_ucs2(&units, cursor).next()
                    };
                    let Some(m) = found else {
                        break;
                    };
                    if m.end() == end {
                        cursor = advance_string_index(&units, cursor, unicode);
                        continue;
                    }
                    parts.push(Value::text(&units[end..m.start()]));
                    if parts.len() == limit {
                        return Ok(Value::array(parts));
                    }
                    for group in &m.captures {
                        parts.push(match group {
                            Some(range) => Value::text(&units[range.clone()]),
                            None => Value::Undefined,
                        });
                        if parts.len() == limit {
                            return Ok(Value::array(parts));
                        }
                    }
                    end = m.end();
                    cursor = if m.end() == m.start() {
                        advance_string_index(&units, end, unicode)
                    } else {
                        end
                    };
                }
                parts.push(Value::text(&units[end..]));
                return Ok(Value::array(parts));
            }
            let splitter = constructor.construct(&[r, Value::text_vec(flags)])?;
            if units.is_empty() {
                let result = regexp_exec(&splitter, &input)?;
                return Ok(Value::array(if matches!(result, Value::Null) { vec![input] } else { Vec::new() }));
            }
            let last_index = text_value("lastIndex");
            let mut parts = Vec::new();
            let mut end = 0;
            let mut cursor = 0;
            while cursor < units.len() {
                set_property(&splitter, &last_index, Value::Number(cursor as f64), true)?;
                let result = regexp_exec(&splitter, &input)?;
                if matches!(result, Value::Null) {
                    cursor = advance_string_index(&units, cursor, unicode);
                    continue;
                }
                let next = to_length(&get(&splitter, &last_index)?)?.min(units.len());
                if next == end {
                    cursor = advance_string_index(&units, cursor, unicode);
                    continue;
                }
                parts.push(Value::text(&units[end.min(cursor)..cursor]));
                end = next;
                if parts.len() == limit {
                    return Ok(Value::array(parts));
                }
                let length = crate::runtime::length_of_array_like(&result)?;
                for index in 1..length {
                    parts.push(get(&result, &Value::Number(index as f64))?);
                    if parts.len() == limit {
                        return Ok(Value::array(parts));
                    }
                }
                cursor = end;
            }
            parts.push(Value::text(&units[end..]));
            Ok(Value::array(parts))
        }).with_builtin_signature("[Symbol.split]", 2),
        PropertyAttributes { writable: true, enumerable: false, configurable: true },
    );
}

fn install_regexp_proto_4(proto: &mut ObjectStorage) {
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
            let full_unicode = flags.contains(['u', 'v']);
            let units = s_val.primitive_text()?;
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
                        let key = text_value("lastIndex");
                        let index = to_length(&get(&matcher, &key)?)?;
                        let next = advance_string_index(&units, index, full_unicode);
                        set_property(&matcher, &key, Value::Number(next as f64), true)?;
                    }
                }
                Ok(iter_result(res, false))
            }).with_builtin_signature("next", 0);
            if let Value::Object(st) = &iter {
                let mut st = st.borrow_mut();
                st.prototype = Some(crate::runtime::extras::iterator_prototype());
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

}
