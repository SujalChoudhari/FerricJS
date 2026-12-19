//! Conservative type facts over locals and statically named calls.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
};

use boa_ast::{
    Expression, Statement, StatementListItem,
    declaration::{Binding, Variable},
    expression::{
        access::{PropertyAccess, PropertyAccessField},
        literal::LiteralKind,
        operator::{
            assign::{Assign, AssignOp, AssignTarget},
            binary::{ArithmeticOp, BinaryOp, LogicalOp, RelationalOp},
            unary::UnaryOp,
        },
    },
    function::FunctionDeclaration,
    statement::{If, Return, iteration::WhileLoop},
    visitor::{VisitWith, Visitor},
};
use boa_interner::Sym;

/// A binding can be pending while its inputs are being analyzed. Generic means
/// that no single native representation has been proved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fact {
    #[default]
    Pending,
    Int,
    Number,
    Undefined,
    NumberOrUndefined,
    Array,
    U8Array,
    NumberArray,
    NumberMatrix,
    Boolean,
    String,
    Null,
    Mixed,
    Generic,
}

impl Fact {
    pub fn is_array(self) -> bool {
        matches!(
            self,
            Self::Array | Self::U8Array | Self::NumberArray | Self::NumberMatrix
        )
    }

    pub fn is_number_array(self) -> bool {
        matches!(self, Self::U8Array | Self::NumberArray)
    }

    pub fn is_number(self) -> bool {
        matches!(self, Self::Int | Self::Number)
    }

    pub fn is_numeric_or_undef(self) -> bool {
        matches!(
            self,
            Self::Int | Self::Number | Self::Undefined | Self::NumberOrUndefined
        )
    }

    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Pending, fact) | (fact, Self::Pending) => fact,
            (left, right) if left == right => left,
            (Self::Int, Self::Number) | (Self::Number, Self::Int) => Self::Number,
            (
                Self::Int | Self::Number | Self::Undefined | Self::NumberOrUndefined,
                Self::Int | Self::Number | Self::Undefined | Self::NumberOrUndefined,
            ) => Self::NumberOrUndefined,
            (Self::U8Array, Self::NumberArray) | (Self::NumberArray, Self::U8Array) => {
                Self::NumberArray
            }
            (
                Self::U8Array | Self::NumberArray | Self::NumberMatrix | Self::Array,
                Self::U8Array | Self::NumberArray | Self::NumberMatrix | Self::Array,
            ) => Self::Array,
            (Self::Generic, _) | (_, Self::Generic) => Self::Generic,
            _ => Self::Mixed,
        }
    }
}

pub fn literal_condition(expression: &Expression) -> Option<bool> {
    match expression {
        Expression::Literal(literal) => match literal.kind() {
            LiteralKind::Bool(value) => Some(*value),
            _ => None,
        },
        Expression::Parenthesized(inner) => literal_condition(inner.expression()),
        _ => None,
    }
}

pub fn narrow_defined(expression: &Expression, intrinsics: Intrinsics) -> Option<Sym> {
    let Expression::Binary(binary) = unwrap_parens(expression) else {
        return None;
    };
    if !matches!(
        binary.op(),
        BinaryOp::Relational(RelationalOp::StrictNotEqual)
    ) {
        return None;
    }
    let is_undef = |expr: &Expression| -> bool {
        matches!(
            unwrap_parens(expr),
            Expression::Identifier(id) if Some(id.sym()) == intrinsics.undefined
        )
    };
    let as_ident = |expr: &Expression| -> Option<Sym> {
        match unwrap_parens(expr) {
            Expression::Identifier(id) if Some(id.sym()) != intrinsics.undefined => Some(id.sym()),
            _ => None,
        }
    };
    if is_undef(binary.rhs()) {
        as_ident(binary.lhs())
    } else if is_undef(binary.lhs()) {
        as_ident(binary.rhs())
    } else {
        None
    }
}


#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VecMode {
    #[default]
    None,
    Ref,
    MutRef,
    U8Ref,
    U8MutRef,
    I32MutRef,
    I64MutRef,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub parameters: Vec<Fact>,
    pub parameter_tuples: Vec<Option<Vec<Fact>>>,
    pub param_vec_mode: Vec<VecMode>,
    pub returns: Fact,
    pub return_tuple: Option<Vec<Fact>>,
    pub parameter_reassigned: Vec<bool>,
}

#[derive(Clone, Copy, Default)]
pub struct Intrinsics {
    pub length: Option<Sym>,
    pub number: Option<Sym>,
    pub infinity: Option<Sym>,
    pub nan: Option<Sym>,
    pub undefined: Option<Sym>,
    pub array: Option<Sym>,
    pub fill: Option<Sym>,
    pub slice: Option<Sym>,
    pub split: Option<Sym>,
    pub push: Option<Sym>,
    pub pop: Option<Sym>,
    pub parse_int: Option<Sym>,
    pub math: Option<Sym>,
    pub object: Option<Sym>,
    pub keys: Option<Sym>,
    pub char_code_at: Option<Sym>,
    pub trim: Option<Sym>,
    pub char_at: Option<Sym>,
    pub index_of: Option<Sym>,
    pub last_index_of: Option<Sym>,
    pub substring: Option<Sym>,
    pub string: Option<Sym>,
}

#[derive(Clone, Default)]
pub struct Facts {
    pub(super) bindings: BTreeMap<Sym, Fact>,
    pub(super) tuples: BTreeMap<Sym, Vec<Fact>>,
    pub(super) unboxed_vecs: BTreeSet<Sym>,
    pub(super) unboxed_u8_vecs: BTreeSet<Sym>,
    pub(super) unboxed_i32_vecs: BTreeSet<Sym>,
    pub(super) unboxed_i64_vecs: BTreeSet<Sym>,
    pub(super) i64_vec_mod_bounds: BTreeMap<Sym, i64>,
    pub(super) cond_ref_aliases: BTreeSet<Sym>,
    pub(super) cond_mut_aliases: BTreeSet<Sym>,
    pub(super) returns: BTreeMap<Sym, Fact>,
    pub(super) return_tuples: BTreeMap<Sym, Vec<Fact>>,
    pub(super) intrinsics: Intrinsics,
}

pub type Signatures = BTreeMap<Sym, Signature>;


impl Facts {
    pub fn infer(
        items: &[StatementListItem],
        parameters: impl Iterator<Item = (Sym, Fact)>,
        signatures: &Signatures,
        intrinsics: Intrinsics,
    ) -> Self {
        let body = Body::new(None, Vec::new(), items);
        Self::for_writes_with_tuples(&body.writes, parameters, std::iter::empty(), signatures, intrinsics)
    }

    pub fn infer_with_tuples(
        items: &[StatementListItem],
        parameters: impl Iterator<Item = (Sym, Fact)>,
        param_tuples: impl Iterator<Item = (Sym, Vec<Fact>)>,
        signatures: &Signatures,
        intrinsics: Intrinsics,
    ) -> Self {
        let body = Body::new(None, Vec::new(), items);
        Self::for_writes_with_tuples(&body.writes, parameters, param_tuples, signatures, intrinsics)
    }

    pub fn expr_tuple(&self, expr: &Expression) -> Option<Vec<Fact>> {
        match unwrap_parens(expr) {
            Expression::Identifier(id) => self.tuples.get(&id.sym()).cloned(),
            Expression::ArrayLiteral(arr) if !arr.as_ref().is_empty() => {
                let elems = arr
                    .as_ref()
                    .iter()
                    .map(|el| el.as_ref().map_or(Fact::Generic, |e| self.expression(e)))
                    .collect();
                Some(elems)
            }
            Expression::Call(call) => {
                if let Expression::Identifier(id) = call.function() {
                    self.return_tuples.get(&id.sym()).cloned()
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn tuple_element(&self, target: &Expression, key: &Expression) -> Option<Fact> {
        let Expression::Literal(lit) = unwrap_parens(key) else {
            return None;
        };
        let idx = match lit.kind() {
            LiteralKind::Int(i) if *i >= 0 => *i as usize,
            LiteralKind::Num(n) if *n >= 0.0 && n.fract() == 0.0 => *n as usize,
            _ => return None,
        };
        let tuple = self.expr_tuple(target)?;
        tuple.get(idx).copied()
    }

    pub fn with_narrowed(&self, sym: Sym, fact: Fact) -> Self {
        let mut copy = self.clone();
        copy.bindings.insert(sym, fact);
        copy
    }


    pub fn is_u8_expr(&self, expr: &Expression) -> bool {
        match unwrap_parens(expr) {
            Expression::Literal(lit) => {
                matches!(lit.kind(), LiteralKind::Int(v) if (0..=255).contains(v))
            }
            Expression::Conditional(cond) => {
                self.is_u8_expr(cond.if_true()) && self.is_u8_expr(cond.if_false())
            }
            Expression::PropertyAccess(PropertyAccess::Simple(prop))
                if matches!(prop.field(), PropertyAccessField::Expr(_)) =>
            {
                self.expression(prop.target()) == Fact::U8Array
            }
            _ => false,
        }
    }

    pub fn is_unboxed_vec(&self, name: Sym) -> bool {
        self.unboxed_vecs.contains(&name)
    }

    pub fn is_unboxed_u8_vec(&self, name: Sym) -> bool {
        self.unboxed_u8_vecs.contains(&name)
    }

    pub fn is_unboxed_i32_vec(&self, name: Sym) -> bool {
        self.unboxed_i32_vecs.contains(&name)
    }

    pub fn is_unboxed_i64_vec(&self, name: Sym) -> bool {
        self.unboxed_i64_vecs.contains(&name)
    }

    pub fn i64_vec_mod_bound(&self, name: Sym) -> Option<i64> {
        self.i64_vec_mod_bounds.get(&name).copied()
    }

    pub fn is_cond_ref_alias(&self, name: Sym) -> bool {
        self.cond_ref_aliases.contains(&name)
    }

    pub fn is_cond_mut_alias(&self, name: Sym) -> bool {
        self.cond_mut_aliases.contains(&name)
    }

    pub fn binding(&self, name: Sym) -> Fact {
        self.bindings.get(&name).copied().unwrap_or(Fact::Generic)
    }

}

mod array_refinement;
mod expression_facts;
mod signatures;
mod unboxed_vecs;
mod writes;

use signatures::Body;
pub use signatures::signatures;
use writes::{
    Writes, compute_i64_vec_mod_bound, is_i32_expr_ast, is_mod_bounded_i64_write, unwrap_parens,
};
