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

#[derive(Default)]
struct Writes<'a> {
    bindings: BTreeMap<Sym, Vec<Option<&'a Expression>>>,
    add_writes: BTreeMap<Sym, Vec<&'a Expression>>,
    int_writes: BTreeSet<Sym>,
    numeric_writes: BTreeSet<Sym>,
    reassigned: BTreeSet<Sym>,
    mutated_arrays: BTreeSet<Sym>,
    escaped_arrays: BTreeSet<Sym>,
    aliased_bindings: BTreeSet<Sym>,
    array_method_calls: BTreeMap<Sym, Vec<Sym>>,
    element_writes: BTreeMap<Sym, Vec<&'a Expression>>,
    element_eq_idents: BTreeMap<Sym, Vec<Sym>>,
    matrix_writes: BTreeMap<Sym, Vec<&'a Expression>>,
    cond_array_aliases: BTreeMap<Sym, (Sym, Sym)>,
    non_i32_array_writes: BTreeSet<Sym>,
    non_i64_array_writes: BTreeSet<Sym>,
    undef_sensitive: BTreeSet<Sym>,
    non_numeric_value_uses: BTreeSet<Sym>,
    value_alias_edges: Vec<(Sym, Sym)>,
    calls: Vec<(Sym, &'a [Expression])>,
    returns: Vec<Option<&'a Expression>>,
}

fn unwrap_parens(mut expr: &Expression) -> &Expression {
    while let Expression::Parenthesized(inner) = expr {
        expr = inner.expression();
    }
    expr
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
            if let Some(init) = variable.init()
                && let Expression::Identifier(source) = unwrap_parens(init)
            {
                // Either binding can change elements observed through the other.
                self.aliased_bindings.extend([name.sym(), source.sym()]);
                self.value_alias_edges.push((name.sym(), source.sym()));
            }
            if let Some(init) = variable.init()
                && let Expression::Conditional(cond) = unwrap_parens(init)
                && let Expression::Identifier(a) = unwrap_parens(cond.if_true())
                && let Expression::Identifier(b) = unwrap_parens(cond.if_false())
                && a.sym() != b.sym()
            {
                self.cond_array_aliases
                    .insert(name.sym(), (a.sym(), b.sym()));
                return cond.condition().visit_with(self);
            }
        }
        variable.visit_with(self)
    }

    fn visit_expression(&mut self, expression: &'a Expression) -> ControlFlow<Self::BreakTy> {
        if let Expression::Call(call) = expression {
            for arg in call.args() {
                if let Expression::Identifier(a) = unwrap_parens(arg) {
                    self.undef_sensitive.insert(a.sym());
                }
            }
            if let Expression::Identifier(name) = call.function() {
                self.calls.push((name.sym(), call.args()));
            } else if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                && let PropertyAccessField::Const(method_id) = prop.field()
            {
                let target = unwrap_parens(prop.target());
                if let Expression::Identifier(id) = target {
                    self.mutated_arrays.insert(id.sym());
                    self.array_method_calls
                        .entry(id.sym())
                        .or_default()
                        .push(method_id.sym());
                    for arg in call.args() {
                        self.element_writes.entry(id.sym()).or_default().push(arg);
                        if let Expression::Identifier(a) = unwrap_parens(arg) {
                            self.escaped_arrays.insert(a.sym());
                        }
                    }
                } else {
                    for arg in call.args() {
                        if let Expression::Identifier(a) = unwrap_parens(arg) {
                            self.escaped_arrays.insert(a.sym());
                            self.non_numeric_value_uses.insert(a.sym());
                        }
                    }
                    if let Expression::PropertyAccess(PropertyAccess::Simple(inner)) = target
                        && let Expression::Identifier(id) = unwrap_parens(inner.target())
                    {
                        for arg in call.args() {
                            self.matrix_writes.entry(id.sym()).or_default().push(arg);
                        }
                    }
                }
            } else {
                for arg in call.args() {
                    if let Expression::Identifier(a) = unwrap_parens(arg) {
                        self.escaped_arrays.insert(a.sym());
                        self.non_numeric_value_uses.insert(a.sym());
                    }
                }
            }
        } else if let Expression::ArrayLiteral(arr) = expression {
            for el in arr.as_ref().iter().flatten() {
                if let Expression::Identifier(id) = unwrap_parens(el) {
                    self.escaped_arrays.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
        } else if let Expression::ObjectLiteral(obj) = expression {
            for prop in obj.properties() {
                if let boa_ast::expression::literal::PropertyDefinition::Property(_, val) = prop
                    && let Expression::Identifier(id) = unwrap_parens(val)
                {
                    self.escaped_arrays.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
        } else if let Expression::Conditional(cond) = expression {
            for branch in [cond.if_true(), cond.if_false()] {
                if let Expression::Identifier(id) = unwrap_parens(branch) {
                    self.escaped_arrays.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
        } else if let Expression::Unary(unary) = expression
            && unary.op() == UnaryOp::TypeOf
        {
            if let Expression::Identifier(id) = unwrap_parens(unary.target()) {
                self.non_numeric_value_uses.insert(id.sym());
            }
        } else if let Expression::Binary(binary) = expression
            && matches!(
                binary.op(),
                BinaryOp::Relational(
                    RelationalOp::StrictEqual
                        | RelationalOp::StrictNotEqual
                        | RelationalOp::Equal
                        | RelationalOp::NotEqual
                ) | BinaryOp::Logical(LogicalOp::Coalesce)
            )
        {
            for side in [binary.lhs(), binary.rhs()] {
                if let Expression::Identifier(id) = unwrap_parens(side) {
                    self.undef_sensitive.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
            for (a, b) in [(binary.lhs(), binary.rhs()), (binary.rhs(), binary.lhs())] {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = unwrap_parens(a)
                    && let Expression::Identifier(arr_id) = unwrap_parens(prop.target())
                    && let Expression::Identifier(rhs_id) = unwrap_parens(b)
                {
                    self.element_eq_idents
                        .entry(arr_id.sym())
                        .or_default()
                        .push(rhs_id.sym());
                }
            }
        } else if let Expression::Update(update) = expression {
            use boa_ast::expression::operator::update::UpdateTarget;
            match update.target() {
                UpdateTarget::Identifier(id) => {
                    self.reassigned.insert(id.sym());
                    self.int_writes.insert(id.sym());
                }
                UpdateTarget::PropertyAccess(PropertyAccess::Simple(prop)) => {
                    if let Expression::Identifier(id) = unwrap_parens(prop.target()) {
                        self.mutated_arrays.insert(id.sym());
                        self.non_i32_array_writes.insert(id.sym());
                        self.non_i64_array_writes.insert(id.sym());
                        self.element_writes.entry(id.sym()).or_default().push(expression);
                    }
                }
                _ => {}
            }
        }
        expression.visit_with(self)
    }

    fn visit_return(&mut self, node: &'a Return) -> ControlFlow<Self::BreakTy> {
        if let Some(expr) = node.target()
            && let Expression::Identifier(id) = unwrap_parens(expr)
        {
            self.escaped_arrays.insert(id.sym());
            self.undef_sensitive.insert(id.sym());
            self.non_numeric_value_uses.insert(id.sym());
        }
        self.returns.push(node.target());
        node.visit_with(self)
    }

    fn visit_assign(&mut self, assign: &'a Assign) -> ControlFlow<Self::BreakTy> {
        if let Expression::Identifier(id) = unwrap_parens(assign.rhs()) {
            self.escaped_arrays.insert(id.sym());
            match assign.lhs() {
                AssignTarget::Identifier(name) => {
                    self.value_alias_edges.push((name.sym(), id.sym()));
                }
                AssignTarget::Access(_) => {
                    self.non_numeric_value_uses.insert(id.sym());
                }
                _ => {}
            }
        }
        match assign.lhs() {
            AssignTarget::Identifier(name) => {
                self.reassigned.insert(name.sym());
                if assign.op() == AssignOp::Assign {
                    self.bindings
                        .entry(name.sym())
                        .or_default()
                        .push(Some(assign.rhs()));
                } else if assign.op() == AssignOp::Add {
                    self.add_writes
                        .entry(name.sym())
                        .or_default()
                        .push(assign.rhs());
                } else if matches!(
                    assign.op(),
                    AssignOp::Sub
                        | AssignOp::Mod
                        | AssignOp::And
                        | AssignOp::Or
                        | AssignOp::Xor
                        | AssignOp::Shl
                        | AssignOp::Shr
                        | AssignOp::Ushr
                ) {
                    self.bindings
                        .entry(name.sym())
                        .or_default()
                        .push(Some(assign.rhs()));
                    self.int_writes.insert(name.sym());
                } else {
                    self.numeric_writes.insert(name.sym());
                }
            }
            AssignTarget::Access(PropertyAccess::Simple(prop)) => {
                let target = unwrap_parens(prop.target());
                if let Expression::Identifier(ident) = target {
                    self.mutated_arrays.insert(ident.sym());
                    let is_i32_write = match assign.op() {
                        AssignOp::Assign => is_i32_expr_ast(assign.rhs()),
                        AssignOp::Or
                        | AssignOp::Xor
                        | AssignOp::And
                        | AssignOp::Shl
                        | AssignOp::Shr => true,
                        _ => false,
                    };
                    if !is_i32_write {
                        self.non_i32_array_writes.insert(ident.sym());
                    }
                    if assign.op() != AssignOp::Assign {
                        self.non_i64_array_writes.insert(ident.sym());
                    }
                    self.element_writes
                        .entry(ident.sym())
                        .or_default()
                        .push(assign.rhs());
                } else if let Expression::PropertyAccess(PropertyAccess::Simple(inner)) = target
                    && let Expression::Identifier(ident) = unwrap_parens(inner.target())
                {
                    self.matrix_writes
                        .entry(ident.sym())
                        .or_default()
                        .push(assign.rhs());
                }
            }
            _ => {}
        }
        assign.visit_with(self)
    }
}

fn is_i32_expr_ast(expr: &Expression) -> bool {
    match unwrap_parens(expr) {
        Expression::Literal(lit) => matches!(lit.kind(), LiteralKind::Int(v) if i32::try_from(*v).is_ok()),
        Expression::Binary(bin) => matches!(bin.op(), BinaryOp::Bitwise(_)),
        Expression::Unary(u) => matches!(u.op(), UnaryOp::Tilde),
        _ => false,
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

fn is_pos_i32_const_expr(expr: &Expression, writes: &Writes<'_>) -> bool {
    match unwrap_parens(expr) {
        Expression::Literal(lit) => {
            matches!(lit.kind(), LiteralKind::Int(v) if *v > 0 && i32::try_from(*v).is_ok())
        }
        Expression::Identifier(id) => {
            let sym = id.sym();
            !writes.reassigned.contains(&sym)
                && writes.bindings.get(&sym).is_some_and(|b| {
                    matches!(b.as_slice(), [Some(init)] if matches!(
                        unwrap_parens(init),
                        Expression::Literal(lit) if matches!(lit.kind(), LiteralKind::Int(v) if *v > 0 && i32::try_from(*v).is_ok())
                    ))
                })
        }
        _ => false,
    }
}

fn is_self_elem_or_i32(expr: &Expression, arr: Sym) -> bool {
    if is_i32_expr_ast(expr) {
        return true;
    }
    if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = unwrap_parens(expr)
        && let Expression::Identifier(id) = unwrap_parens(prop.target())
        && id.sym() == arr
        && matches!(prop.field(), PropertyAccessField::Expr(_))
    {
        return true;
    }
    false
}

fn non_neg_i32_const_value(expr: &Expression, writes: &Writes<'_>) -> Option<i64> {
    match unwrap_parens(expr) {
        Expression::Literal(lit) => match lit.kind() {
            LiteralKind::Int(v) if *v >= 0 && i32::try_from(*v).is_ok() => Some(i64::from(*v)),
            _ => None,
        },
        Expression::Identifier(id) => {
            let sym = id.sym();
            if writes.reassigned.contains(&sym) {
                return None;
            }
            writes.bindings.get(&sym).and_then(|b| match b.as_slice() {
                [Some(init)] => match unwrap_parens(init) {
                    Expression::Literal(lit) => match lit.kind() {
                        LiteralKind::Int(v) if *v >= 0 && i32::try_from(*v).is_ok() => {
                            Some(i64::from(*v))
                        }
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            })
        }
        _ => None,
    }
}

fn is_bounded_self_elem_or_const(expr: &Expression, arr: Sym, m: i64, writes: &Writes<'_>) -> bool {
    if non_neg_i32_const_value(expr, writes).is_some_and(|v| v < m) {
        return true;
    }
    matches!(
        unwrap_parens(expr),
        Expression::PropertyAccess(PropertyAccess::Simple(prop))
            if matches!(unwrap_parens(prop.target()), Expression::Identifier(id) if id.sym() == arr)
                && matches!(prop.field(), PropertyAccessField::Expr(_))
    )
}

fn compute_i64_vec_mod_bound(
    arr: Sym,
    inits: &[Option<&Expression>],
    writes: &Writes<'_>,
    fill_sym: Option<Sym>,
) -> Option<i64> {
    let elem_writes = writes.element_writes.get(&arr)?;
    let mut mod_bound: Option<i64> = None;
    for &e in elem_writes {
        if let Expression::Binary(bin) = unwrap_parens(e)
            && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
            && let Some(m) = non_neg_i32_const_value(bin.rhs(), writes)
            && m > 0
        {
            match mod_bound {
                None => mod_bound = Some(m),
                Some(prev) if prev == m => {}
                Some(_) => return None,
            }
        }
    }
    let m = mod_bound?;
    let inits_ok = inits.iter().all(|opt| {
        let Some(expr) = opt else { return false };
        match unwrap_parens(expr) {
            Expression::ArrayLiteral(lit) => lit
                .as_ref()
                .iter()
                .all(|el| el.as_ref().is_some_and(|v| non_neg_i32_const_value(v, writes).is_some_and(|x| x < m))),
            Expression::Call(call) => {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let PropertyAccessField::Const(method) = prop.field()
                    && Some(method.sym()) == fill_sym
                    && let [arg] = call.args()
                {
                    non_neg_i32_const_value(arg, writes).is_some_and(|x| x < m)
                } else {
                    false
                }
            }
            _ => false,
        }
    });
    if !inits_ok {
        return None;
    }
    let writes_ok = elem_writes.iter().all(|&e| {
        if non_neg_i32_const_value(e, writes).is_some_and(|x| x < m) {
            return true;
        }
        if let Expression::Binary(bin) = unwrap_parens(e)
            && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
            && non_neg_i32_const_value(bin.rhs(), writes) == Some(m)
            && let Expression::Binary(inner) = unwrap_parens(bin.lhs())
            && inner.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
            && is_bounded_self_elem_or_const(inner.lhs(), arr, m, writes)
            && is_bounded_self_elem_or_const(inner.rhs(), arr, m, writes)
        {
            return true;
        }
        false
    });
    writes_ok.then_some(m)
}

fn is_mod_bounded_i64_write(expr: &Expression, arr: Sym, writes: &Writes<'_>) -> bool {
    if is_i32_expr_ast(expr) {
        return true;
    }
    if let Expression::Binary(bin) = unwrap_parens(expr)
        && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
        && is_pos_i32_const_expr(bin.rhs(), writes)
    {
        let lhs = unwrap_parens(bin.lhs());
        if is_self_elem_or_i32(lhs, arr) {
            return true;
        }
        if let Expression::Binary(inner) = lhs
            && matches!(
                inner.op(),
                BinaryOp::Arithmetic(ArithmeticOp::Add | ArithmeticOp::Sub)
            )
            && is_self_elem_or_i32(inner.lhs(), arr)
            && is_self_elem_or_i32(inner.rhs(), arr)
        {
            return true;
        }
    }
    false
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
    pub from_char_code: Option<Sym>,
}

#[derive(Clone, Default)]
pub struct Facts {
    bindings: BTreeMap<Sym, Fact>,
    tuples: BTreeMap<Sym, Vec<Fact>>,
    unboxed_vecs: BTreeSet<Sym>,
    unboxed_u8_vecs: BTreeSet<Sym>,
    unboxed_i32_vecs: BTreeSet<Sym>,
    unboxed_i64_vecs: BTreeSet<Sym>,
    i64_vec_mod_bounds: BTreeMap<Sym, i64>,
    cond_ref_aliases: BTreeSet<Sym>,
    cond_mut_aliases: BTreeSet<Sym>,
    returns: BTreeMap<Sym, Fact>,
    return_tuples: BTreeMap<Sym, Vec<Fact>>,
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
                let parameter_reassigned = body
                    .parameters
                    .iter()
                    .map(|param| param.is_some_and(|sym| body.writes.reassigned.contains(&sym)))
                    .collect();
                (
                    name,
                    Signature {
                        parameters: vec![Fact::Pending; body.parameters.len()],
                        parameter_tuples: vec![None; body.parameters.len()],
                        param_vec_mode: vec![VecMode::None; body.parameters.len()],
                        returns: if body.returns_on_fallthrough {
                            Fact::Generic
                        } else {
                            Fact::Pending
                        },
                        return_tuple: None,
                        parameter_reassigned,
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
            let param_tuples = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&previous[&name].parameter_tuples)
                    .filter_map(|(symbol, tup)| symbol.and_then(|s| tup.as_ref().map(|t| (s, t.clone()))))
            });
            let facts = Facts::for_writes_with_tuples(&body.writes, parameters, param_tuples, &previous, intrinsics);

            // If a callee widened an array parameter due to its own element writes, propagate back.
            if let Some(name) = body.name {
                let sig = signatures.get_mut(&name).unwrap();
                for (index, param_sym) in body.parameters.iter().enumerate() {
                    if let Some(sym) = param_sym {
                        let bound = facts.binding(*sym);
                        if sig.parameters[index] != Fact::Pending {
                            sig.parameters[index] = sig.parameters[index].join(bound);
                        }
                    }
                }
            }

            for (target, args) in &body.writes.calls {
                if let Some(callee) = signatures.get_mut(target) {
                    for (index, parameter) in callee.parameters.iter_mut().enumerate() {
                        *parameter = parameter.join(
                            args.get(index)
                                .map_or(Fact::Generic, |arg| facts.expression(arg)),
                        );
                    }
                    for (index, ptup) in callee.parameter_tuples.iter_mut().enumerate() {
                        if let Some(arg) = args.get(index)
                            && let Some(t) = facts.expr_tuple(arg)
                        {
                            match ptup {
                                None => *ptup = Some(t),
                                Some(prev) if prev.len() == t.len() => {
                                    for (a, b) in prev.iter_mut().zip(t) {
                                        *a = a.join(b);
                                    }
                                }
                                Some(_) => *ptup = None,
                            }
                        } else {
                            *ptup = None;
                        }
                    }
                }
            }
            if let Some(name) = body.name {
                let sig = signatures.get_mut(&name).unwrap();
                for expression in &body.writes.returns {
                    sig.returns = sig
                        .returns
                        .join(expression.map_or(Fact::Generic, |expr| facts.expression(expr)));
                }
                if !body.returns_on_fallthrough && !body.writes.returns.is_empty() {
                    let mut joined: Option<Vec<Fact>> = None;
                    let mut ok = true;
                    for expression in &body.writes.returns {
                        if let Some(expr) = expression
                            && let Some(t) = facts.expr_tuple(expr)
                        {
                            match &mut joined {
                                None => joined = Some(t),
                                Some(prev) if prev.len() == t.len() => {
                                    for (a, b) in prev.iter_mut().zip(t) {
                                        *a = a.join(b);
                                    }
                                }
                                _ => {
                                    ok = false;
                                    break;
                                }
                            }
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    sig.return_tuple = if ok { joined } else { None };
                }
            }
        }
        if signatures == previous {
            break;
        }
    }

    // Narrow NumberOrUndefined parameters to Number when they are only used numerically.
    for body in &bodies {
        if let Some(name) = body.name {
            let mut sensitive = body.writes.non_numeric_value_uses.clone();
            for (target, args) in &body.writes.calls {
                let sig_target = signatures.get(target);
                for (idx, arg) in args.iter().enumerate() {
                    if let Expression::Identifier(id) = unwrap_parens(arg) {
                        let numeric_param = sig_target
                            .and_then(|s| s.parameters.get(idx))
                            .is_some_and(|f| matches!(f, Fact::Int | Fact::Number));
                        if !numeric_param {
                            sensitive.insert(id.sym());
                        }
                    }
                }
            }
            for _ in 0..8 {
                let mut changed = false;
                for &(dst, src) in &body.writes.value_alias_edges {
                    if sensitive.contains(&dst) && sensitive.insert(src) {
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            let sig = signatures.get_mut(&name).unwrap();
            for (i, param_sym) in body.parameters.iter().enumerate() {
                if let Some(sym) = param_sym
                    && sig.parameters[i] == Fact::NumberOrUndefined
                    && !sensitive.contains(sym)
                {
                    sig.parameters[i] = Fact::Number;
                }
            }
        }
    }

    // Converge param_vec_mode downward from Ref/MutRef to None.
    for body in &bodies {
        if let Some(name) = body.name {
            let parameters = body.parameters.iter().zip(&signatures[&name].parameters).filter_map(|(s, f)| s.map(|sym| (sym, *f)));
            let param_tuples = body.parameters.iter().zip(&signatures[&name].parameter_tuples).filter_map(|(s, t)| s.and_then(|sym| t.as_ref().map(|tup| (sym, tup.clone()))));
            let facts = Facts::for_writes_with_tuples(&body.writes, parameters, param_tuples, &signatures, intrinsics);
            let sig = signatures.get_mut(&name).unwrap();
            for (i, param_sym) in body.parameters.iter().enumerate() {
                if let Some(sym) = param_sym
                    && sig.parameters[i].is_number_array()
                    && !sig.parameter_reassigned[i]
                    && facts.can_unbox_param(*sym, &body.writes, intrinsics)
                {
                    sig.param_vec_mode[i] = if body.writes.mutated_arrays.contains(&sym) {
                        if !body.writes.non_i32_array_writes.contains(&sym)
                            && body
                                .writes
                                .array_method_calls
                                .get(&sym)
                                .is_none_or(|m| m.is_empty())
                        {
                            VecMode::I32MutRef
                        } else {
                            VecMode::MutRef
                        }
                    } else {
                        VecMode::Ref
                    };
                }
            }
        }
    }

    loop {
        let prev_modes: Vec<_> = signatures.values().map(|s| s.param_vec_mode.clone()).collect();
        for body in &bodies {
            let parameters = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&signatures[&name].parameters)
                    .filter_map(|(symbol, fact)| symbol.map(|symbol| (symbol, *fact)))
            });
            let param_tuples = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&signatures[&name].parameter_tuples)
                    .filter_map(|(symbol, tup)| symbol.and_then(|s| tup.as_ref().map(|t| (s, t.clone()))))
            });
            let facts = Facts::for_writes_with_tuples(&body.writes, parameters, param_tuples, &signatures, intrinsics);
            let body_param_modes = body.name.map(|n| signatures[&n].param_vec_mode.clone());
            for (target, args) in &body.writes.calls {
                if let Some(callee) = signatures.get_mut(target) {
                    // Check aliasing of same Sym passed to MutRef
                    for (idx, arg) in args.iter().enumerate() {
                        if idx >= callee.param_vec_mode.len() || callee.param_vec_mode[idx] == VecMode::None {
                            continue;
                        }
                        let mode = callee.param_vec_mode[idx];
                        let is_mut = matches!(mode, VecMode::MutRef | VecMode::I32MutRef);
                        let mut downgrade_to_f64 = false;
                        let ok_arg = if let Expression::Identifier(id) = unwrap_parens(arg) {
                            let s = id.sym();
                            let is_i32_arg = facts.is_unboxed_i32_vec(s)
                                || body.parameters.iter().position(|p| *p == Some(s)).is_some_and(|pi| {
                                    body_param_modes.as_ref().unwrap()[pi] == VecMode::I32MutRef
                                });
                            let is_vec = facts.is_unboxed_vec(s)
                                || body.parameters.iter().position(|p| *p == Some(s)).is_some_and(|pi| {
                                    let pm = body_param_modes.as_ref().unwrap()[pi];
                                    pm == VecMode::MutRef
                                        || pm == VecMode::I32MutRef
                                        || (pm == VecMode::Ref && mode == VecMode::Ref)
                                });
                            let aliased = args.iter().enumerate().any(|(j, other)| {
                                j != idx
                                    && matches!(unwrap_parens(other), Expression::Identifier(oid) if oid.sym() == s)
                                    && (is_mut
                                        || matches!(
                                            callee.param_vec_mode.get(j),
                                            Some(VecMode::MutRef | VecMode::I32MutRef)
                                        ))
                            });
                            if mode == VecMode::I32MutRef && !is_i32_arg {
                                downgrade_to_f64 = true;
                            }
                            is_vec && !aliased
                        } else {
                            false
                        };
                        if !ok_arg {
                            callee.param_vec_mode[idx] = VecMode::None;
                        } else if downgrade_to_f64 {
                            callee.param_vec_mode[idx] = VecMode::MutRef;
                        }
                    }
                }
            }
        }
        let cur_modes: Vec<_> = signatures.values().map(|s| s.param_vec_mode.clone()).collect();
        if cur_modes == prev_modes {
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

    fn refine_array_fact(
        &self,
        sym: Sym,
        base: Fact,
        writes: &Writes<'_>,
        signatures: &Signatures,
    ) -> Fact {
        if !base.is_array() {
            return base;
        }
        if writes.aliased_bindings.contains(&sym) {
            return Fact::Array;
        }
        // Check if passed to any callee parameter that widened or is not yet proven NumberArray/NumberMatrix.
        for (target, args) in &writes.calls {
            if let Some(sig) = signatures.get(target) {
                for (idx, arg) in args.iter().enumerate() {
                    if let Expression::Identifier(id) = unwrap_parens(arg)
                        && id.sym() == sym
                        && let Some(param_fact) = sig.parameters.get(idx)
                        && matches!(param_fact, Fact::Array | Fact::Mixed | Fact::Generic)
                    {
                        return Fact::Array;
                    }
                }
            }
        }
        if matches!(base, Fact::U8Array | Fact::NumberArray | Fact::NumberMatrix) {
            return base;
        }
        let Some(inits) = writes.bindings.get(&sym) else {
            return base;
        };

        let elem_writes = writes.element_writes.get(&sym);
        let mat_writes = writes.matrix_writes.get(&sym);

        let all_init_empty_or_u8 = inits.iter().all(|opt_expr| match opt_expr {
            Some(expr) => match unwrap_parens(expr) {
                Expression::ArrayLiteral(arr) => arr
                    .as_ref()
                    .iter()
                    .all(|el| el.as_ref().is_some_and(|e| self.is_u8_expr(e))),
                Expression::Identifier(other) => self.binding(other.sym()) == Fact::U8Array,
                Expression::Call(call)
                    if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) =
                        call.function()
                        && let PropertyAccessField::Const(method) = prop.field()
                        && Some(method.sym()) == self.intrinsics.fill
                        && let [arg] = call.args()
                        && self.is_u8_expr(arg) =>
                {
                    true
                }
                _ => self.expression(expr) == Fact::U8Array,
            },
            None => false,
        });
        let all_elem_u8 = elem_writes.is_none_or(|list| list.iter().all(|e| self.is_u8_expr(e)));
        let no_non_u8_callee = !writes.calls.iter().any(|(target, args)| {
            signatures.get(target).is_some_and(|sig| {
                args.iter().enumerate().any(|(idx, arg)| {
                    matches!(unwrap_parens(arg), Expression::Identifier(id) if id.sym() == sym)
                        && sig
                            .parameters
                            .get(idx)
                            .is_some_and(|pf| *pf != Fact::Pending && *pf != Fact::U8Array)
                })
            })
        });
        if all_init_empty_or_u8 && all_elem_u8 && mat_writes.is_none() && no_non_u8_callee {
            return Fact::U8Array;
        }

        let all_init_empty_or_num = inits
            .iter()
            .all(|opt_expr| match opt_expr {
                Some(expr) => match unwrap_parens(expr) {
                    Expression::ArrayLiteral(arr) => arr.as_ref().iter().all(|el| {
                        el.as_ref()
                            .is_some_and(|e| self.expression(e).is_numeric_or_undef())
                    }),
                    Expression::Identifier(other) => {
                        self.binding(other.sym()).is_number_array()
                    }
                    _ => self.expression(expr).is_number_array(),
                },
                None => false,
            });

        let all_elem_num = elem_writes.is_none_or(|list| {
            list.iter()
                .all(|e| self.expression(e).is_numeric_or_undef())
        });
        if all_init_empty_or_num && all_elem_num && mat_writes.is_none() {
            return Fact::NumberArray;
        }

        let all_init_empty_or_mat = inits
            .iter()
            .all(|opt_expr| match opt_expr {
                Some(expr) => match unwrap_parens(expr) {
                    Expression::ArrayLiteral(arr) => arr.as_ref().iter().all(|el| {
                        el.as_ref().is_some_and(|e| {
                            matches!(
                                self.expression(e),
                                Fact::NumberArray | Fact::NumberMatrix
                            ) || matches!(unwrap_parens(e), Expression::ArrayLiteral(inner) if inner.as_ref().is_empty())
                        })
                    }),
                    Expression::Identifier(other) => {
                        self.binding(other.sym()) == Fact::NumberMatrix
                    }
                    _ => false,
                },
                None => false,
            });
        let all_elem_num_arr = elem_writes.is_none_or(|list| {
            list.iter().all(|e| {
                self.expression(e).is_number_array()
                    || matches!(unwrap_parens(e), Expression::ArrayLiteral(inner) if inner.as_ref().is_empty())
            })
        });
        let all_mat_num = mat_writes.is_none_or(|list| {
            list.iter()
                .all(|e| self.expression(e).is_numeric_or_undef())
        });
        if all_init_empty_or_mat && all_elem_num_arr && all_mat_num {
            return Fact::NumberMatrix;
        }

        base
    }

    fn for_writes_with_tuples(
        writes: &Writes<'_>,
        parameters: impl Iterator<Item = (Sym, Fact)>,
        param_tuples: impl Iterator<Item = (Sym, Vec<Fact>)>,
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
            tuples: param_tuples.collect(),
            unboxed_vecs: BTreeSet::new(),
            unboxed_u8_vecs: BTreeSet::new(),
            unboxed_i32_vecs: BTreeSet::new(),
            unboxed_i64_vecs: BTreeSet::new(),
            i64_vec_mod_bounds: BTreeMap::new(),
            cond_ref_aliases: BTreeSet::new(),
            cond_mut_aliases: BTreeSet::new(),
            returns: signatures
                .iter()
                .map(|(name, signature)| (*name, signature.returns))
                .collect(),
            return_tuples: signatures
                .iter()
                .filter_map(|(name, sig)| sig.return_tuple.as_ref().map(|t| (*name, t.clone())))
                .collect(),
        };
        let mut param_set = BTreeSet::new();
        for (parameter, fact) in parameters {
            param_set.insert(parameter);
            facts.bindings.insert(parameter, fact);
        }

        // A fact widens from Pending through a known type or Mixed to Generic. This
        // worklist-free iteration is deterministic and bounded by lattice height.
        for _ in 0..16 {
            let mut changed = false;
            let keys: Vec<Sym> = facts.bindings.keys().copied().collect();
            for name in keys {
                let old = facts.binding(name);
                let mut next = old;
                if let Some(assignments) = writes.bindings.get(&name) {
                    next = assignments.iter().fold(next, |result, expression| {
                        result.join(expression.map_or(Fact::Generic, |expr| facts.expression(expr)))
                    });
                    if !writes.reassigned.contains(&name)
                        && !writes.aliased_bindings.contains(&name)
                        && let [Some(init)] = assignments.as_slice()
                        && let Some(tup) = facts.expr_tuple(init)
                    {
                        if facts.tuples.get(&name) != Some(&tup) {
                            facts.tuples.insert(name, tup);
                            changed = true;
                        }
                    }
                }
                if let Some(adds) = writes.add_writes.get(&name) {
                    for rhs in adds {
                        let rf = facts.expression(rhs);
                        if next == Fact::String || rf == Fact::String {
                            next = next.join(Fact::String);
                        } else if rf == Fact::Pending {
                            next = next.join(Fact::Pending);
                        } else if next == Fact::Int && rf == Fact::Int {
                            next = Fact::Int;
                        } else if rf.is_numeric_or_undef()
                            && (next.is_numeric_or_undef() || next == Fact::Pending)
                        {
                            next = next.join(Fact::Number);
                        } else {
                            next = next.join(Fact::Generic);
                        }
                    }
                }
                if writes.int_writes.contains(&name) {
                    next = next.join(Fact::Int);
                }
                if writes.numeric_writes.contains(&name) {
                    next = next.join(Fact::Number);
                }
                next = facts.refine_array_fact(name, next, writes, signatures);
                if next != old {
                    facts.bindings.insert(name, next);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        facts.compute_unboxed_vecs(writes, signatures);
        // Narrow local NumberOrUndefined bindings to Number (NaN) when undefined is never observed.
        let keys: Vec<Sym> = facts.bindings.keys().copied().collect();
        for sym in keys {
            if !param_set.contains(&sym)
                && facts.binding(sym) == Fact::NumberOrUndefined
                && !writes.undef_sensitive.contains(&sym)
                && writes.bindings.get(&sym).is_some_and(|list| {
                    list.iter().all(|opt| {
                        opt.is_some_and(|e| facts.expression(e).is_numeric_or_undef())
                    })
                })
            {
                facts.bindings.insert(sym, Fact::Number);
            }
        }
        facts
    }

    fn can_unbox_methods(&self, sym: Sym, writes: &Writes<'_>) -> bool {
        writes.array_method_calls.get(&sym).is_none_or(|methods| {
            methods
                .iter()
                .all(|m| Some(*m) == self.intrinsics.push || Some(*m) == self.intrinsics.pop)
        })
    }

    fn has_undef_element_check(&self, sym: Sym, writes: &Writes<'_>) -> bool {
        writes.element_eq_idents.get(&sym).is_some_and(|idents| {
            idents
                .iter()
                .any(|id| Some(*id) == self.intrinsics.undefined)
        })
    }

    fn can_unbox_param(&self, sym: Sym, writes: &Writes<'_>, _intrinsics: Intrinsics) -> bool {
        if !self.binding(sym).is_number_array()
            || writes.reassigned.contains(&sym)
            || writes.escaped_arrays.contains(&sym)
            || writes.matrix_writes.contains_key(&sym)
            || !self.can_unbox_methods(sym, writes)
        {
            return false;
        }
        let allow_undef = !self.has_undef_element_check(sym, writes);
        writes.element_writes.get(&sym).is_none_or(|list| {
            list.iter().all(|e| {
                let f = self.expression(e);
                f.is_number() || (allow_undef && f == Fact::NumberOrUndefined)
            })
        })
    }

    fn compute_unboxed_vecs(&mut self, writes: &Writes<'_>, signatures: &Signatures) {
        let keys: Vec<Sym> = writes.bindings.keys().copied().collect();
        for sym in keys {
            if !self.binding(sym).is_number_array()
                || writes.reassigned.contains(&sym)
                || writes.escaped_arrays.contains(&sym)
                || writes.matrix_writes.contains_key(&sym)
                || !self.can_unbox_methods(sym, writes)
            {
                continue;
            }
            let Some(inits) = writes.bindings.get(&sym) else {
                continue;
            };
            let ok_inits = inits.iter().all(|opt| {
                let Some(expr) = opt else { return false; };
                let u = unwrap_parens(expr);
                match u {
                    Expression::ArrayLiteral(arr) => arr.as_ref().iter().all(|el| {
                        el.as_ref().is_some_and(|e| self.expression(e).is_number())
                    }),
                    Expression::Call(call) => {
                        if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                            && let PropertyAccessField::Const(method) = prop.field()
                            && Some(method.sym()) == self.intrinsics.fill
                            && let [arg] = call.args()
                            && self.expression(arg).is_number()
                        {
                            matches!(
                                unwrap_parens(prop.target()),
                                Expression::New(_) | Expression::Call(_)
                            )
                        } else {
                            false
                        }
                    }
                    _ => false,
                }
            });
            if !ok_inits {
                continue;
            }
            let allow_undef = !self.has_undef_element_check(sym, writes);
            let ok_writes = writes.element_writes.get(&sym).is_none_or(|list| {
                list.iter().all(|e| {
                    let f = self.expression(e);
                    f.is_number() || (allow_undef && f == Fact::NumberOrUndefined)
                })
            });
            if !ok_writes {
                continue;
            }
            // Must not be passed to any callee parameter with VecMode::None, nor aliased with MutRef
            let mut ok_calls = true;
            for (target, args) in &writes.calls {
                let Some(sig) = signatures.get(target) else {
                    if args.iter().any(|a| matches!(unwrap_parens(a), Expression::Identifier(id) if id.sym() == sym)) {
                        ok_calls = false;
                        break;
                    }
                    continue;
                };
                for (idx, arg) in args.iter().enumerate() {
                    if let Expression::Identifier(id) = unwrap_parens(arg)
                        && id.sym() == sym
                    {
                        let mode = sig.param_vec_mode.get(idx).copied().unwrap_or(VecMode::None);
                        if mode == VecMode::None {
                            ok_calls = false;
                            break;
                        }
                        let aliased = args.iter().enumerate().any(|(j, other)| {
                            j != idx
                                && matches!(unwrap_parens(other), Expression::Identifier(oid) if oid.sym() == sym)
                                && (mode == VecMode::MutRef
                                    || sig.param_vec_mode.get(j) == Some(&VecMode::MutRef))
                        });
                        if aliased {
                            ok_calls = false;
                            break;
                        }
                    }
                }
                if !ok_calls {
                    break;
                }
            }
            if ok_calls {
                self.unboxed_vecs.insert(sym);
                let ok_i32_inits = inits.iter().all(|opt| {
                    let Some(expr) = opt else { return false; };
                    match unwrap_parens(expr) {
                        Expression::ArrayLiteral(arr) => arr
                            .as_ref()
                            .iter()
                            .all(|el| el.as_ref().is_some_and(is_i32_expr_ast)),
                        Expression::Call(call) => {
                            if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) =
                                call.function()
                                && let PropertyAccessField::Const(method) = prop.field()
                                && Some(method.sym()) == self.intrinsics.fill
                                && let [arg] = call.args()
                            {
                                is_i32_expr_ast(arg)
                            } else {
                                false
                            }
                        }
                        _ => false,
                    }
                });
                let ok_i32_calls = writes.calls.iter().all(|(target, args)| {
                    let Some(sig) = signatures.get(target) else {
                        return true;
                    };
                    args.iter().enumerate().all(|(idx, arg)| {
                        if matches!(unwrap_parens(arg), Expression::Identifier(id) if id.sym() == sym)
                        {
                            sig.param_vec_mode.get(idx).copied() == Some(VecMode::I32MutRef)
                        } else {
                            true
                        }
                    })
                });
                let in_cond_alias = writes
                    .cond_array_aliases
                    .values()
                    .any(|&(a, b)| a == sym || b == sym);
                let ok_u8_inits = inits.iter().all(|opt| {
                    let Some(expr) = opt else { return false };
                    match unwrap_parens(expr) {
                        Expression::ArrayLiteral(arr) => arr
                            .as_ref()
                            .iter()
                            .all(|el| el.as_ref().is_some_and(|e| self.is_u8_expr(e))),
                        Expression::Call(call) => {
                            if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) =
                                call.function()
                                && let PropertyAccessField::Const(method) = prop.field()
                                && Some(method.sym()) == self.intrinsics.fill
                                && let [arg] = call.args()
                            {
                                self.is_u8_expr(arg)
                            } else {
                                false
                            }
                        }
                        _ => false,
                    }
                });
                let no_calls_with_sym = !writes.calls.iter().any(|(_, args)| {
                    args.iter().any(|a| {
                        matches!(unwrap_parens(a), Expression::Identifier(id) if id.sym() == sym)
                    })
                });
                let no_methods = writes
                    .array_method_calls
                    .get(&sym)
                    .is_none_or(|m| m.is_empty());
                if ok_u8_inits
                    && no_methods
                    && no_calls_with_sym
                    && writes
                        .element_writes
                        .get(&sym)
                        .is_none_or(|list| list.iter().all(|e| self.is_u8_expr(e)))
                {
                    self.unboxed_u8_vecs.insert(sym);
                } else if !in_cond_alias
                    && ok_i32_inits
                    && !writes.non_i32_array_writes.contains(&sym)
                    && no_methods
                    && ok_i32_calls
                {
                    self.unboxed_i32_vecs.insert(sym);
                } else if !in_cond_alias
                    && ok_i32_inits
                    && !writes.non_i64_array_writes.contains(&sym)
                    && no_methods
                    && no_calls_with_sym
                    && writes.element_writes.get(&sym).is_none_or(|list| {
                        list.iter()
                            .all(|e| is_mod_bounded_i64_write(e, sym, writes))
                    })
                {
                    self.unboxed_i64_vecs.insert(sym);
                    if let Some(m) =
                        compute_i64_vec_mod_bound(sym, inits, writes, self.intrinsics.fill)
                    {
                        self.i64_vec_mod_bounds.insert(sym, m);
                    }
                }
            }
        }
        // Validate conditional array aliases (e.g. double-buffering: cur = c ? a : b; nxt = c ? b : a)
        let mut invalidated = Vec::new();
        for (&x, &(a, b)) in &writes.cond_array_aliases {
            let valid_x = self.binding(x).is_number_array()
                && !writes.reassigned.contains(&x)
                && !writes.escaped_arrays.contains(&x)
                && !writes.matrix_writes.contains_key(&x)
                && self.can_unbox_methods(x, writes)
                && {
                    let allow_undef = !self.has_undef_element_check(x, writes);
                    writes.element_writes.get(&x).is_none_or(|list| {
                        list.iter().all(|e| {
                            let f = self.expression(e);
                            f.is_number() || (allow_undef && f == Fact::NumberOrUndefined)
                        })
                    })
                }
                && self.unboxed_vecs.contains(&a)
                && self.unboxed_vecs.contains(&b);
            if !valid_x {
                invalidated.push(a);
                invalidated.push(b);
                continue;
            }
            if !writes.mutated_arrays.contains(&x) {
                self.cond_ref_aliases.insert(x);
            } else {
                let has_swapped_ro = writes.cond_array_aliases.iter().any(|(&y, &(ya, yb))| {
                    y != x
                        && ya == b
                        && yb == a
                        && !writes.mutated_arrays.contains(&y)
                        && !writes.reassigned.contains(&y)
                        && !writes.escaped_arrays.contains(&y)
                });
                if has_swapped_ro {
                    if self.unboxed_u8_vecs.contains(&a) && self.unboxed_u8_vecs.contains(&b) {
                        let ok_u8 = writes
                            .element_writes
                            .get(&x)
                            .is_none_or(|list| list.iter().all(|e| self.is_u8_expr(e)));
                        if !ok_u8 {
                            self.unboxed_u8_vecs.remove(&a);
                            self.unboxed_u8_vecs.remove(&b);
                        }
                    } else {
                        self.unboxed_u8_vecs.remove(&a);
                        self.unboxed_u8_vecs.remove(&b);
                    }
                    self.cond_mut_aliases.insert(x);
                } else {
                    invalidated.push(a);
                    invalidated.push(b);
                }
            }
        }
        for sym in invalidated {
            self.unboxed_vecs.remove(&sym);
            self.unboxed_u8_vecs.remove(&sym);
        }
        self.cond_ref_aliases.retain(|x| {
            let (a, b) = writes.cond_array_aliases[x];
            self.unboxed_vecs.contains(&a) && self.unboxed_vecs.contains(&b)
        });
        self.cond_mut_aliases.retain(|x| {
            let (a, b) = writes.cond_array_aliases[x];
            self.unboxed_vecs.contains(&a) && self.unboxed_vecs.contains(&b)
        });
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

    pub fn expression(&self, expr: &Expression) -> Fact {
        match expr {
            Expression::Identifier(name) => {
                if [self.intrinsics.infinity, self.intrinsics.nan].contains(&Some(name.sym())) {
                    Fact::Number
                } else if Some(name.sym()) == self.intrinsics.undefined {
                    Fact::Undefined
                } else {
                    self.binding(name.sym())
                }
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if matches!(property.field(), PropertyAccessField::Const(name)
                    if Some(name.sym()) == self.intrinsics.length) =>
            {
                let target_fact = self.expression(property.target());
                if target_fact.is_array() || target_fact == Fact::String {
                    Fact::Int
                } else if target_fact == Fact::Pending {
                    Fact::Pending
                } else {
                    Fact::Generic
                }
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if matches!(property.field(), PropertyAccessField::Expr(_)) =>
            {
                let PropertyAccessField::Expr(key) = property.field() else {
                    unreachable!();
                };
                if let Some(elem_fact) = self.tuple_element(property.target(), key) {
                    return elem_fact;
                }
                let key_fact = self.expression(key);
                let target = unwrap_parens(property.target());
                let target_fact = self.expression(target);
                if target_fact == Fact::Pending || key_fact == Fact::Pending {
                    return Fact::Pending;
                }
                if !key_fact.is_numeric_or_undef() {
                    return Fact::Generic;
                }
                if target_fact.is_number_array() {
                    Fact::NumberOrUndefined
                } else if target_fact == Fact::NumberMatrix {
                    Fact::NumberArray
                } else if let Expression::PropertyAccess(PropertyAccess::Simple(inner)) = target {
                    let inner_target = self.expression(inner.target());
                    let inner_key = match inner.field() {
                        PropertyAccessField::Expr(k) => self.expression(k),
                        _ => Fact::Generic,
                    };
                    if inner_target == Fact::Pending || inner_key == Fact::Pending {
                        Fact::Pending
                    } else if inner_target == Fact::NumberMatrix
                        && inner_key.is_numeric_or_undef()
                    {
                        Fact::NumberOrUndefined
                    } else {
                        Fact::Generic
                    }
                } else {
                    Fact::Generic
                }
            }
            Expression::ArrayLiteral(arr) => {
                if arr.as_ref().iter().all(|el| {
                    el.as_ref()
                        .is_some_and(|e| self.expression(e).is_number())
                }) && !arr.as_ref().is_empty()
                {
                    Fact::NumberArray
                } else {
                    Fact::Array
                }
            }
            Expression::Call(call) => {
                if let Expression::Identifier(name) = call.function() {
                    if (call.args().len() == 1 && Some(name.sym()) == self.intrinsics.number)
                        || Some(name.sym()) == self.intrinsics.parse_int
                    {
                        return Fact::Number;
                    }
                    if Some(name.sym()) == self.intrinsics.string {
                        return Fact::String;
                    }
                    self.returns
                        .get(&name.sym())
                        .copied()
                        .unwrap_or(Fact::Generic)
                } else if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) =
                    call.function()
                    && let PropertyAccessField::Const(method) = prop.field()
                {
                    if let Expression::Identifier(obj) = unwrap_parens(prop.target())
                        && Some(obj.sym()) == self.intrinsics.math
                    {
                        return Fact::Number;
                    }
                    if let Expression::Identifier(obj) = unwrap_parens(prop.target())
                        && Some(obj.sym()) == self.intrinsics.string
                        && Some(method.sym()) == self.intrinsics.from_char_code
                    {
                        return Fact::String;
                    }
                    if Some(method.sym()) == self.intrinsics.char_code_at {
                        return Fact::Number;
                    }
                    if Some(method.sym()) == self.intrinsics.index_of
                        || Some(method.sym()) == self.intrinsics.last_index_of
                    {
                        return Fact::Int;
                    }
                    if Some(method.sym()) == self.intrinsics.trim
                        || Some(method.sym()) == self.intrinsics.char_at
                    {
                        return Fact::String;
                    }
                    if (Some(method.sym()) == self.intrinsics.slice
                        || Some(method.sym()) == self.intrinsics.substring)
                        && self.expression(prop.target()) == Fact::String
                    {
                        return Fact::String;
                    }
                    if Some(method.sym()) == self.intrinsics.fill
                        && let [arg] = call.args()
                        && self.expression(arg).is_number()
                        && let Expression::New(new_expr) = unwrap_parens(prop.target())
                        && let Expression::Identifier(ctor) = new_expr.call().function()
                        && Some(ctor.sym()) == self.intrinsics.array
                    {
                        return Fact::NumberArray;
                    }
                    if Some(method.sym()) == self.intrinsics.fill
                        && let [arg] = call.args()
                        && self.expression(arg).is_number()
                        && let Expression::Call(arr_call) = unwrap_parens(prop.target())
                        && let Expression::Identifier(ctor) = arr_call.function()
                        && Some(ctor.sym()) == self.intrinsics.array
                    {
                        return Fact::NumberArray;
                    }
                    if Some(method.sym()) == self.intrinsics.slice
                        && self.expression(prop.target()).is_number_array()
                    {
                        return Fact::NumberArray;
                    }
                    if Some(method.sym()) == self.intrinsics.split {
                        return Fact::Array;
                    }
                    if let Expression::Identifier(obj) = unwrap_parens(prop.target())
                        && Some(obj.sym()) == self.intrinsics.object
                        && Some(method.sym()) == self.intrinsics.keys
                    {
                        return Fact::Array;
                    }
                    Fact::Generic
                } else {
                    Fact::Generic
                }
            }
            Expression::Parenthesized(inner) => self.expression(inner.expression()),
            Expression::Literal(literal) => match literal.kind() {
                LiteralKind::Int(_) => Fact::Int,
                LiteralKind::Num(_) => Fact::Number,
                LiteralKind::Bool(_) => Fact::Boolean,
                LiteralKind::String(_) => Fact::String,
                LiteralKind::Null => Fact::Null,
                _ => Fact::Generic,
            },
            Expression::Unary(unary) => match unary.op() {
                UnaryOp::Plus | UnaryOp::Minus => {
                    let tf = self.expression(unary.target());
                    match tf {
                        Fact::Pending => Fact::Pending,
                        Fact::Int
                            if unary.op() == UnaryOp::Plus
                                || matches!(
                                    unwrap_parens(unary.target()),
                                    Expression::Literal(lit)
                                        if matches!(lit.kind(), LiteralKind::Int(value) if *value != 0)
                                ) =>
                        {
                            Fact::Int
                        }
                        // Negating an integer that could be zero can produce -0.
                        _ => Fact::Number,
                    }
                }
                UnaryOp::Tilde => Fact::Int,
                UnaryOp::Not => Fact::Boolean,
                _ => Fact::Generic,
            },
            Expression::Update(update) => {
                use boa_ast::expression::operator::update::UpdateTarget;
                if let UpdateTarget::Identifier(id) = update.target() {
                    let bf = self.binding(id.sym());
                    if bf == Fact::Int {
                        Fact::Int
                    } else if bf == Fact::Pending {
                        Fact::Pending
                    } else {
                        Fact::Number
                    }
                } else {
                    Fact::Number
                }
            }
            Expression::Conditional(cond) => self
                .expression(cond.if_true())
                .join(self.expression(cond.if_false())),
            Expression::Binary(binary) => match binary.op() {
                BinaryOp::Arithmetic(ArithmeticOp::Add) => {
                    let lhs = self.expression(binary.lhs());
                    let rhs = self.expression(binary.rhs());
                    if lhs == Fact::String || rhs == Fact::String {
                        Fact::String
                    } else if lhs == Fact::Int && rhs == Fact::Int {
                        Fact::Int
                    } else if (lhs == Fact::Pending && (rhs.is_numeric_or_undef() || rhs == Fact::Pending))
                        || (rhs == Fact::Pending && lhs.is_numeric_or_undef())
                    {
                        Fact::Pending
                    } else if lhs.is_numeric_or_undef() && rhs.is_numeric_or_undef() {
                        Fact::Number
                    } else {
                        Fact::Generic
                    }
                }
                BinaryOp::Arithmetic(ArithmeticOp::Sub | ArithmeticOp::Mul | ArithmeticOp::Mod) => {
                    let lhs = self.expression(binary.lhs());
                    let rhs = self.expression(binary.rhs());
                    if lhs == Fact::Int && rhs == Fact::Int {
                        Fact::Int
                    } else if (lhs == Fact::Pending && (rhs.is_numeric_or_undef() || rhs == Fact::Pending))
                        || (rhs == Fact::Pending && lhs.is_numeric_or_undef())
                    {
                        Fact::Pending
                    } else {
                        Fact::Number
                    }
                }
                BinaryOp::Arithmetic(ArithmeticOp::Div | ArithmeticOp::Exp) => Fact::Number,
                BinaryOp::Bitwise(_) => Fact::Int,
                BinaryOp::Relational(
                    RelationalOp::StrictEqual
                    | RelationalOp::StrictNotEqual
                    | RelationalOp::LessThan
                    | RelationalOp::LessThanOrEqual
                    | RelationalOp::GreaterThan
                    | RelationalOp::GreaterThanOrEqual,
                ) => Fact::Boolean,
                BinaryOp::Logical(LogicalOp::And | LogicalOp::Or) => {
                    let lhs = self.expression(binary.lhs());
                    let rhs = self.expression(binary.rhs());
                    if lhs == Fact::Boolean && rhs == Fact::Boolean {
                        Fact::Boolean
                    } else if (lhs == Fact::Pending && matches!(rhs, Fact::Boolean | Fact::Pending))
                        || (rhs == Fact::Pending && lhs == Fact::Boolean)
                    {
                        Fact::Pending
                    } else {
                        Fact::Generic
                    }
                }
                _ => Fact::Generic,
            },
            _ => Fact::Generic,
        }
    }
}
