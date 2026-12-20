use crate::runtime::*;

fn js_key(name: &str) -> JsText {
    JsText::Owned(Rc::new(name.encode_utf16().collect()))
}

fn str_this(r: Value) -> JsResult<Vec<u16>> {
    to_string(require_object_coercible(r)?)?.primitive_text()
}

pub fn install_extra_string_methods(p: &mut ObjectStorage) {
    install_string_index_methods(p);
    install_string_case_and_repeat(p);
    install_string_trim_and_pad(p);
    install_string_unicode_and_match(p);
    install_string_split(p);
    install_string_search_replace_all(p);
    install_string_replace(p);
}

fn install_string_index_methods(p: &mut ObjectStorage) {
    for (name, len) in [("charCodeAt", 1u8), ("indexOf", 1), ("startsWith", 1), ("slice", 2), ("substring", 2), ("trim", 0)] {
        p.insert_hidden(js_key(name), Value::compiled_function(false, move |r, _, args| {
            let s = str_this(r)?;
            MethodCall::Intrinsic { receiver: Value::text(&s), name }.invoke(args.to_vec())
        }).with_builtin_signature(name, len));
    }

    p.insert_hidden(js_key("charAt"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let index = to_number(&argument(args, 0))?.trunc();
        let index = if index.is_nan() { 0.0 } else { index };
        if index < 0.0 || index >= s.len() as f64 {
            return Ok(Value::text(&[]));
        }
        Ok(Value::text(&[s[index as usize]]))
    }).with_builtin_signature("charAt", 1));

    p.insert_hidden(js_key("lastIndexOf"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let search = to_string(argument(args, 0))?.primitive_text()?;
        let position = to_number(&argument(args, 1))?;
        let position = if position.is_nan() { f64::INFINITY } else { position.trunc() };
        let start = position.clamp(0.0, s.len() as f64) as usize;
        if search.is_empty() {
            return Ok(Value::Number(start as f64));
        }
        let end = start.saturating_add(search.len()).min(s.len());
        let found = s[..end].windows(search.len()).rposition(|part| part == search);
        Ok(Value::Number(found.map_or(-1.0, |index| index as f64)))
    }).with_builtin_signature("lastIndexOf", 1));

    for (name, ends_with) in [("endsWith", true), ("includes", false)] {
        p.insert_hidden(js_key(name), Value::compiled_function(false, move |r, _, args| {
            let s = str_this(r)?;
            let search = argument(args, 0);
            if is_regexp(&search)? {
                return Err(JsError::Thrown(Value::error("TypeError", "Expected a non-RegExp search string")));
            }
            let search = to_string(search)?.primitive_text()?;
            let position = argument(args, 1);
            let position = if ends_with && matches!(position, Value::Undefined) {
                s.len()
            } else {
                to_number(&position)?.trunc().max(0.0).min(s.len() as f64) as usize
            };
            Ok(Value::Bool(if ends_with {
                s[..position].ends_with(&search)
            } else {
                search.is_empty() || s[position..].windows(search.len()).any(|part| part == search)
            }))
        }).with_builtin_signature(name, 1));
    }

    p.insert_hidden(js_key("at"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let n = to_number(&argument(args, 0))?.trunc();
        let k = if n.is_nan() { 0.0 } else if n < 0.0 { s.len() as f64 + n } else { n };
        if k < 0.0 || k >= s.len() as f64 {
            Ok(Value::Undefined)
        } else {
            Ok(Value::text(&[s[k as usize]]))
        }
    }).with_builtin_signature("at", 1));

}

fn install_string_case_and_repeat(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("codePointAt"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let pos = to_number(&argument(args, 0))?.trunc();
        let pos = if pos.is_nan() { 0.0 } else { pos };
        if pos < 0.0 || pos >= s.len() as f64 {
            return Ok(Value::Undefined);
        }
        let i = pos as usize;
        let first = s[i];
        if (0xD800..=0xDBFF).contains(&first) && i + 1 < s.len() {
            let second = s[i + 1];
            if (0xDC00..=0xDFFF).contains(&second) {
                let cp = ((first as u32 - 0xD800) << 10) + (second as u32 - 0xDC00) + 0x10000;
                return Ok(Value::Number(cp as f64));
            }
        }
        Ok(Value::Number(first as f64))
    }).with_builtin_signature("codePointAt", 1));

    p.insert_hidden(js_key("concat"), Value::compiled_function(false, move |r, _, args| {
        let mut s = str_this(r)?;
        for a in args {
            s.extend_from_slice(&to_string(a.clone())?.primitive_text()?);
        }
        Ok(Value::text(&s))
    }).with_builtin_signature("concat", 1));

    p.insert_hidden(js_key("repeat"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let n = to_number(&argument(args, 0))?.trunc();
        if n < 0.0 || n.is_infinite() {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid count value in String.prototype.repeat")));
        }
        let count = if n.is_nan() { 0 } else { n as usize };
        if s.is_empty() || count == 0 {
            return Ok(Value::text(&[]));
        }
        let mut out = Vec::with_capacity(s.len().saturating_mul(count));
        for _ in 0..count { out.extend_from_slice(&s); }
        Ok(Value::text(&out))
    }).with_builtin_signature("repeat", 1));

    for (name, uppercase) in [
        ("toLowerCase", false), ("toLocaleLowerCase", false),
        ("toUpperCase", true), ("toLocaleUpperCase", true),
    ] {
        p.insert_hidden(js_key(name), Value::compiled_function(false, move |r, _, _| {
            let units = str_this(r)?;
            let mut result = Vec::new();
            // Apply Unicode casing to runs of valid UTF-16, preserving lone surrogates.
            let mut start = 0;
            let mut end = 0;
            for decoded in char::decode_utf16(units.iter().copied()) {
                match decoded {
                    Ok(ch) => end += ch.len_utf16(),
                    Err(err) => {
                        append_case_mapped(&mut result, &units[start..end], uppercase);
                        result.push(err.unpaired_surrogate());
                        end += 1;
                        start = end;
                    }
                }
            }
            append_case_mapped(&mut result, &units[start..], uppercase);
            Ok(Value::text_vec(result))
        }).with_builtin_signature(name, 0));
    }

}

fn install_string_trim_and_pad(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("localeCompare"), Value::compiled_function(false, move |r, _, args| {
        let s = str_this(r)?;
        let other = to_string(argument(args, 0))?.primitive_text()?;
        use icu_normalizer::ComposingNormalizerBorrowed;
        let normalize: for<'a> fn(&'a [u16]) -> std::borrow::Cow<'a, [u16]> =
            |input| ComposingNormalizerBorrowed::new_nfc().normalize_utf16(input);
        let result = match normalize_utf16(&s, normalize).cmp(&normalize_utf16(&other, normalize)) {
            std::cmp::Ordering::Less => -1.0,
            std::cmp::Ordering::Equal => 0.0,
            std::cmp::Ordering::Greater => 1.0,
        };
        Ok(Value::Number(result))
    }).with_builtin_signature("localeCompare", 1));

    let trim_start_fn = Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        let start = s.iter().position(|&c| !char::from_u32(u32::from(c)).is_some_and(is_js_whitespace)).unwrap_or(s.len());
        Ok(Value::text(&s[start..]))
    }).with_builtin_signature("trimStart", 0);
    p.insert_hidden(js_key("trimStart"), trim_start_fn.clone());
    p.insert_hidden(js_key("trimLeft"), trim_start_fn);

    let trim_end_fn = Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        let end = s.iter().rposition(|&c| !char::from_u32(u32::from(c)).is_some_and(is_js_whitespace)).map_or(0, |i| i + 1);
        Ok(Value::text(&s[..end]))
    }).with_builtin_signature("trimEnd", 0);
    p.insert_hidden(js_key("trimEnd"), trim_end_fn.clone());
    p.insert_hidden(js_key("trimRight"), trim_end_fn);

    for (name, is_start) in [("padStart", true), ("padEnd", false)] {
        p.insert_hidden(js_key(name), Value::compiled_function(false, move |r, _, args| {
            let s = str_this(r)?;
            let max_len = to_number(&argument(args, 0))?.trunc();
            if max_len.is_nan() || max_len <= s.len() as f64 {
                return Ok(Value::text(&s));
            }
            let max_len = max_len as usize;
            let fill = match args.get(1) {
                None | Some(Value::Undefined) => vec![32u16],
                Some(v) => to_string(v.clone())?.primitive_text()?,
            };
            if fill.is_empty() {
                return Ok(Value::text(&s));
            }
            let pad_len = max_len - s.len();
            let mut pad = Vec::with_capacity(pad_len);
            while pad.len() < pad_len {
                let take = (pad_len - pad.len()).min(fill.len());
                pad.extend_from_slice(&fill[..take]);
            }
            let mut out = Vec::with_capacity(max_len);
            if is_start {
                out.extend_from_slice(&pad);
                out.extend_from_slice(&s);
            } else {
                out.extend_from_slice(&s);
                out.extend_from_slice(&pad);
            }
            Ok(Value::text(&out))
        }).with_builtin_signature(name, 1));
    }

}

fn install_string_unicode_and_match(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("isWellFormed"), Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        Ok(Value::Bool(std::char::decode_utf16(s.iter().copied()).all(|c| c.is_ok())))
    }).with_builtin_signature("isWellFormed", 0));

    p.insert_hidden(js_key("toWellFormed"), Value::compiled_function(false, move |r, _, _| {
        let s = str_this(r)?;
        let mut out = Vec::with_capacity(s.len());
        for c in std::char::decode_utf16(s.iter().copied()) {
            let ch = c.unwrap_or('\u{FFFD}');
            let mut buf = [0u16; 2];
            out.extend_from_slice(ch.encode_utf16(&mut buf));
        }
        Ok(Value::text(&out))
    }).with_builtin_signature("toWellFormed", 0));

    p.insert_hidden(js_key("normalize"), Value::compiled_function(false, move |r, _, args| {
        use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

        let input = str_this(r)?;
        let form = match argument(args, 0) {
            Value::Undefined => "NFC".to_owned(),
            value => String::from_utf16_lossy(&to_string(value)?.primitive_text()?),
        };
        let normalize: for<'a> fn(&'a [u16]) -> std::borrow::Cow<'a, [u16]> = match form.as_str() {
            "NFC" => |input| ComposingNormalizerBorrowed::new_nfc().normalize_utf16(input),
            "NFKC" => |input| ComposingNormalizerBorrowed::new_nfkc().normalize_utf16(input),
            "NFD" => |input| DecomposingNormalizerBorrowed::new_nfd().normalize_utf16(input),
            "NFKD" => |input| DecomposingNormalizerBorrowed::new_nfkd().normalize_utf16(input),
            _ => return Err(JsError::Thrown(Value::error("RangeError", "Invalid Unicode normalization form"))),
        };
        Ok(Value::text_vec(normalize_utf16(&input, normalize)))
    }).with_builtin_signature("normalize", 0));

    p.insert_hidden(js_key("match"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let re_arg = argument(args, 0);
        if let Some(matcher) = string_symbol_method(&re_arg, SYM_MATCH)? {
            return matcher.call_with_receiver(re_arg, &[r]);
        }
        let s = to_string(r)?;
        let re = regexp::regexp_create(re_arg)?;
        let sym_match = get(&re, &Value::Symbol(SYM_MATCH))?;
        sym_match.call_with_receiver(re, &[s])
    }).with_builtin_signature("match", 1));

    p.insert_hidden(js_key("matchAll"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let re_arg = argument(args, 0);
        if is_regexp(&re_arg)? {
            let flags = get(&re_arg, &Value::text_vec("flags".encode_utf16().collect()))?;
            let flags = to_string(require_object_coercible(flags)?)?.primitive_text()?;
            if !flags.contains(&(b'g' as u16)) {
                return Err(JsError::Thrown(Value::error("TypeError", "String.prototype.matchAll called with a non-global RegExp argument")));
            }
        }
        if let Some(matcher) = string_symbol_method(&re_arg, SYM_MATCH_ALL)? {
            return matcher.call_with_receiver(re_arg, &[r]);
        }
        let s = to_string(r)?;
        let pattern = if matches!(re_arg, Value::Undefined) { re_arg } else { to_string(re_arg)? };
        let re = regexp::regexp_function().construct(&[pattern, Value::static_text(&[b'g' as u16])])?;
        let sym_ma = get(&re, &Value::Symbol(SYM_MATCH_ALL))?;
        sym_ma.call_with_receiver(re, &[s])
    }).with_builtin_signature("matchAll", 1));

}

fn install_string_split(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("split"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let sep = argument(args, 0);
        let limit_arg = argument(args, 1);
        if let Some(splitter) = string_symbol_method(&sep, SYM_SPLIT)? {
            return splitter.call_with_receiver(sep, &[r, limit_arg]);
        }
        let s = to_string(r)?.primitive_text()?;
        let lim = if matches!(limit_arg, Value::Undefined) {
            u32::MAX
        } else {
            to_u32(to_number(&limit_arg)?)
        } as usize;
        if matches!(sep, Value::Undefined) {
            return Ok(Value::array(if lim == 0 { Vec::new() } else { vec![Value::text(&s)] }));
        }
        let pat = to_string(sep)?.primitive_text()?;
        if lim == 0 {
            return Ok(Value::array(Vec::new()));
        }
        if pat.is_empty() {
            let parts: Vec<Value> = s.iter().take(lim).map(|u| Value::text(&[*u])).collect();
            return Ok(Value::array(parts));
        }
        let mut parts = Vec::new();
        let mut pos = 0usize;
        while parts.len() < lim && pos + pat.len() <= s.len() {
            if let Some(rel) = s[pos..].windows(pat.len()).position(|w| w == pat.as_slice()) {
                parts.push(Value::text(&s[pos..pos + rel]));
                pos += rel + pat.len();
            } else {
                break;
            }
        }
        if parts.len() < lim {
            parts.push(Value::text(&s[pos..]));
        }
        Ok(Value::array(parts))
    }).with_builtin_signature("split", 2));

}

fn install_string_search_replace_all(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("replaceAll"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let search = argument(args, 0);
        let replace_val = argument(args, 1);
        if is_regexp(&search)? {
            let flags = get(&search, &Value::text_vec("flags".encode_utf16().collect()))?;
            let flags = to_string(require_object_coercible(flags)?)?.primitive_text()?;
            if !flags.contains(&(b'g' as u16)) {
                return Err(JsError::Thrown(Value::error("TypeError", "String.prototype.replaceAll called with a non-global RegExp argument")));
            }
        }
        if let Some(replacer) = string_symbol_method(&search, SYM_REPLACE)? {
            return replacer.call_with_receiver(search, &[r, replace_val]);
        }
        let input = to_string(r)?;
        let s = input.primitive_text()?;
        let search = to_string(search)?;
        let pat = search.primitive_text()?;
        let replacement = if replace_val.is_callable() {
            None
        } else {
            Some(to_string(replace_val.clone())?.primitive_text()?)
        };
        let mut out = Vec::new();
        let mut end = 0;
        let mut next = 0;
        while next <= s.len() {
            let start = if pat.is_empty() {
                next
            } else if let Some(offset) = s[next..].windows(pat.len()).position(|part| part == pat) {
                next + offset
            } else {
                break;
            };
            out.extend_from_slice(&s[end..start]);
            end = start + pat.len();
            if let Some(replacement) = &replacement {
                append_string_replacement(&mut out, replacement, &s, start, end);
            } else {
                let result = replace_val.clone().call(&[search.clone(), Value::Number(start as f64), input.clone()])?;
                out.extend(to_string(result)?.primitive_text()?);
            }
            next = start + pat.len().max(1);
        }
        out.extend_from_slice(&s[end..]);
        Ok(Value::text_vec(out))
    }).with_builtin_signature("replaceAll", 2));

    p.insert_hidden(js_key("search"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let re_arg = argument(args, 0);
        if let Some(searcher) = string_symbol_method(&re_arg, SYM_SEARCH)? {
            return searcher.call_with_receiver(re_arg, &[r]);
        }
        let s = to_string(r)?;
        let re = regexp::regexp_create(re_arg)?;
        let sym_search = get(&re, &Value::Symbol(SYM_SEARCH))?;
        sym_search.call_with_receiver(re, &[s])
    }).with_builtin_signature("search", 1));

}

fn install_string_replace(p: &mut ObjectStorage) {
    p.insert_hidden(js_key("replace"), Value::compiled_function(false, move |r, _, args| {
        let r = require_object_coercible(r)?;
        let search = argument(args, 0);
        let replace_val = argument(args, 1);
        if let Some(replacer) = string_symbol_method(&search, SYM_REPLACE)? {
            return replacer.call_with_receiver(search, &[r, replace_val]);
        }
        let input = to_string(r)?;
        let s = input.primitive_text()?;
        let search = to_string(search)?;
        let pat = search.primitive_text()?;
        let replacement = if replace_val.is_callable() {
            None
        } else {
            Some(to_string(replace_val.clone())?.primitive_text()?)
        };
        let position = if pat.is_empty() { Some(0) } else { s.windows(pat.len()).position(|w| w == pat.as_slice()) };
        let Some(start) = position else { return Ok(input); };
        let end = start + pat.len();
        let mut out = s[..start].to_vec();
        if let Some(replacement) = &replacement {
            append_string_replacement(&mut out, replacement, &s, start, end);
        } else {
            let result = replace_val.call(&[search, Value::Number(start as f64), input])?;
            out.extend(to_string(result)?.primitive_text()?);
        }
        out.extend_from_slice(&s[end..]);
        Ok(Value::text_vec(out))
    }).with_builtin_signature("replace", 2));
}
