use super::*;

pub(super) fn dynamic_function_kind(name: &str) -> Option<&'static str> {
    match name {
        "Function" => Some("ferric_vm::FunctionKind::Normal"),
        "AsyncFunction" => Some("ferric_vm::FunctionKind::Async"),
        "GeneratorFunction" => Some("ferric_vm::FunctionKind::Generator"),
        "AsyncGeneratorFunction" => Some("ferric_vm::FunctionKind::AsyncGenerator"),
        _ => None,
    }
}

pub(super) fn number(value: f64) -> String {
    format!("Value::Number(f64::from_bits({}))", value.to_bits())
}

pub(super) fn at(expr: &Expression, reason: &str) -> String {
    let start = expr.span().start();
    format!(
        "line {}, col {}: {reason}",
        start.line_number(),
        start.column_number()
    )
}


pub(super) fn binary_code(op: BinaryOp, left: &str, right: &str) -> Option<String> {
    let order =
        |predicate| format!("runtime::compare(&({left}), &({right}), |order| order.{predicate}())?");
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Add) => format!("runtime::add({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Sub) => format!("runtime::sub({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Mul) => format!("runtime::mul({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Div) => format!("runtime::div({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Mod) => format!("runtime::rem({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Exp) => format!("runtime::exp({left}, {right})?"),
        BinaryOp::Bitwise(bit_op) => {
            use boa_ast::expression::operator::binary::BitwiseOp;
            let op_id = match bit_op {
                BitwiseOp::And => 0,
                BitwiseOp::Or => 1,
                BitwiseOp::Xor => 2,
                BitwiseOp::Shl => 3,
                BitwiseOp::Shr => 4,
                BitwiseOp::UShr => 5,
            };
            format!("runtime::bit_op({op_id}, {left}, {right})?")
        }
        BinaryOp::Relational(RelationalOp::LessThan) => order("is_lt"),
        BinaryOp::Relational(RelationalOp::LessThanOrEqual) => order("is_le"),
        BinaryOp::Relational(RelationalOp::GreaterThan) => order("is_gt"),
        BinaryOp::Relational(RelationalOp::GreaterThanOrEqual) => order("is_ge"),
        BinaryOp::Relational(RelationalOp::StrictEqual) => {
            format!("Value::Bool(({left}).equals(&({right})))")
        }
        BinaryOp::Relational(RelationalOp::Equal) => {
            format!("Value::Bool(runtime::loose_equal(&({left}), &({right}))?)")
        }
        BinaryOp::Relational(RelationalOp::NotEqual) => {
            format!("Value::Bool(!runtime::loose_equal(&({left}), &({right}))?)")
        }
        BinaryOp::Relational(RelationalOp::StrictNotEqual) => {
            format!("Value::Bool(!({left}).equals(&({right})))")
        }
        BinaryOp::Relational(RelationalOp::InstanceOf) => {
            format!("runtime::instance_of({left}, {right})?")
        }
        BinaryOp::Relational(RelationalOp::In) => {
            format!("runtime::has_property({left}, {right})?")
        }
        BinaryOp::Logical(LogicalOp::And) => {
            format!("{{ let left = {left}; if left.truthy() {{ {right} }} else {{ left }} }}")
        }
        BinaryOp::Logical(LogicalOp::Or) => {
            format!("{{ let left = {left}; if left.truthy() {{ left }} else {{ {right} }} }}")
        }
        BinaryOp::Logical(LogicalOp::Coalesce) => {
            format!("{{ let left = {left}; if matches!(left, Value::Undefined | Value::Null) {{ {right} }} else {{ left }} }}")
        }
        _ => return None,
    })
}

pub(super) fn arithmetic(op: ArithmeticOp) -> Option<&'static str> {
    Some(match op {
        ArithmeticOp::Add => "+",
        ArithmeticOp::Sub => "-",
        ArithmeticOp::Mul => "*",
        ArithmeticOp::Div => "/",
        ArithmeticOp::Mod => "%",
        _ => return None,
    })
}

pub(super) fn numeric_comparison(op: RelationalOp) -> Option<&'static str> {
    Some(match op {
        RelationalOp::StrictEqual => "==",
        RelationalOp::StrictNotEqual => "!=",
        RelationalOp::LessThan => "<",
        RelationalOp::LessThanOrEqual => "<=",
        RelationalOp::GreaterThan => ">",
        RelationalOp::GreaterThanOrEqual => ">=",
        _ => return None,
    })
}

pub(super) fn is_anonymous_function_def(expr: &Expression) -> bool {
    match unwrap_parens_expr(expr) {
        Expression::ArrowFunction(_) | Expression::AsyncArrowFunction(_) => true,
        Expression::FunctionExpression(f) => f.name().is_none(),
        Expression::AsyncFunctionExpression(f) => f.name().is_none(),
        Expression::GeneratorExpression(f) => f.name().is_none(),
        Expression::AsyncGeneratorExpression(f) => f.name().is_none(),
        Expression::ClassExpression(c) => c.name().is_none(),
        _ => false,
    }
}

pub(super) fn unwrap_parens_expr(mut expr: &Expression) -> &Expression {
    while let Expression::Parenthesized(inner) = expr {
        expr = inner.expression();
    }
    expr
}


pub(super) fn bitwise_helper(op: boa_ast::expression::operator::binary::BitwiseOp) -> &'static str {
    use boa_ast::expression::operator::binary::BitwiseOp;
    match op {
        BitwiseOp::And => "bit_and",
        BitwiseOp::Or => "bit_or",
        BitwiseOp::Xor => "bit_xor",
        BitwiseOp::Shl => "shl",
        BitwiseOp::Shr => "shr",
        BitwiseOp::UShr => "ushr",
    }
}

