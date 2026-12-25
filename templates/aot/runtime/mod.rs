// Runtime operations called by generated Rust. Control flow and calls are compiled.
#![allow(dead_code)]

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, hash_map::Entry},
    fmt,
    hash::{BuildHasher, Hash, Hasher},
    io::{self, Read},
    ops::Deref,
    rc::Rc,
};

#[path = "../promise/mod.rs"]
pub mod promise;
#[path = "../modules.rs"]
pub mod modules;
#[path = "../typed_array/mod.rs"]
pub mod typed_array;
#[path = "../gc.rs"]
pub mod gc;
#[path = "../collections/mod.rs"]
pub mod collections;
#[path = "../regexp/mod.rs"]
pub mod regexp;
#[path = "../date/mod.rs"]
pub mod date;
#[path = "../generator.rs"]
pub mod generator;
#[path = "../extras/mod.rs"]
pub mod extras;
#[path = "../temporal/mod.rs"]
pub mod temporal;
pub mod host_modules;

pub type ArrayBufferHandle = Rc<typed_array::ArrayBufferData>;
pub type TypedArrayHandle = Rc<typed_array::TypedArrayData>;
pub type DataViewHandle = Rc<typed_array::DataViewData>;

pub type JsResult<T> = Result<T, JsError>;

#[derive(Clone)]
pub enum JsError {
    Thrown(Value),
    Runtime(String),
}

impl From<String> for JsError {
    fn from(message: String) -> Self {
        Self::Runtime(message)
    }
}

impl From<&str> for JsError {
    fn from(message: &str) -> Self {
        Self::Runtime(message.into())
    }
}

impl fmt::Display for JsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Thrown(value @ Value::Error(_)) => match error_to_string(value.clone()) {
                Ok(Value::Text(text)) => formatter.write_str(&String::from_utf16_lossy(&text)),
                _ => formatter.write_str("Error"),
            },
            Self::Thrown(value) => match value.primitive_text() {
                Ok(text) => formatter.write_str(&String::from_utf16_lossy(&text)),
                Err(error) => error.fmt(formatter),
            },
            Self::Runtime(message) => formatter.write_str(message),
        }
    }
}

pub fn report_test_error(error: &JsError) {
    let constructor = match error {
        JsError::Thrown(value) if value.is_object() => {
            get(value, &Value::static_text(CONSTRUCTOR_KEY)).ok()
                .filter(|constructor| matches!(constructor, Value::Function(_)))
                .and_then(|constructor| get(&constructor, &Value::static_text(NAME_KEY)).ok())
                .and_then(|name| match name {
                    Value::Text(text) => Some(String::from_utf16_lossy(&text)),
                    _ => None,
                })
        }
        _ => None,
    };
    if let Some(constructor) = constructor {
        // Quoting keeps arbitrary JavaScript names out of the line protocol.
        eprintln!("FerricJS:UncaughtConstructor:{constructor:?}");
    } else {
        eprintln!("FerricJS:UncaughtConstructor:null");
    }
    if let JsError::Thrown(value @ Value::Object(_)) = error
        && let Ok(Some(OwnProperty { value: Value::Text(message), .. })) = lookup_property(value, MESSAGE_KEY)
    {
        eprintln!("{}", String::from_utf16_lossy(&message));
    } else {
        eprintln!("{error}");
    }
}

pub enum Completion {
    Normal,
    Return(Value),
    Break(usize),
    Continue(usize),
}

#[derive(Clone)]
pub struct Binding(Rc<RefCell<BindingState>>);

#[derive(Default)]
enum BindingState {
    PendingGlobal,
    #[default]
    Uninitialized,
    Initialized(Value),
}

impl Binding {
    pub fn new(value: Value) -> Self {
        Self(Rc::new(RefCell::new(BindingState::Initialized(value))))
    }

    pub fn uninitialized() -> Self {
        Self(Rc::default())
    }

    pub fn pending_global() -> Self {
        Self(Rc::new(RefCell::new(BindingState::PendingGlobal)))
    }

    pub fn enter_tdz(&self) {
        *self.0.borrow_mut() = BindingState::Uninitialized;
    }

    pub fn initialize(&self, value: Value) {
        *self.0.borrow_mut() = BindingState::Initialized(value);
    }

    pub(super) fn before_initialization() -> JsError {
        JsError::Thrown(Value::error(
            "ReferenceError",
            "Cannot access a lexical binding before initialization",
        ))
    }

    pub fn get(&self) -> JsResult<Value> {
        match &*self.0.borrow() {
            BindingState::Initialized(value) => Ok(value.clone()),
            BindingState::Uninitialized => Err(Self::before_initialization()),
            BindingState::PendingGlobal => Err(JsError::Thrown(Value::error("ReferenceError", "global binding does not exist yet"))),
        }
    }

    pub fn type_of(&self) -> JsResult<Value> {
        match &*self.0.borrow() {
            BindingState::Initialized(value) => Ok(value.type_of()),
            BindingState::Uninitialized => Err(Self::before_initialization()),
            BindingState::PendingGlobal => Ok(Value::Undefined.type_of()),
        }
    }

    pub fn set(&self, value: Value, mutable: bool) -> JsResult<Value> {
        let mut slot = self.0.borrow_mut();
        if !matches!(*slot, BindingState::Initialized(_)) {
            return Err(Self::before_initialization());
        }
        if !mutable {
            return Err(JsError::Thrown(Value::error("TypeError", "assignment to a constant binding")));
        }
        *slot = BindingState::Initialized(value.clone());
        Ok(value)
    }
}


mod function;
mod symbol;
mod object;
mod value;
mod uri;
mod globals;
mod number_ops;
mod property_ops;
mod array;
mod error;
mod primitives;
mod json;
mod iterator;
mod bigint;
mod math;
mod classes;
mod proxy_reflect;
mod string;

pub use function::*;
pub use symbol::*;
pub use object::*;
pub use value::*;
use uri::*;
pub use globals::*;
pub use number_ops::*;
pub use property_ops::*;
pub use array::*;
pub use error::*;
pub use primitives::*;
pub use json::*;
pub use iterator::*;
pub use bigint::*;
pub use math::*;
pub use classes::*;
pub use proxy_reflect::*;
pub use string::*;
