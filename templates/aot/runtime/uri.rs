use super::*;

pub(super) fn malformed_uri() -> JsError {
    JsError::Thrown(Value::error("URIError", "URI malformed"))
}

pub(super) fn encode_uri(args: &[Value], component: bool) -> JsResult<Value> {
    let units = to_string(argument(args, 0))?.primitive_text()?;
    let text = String::from_utf16(&units).map_err(|_| malformed_uri())?;
    Ok(Value::text_vec(date::encode_uri_impl(&text, component)?.encode_utf16().collect()))
}

pub(super) fn decode_uri(args: &[Value], component: bool) -> JsResult<Value> {
    let input = to_string(argument(args, 0))?.primitive_text()?;
    let mut output = Vec::with_capacity(input.len());
    let mut bytes = Vec::new();
    let mut offset = 0;
    while let Some(&unit) = input.get(offset) {
        if unit != u16::from(b'%') {
            output.push(unit);
            offset += 1;
            continue;
        }
        let mut escaped = offset;
        bytes.clear();
        while input.get(offset) == Some(&u16::from(b'%')) {
            let nibble = |index| {
                input.get(index).and_then(|&unit| char::from_u32(u32::from(unit)))
                    .and_then(|ch| ch.to_digit(16))
                    .ok_or_else(malformed_uri)
            };
            bytes.push((nibble(offset + 1)? * 16 + nibble(offset + 2)?) as u8);
            offset += 3;
        }
        for ch in std::str::from_utf8(&bytes).map_err(|_| malformed_uri())?.chars() {
            let end = escaped + 3 * ch.len_utf8();
            if !component && ch.is_ascii() && b";/?:@&=+$,#".contains(&(ch as u8)) {
                output.extend_from_slice(&input[escaped..end]);
            } else {
                output.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
            }
            escaped = end;
        }
    }
    Ok(Value::text_vec(output))
}

