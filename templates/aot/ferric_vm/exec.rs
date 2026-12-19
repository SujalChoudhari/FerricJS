use super::*;

#[inline(always)]
pub(super) fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Undefined | Value::Hole | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::Text(t) => !t.is_empty(),
        _ => true,
    }
}

#[inline(always)]
pub(super) fn strict_eq(l: &Value, r: &Value) -> bool {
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

pub(super) fn load_global(name: &[u16]) -> JsResult<Value> {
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

pub(super) fn store_global(name: &[u16], value: Value, strict: bool) -> JsResult<Value> {
    let g = runtime::global_this();
    let key = Value::text(name);
    runtime::set_property(&g, &key, value, strict)
}

pub(super) fn lookup_builtin(name: &[u16]) -> Option<Value> {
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

pub(super) fn exec_sync_fast(
    bc: &Bytecode,
    this: &Value,
    args: &[Value],
    bindings: &[Binding],
) -> JsResult<Value> {
    let mut stack: [Value; 32] = [const { Value::Undefined }; 32];
    let mut locals: [Value; 16] = [const { Value::Undefined }; 16];
    let mut sp: usize = 0;
    let mut pc: usize = 0;
    let ops = &bc.ops;
    let consts = &bc.consts;
    let names = &bc.names;

    while pc < ops.len() {
        let op = ops[pc];
        pc += 1;
        match op {
            Op::LoadConst(idx) => {
                let v = match &consts[idx as usize] {
                    ConstVal::Undefined => Value::Undefined,
                    ConstVal::Null => Value::Null,
                    ConstVal::Bool(b) => Value::Bool(*b),
                    ConstVal::Num(n) => Value::Number(*n),
                    ConstVal::Text(t) => Value::text(t),
                    ConstVal::Fn(sub) => make_callable(sub.clone(), bindings.to_vec()),
                };
                stack[sp] = v;
                sp += 1;
            }
            Op::LoadParam(idx) => {
                stack[sp] = args.get(idx as usize).cloned().unwrap_or(Value::Undefined);
                sp += 1;
            }
            Op::LoadLocal(idx) => {
                stack[sp] = locals[idx as usize].clone();
                sp += 1;
            }
            Op::StoreLocal(idx) => {
                locals[idx as usize] = stack[sp - 1].clone();
            }
            Op::LoadBinding(idx) => {
                stack[sp] = bindings[idx as usize].get()?;
                sp += 1;
            }
            Op::StoreBinding(idx) => {
                bindings[idx as usize].set(stack[sp - 1].clone(), true)?;
            }
            Op::InitBinding(idx) => {
                bindings[idx as usize].initialize(stack[sp - 1].clone());
            }
            Op::LoadGlobal(idx) => {
                stack[sp] = load_global(&names[idx as usize])?;
                sp += 1;
            }
            Op::StoreGlobal(idx) => {
                store_global(&names[idx as usize], stack[sp - 1].clone(), bc.strict)?;
            }
            Op::LoadThis => {
                stack[sp] = this.clone();
                sp += 1;
            }
            Op::Dup => {
                stack[sp] = stack[sp - 1].clone();
                sp += 1;
            }
            Op::Pop => {
                sp -= 1;
            }
            Op::Add => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a + b),
                    _ => runtime::add(l, r)?,
                };
            }
            Op::Sub => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a - b),
                    _ => Value::Number(l.number()? - r.number()?),
                };
            }
            Op::Mul => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a * b),
                    _ => Value::Number(l.number()? * r.number()?),
                };
            }
            Op::Div => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a / b),
                    _ => Value::Number(l.number()? / r.number()?),
                };
            }
            Op::Mod => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a % b),
                    _ => Value::Number(l.number()? % r.number()?),
                };
            }
            Op::Pow => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(l.number()?.powf(r.number()?));
            }
            Op::Neg => {
                let v = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(-v.number()?);
            }
            Op::Pos => {
                let v = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(v.number()?);
            }
            Op::Not => {
                stack[sp - 1] = Value::Bool(!is_truthy(&stack[sp - 1]));
            }
            Op::BitNot => {
                let v = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(runtime::bit_not(v.number()?));
            }
            Op::BitAnd => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(runtime::bit_and(l.number()?, r.number()?));
            }
            Op::BitOr => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(runtime::bit_or(l.number()?, r.number()?));
            }
            Op::BitXor => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(runtime::bit_xor(l.number()?, r.number()?));
            }
            Op::Shl => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(runtime::shl(l.number()?, r.number()?));
            }
            Op::Shr => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(runtime::shr(l.number()?, r.number()?));
            }
            Op::UShr => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Number(runtime::ushr(l.number()?, r.number()?));
            }
            Op::Lt => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a < b),
                    _ => runtime::compare(&l, &r, |o| o.is_lt())?,
                };
            }
            Op::Le => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a <= b),
                    _ => runtime::compare(&l, &r, |o| o.is_le())?,
                };
            }
            Op::Gt => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a > b),
                    _ => runtime::compare(&l, &r, |o| o.is_gt())?,
                };
            }
            Op::Ge => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a >= b),
                    _ => runtime::compare(&l, &r, |o| o.is_ge())?,
                };
            }
            Op::Eq => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Bool(runtime::loose_equal(&l, &r)?);
            }
            Op::Ne => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Bool(!runtime::loose_equal(&l, &r)?);
            }
            Op::StrictEq => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Bool(strict_eq(&l, &r));
            }
            Op::StrictNe => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = Value::Bool(!strict_eq(&l, &r));
            }
            Op::In => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = runtime::has_property(l, r)?;
            }
            Op::InstanceOf => {
                sp -= 1;
                let r = std::mem::replace(&mut stack[sp], Value::Undefined);
                let l = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = runtime::instance_of(l, r)?;
            }
            Op::TypeOf => {
                stack[sp - 1] = stack[sp - 1].type_of();
            }
            Op::Jump(target) => pc = target,
            Op::JumpIfFalse(target) => {
                sp -= 1;
                if !is_truthy(&stack[sp]) {
                    pc = target;
                }
            }
            Op::JumpIfTrue(target) => {
                sp -= 1;
                if is_truthy(&stack[sp]) {
                    pc = target;
                }
            }
            Op::JumpIfNullish(target) => {
                if matches!(stack[sp - 1], Value::Undefined | Value::Null) {
                    pc = target;
                }
            }
            Op::NewArray(len) => {
                let start = sp - len as usize;
                let elems = stack[start..sp].to_vec();
                sp = start;
                stack[sp] = Value::array(elems);
                sp += 1;
            }
            Op::NewObject => {
                stack[sp] = Value::object();
                sp += 1;
            }
            Op::GetProp(idx) => {
                let key = Value::text(&names[idx as usize]);
                stack[sp - 1] = runtime::get(&stack[sp - 1], &key)?;
            }
            Op::GetElem => {
                sp -= 1;
                let key = std::mem::replace(&mut stack[sp], Value::Undefined);
                stack[sp - 1] = runtime::get(&stack[sp - 1], &key)?;
            }
            Op::SetProp(idx) => {
                sp -= 1;
                let val = std::mem::replace(&mut stack[sp], Value::Undefined);
                let key = Value::text(&names[idx as usize]);
                stack[sp - 1] = runtime::set_property(&stack[sp - 1], &key, val, bc.strict)?;
            }
            Op::DefineLiteralProp(idx) => {
                sp -= 2;
                let object = std::mem::replace(&mut stack[sp], Value::Undefined);
                let value = std::mem::replace(&mut stack[sp + 1], Value::Undefined);
                runtime::define_literal_property(&object, runtime::property_key(Value::text(&names[idx as usize]))?, value, true)?;
            }
            Op::SetElem => {
                sp -= 2;
                let val = std::mem::replace(&mut stack[sp + 1], Value::Undefined);
                let key = std::mem::replace(&mut stack[sp], Value::Undefined);
                stack[sp - 1] = runtime::set_property(&stack[sp - 1], &key, val, bc.strict)?;
            }
            Op::DeleteElem => {
                sp -= 1;
                let key = std::mem::replace(&mut stack[sp], Value::Undefined);
                let target = std::mem::replace(&mut stack[sp - 1], Value::Undefined);
                stack[sp - 1] = runtime::delete_property(target, key, bc.strict)?;
            }
            Op::Call(argc) => {
                let start = sp - argc as usize;
                let callee = std::mem::replace(&mut stack[start - 1], Value::Undefined);
                let res = callee.call(&stack[start..sp])?;
                sp = start - 1;
                stack[sp] = res;
                sp += 1;
            }
            Op::CallMethod(name_idx, argc) => {
                let start = sp - argc as usize;
                let receiver = std::mem::replace(&mut stack[start - 1], Value::Undefined);
                let key = Value::text(&names[name_idx as usize]);
                let callee = runtime::get(&receiver, &key)?;
                let res = callee.call_with_receiver(receiver, &stack[start..sp])?;
                sp = start - 1;
                stack[sp] = res;
                sp += 1;
            }
            Op::New(argc) => {
                let start = sp - argc as usize;
                let ctor = std::mem::replace(&mut stack[start - 1], Value::Undefined);
                let res = ctor.construct(&stack[start..sp])?;
                sp = start - 1;
                stack[sp] = res;
                sp += 1;
            }
            Op::MakeClosure(idx) => {
                let ConstVal::Fn(sub) = &consts[idx as usize] else {
                    return Err("FerricVM: invalid closure constant".into());
                };
                stack[sp] = make_callable(sub.clone(), bindings.to_vec());
                sp += 1;
            }
            Op::Throw => {
                sp -= 1;
                return Err(JsError::Thrown(std::mem::replace(&mut stack[sp], Value::Undefined)));
            }
            Op::Return => {
                return Ok(std::mem::replace(&mut stack[sp - 1], Value::Undefined));
            }
            Op::PushTry(_) | Op::PopTry | Op::Yield | Op::Await => unreachable!(),
        }
    }
    Ok(if sp > 0 {
        std::mem::replace(&mut stack[sp - 1], Value::Undefined)
    } else {
        Value::Undefined
    })
}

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
        FunctionKind::Generator => {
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
        FunctionKind::AsyncGenerator => {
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
    }
}

pub(super) fn iter_result(value: Value, done: bool) -> JsResult<Value> {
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
