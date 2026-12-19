use super::*;

impl Facts {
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
