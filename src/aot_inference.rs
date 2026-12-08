//! Conservative type facts over locals and statically named calls.

use std::{collections::BTreeMap, ops::ControlFlow};

use boa_ast::{
    Expression, Statement, StatementListItem,
    declaration::{Binding, Variable},
    expression::{
        access::{PropertyAccess, PropertyAccessField},
        literal::LiteralKind,
        operator::{
            assign::{Assign, AssignOp, AssignTarget},
            binary::{ArithmeticOp, BinaryOp, RelationalOp},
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
    Number,
    Array,
    Boolean,
    String,
    Null,
    Mixed,
    Generic,
}

impl Fact {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Pending, fact) | (fact, Self::Pending) => fact,
            (left, right) if left == right => left,
            (Self::Generic, _) | (_, Self::Generic) => Self::Generic,
            _ => Self::Mixed,
        }
    }
}

#[derive(Default)]
struct Writes<'a> {
    bindings: BTreeMap<Sym, Vec<Option<&'a Expression>>>,
    calls: Vec<(Sym, &'a [Expression])>,
    returns: Vec<Option<&'a Expression>>,
}

impl<'a> Visitor<'a> for Writes<'a> {
    type BreakTy = ();

    fn visit_if(&mut self, branch: &'a If) -> ControlFlow<Self::BreakTy> {
        match literal_condition(branch.cond()) {
            Some(true) => self.visit_statement(branch.body()),
            Some(false) => {
                if let Some(otherwise) = branch.else_node() {
                    self.visit_statement(otherwise)?;
                }
                ControlFlow::Continue(())
            }
            None => branch.visit_with(self),
        }
    }

    fn visit_while_loop(&mut self, body: &'a WhileLoop) -> ControlFlow<Self::BreakTy> {
        if literal_condition(body.condition()) == Some(false) {
            return ControlFlow::Continue(());
        }
        body.visit_with(self)
    }

    fn visit_function_declaration(
        &mut self,
        _: &'a FunctionDeclaration,
    ) -> ControlFlow<Self::BreakTy> {
        // Named functions get a separate analysis with independent bindings.
        ControlFlow::Continue(())
    }

    fn visit_variable(&mut self, variable: &'a Variable) -> ControlFlow<Self::BreakTy> {
        if let Binding::Identifier(name) = variable.binding() {
            self.bindings
                .entry(name.sym())
                .or_default()
                .push(variable.init());
        }
        variable.visit_with(self)
    }

    fn visit_expression(&mut self, expression: &'a Expression) -> ControlFlow<Self::BreakTy> {
        if let Expression::Call(call) = expression
            && let Expression::Identifier(name) = call.function()
        {
            self.calls.push((name.sym(), call.args()));
        }
        expression.visit_with(self)
    }

    fn visit_return(&mut self, node: &'a Return) -> ControlFlow<Self::BreakTy> {
        self.returns.push(node.target());
        node.visit_with(self)
    }

    fn visit_assign(&mut self, assign: &'a Assign) -> ControlFlow<Self::BreakTy> {
        if let AssignTarget::Identifier(name) = assign.lhs() {
            let value = (assign.op() == AssignOp::Assign).then(|| assign.rhs());
            self.bindings.entry(name.sym()).or_default().push(value);
        }
        assign.visit_with(self)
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub parameters: Vec<Fact>,
    pub returns: Fact,
}

#[derive(Clone, Copy, Default)]
pub struct Intrinsics {
    pub length: Option<Sym>,
    pub number: Option<Sym>,
    pub infinity: Option<Sym>,
    pub nan: Option<Sym>,
}

#[derive(Default)]
pub struct Facts {
    bindings: BTreeMap<Sym, Fact>,
    returns: BTreeMap<Sym, Fact>,
    intrinsics: Intrinsics,
}

pub type Signatures = BTreeMap<Sym, Signature>;

struct Body<'a> {
    name: Option<Sym>,
    parameters: Vec<Option<Sym>>,
    returns_on_fallthrough: bool,
    writes: Writes<'a>,
}

impl<'a> Body<'a> {
    fn new(
        name: Option<Sym>,
        parameters: Vec<Option<Sym>>,
        items: &'a [StatementListItem],
    ) -> Self {
        let mut writes = Writes::default();
        for item in items {
            let _ = item.visit_with(&mut writes);
        }
        let returns_on_fallthrough = !matches!(
            items.last(),
            Some(StatementListItem::Statement(last)) if matches!(last.as_ref(), Statement::Return(_))
        );
        Self {
            name,
            parameters,
            returns_on_fallthrough,
            writes,
        }
    }
}

/// Infer over all statically named call sites in this closed script.
pub fn signatures(
    items: &[StatementListItem],
    functions: &[&FunctionDeclaration],
    intrinsics: Intrinsics,
) -> Signatures {
    let mut bodies = vec![Body::new(None, Vec::new(), items)];
    for function in functions {
        let parameters = function
            .parameters()
            .as_ref()
            .iter()
            .map(|parameter| match parameter.variable().binding() {
                Binding::Identifier(name) => Some(name.sym()),
                _ => None,
            })
            .collect();
        bodies.push(Body::new(
            Some(function.name().sym()),
            parameters,
            function.body().statements(),
        ));
    }
    let mut signatures: Signatures = bodies
        .iter()
        .filter_map(|body| {
            body.name.map(|name| {
                (
                    name,
                    Signature {
                        parameters: vec![Fact::Pending; body.parameters.len()],
                        returns: if body.returns_on_fallthrough {
                            Fact::Generic
                        } else {
                            Fact::Pending
                        },
                    },
                )
            })
        })
        .collect();

    loop {
        let previous = signatures.clone();
        for body in &bodies {
            let parameters = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&previous[&name].parameters)
                    .filter_map(|(symbol, fact)| symbol.map(|symbol| (symbol, *fact)))
            });
            let facts = Facts::for_writes(&body.writes, parameters, &previous, intrinsics);
            for (target, args) in &body.writes.calls {
                if let Some(callee) = signatures.get_mut(target) {
                    for (index, parameter) in callee.parameters.iter_mut().enumerate() {
                        *parameter = parameter.join(
                            args.get(index)
                                .map_or(Fact::Generic, |arg| facts.expression(arg)),
                        );
                    }
                }
            }
            if let Some(name) = body.name {
                let result = &mut signatures.get_mut(&name).unwrap().returns;
                for expression in &body.writes.returns {
                    *result = result
                        .join(expression.map_or(Fact::Generic, |expr| facts.expression(expr)));
                }
            }
        }
        if signatures == previous {
            return signatures;
        }
    }
}

impl Facts {
    pub fn infer(
        items: &[StatementListItem],
        parameters: impl Iterator<Item = (Sym, Fact)>,
        signatures: &Signatures,
        intrinsics: Intrinsics,
    ) -> Self {
        let body = Body::new(None, Vec::new(), items);
        Self::for_writes(&body.writes, parameters, signatures, intrinsics)
    }

    fn for_writes(
        writes: &Writes<'_>,
        parameters: impl Iterator<Item = (Sym, Fact)>,
        signatures: &Signatures,
        intrinsics: Intrinsics,
    ) -> Self {
        let mut facts = Self {
            intrinsics,
            bindings: writes
                .bindings
                .keys()
                .map(|name| (*name, Fact::Pending))
                .collect(),
            returns: signatures
                .iter()
                .map(|(name, signature)| (*name, signature.returns))
                .collect(),
        };
        for (parameter, fact) in parameters {
            facts.bindings.insert(parameter, fact);
        }

        // A fact widens from Pending through a known type or Mixed to Generic. This
        // worklist-free iteration is deterministic and bounded by lattice height.
        loop {
            let mut changed = false;
            for (name, assignments) in &writes.bindings {
                let old = facts.binding(*name);
                let next = assignments.iter().fold(old, |result, expression| {
                    result.join(expression.map_or(Fact::Generic, |expr| facts.expression(expr)))
                });
                if next != old {
                    facts.bindings.insert(*name, next);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        facts
    }

    pub fn binding(&self, name: Sym) -> Fact {
        self.bindings.get(&name).copied().unwrap_or(Fact::Generic)
    }

    pub fn expression(&self, expr: &Expression) -> Fact {
        match expr {
            Expression::Identifier(name) => {
                if [self.intrinsics.infinity, self.intrinsics.nan].contains(&Some(name.sym())) {
                    Fact::Number
                } else {
                    self.binding(name.sym())
                }
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if matches!(property.field(), PropertyAccessField::Const(name)
                    if Some(name.sym()) == self.intrinsics.length) =>
            {
                match self.expression(property.target()) {
                    Fact::Array => Fact::Number,
                    Fact::Pending => Fact::Pending,
                    _ => Fact::Generic,
                }
            }
            Expression::ArrayLiteral(_) => Fact::Array,
            Expression::Call(call) => {
                if let Expression::Identifier(name) = call.function() {
                    if call.args().len() == 1 && Some(name.sym()) == self.intrinsics.number {
                        return Fact::Number;
                    }
                    self.returns
                        .get(&name.sym())
                        .copied()
                        .unwrap_or(Fact::Generic)
                } else {
                    Fact::Generic
                }
            }
            Expression::Parenthesized(inner) => self.expression(inner.expression()),
            Expression::Literal(literal) => match literal.kind() {
                LiteralKind::Int(_) | LiteralKind::Num(_) => Fact::Number,
                LiteralKind::Bool(_) => Fact::Boolean,
                LiteralKind::String(_) => Fact::String,
                LiteralKind::Null => Fact::Null,
                _ => Fact::Generic,
            },
            Expression::Unary(unary) => match unary.op() {
                UnaryOp::Plus | UnaryOp::Minus => Fact::Number,
                UnaryOp::Not => Fact::Boolean,
                _ => Fact::Generic,
            },
            Expression::Binary(binary) => match binary.op() {
                BinaryOp::Arithmetic(ArithmeticOp::Add) => {
                    match (self.expression(binary.lhs()), self.expression(binary.rhs())) {
                        (Fact::Number, Fact::Number) => Fact::Number,
                        (Fact::Pending, Fact::Pending | Fact::Number)
                        | (Fact::Number, Fact::Pending) => Fact::Pending,
                        _ => Fact::Generic,
                    }
                }
                BinaryOp::Arithmetic(
                    ArithmeticOp::Sub | ArithmeticOp::Mul | ArithmeticOp::Div | ArithmeticOp::Mod,
                ) => Fact::Number,
                BinaryOp::Relational(
                    RelationalOp::StrictEqual
                    | RelationalOp::StrictNotEqual
                    | RelationalOp::LessThan
                    | RelationalOp::LessThanOrEqual
                    | RelationalOp::GreaterThan
                    | RelationalOp::GreaterThanOrEqual,
                ) => Fact::Boolean,
                _ => Fact::Generic,
            },
            _ => Fact::Generic,
        }
    }
}
