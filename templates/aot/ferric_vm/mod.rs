// FerricVM: compact pure-Rust bytecode VM over runtime::Value and runtime::Binding.
#![allow(dead_code)]

use crate::runtime::{self, Binding, JsError, JsResult, Value};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FunctionKind {
    Normal,
    Async,
    Generator,
    AsyncGenerator,
}

#[derive(Clone)]
pub enum ConstVal {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Text(Vec<u16>),
    Fn(Rc<Bytecode>),
}

#[derive(Clone, Copy, Debug)]
pub enum Op {
    LoadConst(u16),
    LoadParam(u16),
    LoadLocal(u16),
    StoreLocal(u16),
    LoadBinding(u16),
    StoreBinding(u16),
    InitBinding(u16),
    LoadGlobal(u16),
    StoreGlobal(u16),
    LoadThis,
    Dup,
    Pop,

    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Neg,
    Pos,
    Not,
    BitNot,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    StrictEq,
    StrictNe,
    In,
    InstanceOf,
    TypeOf,

    Jump(usize),
    JumpIfFalse(usize),
    JumpIfTrue(usize),
    JumpIfNullish(usize),

    NewArray(u16),
    NewObject,
    GetProp(u16),
    GetElem,
    SetProp(u16),
    DefineLiteralProp(u16),
    SetElem,
    DeleteElem,
    Call(u16),
    CallMethod(u16, u16),
    New(u16),
    MakeClosure(u16),

    PushTry(usize),
    PopTry,
    Throw,
    Return,
    Yield,
    Await,
}

#[derive(Clone)]
pub struct Bytecode {
    pub ops: Vec<Op>,
    pub consts: Vec<ConstVal>,
    pub names: Vec<Vec<u16>>,
    pub num_params: u16,
    pub num_locals: u16,
    pub kind: FunctionKind,
    pub strict: bool,
    pub source: Option<String>,
    pub captured_names: Vec<String>,
}

#[cfg(feature = "parser")]
mod compiler;
mod exec;
mod frame;

pub use exec::*;
use frame::*;
