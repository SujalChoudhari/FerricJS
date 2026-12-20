use crate::ferric_vm::*;

struct FastSync<'a> {
    stack: [Value; 32],
    locals: [Value; 16],
    sp: usize,
    pc: usize,
    bc: &'a Bytecode,
    this: &'a Value,
    args: &'a [Value],
    bindings: &'a [Binding],
}

impl<'a> FastSync<'a> {
    #[inline(always)]
    fn pop2(&mut self) -> (Value, Value) {
        self.sp -= 1;
        let r = std::mem::replace(&mut self.stack[self.sp], Value::Undefined);
        let l = std::mem::replace(&mut self.stack[self.sp - 1], Value::Undefined);
        (l, r)
    }

    #[inline(always)]
    fn step_load_store(&mut self, op: Op) -> JsResult<()> {
        match op {
            Op::LoadConst(idx) => {
                let v = match &self.bc.consts[idx as usize] {
                    ConstVal::Undefined => Value::Undefined,
                    ConstVal::Null => Value::Null,
                    ConstVal::Bool(b) => Value::Bool(*b),
                    ConstVal::Num(n) => Value::Number(*n),
                    ConstVal::Text(t) => Value::text(t),
                    ConstVal::Fn(sub) => make_callable(sub.clone(), self.bindings.to_vec()),
                };
                self.stack[self.sp] = v;
                self.sp += 1;
            }
            Op::LoadParam(idx) => {
                self.stack[self.sp] = self.args.get(idx as usize).cloned().unwrap_or(Value::Undefined);
                self.sp += 1;
            }
            Op::LoadLocal(idx) => {
                self.stack[self.sp] = self.locals[idx as usize].clone();
                self.sp += 1;
            }
            Op::StoreLocal(idx) => {
                self.locals[idx as usize] = self.stack[self.sp - 1].clone();
            }
            Op::LoadBinding(idx) => {
                self.stack[self.sp] = self.bindings[idx as usize].get()?;
                self.sp += 1;
            }
            Op::StoreBinding(idx) => {
                self.bindings[idx as usize].set(self.stack[self.sp - 1].clone(), true)?;
            }
            Op::InitBinding(idx) => {
                self.bindings[idx as usize].initialize(self.stack[self.sp - 1].clone());
            }
            Op::LoadGlobal(idx) => {
                self.stack[self.sp] = load_global(&self.bc.names[idx as usize])?;
                self.sp += 1;
            }
            Op::StoreGlobal(idx) => {
                store_global(&self.bc.names[idx as usize], self.stack[self.sp - 1].clone(), self.bc.strict)?;
            }
            Op::LoadThis => {
                self.stack[self.sp] = self.this.clone();
                self.sp += 1;
            }
            Op::Dup => {
                self.stack[self.sp] = self.stack[self.sp - 1].clone();
                self.sp += 1;
            }
            Op::Pop => self.sp -= 1,
            _ => {}
        }
        Ok(())
    }

    #[inline(always)]
    fn step_arith(&mut self, op: Op) -> JsResult<()> {
        match op {
            Op::Add => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a + b),
                    _ => runtime::add(l, r)?,
                };
            }
            Op::Sub => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a - b),
                    _ => Value::Number(l.number()? - r.number()?),
                };
            }
            Op::Mul => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a * b),
                    _ => Value::Number(l.number()? * r.number()?),
                };
            }
            Op::Div => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a / b),
                    _ => Value::Number(l.number()? / r.number()?),
                };
            }
            Op::Mod => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a % b),
                    _ => Value::Number(l.number()? % r.number()?),
                };
            }
            Op::Pow => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Number(l.number()?.powf(r.number()?));
            }
            Op::Neg => {
                let v = std::mem::replace(&mut self.stack[self.sp - 1], Value::Undefined);
                self.stack[self.sp - 1] = Value::Number(-v.number()?);
            }
            Op::Pos => {
                let v = std::mem::replace(&mut self.stack[self.sp - 1], Value::Undefined);
                self.stack[self.sp - 1] = Value::Number(v.number()?);
            }
            _ => {}
        }
        Ok(())
    }

    #[inline(always)]
    fn step_bit_cmp(&mut self, op: Op) -> JsResult<()> {
        match op {
            Op::Not => self.stack[self.sp - 1] = Value::Bool(!is_truthy(&self.stack[self.sp - 1])),
            Op::BitNot => {
                let v = std::mem::replace(&mut self.stack[self.sp - 1], Value::Undefined);
                self.stack[self.sp - 1] = Value::Number(runtime::bit_not(v.number()?));
            }
            Op::BitAnd => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Number(runtime::bit_and(l.number()?, r.number()?));
            }
            Op::BitOr => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Number(runtime::bit_or(l.number()?, r.number()?));
            }
            Op::BitXor => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Number(runtime::bit_xor(l.number()?, r.number()?));
            }
            Op::Shl => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Number(runtime::shl(l.number()?, r.number()?));
            }
            Op::Shr => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Number(runtime::shr(l.number()?, r.number()?));
            }
            Op::UShr => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Number(runtime::ushr(l.number()?, r.number()?));
            }
            Op::Lt => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a < b),
                    _ => runtime::compare(&l, &r, |o| o.is_lt())?,
                };
            }
            Op::Le => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a <= b),
                    _ => runtime::compare(&l, &r, |o| o.is_le())?,
                };
            }
            Op::Gt => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a > b),
                    _ => runtime::compare(&l, &r, |o| o.is_gt())?,
                };
            }
            Op::Ge => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a >= b),
                    _ => runtime::compare(&l, &r, |o| o.is_ge())?,
                };
            }
            _ => {}
        }
        Ok(())
    }

    #[inline(always)]
    fn step_relational(&mut self, op: Op) -> JsResult<()> {
        match op {
            Op::Eq => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Bool(runtime::loose_equal(&l, &r)?);
            }
            Op::Ne => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Bool(!runtime::loose_equal(&l, &r)?);
            }
            Op::StrictEq => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Bool(strict_eq(&l, &r));
            }
            Op::StrictNe => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = Value::Bool(!strict_eq(&l, &r));
            }
            Op::In => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = runtime::has_property(l, r)?;
            }
            Op::InstanceOf => {
                let (l, r) = self.pop2();
                self.stack[self.sp - 1] = runtime::instance_of(l, r)?;
            }
            Op::TypeOf => {
                self.stack[self.sp - 1] = self.stack[self.sp - 1].type_of();
            }
            _ => {}
        }
        Ok(())
    }

    #[inline(always)]
    fn step_jump_prop(&mut self, op: Op) -> JsResult<()> {
        let names = &self.bc.names;
        match op {
            Op::Jump(target) => self.pc = target,
            Op::JumpIfFalse(target) => {
                self.sp -= 1;
                if !is_truthy(&self.stack[self.sp]) {
                    self.pc = target;
                }
            }
            Op::JumpIfTrue(target) => {
                self.sp -= 1;
                if is_truthy(&self.stack[self.sp]) {
                    self.pc = target;
                }
            }
            Op::JumpIfNullish(target) => {
                if matches!(self.stack[self.sp - 1], Value::Undefined | Value::Null) {
                    self.pc = target;
                }
            }
            Op::NewArray(len) => {
                let start = self.sp - len as usize;
                let elems = self.stack[start..self.sp].to_vec();
                self.sp = start;
                self.stack[self.sp] = Value::array(elems);
                self.sp += 1;
            }
            Op::NewObject => {
                self.stack[self.sp] = Value::object();
                self.sp += 1;
            }
            Op::GetProp(idx) => {
                let key = Value::text(&names[idx as usize]);
                self.stack[self.sp - 1] = runtime::get(&self.stack[self.sp - 1], &key)?;
            }
            Op::GetElem => {
                self.sp -= 1;
                let key = std::mem::replace(&mut self.stack[self.sp], Value::Undefined);
                self.stack[self.sp - 1] = runtime::get(&self.stack[self.sp - 1], &key)?;
            }
            Op::SetProp(idx) => {
                self.sp -= 1;
                let val = std::mem::replace(&mut self.stack[self.sp], Value::Undefined);
                let key = Value::text(&names[idx as usize]);
                self.stack[self.sp - 1] = runtime::set_property(&self.stack[self.sp - 1], &key, val, self.bc.strict)?;
            }
            Op::DefineLiteralProp(idx) => {
                self.sp -= 2;
                let object = std::mem::replace(&mut self.stack[self.sp], Value::Undefined);
                let value = std::mem::replace(&mut self.stack[self.sp + 1], Value::Undefined);
                runtime::define_literal_property(
                    &object,
                    runtime::property_key(Value::text(&names[idx as usize]))?,
                    value,
                    true,
                )?;
            }
            Op::SetElem => {
                self.sp -= 2;
                let val = std::mem::replace(&mut self.stack[self.sp + 1], Value::Undefined);
                let key = std::mem::replace(&mut self.stack[self.sp], Value::Undefined);
                self.stack[self.sp - 1] = runtime::set_property(&self.stack[self.sp - 1], &key, val, self.bc.strict)?;
            }
            Op::DeleteElem => {
                let (target, key) = self.pop2();
                self.stack[self.sp - 1] = runtime::delete_property(target, key, self.bc.strict)?;
            }
            _ => {}
        }
        Ok(())
    }

    #[inline(always)]
    fn step_call_ctrl(&mut self, op: Op) -> JsResult<Option<Value>> {
        match op {
            Op::Call(argc) => {
                let start = self.sp - argc as usize;
                let callee = std::mem::replace(&mut self.stack[start - 1], Value::Undefined);
                let res = callee.call(&self.stack[start..self.sp])?;
                self.sp = start - 1;
                self.stack[self.sp] = res;
                self.sp += 1;
            }
            Op::CallMethod(name_idx, argc) => {
                let start = self.sp - argc as usize;
                let receiver = std::mem::replace(&mut self.stack[start - 1], Value::Undefined);
                let key = Value::text(&self.bc.names[name_idx as usize]);
                let callee = runtime::get(&receiver, &key)?;
                let res = callee.call_with_receiver(receiver, &self.stack[start..self.sp])?;
                self.sp = start - 1;
                self.stack[self.sp] = res;
                self.sp += 1;
            }
            Op::New(argc) => {
                let start = self.sp - argc as usize;
                let ctor = std::mem::replace(&mut self.stack[start - 1], Value::Undefined);
                let res = ctor.construct(&self.stack[start..self.sp])?;
                self.sp = start - 1;
                self.stack[self.sp] = res;
                self.sp += 1;
            }
            Op::MakeClosure(idx) => {
                let ConstVal::Fn(sub) = &self.bc.consts[idx as usize] else {
                    return Err("FerricVM: invalid closure constant".into());
                };
                self.stack[self.sp] = make_callable(sub.clone(), self.bindings.to_vec());
                self.sp += 1;
            }
            Op::Throw => {
                self.sp -= 1;
                return Err(JsError::Thrown(std::mem::replace(&mut self.stack[self.sp], Value::Undefined)));
            }
            Op::Return => {
                return Ok(Some(std::mem::replace(&mut self.stack[self.sp - 1], Value::Undefined)));
            }
            Op::PushTry(_) | Op::PopTry | Op::Yield | Op::Await => unreachable!(),
            _ => {}
        }
        Ok(None)
    }
}

pub(super) fn exec_sync_fast(
    bc: &Bytecode,
    this: &Value,
    args: &[Value],
    bindings: &[Binding],
) -> JsResult<Value> {
    let mut state = FastSync {
        stack: [const { Value::Undefined }; 32],
        locals: [const { Value::Undefined }; 16],
        sp: 0,
        pc: 0,
        bc,
        this,
        args,
        bindings,
    };
    while state.pc < bc.ops.len() {
        let op = bc.ops[state.pc];
        state.pc += 1;
        match op {
            Op::LoadConst(_) | Op::LoadParam(_) | Op::LoadLocal(_) | Op::StoreLocal(_)
            | Op::LoadBinding(_) | Op::StoreBinding(_) | Op::InitBinding(_)
            | Op::LoadGlobal(_) | Op::StoreGlobal(_) | Op::LoadThis | Op::Dup | Op::Pop => {
                state.step_load_store(op)?;
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Pow | Op::Neg | Op::Pos => {
                state.step_arith(op)?;
            }
            Op::Not | Op::BitNot | Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr
            | Op::UShr | Op::Lt | Op::Le | Op::Gt | Op::Ge => state.step_bit_cmp(op)?,
            Op::Eq | Op::Ne | Op::StrictEq | Op::StrictNe | Op::In | Op::InstanceOf
            | Op::TypeOf => state.step_relational(op)?,
            Op::Jump(_) | Op::JumpIfFalse(_) | Op::JumpIfTrue(_) | Op::JumpIfNullish(_)
            | Op::NewArray(_) | Op::NewObject | Op::GetProp(_) | Op::GetElem | Op::SetProp(_)
            | Op::DefineLiteralProp(_) | Op::SetElem | Op::DeleteElem => state.step_jump_prop(op)?,
            _ => {
                if let Some(res) = state.step_call_ctrl(op)? {
                    return Ok(res);
                }
            }
        }
    }
    Ok(if state.sp > 0 {
        std::mem::replace(&mut state.stack[state.sp - 1], Value::Undefined)
    } else {
        Value::Undefined
    })
}
