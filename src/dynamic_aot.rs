use crate::aot_inference::{self, Fact, Facts, Signatures};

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

pub fn lower(source: &str, specialize: bool) -> Result<String> {
    let mut interner = Interner::default();
    let script = Parser::new(Source::from_bytes(source))
        .parse_script(&Scope::new_global(), &mut interner)
        .map_err(|error| error.to_string())?;
    let items = script.statements().statements();
    let mut compiler = Compiler {
        interner,
        functions: HashMap::new(),
        facts: Facts::default(),
        signatures: Signatures::default(),
        returns_number: false,
        specialize,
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

    if specialize {
        let functions = items.iter().filter_map(function).collect::<Vec<_>>();
        compiler.signatures = aot_inference::signatures(items, &functions);
    }
    let mut out = String::from(
        "#![allow(unused_parens, unused_variables, unused_mut, unreachable_code, dead_code)]\nmod runtime;\nuse runtime::{JsResult, Value};\n",
    );
    for item in items {
        if let Some(function) = function(item) {
            compiler.function(function, &mut out)?;
        }
    }
    compiler.facts = if specialize {
        Facts::infer(items, std::iter::empty(), &compiler.signatures)
    } else {
        Facts::default()
    };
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
    facts: Facts,
    specialize: bool,
    signatures: Signatures,
    returns_number: bool,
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

    fn function(&mut self, function: &FunctionDeclaration, out: &mut String) -> Result<()> {
        let mut locals = Locals::new();
        let mut parameters = Vec::new();
        for parameter in function.parameters().as_ref() {
            if parameter.init().is_some() || parameter.is_rest_param() {
                return Err("default and rest parameters are outside the native subset".into());
            }
            let Binding::Identifier(name) = parameter.variable().binding() else {
                return Err("destructured parameters are outside the native subset".into());
            };
            self.binding(&mut locals, name.sym(), true)?;
            parameters.push(name.sym());
        }
        let symbol = function.name().sym();
        let signature = self.signatures.get(&symbol);
        let parameter_facts = parameters
            .iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    *name,
                    signature.map_or(Fact::Generic, |signature| signature.parameters[index]),
                )
            })
            .collect::<Vec<_>>();
        self.returns_number = signature.is_some_and(|signature| signature.returns == Fact::Number);
        self.facts = if self.specialize {
            Facts::infer(
                function.body().statements(),
                parameter_facts.iter().copied(),
                &self.signatures,
            )
        } else {
            Facts::default()
        };
        let mut setup = String::new();
        let args = parameter_facts
            .iter()
            .map(|(sym, fact)| {
                let name = sym.get();
                if *fact == Fact::Number {
                    if self.facts.binding(*sym) == Fact::Number {
                        format!("mut v{name}: f64")
                    } else {
                        writeln!(setup, "let mut v{name} = Value::Number(p{name});").unwrap();
                        format!("p{name}: f64")
                    }
                } else {
                    format!("mut v{name}: Value")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let return_type = if self.returns_number { "f64" } else { "Value" };
        writeln!(
            out,
            "fn f{}({args}) -> JsResult<{return_type}> {{",
            symbol.get()
        )
        .unwrap();
        out.push_str(&setup);
        for item in function.body().statements() {
            self.item(item, &mut locals, true, out)?;
        }
        if !self.returns_number {
            out.push_str("Ok(Value::Undefined)\n");
        }
        out.push_str("}\n");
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
                    let sym = name.sym();
                    let modifier = if mutable { "mut " } else { "" };
                    if self.facts.binding(sym) == Fact::Number {
                        let init = variable
                            .init()
                            .ok_or("numeric binding needs an initializer")?;
                        let rhs = self.number_expression(init, locals)?;
                        writeln!(out, "let {modifier}v{}: f64 = {rhs};", sym.get()).unwrap();
                    } else {
                        let init = variable
                            .init()
                            .map(|expr| self.expression(expr, locals))
                            .transpose()?
                            .unwrap_or_else(|| "Value::Undefined".into());
                        writeln!(out, "let {modifier}v{} = {init};", sym.get()).unwrap();
                    }
                    self.binding(locals, sym, mutable)?;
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
                if self.returns_number {
                    let value = return_.target().ok_or("numeric return requires a value")?;
                    writeln!(
                        out,
                        "return Ok({});",
                        self.number_expression(value, locals)?
                    )
                    .unwrap();
                    return Ok(());
                }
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

    fn named_call(
        &self,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<Option<(String, bool)>> {
        let Expression::Identifier(name) = call.function() else {
            return Ok(None);
        };
        let symbol = name.sym();
        let Some(&arity) = self.functions.get(&symbol) else {
            return Ok(None);
        };
        let signature = self.signatures.get(&symbol);
        let mut code = String::from("{");
        for (index, arg) in call.args().iter().enumerate() {
            let typed = signature
                .is_some_and(|signature| signature.parameters.get(index) == Some(&Fact::Number));
            let arg = if typed {
                self.number_expression(arg, locals)?
            } else {
                self.expression(arg, locals)?
            };
            write!(code, "let _arg{index} = {arg};").unwrap();
        }
        let arguments = (0..arity)
            .map(|index| {
                if index < call.args().len() {
                    format!("_arg{index}")
                } else {
                    "Value::Undefined".into()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        write!(code, "f{}({arguments})? }}", symbol.get()).unwrap();
        Ok(Some((
            code,
            signature.is_some_and(|signature| signature.returns == Fact::Number),
        )))
    }

    fn number_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.facts.binding(name.sym()) == Fact::Number =>
            {
                return Ok(format!("v{}", name.sym().get()));
            }
            Expression::Call(call) if self.facts.expression(expr) == Fact::Number => {
                if let Some((generated, true)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
            }
            Expression::Literal(literal) => {
                let value = match literal.kind() {
                    LiteralKind::Int(value) => Some(f64::from(*value)),
                    LiteralKind::Num(value) => Some(*value),
                    _ => None,
                };
                if let Some(value) = value {
                    return Ok(format!("f64::from_bits({})", value.to_bits()));
                }
            }
            Expression::Parenthesized(inner) => {
                return self.number_expression(inner.expression(), locals);
            }
            Expression::Binary(binary)
                if let BinaryOp::Arithmetic(operation) = binary.op()
                    && let Some(operator) = arithmetic(operation)
                    && self.facts.expression(binary.lhs()) == Fact::Number
                    && self.facts.expression(binary.rhs()) == Fact::Number =>
            {
                let left = self.number_expression(binary.lhs(), locals)?;
                let right = self.number_expression(binary.rhs(), locals)?;
                return Ok(format!("({left} {operator} {right})"));
            }
            _ => {}
        }
        Ok(format!("({}).number()?", self.expression(expr, locals)?))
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
                    if self.facts.binding(symbol) == Fact::Number {
                        format!("Value::Number(v{})", symbol.get())
                    } else {
                        format!("v{}.clone()", symbol.get())
                    }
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
                        let sym = name.sym();
                        let name = sym.get();
                        if self.facts.binding(sym) == Fact::Number {
                            let rhs = self.number_expression(assign.rhs(), locals)?;
                            format!(
                                "{{ let value = {rhs}; v{name} = value; Value::Number(value) }}"
                            )
                        } else {
                            format!("{{ let value = {value}; v{name} = value.clone(); value }}")
                        }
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
                if self.specialize
                    && self.facts.expression(binary.lhs()) == Fact::Number
                    && self.facts.expression(binary.rhs()) == Fact::Number
                {
                    let operator = match binary.op() {
                        BinaryOp::Arithmetic(operation) => {
                            arithmetic(operation).map(|op| (op, "Number"))
                        }
                        BinaryOp::Relational(operation) => {
                            numeric_comparison(operation).map(|op| (op, "Bool"))
                        }
                        _ => None,
                    };
                    if let Some((operator, result)) = operator {
                        let left = self.number_expression(binary.lhs(), locals)?;
                        let right = self.number_expression(binary.rhs(), locals)?;
                        return Ok(format!("Value::{result}({left} {operator} {right})"));
                    }
                }
                let left = self.expression(binary.lhs(), locals)?;
                let right = self.expression(binary.rhs(), locals)?;
                binary_code(binary.op(), &left, &right).ok_or_else(unsupported)?
            }
            Expression::Call(call) => {
                if let Some((generated, returns_number)) = self.named_call(call, locals)? {
                    return Ok(if returns_number {
                        format!("Value::Number({generated})")
                    } else {
                        generated
                    });
                }
                let args = call
                    .args()
                    .iter()
                    .map(|arg| self.expression(arg, locals))
                    .collect::<Result<Vec<_>>>()?;
                match call.function() {
                    Expression::Identifier(name) => {
                        match (self.name(name.sym()), args.as_slice()) {
                            (Some("readText"), []) => "runtime::read_text()?".into(),
                            (Some("Number"), [arg]) => format!("Value::Number(({arg}).number()?)"),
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

fn arithmetic(op: ArithmeticOp) -> Option<&'static str> {
    Some(match op {
        ArithmeticOp::Add => "+",
        ArithmeticOp::Sub => "-",
        ArithmeticOp::Mul => "*",
        ArithmeticOp::Div => "/",
        ArithmeticOp::Mod => "%",
        _ => return None,
    })
}

fn numeric_comparison(op: RelationalOp) -> Option<&'static str> {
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
