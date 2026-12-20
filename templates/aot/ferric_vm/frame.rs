use super::*;

#[derive(Clone)]
pub(super) struct VmFrame {
    pub(super) bc: Rc<Bytecode>,
    pub(super) pc: usize,
    pub(super) this: Value,
    pub(super) args: Vec<Value>,
    pub(super) locals: Vec<Value>,
    pub(super) bindings: Vec<Binding>,
    pub(super) stack: Vec<Value>,
    pub(super) try_stack: Vec<(usize, usize)>,
}

pub(super) enum StepResult {
    Returned(Value),
    Yielded(Value),
    Awaited(Value),
}

impl VmFrame {
    pub(super) fn new(bc: Rc<Bytecode>, this: Value, args: &[Value], bindings: Vec<Binding>) -> Self {
        let locals = vec![Value::Undefined; bc.num_locals as usize];
        Self {
            bc,
            pc: 0,
            this,
            args: args.to_vec(),
            locals,
            bindings,
            stack: Vec::with_capacity(16),
            try_stack: Vec::new(),
        }
    }

    pub(super) fn run(&mut self) -> JsResult<StepResult> {
        loop {
            match self.step_loop() {
                Ok(res) => return Ok(res),
                Err(err) => {
                    if let Some((catch_pc, stack_len)) = self.try_stack.pop() {
                        self.stack.truncate(stack_len);
                        let thrown = match err {
                            JsError::Thrown(v) => v,
                            JsError::Runtime(msg) => Value::error("Error", msg),
                        };
                        self.stack.push(thrown);
                        self.pc = catch_pc;
                    } else {
                        return Err(err);
                    }
                }
            }
        }
    }

    #[inline(always)]
    pub(super) fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or(Value::Undefined)
    }

    pub(super) fn step_loop(&mut self) -> JsResult<StepResult> {
        let bc = self.bc.clone();
        while self.pc < bc.ops.len() {
            let op = bc.ops[self.pc];
            self.pc += 1;
            if let Some(res) = self.step_op(&bc, op)? {
                return Ok(res);
            }
        }
        Ok(StepResult::Returned(
            self.stack.pop().unwrap_or(Value::Undefined),
        ))
    }

    fn step_op(&mut self, bc: &Bytecode, op: Op) -> JsResult<Option<StepResult>> {
        match op {
            Op::LoadConst(_)
            | Op::LoadParam(_)
            | Op::LoadLocal(_)
            | Op::StoreLocal(_)
            | Op::LoadBinding(_)
            | Op::StoreBinding(_)
            | Op::InitBinding(_)
            | Op::LoadGlobal(_)
            | Op::StoreGlobal(_)
            | Op::LoadThis
            | Op::Dup
            | Op::Pop => self.step_load_store(bc, op)?,
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Pow | Op::Neg | Op::Pos => {
                self.step_arith(op)?
            }
            Op::Not
            | Op::BitNot
            | Op::BitAnd
            | Op::BitOr
            | Op::BitXor
            | Op::Shl
            | Op::Shr
            | Op::UShr
            | Op::Lt
            | Op::Le
            | Op::Gt
            | Op::Ge => self.step_bit_cmp(op)?,
            Op::Eq | Op::Ne | Op::StrictEq | Op::StrictNe | Op::In | Op::InstanceOf | Op::TypeOf => {
                self.step_relational(op)?
            }
            Op::Jump(_)
            | Op::JumpIfFalse(_)
            | Op::JumpIfTrue(_)
            | Op::JumpIfNullish(_)
            | Op::NewArray(_)
            | Op::NewObject
            | Op::GetProp(_)
            | Op::GetElem
            | Op::SetProp(_)
            | Op::DefineLiteralProp(_)
            | Op::SetElem
            | Op::DeleteElem => self.step_jump_prop(bc, op)?,
            _ => return self.step_call_ctrl(bc, op),
        }
        Ok(None)
    }

    fn step_load_store(&mut self, bc: &Bytecode, op: Op) -> JsResult<()> {
        let consts = &bc.consts;
        let names = &bc.names;
        match op {
            Op::LoadConst(idx) => {
                let v = match &consts[idx as usize] {
                    ConstVal::Undefined => Value::Undefined,
                    ConstVal::Null => Value::Null,
                    ConstVal::Bool(b) => Value::Bool(*b),
                    ConstVal::Num(n) => Value::Number(*n),
                    ConstVal::Text(t) => Value::text(t),
                    ConstVal::Fn(sub) => make_callable(sub.clone(), self.bindings.clone()),
                };
                self.stack.push(v);
            }
            Op::LoadParam(idx) => {
                let v = self.args.get(idx as usize).cloned().unwrap_or(Value::Undefined);
                self.stack.push(v);
            }
            Op::LoadLocal(idx) => self.stack.push(self.locals[idx as usize].clone()),
            Op::StoreLocal(idx) => {
                let v = self.stack.last().cloned().unwrap_or(Value::Undefined);
                self.locals[idx as usize] = v;
            }
            Op::LoadBinding(idx) => self.stack.push(self.bindings[idx as usize].get()?),
            Op::StoreBinding(idx) => {
                let v = self.stack.last().cloned().unwrap_or(Value::Undefined);
                self.bindings[idx as usize].set(v, true)?;
            }
            Op::InitBinding(idx) => {
                let v = self.stack.last().cloned().unwrap_or(Value::Undefined);
                self.bindings[idx as usize].initialize(v);
            }
            Op::LoadGlobal(idx) => {
                let v = load_global(&names[idx as usize])?;
                self.stack.push(v);
            }
            Op::StoreGlobal(idx) => {
                let v = self.stack.last().cloned().unwrap_or(Value::Undefined);
                store_global(&names[idx as usize], v, bc.strict)?;
            }
            Op::LoadThis => self.stack.push(self.this.clone()),
            Op::Dup => {
                let v = self.stack.last().cloned().unwrap_or(Value::Undefined);
                self.stack.push(v);
            }
            Op::Pop => {
                self.stack.pop();
            }
            _ => {}
        }
        Ok(())
    }

    fn step_arith(&mut self, op: Op) -> JsResult<()> {
        match op {
            Op::Add => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a + b),
                    _ => runtime::add(l, r)?,
                };
                self.stack.push(out);
            }
            Op::Sub => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a - b),
                    _ => Value::Number(l.number()? - r.number()?),
                };
                self.stack.push(out);
            }
            Op::Mul => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a * b),
                    _ => Value::Number(l.number()? * r.number()?),
                };
                self.stack.push(out);
            }
            Op::Div => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a / b),
                    _ => Value::Number(l.number()? / r.number()?),
                };
                self.stack.push(out);
            }
            Op::Mod => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a % b),
                    _ => Value::Number(l.number()? % r.number()?),
                };
                self.stack.push(out);
            }
            Op::Pow => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Number(l.number()?.powf(r.number()?)));
            }
            Op::Neg => {
                let v = self.pop();
                self.stack.push(Value::Number(-v.number()?));
            }
            Op::Pos => {
                let v = self.pop();
                self.stack.push(Value::Number(v.number()?));
            }
            _ => {}
        }
        Ok(())
    }

    fn step_bit_cmp(&mut self, op: Op) -> JsResult<()> {
        match op {
            Op::Not => {
                let v = self.pop();
                self.stack.push(Value::Bool(!is_truthy(&v)));
            }
            Op::BitNot => {
                let v = self.pop();
                self.stack.push(Value::Number(runtime::bit_not(v.number()?)));
            }
            Op::BitAnd => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Number(runtime::bit_and(l.number()?, r.number()?)));
            }
            Op::BitOr => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Number(runtime::bit_or(l.number()?, r.number()?)));
            }
            Op::BitXor => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Number(runtime::bit_xor(l.number()?, r.number()?)));
            }
            Op::Shl => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Number(runtime::shl(l.number()?, r.number()?)));
            }
            Op::Shr => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Number(runtime::shr(l.number()?, r.number()?)));
            }
            Op::UShr => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Number(runtime::ushr(l.number()?, r.number()?)));
            }
            Op::Lt => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a < b),
                    _ => runtime::compare(&l, &r, |o| o.is_lt())?,
                };
                self.stack.push(out);
            }
            Op::Le => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a <= b),
                    _ => runtime::compare(&l, &r, |o| o.is_le())?,
                };
                self.stack.push(out);
            }
            Op::Gt => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a > b),
                    _ => runtime::compare(&l, &r, |o| o.is_gt())?,
                };
                self.stack.push(out);
            }
            Op::Ge => {
                let (r, l) = (self.pop(), self.pop());
                let out = match (&l, &r) {
                    (Value::Number(a), Value::Number(b)) => Value::Bool(a >= b),
                    _ => runtime::compare(&l, &r, |o| o.is_ge())?,
                };
                self.stack.push(out);
            }
            _ => {}
        }
        Ok(())
    }

    fn step_relational(&mut self, op: Op) -> JsResult<()> {
        match op {
            Op::Eq => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Bool(runtime::loose_equal(&l, &r)?));
            }
            Op::Ne => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Bool(!runtime::loose_equal(&l, &r)?));
            }
            Op::StrictEq => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Bool(strict_eq(&l, &r)));
            }
            Op::StrictNe => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(Value::Bool(!strict_eq(&l, &r)));
            }
            Op::In => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(runtime::has_property(l, r)?);
            }
            Op::InstanceOf => {
                let (r, l) = (self.pop(), self.pop());
                self.stack.push(runtime::instance_of(l, r)?);
            }
            Op::TypeOf => {
                let v = self.pop();
                self.stack.push(v.type_of());
            }
            _ => {}
        }
        Ok(())
    }

    fn step_jump_prop(&mut self, bc: &Bytecode, op: Op) -> JsResult<()> {
        let names = &bc.names;
        match op {
            Op::Jump(target) => self.pc = target,
            Op::JumpIfFalse(target) => {
                let v = self.pop();
                if !is_truthy(&v) {
                    self.pc = target;
                }
            }
            Op::JumpIfTrue(target) => {
                let v = self.pop();
                if is_truthy(&v) {
                    self.pc = target;
                }
            }
            Op::JumpIfNullish(target) => {
                let v = self.stack.last().cloned().unwrap_or(Value::Undefined);
                if matches!(v, Value::Undefined | Value::Null) {
                    self.pc = target;
                }
            }
            Op::NewArray(len) => {
                let start = self.stack.len().saturating_sub(len as usize);
                let elems = self.stack.split_off(start);
                self.stack.push(Value::array(elems));
            }
            Op::NewObject => self.stack.push(Value::object()),
            Op::GetProp(idx) => {
                let obj = self.pop();
                let key = Value::text(&names[idx as usize]);
                self.stack.push(runtime::get(&obj, &key)?);
            }
            Op::GetElem => {
                let (key, obj) = (self.pop(), self.pop());
                self.stack.push(runtime::get(&obj, &key)?);
            }
            Op::SetProp(idx) => {
                let (val, obj) = (self.pop(), self.pop());
                let key = Value::text(&names[idx as usize]);
                let res = runtime::set_property(&obj, &key, val, bc.strict)?;
                self.stack.push(res);
            }
            Op::DefineLiteralProp(idx) => {
                let (value, object) = (self.pop(), self.pop());
                runtime::define_literal_property(
                    &object,
                    runtime::property_key(Value::text(&names[idx as usize]))?,
                    value,
                    true,
                )?;
            }
            Op::SetElem => {
                let (val, key, obj) = (self.pop(), self.pop(), self.pop());
                let res = runtime::set_property(&obj, &key, val, bc.strict)?;
                self.stack.push(res);
            }
            Op::DeleteElem => {
                let (key, target) = (self.pop(), self.pop());
                self.stack.push(runtime::delete_property(target, key, bc.strict)?);
            }
            _ => {}
        }
        Ok(())
    }

    fn step_call_ctrl(&mut self, bc: &Bytecode, op: Op) -> JsResult<Option<StepResult>> {
        match op {
            Op::Call(argc) => {
                let start = self.stack.len().saturating_sub(argc as usize);
                let args = self.stack.split_off(start);
                let callee = self.pop();
                let res = callee.call(&args)?;
                self.stack.push(res);
            }
            Op::CallMethod(name_idx, argc) => {
                let start = self.stack.len().saturating_sub(argc as usize);
                let args = self.stack.split_off(start);
                let receiver = self.pop();
                let key = Value::text(&bc.names[name_idx as usize]);
                let callee = runtime::get(&receiver, &key)?;
                let res = callee.call_with_receiver(receiver, &args)?;
                self.stack.push(res);
            }
            Op::New(argc) => {
                let start = self.stack.len().saturating_sub(argc as usize);
                let args = self.stack.split_off(start);
                let ctor = self.pop();
                let res = ctor.construct(&args)?;
                self.stack.push(res);
            }
            Op::MakeClosure(idx) => {
                let ConstVal::Fn(sub) = &bc.consts[idx as usize] else {
                    return Err("FerricVM: invalid closure constant".into());
                };
                self.stack.push(make_callable(sub.clone(), self.bindings.clone()));
            }
            Op::PushTry(catch_pc) => self.try_stack.push((catch_pc, self.stack.len())),
            Op::PopTry => {
                self.try_stack.pop();
            }
            Op::Throw => return Err(JsError::Thrown(self.pop())),
            Op::Return => return Ok(Some(StepResult::Returned(self.pop()))),
            Op::Yield => return Ok(Some(StepResult::Yielded(self.pop()))),
            Op::Await => return Ok(Some(StepResult::Awaited(self.pop()))),
            _ => {}
        }
        Ok(None)
    }
}
