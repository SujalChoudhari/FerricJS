// Additional ECMAScript early errors accepted by Boa 0.22.
use std::{ops::ControlFlow, path::Path};

use boa_ast::{
    Declaration, Position, Punctuator, Spanned, StatementListItem,
    declaration::{Binding, LexicalDeclaration},
    pattern::{ObjectPattern, ObjectPatternElement},
    scope::Scope,
    statement::Switch,
    visitor::{VisitWith, Visitor},
};
use boa_engine::{JsError, JsNativeError, JsResult};
use boa_interner::Interner;
use boa_parser::{Lexer, Parser, Source, lexer::token::TokenKind};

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

fn source_from(source: &str, position: Position) -> Option<&str> {
    let mut line = 1;
    let mut column = 1;
    let mut characters = source.char_indices().peekable();
    while let Some((offset, character)) = characters.next() {
        if line == position.line_number() && column == position.column_number() {
            return Some(&source[offset..]);
        }
        match character {
            '\r' | '\n' | '\u{2028}' | '\u{2029}' => {
                if character == '\r' {
                    characters.next_if(|(_, next)| *next == '\n');
                }
                line += 1;
                column = 1;
            }
            _ => column += 1,
        }
    }
    None
}

struct EarlyChecks<'s> {
    source: &'s str,
    interner: Interner,
}

impl Visitor<'_> for EarlyChecks<'_> {
    type BreakTy = JsError;

    fn visit_object_pattern(&mut self, pattern: &ObjectPattern) -> ControlFlow<Self::BreakTy> {
        let tail = match pattern.bindings().last() {
            Some(ObjectPatternElement::RestProperty { ident }) => Some(ident.span().end()),
            Some(ObjectPatternElement::AssignmentRestPropertyAccess { access }) => {
                Some(access.span().end())
            }
            _ => None,
        };
        if let Some((end, source)) =
            tail.and_then(|end| source_from(self.source, end).map(|source| (end, source)))
        {
            // Boa retains the target span but drops the trailing comma when it
            // converts a cover object literal to an assignment pattern.
            let mut lexer = Lexer::from(source.as_bytes());
            while let Ok(Some(token)) = lexer.next(&mut self.interner) {
                match token.kind() {
                    TokenKind::LineTerminator
                    | TokenKind::Punctuator(Punctuator::CloseBracket | Punctuator::CloseParen) => {}
                    TokenKind::Punctuator(Punctuator::Comma) => {
                        return ControlFlow::Break(syntax(
                            "a rest property cannot have a trailing comma",
                            Some(end),
                        ));
                    }
                    _ => break,
                }
            }
        }
        pattern.visit_with(self)
    }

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
    if !source.contains("using") && !source.contains("...") {
        return Ok(());
    }
    let mut parser = Parser::new(Source::from_bytes(source).with_path(path));
    let scope = Scope::new_global();
    let mut interner = Interner::default();
    let parse_error =
        |error: boa_parser::Error| JsNativeError::syntax().with_message(error.to_string());
    let mut checks = EarlyChecks {
        source,
        interner: Interner::default(),
    };
    let result = match source_type {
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
            script.visit_with(&mut checks)
        }
        SourceType::Module => {
            let module = parser
                .parse_module(&scope, &mut interner)
                .map_err(parse_error)?;
            module.visit_with(&mut checks)
        }
    };
    match result {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(error) => Err(error),
    }
}
