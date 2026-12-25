use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

use boa_ast::{
    Declaration, Expression, Spanned, Statement, StatementListItem,
    declaration::{Binding, LexicalDeclaration},
    expression::{
        access::{PropertyAccess, PropertyAccessField},
        literal::LiteralKind,
        operator::{
            binary::{ArithmeticOp, BinaryOp, LogicalOp, RelationalOp},
            unary::UnaryOp,
        },
    },
    function::FunctionDeclaration,
    scope::Scope,
};
use boa_interner::{Interner, Sym};
use boa_parser::{Parser, Source};

type Result<T> = std::result::Result<T, String>;
type Bindings = HashSet<Sym>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Number,
    Boolean,
}

pub fn lower(source: &str) -> Result<String> {
    let preprocessed = ferricjs::preprocess_await_using(source);
    let mut interner = Interner::default();
    let scope = Scope::new_global();
    let script = Parser::new(Source::from_bytes(preprocessed.as_ref()))
        .parse_script(&scope, &mut interner)
        .map_err(|error| error.to_string())?;
    let mut lowerer = Lowerer {
        console: interner.get_or_intern("console"),
        log: interner.get_or_intern("log"),
        functions: HashMap::new(),
    };
    let mut functions = String::from("#![allow(unused_parens)]\n");
    let mut main = String::from("fn main() {\n");
    let mut locals = Bindings::new();
    for item in script.statements().statements() {
        if let StatementListItem::Declaration(declaration) = item
            && let Declaration::FunctionDeclaration(function) = declaration.as_ref()
        {
            lowerer.function(function, &locals, &mut functions)?;
        } else {
            lowerer.item(item, &mut locals, false, &mut main)?;
        }
    }
    main.push_str("}\n");
    functions.push_str(&main);
    functions.push_str(
        r#"
#[allow(dead_code)]
fn log_number(value: f64) {
    if value == 0.0 && value.is_sign_negative() {
        println!("-0");
    } else {
        println!("{}", ryu_js::Buffer::new().format(value));
    }
}
"#,
    );
    Ok(functions)
}

struct Lowerer {
    console: Sym,
    log: Sym,
    functions: HashMap<Sym, usize>,
}

impl Lowerer {
    fn function(
        &mut self,
        function: &FunctionDeclaration,
        outer: &Bindings,
        out: &mut String,
    ) -> Result<()> {
        let name = function.name();
        let symbol = name.sym();
        if outer.contains(&symbol) || self.functions.contains_key(&symbol) || symbol == self.console
        {
            let position = name.span().start();
            return Err(format!(
                "line {}, col {}: unsupported function binding",
                position.line_number(),
                position.column_number()
            ));
        }
        let mut locals = Bindings::new();
        let parameters = function.parameters().as_ref();
        let mut arguments = Vec::new();
        for parameter in parameters {
            if !parameter.is_identifier() || parameter.init().is_some() || parameter.is_rest_param()
            {
                return Err("direct functions require plain numeric parameters".into());
            }
            let Binding::Identifier(identifier) = parameter.variable().binding() else {
                return Err("direct functions require identifier parameters".into());
            };
            let symbol = identifier.sym();
            self.bind(symbol, &mut locals)?;
            arguments.push(format!("v{}: f64", symbol.get()));
        }
        let body = function.body().statements();
        if !matches!(body.last(), Some(StatementListItem::Statement(statement)) if matches!(statement.as_ref(), Statement::Return(_)))
        {
            return Err("direct functions must end with a numeric return".into());
        }

        writeln!(
            out,
            "fn f{}({}) -> f64 {{",
            symbol.get(),
            arguments.join(", ")
        )
        .unwrap();
        for item in body {
            self.item(item, &mut locals, true, out)?;
        }
        out.push_str("}\n");
        self.functions.insert(symbol, parameters.len());
        Ok(())
    }

    fn bind(&self, symbol: Sym, locals: &mut Bindings) -> Result<()> {
        if symbol == self.console || self.functions.contains_key(&symbol) || !locals.insert(symbol)
        {
            return Err("direct compilation requires distinct bindings without shadowing".into());
        }
        Ok(())
    }

    fn item(
        &self,
        item: &StatementListItem,
        locals: &mut Bindings,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        match item {
            StatementListItem::Statement(statement) => {
                self.statement(statement, locals, in_function, out)
            }
            StatementListItem::Declaration(declaration) => {
                let Declaration::Lexical(LexicalDeclaration::Const(variables)) =
                    declaration.as_ref()
                else {
                    return Err("direct compilation supports numeric const declarations and top-level functions".into());
                };
                for variable in variables.as_ref() {
                    let (Binding::Identifier(name), Some(initializer)) =
                        (variable.binding(), variable.init())
                    else {
                        return Err(
                            "direct constants require an identifier and a numeric initializer"
                                .into(),
                        );
                    };
                    let value = self.expect(initializer, Kind::Number, locals)?;
                    let symbol = name.sym();
                    self.bind(symbol, locals)?;
                    writeln!(out, "let v{} = {value};", symbol.get()).unwrap();
                }
                Ok(())
            }
        }
    }

    fn statement(
        &self,
        statement: &Statement,
        locals: &Bindings,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        match statement {
            Statement::Empty => {}
            Statement::Expression(Expression::Literal(literal)) if literal.as_string().is_some() => {}
            Statement::Expression(Expression::Call(call)) if self.console_log(call.function()) && call.args().len() == 1 => {
                let (kind, value) = self.expression(&call.args()[0], locals)?;
                match kind {
                    Kind::Number => writeln!(out, "log_number({value});").unwrap(),
                    Kind::Boolean => writeln!(out, "println!(\"{{}}\", {value});").unwrap(),
                }
            }
            Statement::Expression(expression) => {
                let (_, value) = self.expression(expression, locals)?;
                writeln!(out, "let _ = {value};").unwrap();
            }
            Statement::Block(block) => {
                out.push_str("{\n");
                let mut scope = locals.clone();
                for item in block.statement_list().statements() {
                    self.item(item, &mut scope, in_function, out)?;
                }
                out.push_str("}\n");
            }
            Statement::If(branch) => {
                let condition = self.expect(branch.cond(), Kind::Boolean, locals)?;
                writeln!(out, "if {condition} {{").unwrap();
                self.statement(branch.body(), locals, in_function, out)?;
                if let Some(otherwise) = branch.else_node() {
                    out.push_str("} else {\n");
                    self.statement(otherwise, locals, in_function, out)?;
                }
                out.push_str("}\n");
            }
            Statement::Return(return_) if in_function => {
                let target = return_.target().ok_or("direct functions must return a number")?;
                let value = self.expect(target, Kind::Number, locals)?;
                writeln!(out, "return {value};").unwrap();
            }
            Statement::WhileLoop(loop_) => {
                return Err(at(loop_.condition(), "while loops require the embedded runtime"));
            }
            Statement::Throw(throw_) => {
                return Err(at(throw_.target(), "throw requires the embedded runtime"));
            }
            _ => return Err("statement is outside the direct Rust subset (expected a block, if, or numeric return)".into()),
        }
        Ok(())
    }

    fn console_log(&self, expression: &Expression) -> bool {
        let Expression::PropertyAccess(PropertyAccess::Simple(property)) = expression else {
            return false;
        };
        matches!(property.target(), Expression::Identifier(name) if name.sym() == self.console)
            && matches!(property.field(), PropertyAccessField::Const(name) if name.sym() == self.log)
    }

    fn expect(&self, expression: &Expression, expected: Kind, locals: &Bindings) -> Result<String> {
        let (kind, code) = self.expression(expression, locals)?;
        if kind != expected {
            return Err(at(
                expression,
                "operand would require JavaScript type coercion",
            ));
        }
        Ok(code)
    }

    fn expression(&self, expression: &Expression, locals: &Bindings) -> Result<(Kind, String)> {
        let unsupported = || at(expression, "expression is outside the direct Rust subset");
        let result = match expression {
            Expression::ArrayLiteral(_) => {
                return Err(at(
                    expression,
                    "array literals require the embedded runtime",
                ));
            }
            Expression::ObjectLiteral(_) => {
                return Err(at(
                    expression,
                    "object literals require the embedded runtime",
                ));
            }
            Expression::FunctionExpression(_) | Expression::ArrowFunction(_) => {
                return Err(at(
                    expression,
                    "function values require the embedded runtime",
                ));
            }
            Expression::Literal(literal) => match literal.kind() {
                LiteralKind::Int(number) => (Kind::Number, number_literal(f64::from(*number))),
                LiteralKind::Num(number) => (Kind::Number, number_literal(*number)),
                LiteralKind::Bool(value) => (Kind::Boolean, value.to_string()),
                _ => return Err(unsupported()),
            },
            Expression::Identifier(name) if locals.contains(&name.sym()) => {
                (Kind::Number, format!("v{}", name.sym().get()))
            }
            Expression::Parenthesized(inner) => return self.expression(inner.expression(), locals),
            Expression::Unary(unary) => {
                let op = match unary.op() {
                    UnaryOp::Minus => "-",
                    UnaryOp::Plus => "",
                    _ => return Err(unsupported()),
                };
                let target = self.expect(unary.target(), Kind::Number, locals)?;
                (Kind::Number, format!("({op}{target})"))
            }
            Expression::Binary(binary) => {
                let Some((op, operands, result)) = binary_operator(binary.op()) else {
                    return Err(unsupported());
                };
                let left = self.expect(binary.lhs(), operands, locals)?;
                let right = self.expect(binary.rhs(), operands, locals)?;
                (result, format!("({left} {op} {right})"))
            }
            Expression::Call(call) => {
                let Expression::Identifier(name) = call.function() else {
                    return Err(unsupported());
                };
                let symbol = name.sym();
                if locals.contains(&symbol)
                    || self.functions.get(&symbol) != Some(&call.args().len())
                {
                    return Err(at(
                        expression,
                        "call requires a previously declared direct function and a matching argument count",
                    ));
                }
                let args = call
                    .args()
                    .iter()
                    .map(|arg| self.expect(arg, Kind::Number, locals))
                    .collect::<Result<Vec<_>>>()?;
                (
                    Kind::Number,
                    format!("f{}({})", symbol.get(), args.join(", ")),
                )
            }
            _ => return Err(unsupported()),
        };
        Ok(result)
    }
}

fn number_literal(value: f64) -> String {
    format!("f64::from_bits({})", value.to_bits())
}

fn at(expression: &Expression, message: &str) -> String {
    let start = expression.span().start();
    format!(
        "line {}, col {}: {message}",
        start.line_number(),
        start.column_number()
    )
}

fn binary_operator(op: BinaryOp) -> Option<(&'static str, Kind, Kind)> {
    use Kind::{Boolean, Number};
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Add) => ("+", Number, Number),
        BinaryOp::Arithmetic(ArithmeticOp::Sub) => ("-", Number, Number),
        BinaryOp::Arithmetic(ArithmeticOp::Mul) => ("*", Number, Number),
        BinaryOp::Arithmetic(ArithmeticOp::Div) => ("/", Number, Number),
        BinaryOp::Arithmetic(ArithmeticOp::Mod) => ("%", Number, Number),
        BinaryOp::Relational(RelationalOp::StrictEqual) => ("==", Number, Boolean),
        BinaryOp::Relational(RelationalOp::StrictNotEqual) => ("!=", Number, Boolean),
        BinaryOp::Relational(RelationalOp::LessThan) => ("<", Number, Boolean),
        BinaryOp::Relational(RelationalOp::LessThanOrEqual) => ("<=", Number, Boolean),
        BinaryOp::Relational(RelationalOp::GreaterThan) => (">", Number, Boolean),
        BinaryOp::Relational(RelationalOp::GreaterThanOrEqual) => (">=", Number, Boolean),
        BinaryOp::Logical(LogicalOp::And) => ("&&", Boolean, Boolean),
        BinaryOp::Logical(LogicalOp::Or) => ("||", Boolean, Boolean),
        _ => return None,
    })
}
