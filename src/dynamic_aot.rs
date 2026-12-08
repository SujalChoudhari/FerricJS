use std::{collections::HashMap, fmt::Write};

use boa_ast::{
    Declaration, Expression, Spanned, Statement, StatementListItem,
    declaration::{Binding, LexicalDeclaration},
    expression::{
        access::{PropertyAccess, PropertyAccessField},
        literal::{LiteralKind, PropertyDefinition},
        operator::{
            assign::{AssignOp, AssignTarget},
            binary::{ArithmeticOp, BinaryOp, LogicalOp, RelationalOp},
            unary::UnaryOp,
        },
    },
    function::FunctionDeclaration,
    property::PropertyName,
    scope::Scope,
};
use boa_interner::{Interner, Sym};
use boa_parser::{Parser, Source};

type Result<T> = std::result::Result<T, String>;
type Locals = HashMap<Sym, bool>;

pub fn lower(source: &str) -> Result<String> {
    let mut interner = Interner::default();
    let script = Parser::new(Source::from_bytes(source))
        .parse_script(&Scope::new_global(), &mut interner)
        .map_err(|error| error.to_string())?;
    let items = script.statements().statements();
    let mut compiler = Compiler {
        interner,
        functions: HashMap::new(),
    };
    for item in items {
        if let Some(function) = function(item) {
            let name = function.name().sym();
            if compiler.reserved(name)
                || compiler
                    .functions
                    .insert(name, function.parameters().as_ref().len())
                    .is_some()
            {
                return Err("direct functions require distinct non-host names".into());
            }
        }
    }

    let mut out = String::from(
        "#![allow(unused_parens, unused_variables, unused_mut, unreachable_code, dead_code)]\nmod runtime;\nuse runtime::{JsResult, Value};\n",
    );
    for item in items {
        if let Some(function) = function(item) {
            compiler.function(function, &mut out)?;
        }
    }
    out.push_str("fn run() -> JsResult<Value> {\n");
    let mut locals = Locals::new();
    for item in items {
        if function(item).is_none() {
            compiler.item(item, &mut locals, false, &mut out)?;
        }
    }
    out.push_str(
        "Ok(Value::Undefined)\n}\nfn main() -> std::process::ExitCode {\n match run() {\n Ok(_) => std::process::ExitCode::SUCCESS,\n Err(error) => { eprintln!(\"{error}\"); std::process::ExitCode::FAILURE }\n}\n}\n",
    );
    Ok(out)
}

fn function(item: &StatementListItem) -> Option<&FunctionDeclaration> {
    if let StatementListItem::Declaration(declaration) = item
        && let Declaration::FunctionDeclaration(function) = declaration.as_ref()
    {
        return Some(function);
    }
    None
}

struct Compiler {
    interner: Interner,
    functions: HashMap<Sym, usize>,
}

impl Compiler {
    fn name(&self, symbol: Sym) -> Option<&str> {
        self.interner.resolve_expect(symbol).utf8()
    }

    fn reserved(&self, symbol: Sym) -> bool {
        matches!(
            self.name(symbol),
            Some("console" | "Number" | "readText" | "undefined" | "Infinity" | "NaN" | "Error")
        )
    }

    fn binding(&self, locals: &mut Locals, name: Sym, mutable: bool) -> Result<()> {
        if self.reserved(name)
            || self.functions.contains_key(&name)
            || locals.insert(name, mutable).is_some()
        {
            return Err("shadowed or reserved binding is outside the native subset".into());
        }
        Ok(())
    }

    fn function(&self, function: &FunctionDeclaration, out: &mut String) -> Result<()> {
        let mut locals = Locals::new();
        let mut args = Vec::new();
        for parameter in function.parameters().as_ref() {
            if parameter.init().is_some() || parameter.is_rest_param() {
                return Err("default and rest parameters are outside the native subset".into());
            }
            let Binding::Identifier(name) = parameter.variable().binding() else {
                return Err("destructured parameters are outside the native subset".into());
            };
            self.binding(&mut locals, name.sym(), true)?;
            args.push(format!("mut v{}: Value", name.sym().get()));
        }
        writeln!(
            out,
            "fn f{}({}) -> JsResult<Value> {{",
            function.name().sym().get(),
            args.join(", ")
        )
        .unwrap();
        for item in function.body().statements() {
            self.item(item, &mut locals, true, out)?;
        }
        out.push_str("Ok(Value::Undefined)\n}\n");
        Ok(())
    }

    fn item(
        &self,
        item: &StatementListItem,
        locals: &mut Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        match item {
            StatementListItem::Statement(statement) => {
                self.statement(statement, locals, in_function, out)
            }
            StatementListItem::Declaration(declaration) => {
                let Declaration::Lexical(declaration) = declaration.as_ref() else {
                    return Err(
                        "only top-level functions and lexical declarations can compile directly"
                            .into(),
                    );
                };
                let (variables, mutable) = match declaration {
                    LexicalDeclaration::Let(variables) => (variables, true),
                    LexicalDeclaration::Const(variables) => (variables, false),
                    _ => return Err("unsupported lexical declaration".into()),
                };
                for variable in variables.as_ref() {
                    let Binding::Identifier(name) = variable.binding() else {
                        return Err("destructuring is outside the native subset".into());
                    };
                    let init = variable
                        .init()
                        .map(|expr| self.expression(expr, locals))
                        .transpose()?
                        .unwrap_or_else(|| "Value::Undefined".into());
                    self.binding(locals, name.sym(), mutable)?;
                    let modifier = if mutable { "mut " } else { "" };
                    writeln!(out, "let {modifier}v{} = {init};", name.sym().get()).unwrap();
                }
                Ok(())
            }
        }
    }

    fn statement(
        &self,
        statement: &Statement,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        match statement {
            Statement::Empty => {}
            Statement::Expression(expr) => {
                writeln!(out, "let _ = {};", self.expression(expr, locals)?).unwrap()
            }
            Statement::WhileLoop(loop_) => {
                writeln!(
                    out,
                    "while ({}).truthy() {{",
                    self.expression(loop_.condition(), locals)?
                )
                .unwrap();
                self.statement(loop_.body(), locals, in_function, out)?;
                out.push_str("}\n");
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
                writeln!(
                    out,
                    "if ({}).truthy() {{",
                    self.expression(branch.cond(), locals)?
                )
                .unwrap();
                self.statement(branch.body(), locals, in_function, out)?;
                if let Some(otherwise) = branch.else_node() {
                    out.push_str("} else {\n");
                    self.statement(otherwise, locals, in_function, out)?;
                }
                out.push_str("}\n");
            }
            Statement::Return(return_) if in_function => {
                let value = return_
                    .target()
                    .map(|expr| self.expression(expr, locals))
                    .transpose()?
                    .unwrap_or_else(|| "Value::Undefined".into());
                writeln!(out, "return Ok({value});").unwrap();
            }
            Statement::Throw(throw_) => {
                let value = self.expression(throw_.target(), locals)?;
                writeln!(out, "return Err(runtime::error_text({value}));").unwrap();
            }
            _ => return Err("statement is outside the native subset".into()),
        }
        Ok(())
    }

    fn text(&self, symbol: Sym) -> String {
        format!(
            "Value::text(&{:?})",
            self.interner.resolve_expect(symbol).utf16()
        )
    }

    fn property(&self, property: &PropertyAccess, locals: &Locals) -> Result<(String, String)> {
        let PropertyAccess::Simple(property) = property else {
            return Err("unsupported property access".into());
        };
        let target = self.expression(property.target(), locals)?;
        let key = match property.field() {
            PropertyAccessField::Const(name) => self.text(name.sym()),
            PropertyAccessField::Expr(expression) => self.expression(expression, locals)?,
        };
        Ok((target, key))
    }

    fn expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok(match expr {
            Expression::Literal(literal) => match literal.kind() {
                LiteralKind::Int(value) => number(f64::from(*value)),
                LiteralKind::Num(value) => number(*value),
                LiteralKind::Bool(value) => format!("Value::Bool({value})"),
                LiteralKind::String(symbol) => self.text(*symbol),
                LiteralKind::Null => "Value::Null".into(),
                _ => return Err(unsupported()),
            },
            Expression::Identifier(name) => {
                let symbol = name.sym();
                if locals.contains_key(&symbol) {
                    format!("v{}.clone()", symbol.get())
                } else {
                    match self.name(symbol) {
                        Some("undefined") => "Value::Undefined".into(),
                        Some("Infinity") => number(f64::INFINITY),
                        Some("NaN") => number(f64::NAN),
                        _ => return Err(at(expr, "unbound identifier or unsupported capture")),
                    }
                }
            }
            Expression::Parenthesized(inner) => self.expression(inner.expression(), locals)?,
            Expression::ArrayLiteral(array) => {
                let values = array
                    .as_ref()
                    .iter()
                    .map(|element| {
                        let element = element.as_ref().ok_or_else(|| {
                            at(expr, "sparse array literals are outside the native subset")
                        })?;
                        self.expression(element, locals)
                    })
                    .collect::<Result<Vec<_>>>()?;
                format!("Value::array(vec![{}])", values.join(", "))
            }
            Expression::ObjectLiteral(object) => {
                let mut code = String::from("{ let object = Value::object();");
                for property in object.properties() {
                    let PropertyDefinition::Property(name, value) = property else {
                        return Err(at(expr, "object literal requires ordinary data properties"));
                    };
                    let key = match name {
                        PropertyName::Literal(name) => self.text(name.sym()),
                        PropertyName::Computed(key) => self.expression(key, locals)?,
                    };
                    let value = self.expression(value, locals)?;
                    write!(code, "runtime::set(object.clone(), {key}, {value})?;").unwrap();
                }
                code.push_str("object }");
                code
            }
            Expression::PropertyAccess(property) => {
                let (target, key) = self
                    .property(property, locals)
                    .map_err(|reason| at(expr, &reason))?;
                format!("runtime::get({target}, {key})?")
            }
            Expression::Assign(assign) if assign.op() == AssignOp::Assign => {
                let value = self.expression(assign.rhs(), locals)?;
                match assign.lhs() {
                    AssignTarget::Identifier(name) if locals.get(&name.sym()) == Some(&true) => {
                        let name = name.sym().get();
                        format!("{{ let value = {value}; v{name} = value.clone(); value }}")
                    }
                    AssignTarget::Access(property) => {
                        let (target, key) = self.property(property, locals)?;
                        format!("runtime::set({target}, {key}, {value})?")
                    }
                    _ => {
                        return Err(at(
                            expr,
                            "assignment requires a mutable binding or a supported property",
                        ));
                    }
                }
            }
            Expression::Unary(unary) => {
                let target = self.expression(unary.target(), locals)?;
                match unary.op() {
                    UnaryOp::Plus => format!("Value::Number(({target}).number()?)"),
                    UnaryOp::Minus => format!("Value::Number(-({target}).number()?)"),
                    UnaryOp::Not => format!("Value::Bool(!({target}).truthy())"),
                    _ => return Err(unsupported()),
                }
            }
            Expression::Binary(binary) => {
                let left = self.expression(binary.lhs(), locals)?;
                let right = self.expression(binary.rhs(), locals)?;
                binary_code(binary.op(), &left, &right).ok_or_else(unsupported)?
            }
            Expression::Call(call) => {
                let args = call
                    .args()
                    .iter()
                    .map(|arg| self.expression(arg, locals))
                    .collect::<Result<Vec<_>>>()?;
                match call.function() {
                    Expression::Identifier(name) => {
                        let symbol = name.sym();
                        match (self.name(symbol), args.as_slice()) {
                            (Some("readText"), []) => "runtime::read_text()?".into(),
                            (Some("Number"), [arg]) => format!("Value::Number(({arg}).number()?)"),
                            _ if self.functions.contains_key(&symbol) => {
                                let arity = self.functions[&symbol];
                                let mut call = String::from("{");
                                for (index, arg) in args.iter().enumerate() {
                                    write!(call, "let _arg{index} = {arg};").unwrap();
                                }
                                let args = (0..arity)
                                    .map(|index| {
                                        if index < args.len() {
                                            format!("_arg{index}")
                                        } else {
                                            "Value::Undefined".into()
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                write!(call, "f{}({args})? }}", symbol.get()).unwrap();
                                call
                            }
                            _ => {
                                return Err(at(
                                    expr,
                                    "direct call requires a supported builtin or named function",
                                ));
                            }
                        }
                    }
                    Expression::PropertyAccess(PropertyAccess::Simple(property)) => {
                        let PropertyAccessField::Const(name) = property.field() else {
                            return Err(unsupported());
                        };
                        let method = self.name(name.sym()).ok_or_else(unsupported)?;
                        if matches!(property.target(), Expression::Identifier(name) if self.name(name.sym()) == Some("console"))
                            && method == "log"
                            && args.len() == 1
                        {
                            format!("runtime::log({})?", args[0])
                        } else if matches!(method, "push" | "pop" | "split" | "trim") {
                            let receiver = self.expression(property.target(), locals)?;
                            format!(
                                "runtime::method({receiver}, {method:?}, vec![{}])?",
                                args.join(", ")
                            )
                        } else {
                            return Err(at(expr, "method is outside the native subset"));
                        }
                    }
                    _ => return Err(unsupported()),
                }
            }
            _ => return Err(unsupported()),
        })
    }
}

fn number(value: f64) -> String {
    format!("Value::Number(f64::from_bits({}))", value.to_bits())
}

fn at(expr: &Expression, reason: &str) -> String {
    let start = expr.span().start();
    format!(
        "line {}, col {}: {reason}",
        start.line_number(),
        start.column_number()
    )
}

fn binary_code(op: BinaryOp, left: &str, right: &str) -> Option<String> {
    let numeric = |op| {
        format!("{{ let (a, b) = ({left}, {right}); Value::Number(a.number()? {op} b.number()?) }}")
    };
    let order =
        |predicate| format!("runtime::compare({left}, {right}, |order| order.{predicate}())?");
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Add) => format!("runtime::add({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Sub) => numeric("-"),
        BinaryOp::Arithmetic(ArithmeticOp::Mul) => numeric("*"),
        BinaryOp::Arithmetic(ArithmeticOp::Div) => numeric("/"),
        BinaryOp::Arithmetic(ArithmeticOp::Mod) => numeric("%"),
        BinaryOp::Relational(RelationalOp::LessThan) => order("is_lt"),
        BinaryOp::Relational(RelationalOp::LessThanOrEqual) => order("is_le"),
        BinaryOp::Relational(RelationalOp::GreaterThan) => order("is_gt"),
        BinaryOp::Relational(RelationalOp::GreaterThanOrEqual) => order("is_ge"),
        BinaryOp::Relational(RelationalOp::StrictEqual) => {
            format!("Value::Bool(({left}).equals(&({right})))")
        }
        BinaryOp::Relational(RelationalOp::StrictNotEqual) => {
            format!("Value::Bool(!({left}).equals(&({right})))")
        }
        BinaryOp::Logical(LogicalOp::And) => {
            format!("{{ let left = {left}; if left.truthy() {{ {right} }} else {{ left }} }}")
        }
        BinaryOp::Logical(LogicalOp::Or) => {
            format!("{{ let left = {left}; if left.truthy() {{ left }} else {{ {right} }} }}")
        }
        _ => return None,
    })
}
