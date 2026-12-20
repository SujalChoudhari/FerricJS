use super::*;

#[inline(always)]
pub(in crate::ferric_vm) fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Undefined | Value::Hole | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::Text(t) => !t.is_empty(),
        _ => true,
    }
}

#[inline(always)]
pub(in crate::ferric_vm) fn strict_eq(l: &Value, r: &Value) -> bool {
    match (l, r) {
        (Value::Undefined | Value::Hole, Value::Undefined | Value::Hole) => true,
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::Text(a), Value::Text(b)) => a == b,
        (Value::Object(a), Value::Object(b)) => Rc::ptr_eq(a, b),
        (Value::Array(a), Value::Array(b)) => a.ptr_eq(b),
        (Value::Function(a), Value::Function(b)) => Rc::ptr_eq(a, b),
        (Value::Error(a), Value::Error(b)) => Rc::ptr_eq(a, b),
        (Value::Promise(a), Value::Promise(b)) => a.same(b),
        _ => false,
    }
}

pub(in crate::ferric_vm) fn load_global(name: &[u16]) -> JsResult<Value> {
    let g = runtime::global_this();
    let key = Value::text(name);
    if let Value::Bool(_) = runtime::has_own(g.clone(), key.clone())? {
        // fast check below via runtime::get
    }
    if let Some(builtin) = lookup_builtin(name) {
        // Prefer user-exposed global binding if present, otherwise builtin
        if let Ok(val) = runtime::get(&g, &key)
            && !matches!(val, Value::Undefined)
        {
            return Ok(val);
        }
        return Ok(builtin);
    }
    runtime::get(&g, &key)
}

pub(in crate::ferric_vm) fn store_global(name: &[u16], value: Value, strict: bool) -> JsResult<Value> {
    let g = runtime::global_this();
    let key = Value::text(name);
    runtime::set_property(&g, &key, value, strict)
}

pub(in crate::ferric_vm) fn lookup_builtin(name: &[u16]) -> Option<Value> {
    let s = String::from_utf16_lossy(name);
    match s.as_str() {
        "globalThis" => Some(runtime::global_this()),
        "undefined" => Some(Value::Undefined),
        "NaN" => Some(Value::Number(f64::NAN)),
        "Infinity" => Some(Value::Number(f64::INFINITY)),
        "JSON" => Some(runtime::json_object()),
        "Function" => Some(Value::compiled_function(true, |_, _, args| {
            dynamic_function(FunctionKind::Normal, args)
        })),
        "AsyncFunction" => Some(Value::compiled_function(true, |_, _, args| {
            dynamic_function(FunctionKind::Async, args)
        })),
        "GeneratorFunction" => Some(Value::compiled_function(true, |_, _, args| {
            dynamic_function(FunctionKind::Generator, args)
        })),
        "AsyncGeneratorFunction" => Some(Value::compiled_function(true, |_, _, args| {
            dynamic_function(FunctionKind::AsyncGenerator, args)
        })),
        "eval" => Some(Value::compiled_function(false, |_, _, args| {
            indirect_eval(args)
        })),
        "Error" => Some(runtime::error_constructor("Error")),
        "TypeError" => Some(runtime::error_constructor("TypeError")),
        "ReferenceError" => Some(runtime::error_constructor("ReferenceError")),
        "SyntaxError" => Some(runtime::error_constructor("SyntaxError")),
        "RangeError" => Some(runtime::error_constructor("RangeError")),
        "Promise" => Some(runtime::promise::promise_function()),
        "parseInt" => Some(Value::compiled_function(false, |_, _, args| {
            let v = args.first().cloned().unwrap_or(Value::Undefined);
            let r = args.get(1).cloned();
            Ok(Value::Number(runtime::parse_int(v, r)?))
        })),
        "Number" => Some(runtime::number_function()),
        "String" => Some(runtime::string_function()),
        "Boolean" => Some(runtime::boolean_function()),
        "Object" => Some(runtime::object_function()),
        "Array" => Some(Value::compiled_function(true, |_, _, args| {
            runtime::array_new(args.to_vec())
        })),
        "console" => {
            let obj = Value::object();
            let log = Value::compiled_function(false, |_, _, args| {
                for a in args {
                    runtime::log(a.clone())?;
                }
                Ok(Value::Undefined)
            });
            let _ = runtime::set(&obj, &Value::text(&"log".encode_utf16().collect::<Vec<_>>()), log);
            Some(obj)
        }
        "Math" => Some(runtime::math_object()),
        _ => None,
    }
}

pub fn make_callable(bc: Rc<Bytecode>, bindings: Vec<Binding>) -> Value {
    let source = bc.source.clone();
    let kind = bc.kind;
    let fn_val = Value::compiled_function(kind == FunctionKind::Normal, move |this, _, args| {
        if kind == FunctionKind::Normal
            && bc.num_locals <= 16
            && !bc.ops.iter().any(|op| matches!(op, Op::PushTry(_) | Op::Yield | Op::Await))
        {
            return exec_sync_fast(&bc, &this, args, &bindings);
        }
        exec_bytecode(bc.clone(), this, args, bindings.clone())
    });
    let fn_val = match kind {
        FunctionKind::Normal => fn_val,
        FunctionKind::Async => fn_val.with_function_kind_prototype(true, false),
        FunctionKind::Generator => fn_val.with_function_kind_prototype(false, true),
        FunctionKind::AsyncGenerator => fn_val.with_function_kind_prototype(true, true),
    };
    if let Some(src) = source {
        let to_str = Value::compiled_function(false, move |_, _, _| {
            Ok(Value::text_vec(src.encode_utf16().collect()))
        });
        let _ = runtime::set(
            &fn_val,
            &Value::text(&"toString".encode_utf16().collect::<Vec<_>>()),
            to_str,
        );
    }
    fn_val
}


mod fast_sync;
use fast_sync::*;

pub fn exec_bytecode(
    bc: Rc<Bytecode>,
    this: Value,
    args: &[Value],
    bindings: Vec<Binding>,
) -> JsResult<Value> {
    match bc.kind {
        FunctionKind::Normal => {
            if bc.num_locals <= 16 && !bc.ops.iter().any(|op| matches!(op, Op::PushTry(_) | Op::Yield | Op::Await)) {
                return exec_sync_fast(&bc, &this, args, &bindings);
            }
            let mut frame = VmFrame::new(bc, this, args, bindings);
            match frame.run()? {
                StepResult::Returned(v) => Ok(v),
                StepResult::Yielded(_) | StepResult::Awaited(_) => {
                    Err("FerricVM: unexpected yield/await in synchronous function".into())
                }
            }
        }
        FunctionKind::Async => {
            let mut frame = VmFrame::new(bc, this, args, bindings);
            Ok(runtime::promise::spawn(async move {
                loop {
                    match frame.run()? {
                        StepResult::Returned(v) => return Ok(v),
                        StepResult::Awaited(p) => {
                            let resolved = runtime::promise::await_value(p).await?;
                            frame.stack.push(resolved);
                        }
                        StepResult::Yielded(_) => {
                            return Err("FerricVM: unexpected yield in async function".into());
                        }
                    }
                }
            }))
        }
        FunctionKind::Generator => exec_generator(bc, this, args, bindings),
        FunctionKind::AsyncGenerator => exec_async_generator(bc, this, args, bindings),
    }
}

fn exec_generator(bc: Rc<Bytecode>, this: Value, args: &[Value], bindings: Vec<Binding>) -> JsResult<Value> {
            let frame = Rc::new(RefCell::new(VmFrame::new(bc, this, args, bindings)));
            let done = Rc::new(RefCell::new(false));
            let gen_obj = Value::object();

            let f_next = frame.clone();
            let d_next = done.clone();
            let next_fn = Value::compiled_function(false, move |_, _, args| {
                if *d_next.borrow() {
                    return iter_result(Value::Undefined, true);
                }
                let sent = args.first().cloned().unwrap_or(Value::Undefined);
                let mut fr = f_next.borrow_mut();
                if fr.pc > 0 {
                    fr.stack.push(sent);
                }
                match fr.run() {
                    Ok(StepResult::Yielded(v)) => iter_result(v, false),
                    Ok(StepResult::Returned(v)) => {
                        *d_next.borrow_mut() = true;
                        iter_result(v, true)
                    }
                    Ok(StepResult::Awaited(_)) => Err("FerricVM: unexpected await in generator".into()),
                    Err(e) => {
                        *d_next.borrow_mut() = true;
                        Err(e)
                    }
                }
            });

            let d_ret = done.clone();
            let ret_fn = Value::compiled_function(false, move |_, _, args| {
                *d_ret.borrow_mut() = true;
                iter_result(args.first().cloned().unwrap_or(Value::Undefined), true)
            });

            let _ = runtime::set(&gen_obj, &Value::text(&"next".encode_utf16().collect::<Vec<_>>()), next_fn);
            let _ = runtime::set(&gen_obj, &Value::text(&"return".encode_utf16().collect::<Vec<_>>()), ret_fn);
            Ok(gen_obj)

}

fn exec_async_generator(bc: Rc<Bytecode>, this: Value, args: &[Value], bindings: Vec<Binding>) -> JsResult<Value> {
            let frame = Rc::new(RefCell::new(VmFrame::new(bc, this, args, bindings)));
            let done = Rc::new(RefCell::new(false));
            let gen_obj = Value::object();

            let f_next = frame.clone();
            let d_next = done.clone();
            let next_fn = Value::compiled_function(false, move |_, _, args| {
                let f_inner = f_next.clone();
                let d_inner = d_next.clone();
                let sent = args.first().cloned().unwrap_or(Value::Undefined);
                Ok(runtime::promise::spawn(async move {
                    if *d_inner.borrow() {
                        return iter_result(Value::Undefined, true);
                    }
                    let mut first = true;
                    loop {
                        let step = {
                            let mut fr = f_inner.borrow_mut();
                            if first && fr.pc > 0 {
                                fr.stack.push(sent.clone());
                            }
                            first = false;
                            fr.run()
                        };
                        match step {
                            Ok(StepResult::Yielded(v)) => return iter_result(v, false),
                            Ok(StepResult::Returned(v)) => {
                                *d_inner.borrow_mut() = true;
                                return iter_result(v, true);
                            }
                            Ok(StepResult::Awaited(p)) => {
                                let resolved = runtime::promise::await_value(p).await?;
                                f_inner.borrow_mut().stack.push(resolved);
                            }
                            Err(e) => {
                                *d_inner.borrow_mut() = true;
                                return Err(e);
                            }
                        }
                    }
                }))
            });
            let _ = runtime::set(&gen_obj, &Value::text(&"next".encode_utf16().collect::<Vec<_>>()), next_fn);
            Ok(gen_obj)

}

pub(in crate::ferric_vm) fn iter_result(value: Value, done: bool) -> JsResult<Value> {
    let obj = Value::object();
    runtime::set(&obj, &Value::text(&"value".encode_utf16().collect::<Vec<_>>()), value)?;
    runtime::set(&obj, &Value::text(&"done".encode_utf16().collect::<Vec<_>>()), Value::Bool(done))?;
    Ok(obj)
}

pub fn install_globals() -> JsResult<()> {
    let g = runtime::global_this();
    let eval_fn = Value::compiled_function(false, |_, _, args| indirect_eval(args));
    let fn_ctor = Value::compiled_function(true, |_, _, args| {
        dynamic_function(FunctionKind::Normal, args)
    });
    let async_fn_ctor = Value::compiled_function(true, |_, _, args| {
        dynamic_function(FunctionKind::Async, args)
    });
    let gen_fn_ctor = Value::compiled_function(true, |_, _, args| {
        dynamic_function(FunctionKind::Generator, args)
    });
    let async_gen_fn_ctor = Value::compiled_function(true, |_, _, args| {
        dynamic_function(FunctionKind::AsyncGenerator, args)
    });
    runtime::set(&g, &Value::text(&"eval".encode_utf16().collect::<Vec<_>>()), eval_fn)?;
    runtime::set(&g, &Value::text(&"Function".encode_utf16().collect::<Vec<_>>()), fn_ctor)?;
    runtime::set(&g, &Value::text(&"AsyncFunction".encode_utf16().collect::<Vec<_>>()), async_fn_ctor)?;
    runtime::set(&g, &Value::text(&"GeneratorFunction".encode_utf16().collect::<Vec<_>>()), gen_fn_ctor)?;
    runtime::set(&g, &Value::text(&"AsyncGeneratorFunction".encode_utf16().collect::<Vec<_>>()), async_gen_fn_ctor)?;
    Ok(())
}

pub fn import_runtime_module(referrer_path: &str, request: &str) -> Value {
    #[cfg(feature = "parser")]
    {
        compiler::load_runtime_module(referrer_path, request)
    }
    #[cfg(not(feature = "parser"))]
    {
        let _ = (referrer_path, request);
        runtime::promise::spawn(async move {
            Err(JsError::Thrown(Value::error(
                "TypeError",
                "FerricVM: runtime parser feature is not enabled for dynamic module loading",
            )))
        })
    }
}

pub fn direct_eval(
    args: &[Value],
    env: &[(&str, Binding)],
    strict: bool,
    this: Value,
) -> JsResult<Value> {
    let Some(first) = args.first() else {
        return Ok(Value::Undefined);
    };
    let Value::Text(text) = first else {
        return Ok(first.clone());
    };
    let source = String::from_utf16_lossy(text);
    #[cfg(feature = "parser")]
    {
        compiler::eval_source(&source, env, strict, this)
    }
    #[cfg(not(feature = "parser"))]
    {
        let _ = (source, env, strict, this);
        Err("FerricVM: runtime parser feature is not enabled".into())
    }
}

pub fn indirect_eval(args: &[Value]) -> JsResult<Value> {
    direct_eval(args, &[], false, runtime::global_this())
}

pub fn dynamic_function(kind: FunctionKind, args: &[Value]) -> JsResult<Value> {
    #[cfg(feature = "parser")]
    {
        compiler::compile_dynamic_function(kind, args)
    }
    #[cfg(not(feature = "parser"))]
    {
        let _ = (kind, args);
        Err("FerricVM: runtime parser feature is not enabled".into())
    }
}
