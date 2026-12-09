// Additional resource-declaration early errors accepted by Boa 0.22.
use std::{ops::ControlFlow, path::Path};

use boa_ast::{
    Declaration, Position, Spanned, StatementListItem,
    declaration::{Binding, LexicalDeclaration},
    scope::Scope,
    statement::Switch,
    visitor::{VisitWith, Visitor},
};
use boa_engine::{JsError, JsNativeError, JsResult};
use boa_interner::Interner;
use boa_parser::{Parser, Source};

use crate::SourceType;

fn resource_declaration(items: &[StatementListItem]) -> Option<Option<Position>> {
    for item in items {
        let StatementListItem::Declaration(declaration) = item else {
            continue;
        };
        let Declaration::Lexical(
            LexicalDeclaration::Using(variables) | LexicalDeclaration::AwaitUsing(variables),
        ) = declaration.as_ref()
        else {
            continue;
        };
        let position = variables.as_ref().first().and_then(|variable| {
            if let Binding::Identifier(name) = variable.binding() {
                Some(name.span().start())
            } else {
                variable.init().map(|expression| expression.span().start())
            }
        });
        return Some(position);
    }
    None
}

fn syntax(message: &str, position: Option<Position>) -> JsError {
    let text = position.map_or_else(
        || message.to_owned(),
        |position| {
            format!(
                "{message} at line {}, col {}",
                position.line_number(),
                position.column_number()
            )
        },
    );
    JsNativeError::syntax().with_message(text).into()
}

struct ResourceChecks;

impl Visitor<'_> for ResourceChecks {
    type BreakTy = JsError;

    fn visit_switch(&mut self, switch: &Switch) -> ControlFlow<Self::BreakTy> {
        for case in switch.cases() {
            if let Some(position) = resource_declaration(case.body().statements()) {
                return ControlFlow::Break(syntax(
                    "using declarations require a block inside a switch clause",
                    position,
                ));
            }
        }
        switch.visit_with(self)
    }
}

pub(crate) fn check(source: &str, path: &Path, source_type: SourceType) -> JsResult<()> {
    // Both contextual resource-declaration keywords contain this literal.
    if !source.contains("using") {
        return Ok(());
    }
    let mut parser = Parser::new(Source::from_bytes(source).with_path(path));
    let scope = Scope::new_global();
    let mut interner = Interner::default();
    let parse_error =
        |error: boa_parser::Error| JsNativeError::syntax().with_message(error.to_string());
    let checks = match source_type {
        SourceType::Script => {
            let script = parser
                .parse_script(&scope, &mut interner)
                .map_err(parse_error)?;
            if let Some(position) = resource_declaration(script.statements().statements()) {
                return Err(syntax(
                    "using declarations are not allowed at the top level of a script",
                    position,
                ));
            }
            script.visit_with(&mut ResourceChecks)
        }
        SourceType::Module => {
            let module = parser
                .parse_module(&scope, &mut interner)
                .map_err(parse_error)?;
            module.visit_with(&mut ResourceChecks)
        }
    };
    match checks {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(error) => Err(error),
    }
}
