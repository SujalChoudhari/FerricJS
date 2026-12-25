use std::{
    fs,
    io::{self, Read, Write},
};

use super::{JsError, JsResult, Value};

fn check_arity(args: &[Value], expected: usize) -> JsResult<()> {
    if args.len() != expected {
        return Err(JsError::Thrown(Value::error(
            "TypeError",
            format!("expected {expected} arguments, received {}", args.len()),
        )));
    }
    Ok(())
}

fn require_utf8_string(args: &[Value], index: usize) -> JsResult<String> {
    let Some(value) = args.get(index) else {
        return Err(JsError::Thrown(Value::error(
            "TypeError",
            "missing argument",
        )));
    };
    let Value::Text(units) = value else {
        return Err(JsError::Thrown(Value::error(
            "TypeError",
            format!("argument {}: expected string", index + 1),
        )));
    };
    String::from_utf16(units).map_err(|_| {
        JsError::Thrown(Value::error(
            "TypeError",
            format!("argument {}: expected a string representable as UTF-8", index + 1),
        ))
    })
}

fn io_err(message: impl Into<String>) -> JsError {
    JsError::Thrown(Value::error("Error", message))
}

pub fn cli_args(args: &[Value]) -> JsResult<Value> {
    check_arity(args, 0)?;
    let mut values = Vec::new();
    for arg in std::env::args_os().skip(1) {
        let text = arg
            .into_string()
            .map_err(|_| io_err("process argument is not valid UTF-8"))?;
        values.push(Value::text_vec(text.encode_utf16().collect()));
    }
    Ok(Value::array(values))
}

pub fn cli_read_stdin(args: &[Value]) -> JsResult<Value> {
    check_arity(args, 0)?;
    let mut text = String::new();
    io::stdin()
        .lock()
        .read_to_string(&mut text)
        .map_err(|error| io_err(error.to_string()))?;
    Ok(Value::text_vec(text.encode_utf16().collect()))
}

pub fn cli_write_stdout(args: &[Value]) -> JsResult<Value> {
    check_arity(args, 1)?;
    let text = require_utf8_string(args, 0)?;
    io::stdout()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|error| io_err(error.to_string()))?;
    Ok(Value::Undefined)
}

pub fn cli_write_stderr(args: &[Value]) -> JsResult<Value> {
    check_arity(args, 1)?;
    let text = require_utf8_string(args, 0)?;
    io::stderr()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|error| io_err(error.to_string()))?;
    Ok(Value::Undefined)
}

pub fn cli_exit(args: &[Value]) -> JsResult<Value> {
    check_arity(args, 1)?;
    let Value::Number(code) = args[0] else {
        return Err(JsError::Thrown(Value::error(
            "TypeError",
            "argument 1: expected number",
        )));
    };
    if !(0.0..=255.0).contains(&code) || code.fract() != 0.0 {
        return Err(JsError::Thrown(Value::error(
            "RangeError",
            "exit status must be an integer from 0 to 255",
        )));
    }
    io::stdout()
        .lock()
        .flush()
        .map_err(|error| io_err(error.to_string()))?;
    io::stderr()
        .lock()
        .flush()
        .map_err(|error| io_err(error.to_string()))?;
    std::process::exit(code as i32)
}

pub fn fs_read_text(args: &[Value]) -> JsResult<Value> {
    check_arity(args, 1)?;
    let path = require_utf8_string(args, 0)?;
    let text = fs::read_to_string(&path).map_err(|error| io_err(format!("{path}: {error}")))?;
    Ok(Value::text_vec(text.encode_utf16().collect()))
}

pub fn fs_write_text(args: &[Value]) -> JsResult<Value> {
    check_arity(args, 2)?;
    let path = require_utf8_string(args, 0)?;
    let text = require_utf8_string(args, 1)?;
    fs::write(&path, text).map_err(|error| io_err(format!("{path}: {error}")))?;
    Ok(Value::Undefined)
}
