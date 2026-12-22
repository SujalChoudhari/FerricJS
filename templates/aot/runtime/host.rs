use std::{
    fmt::Display,
    fs,
    io::{self, Read, Write},
};

use super::{JsError, JsResult, Value};

fn type_error(message: impl Into<String>) -> JsError {
    JsError::Thrown(Value::error("TypeError", message))
}

fn range_error(message: impl Into<String>) -> JsError {
    JsError::Thrown(Value::error("RangeError", message))
}

fn io_error(error: impl Display) -> JsError {
    JsError::Thrown(Value::error("Error", error.to_string()))
}

fn check_arity(args: &[Value], expected: usize) -> JsResult<()> {
    if args.len() != expected {
        return Err(type_error(format!(
            "expected {expected} arguments, received {}",
            args.len()
        )));
    }
    Ok(())
}

fn expect_string(args: &[Value], index: usize) -> JsResult<String> {
    let value = args
        .get(index)
        .ok_or_else(|| type_error("missing argument"))?;
    let Value::Text(text) = value else {
        return Err(type_error(format!("argument {}: expected string", index + 1)));
    };
    String::from_utf16(text).map_err(|_| {
        type_error(format!(
            "argument {}: expected a string representable as UTF-8",
            index + 1
        ))
    })
}

fn expect_number(args: &[Value], index: usize) -> JsResult<f64> {
    let value = args
        .get(index)
        .ok_or_else(|| type_error("missing argument"))?;
    let Value::Number(number) = *value else {
        return Err(type_error(format!("argument {}: expected number", index + 1)));
    };
    Ok(number)
}

fn host_fn(
    name: &'static str,
    arity: usize,
    body: fn(&[Value]) -> JsResult<Value>,
) -> Value {
    Value::function(move |args| {
        check_arity(args, arity)?;
        body(args)
    })
    .with_builtin_signature(name, arity as u8)
}

fn args(_: &[Value]) -> JsResult<Value> {
    let mut values = Vec::new();
    for arg in std::env::args_os().skip(1) {
        let text = arg
            .into_string()
            .map_err(|_| io_error("process argument is not valid UTF-8"))?;
        values.push(Value::text_vec(text.encode_utf16().collect()));
    }
    Ok(Value::array(values))
}

fn read_stdin(_: &[Value]) -> JsResult<Value> {
    let mut text = String::new();
    io::stdin()
        .lock()
        .read_to_string(&mut text)
        .map_err(io_error)?;
    Ok(Value::text_vec(text.encode_utf16().collect()))
}

fn write_stdout(args: &[Value]) -> JsResult<Value> {
    let text = expect_string(args, 0)?;
    io::stdout()
        .lock()
        .write_all(text.as_bytes())
        .map_err(io_error)?;
    Ok(Value::Undefined)
}

fn write_stderr(args: &[Value]) -> JsResult<Value> {
    let text = expect_string(args, 0)?;
    io::stderr()
        .lock()
        .write_all(text.as_bytes())
        .map_err(io_error)?;
    Ok(Value::Undefined)
}

fn exit(args: &[Value]) -> JsResult<Value> {
    let code = expect_number(args, 0)?;
    if !(0.0..=255.0).contains(&code) || code.fract() != 0.0 {
        return Err(range_error("exit status must be an integer from 0 to 255"));
    }
    io::stdout().lock().flush().map_err(io_error)?;
    io::stderr().lock().flush().map_err(io_error)?;
    std::process::exit(code as i32)
}

fn read_text(args: &[Value]) -> JsResult<Value> {
    let path = expect_string(args, 0)?;
    let text = fs::read_to_string(&path).map_err(|error| io_error(format!("{path}: {error}")))?;
    Ok(Value::text_vec(text.encode_utf16().collect()))
}

fn write_text(args: &[Value]) -> JsResult<Value> {
    let path = expect_string(args, 0)?;
    let text = expect_string(args, 1)?;
    fs::write(&path, text).map_err(|error| io_error(format!("{path}: {error}")))?;
    Ok(Value::Undefined)
}

pub fn export(specifier: &str, name: &str) -> JsResult<Value> {
    match (specifier, name) {
        ("ferric:cli", "args") => Ok(host_fn("args", 0, args)),
        ("ferric:cli", "readStdin") => Ok(host_fn("readStdin", 0, read_stdin)),
        ("ferric:cli", "writeStdout") => Ok(host_fn("writeStdout", 1, write_stdout)),
        ("ferric:cli", "writeStderr") => Ok(host_fn("writeStderr", 1, write_stderr)),
        ("ferric:cli", "exit") => Ok(host_fn("exit", 1, exit)),
        ("ferric:fs", "readText") => Ok(host_fn("readText", 1, read_text)),
        ("ferric:fs", "writeText") => Ok(host_fn("writeText", 2, write_text)),
        _ => Err(type_error(format!(
            "unavailable host export {specifier:?}:{name:?}"
        ))),
    }
}
