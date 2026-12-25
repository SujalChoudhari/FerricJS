// Additional ECMAScript early errors accepted by Boa 0.22.
use std::{borrow::Cow, ops::ControlFlow, path::Path};

use boa_ast::{
    Declaration, Keyword, Position, Punctuator, Spanned, StatementListItem,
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

fn position_to_byte(source: &str, target: Position) -> Option<usize> {
    let mut line = 1;
    let mut column = 1;
    for (offset, character) in source.char_indices() {
        if line == target.line_number() && column == target.column_number() {
            return Some(offset);
        }
        if character == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    if line == target.line_number() && column == target.column_number() {
        Some(source.len())
    } else {
        None
    }
}

/// Work around a boa_parser 0.22 quirk where `await using` preceded by a line
/// terminator fails statement/declaration lookahead (`peek_no_skip_line_term(1)`).
pub fn preprocess_await_using(source: &str) -> Cow<'_, str> {
    if !source.contains("await") || !source.contains("using") {
        return Cow::Borrowed(source);
    }
    let mut lexer = Lexer::from(source.as_bytes());
    let mut interner = Interner::default();
    let mut tokens = Vec::new();
    while let Ok(Some(tok)) = lexer.next(&mut interner) {
        tokens.push(tok);
    }
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0;
    while i + 2 < tokens.len() {
        if matches!(tokens[i].kind(), TokenKind::LineTerminator) {
            let lt_start_pos = tokens[i].span().start();
            let mut j = i + 1;
            while j < tokens.len() && matches!(tokens[j].kind(), TokenKind::LineTerminator) {
                j += 1;
            }
            if j + 2 < tokens.len()
                && matches!(tokens[j].kind(), TokenKind::Keyword((Keyword::Await, false)))
                && matches!(tokens[j + 1].kind(), TokenKind::Keyword((Keyword::Using, false)))
                && matches!(
                    tokens[j + 2].kind(),
                    TokenKind::IdentifierName(_)
                        | TokenKind::Keyword((
                            Keyword::Await
                                | Keyword::Yield
                                | Keyword::Let
                                | Keyword::Async
                                | Keyword::Of,
                            _
                        ))
                )
            {
                let prev_non_lt = (0..i)
                    .rev()
                    .find(|&k| !matches!(tokens[k].kind(), TokenKind::LineTerminator))
                    .map(|k| tokens[k].kind());
                let needs_semi = !matches!(
                    prev_non_lt,
                    None | Some(
                        TokenKind::Punctuator(
                            Punctuator::OpenBlock
                                | Punctuator::Semicolon
                                | Punctuator::OpenParen
                                | Punctuator::Colon
                        ) | TokenKind::Keyword((Keyword::Else | Keyword::Do, _))
                    )
                );
                if let (Some(lt_byte), Some(await_byte), Some(using_end_byte)) = (
                    position_to_byte(source, lt_start_pos),
                    position_to_byte(source, tokens[j].span().start()),
                    position_to_byte(source, tokens[j + 1].span().end()),
                ) {
                    let prefix = if needs_semi { "; " } else { " " };
                    let moved_ws = &source[lt_byte..await_byte];
                    edits.push((
                        lt_byte,
                        using_end_byte,
                        format!("{prefix}await using{moved_ws}"),
                    ));
                    i = j + 2;
                    continue;
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    if edits.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len() + edits.len() * 2);
    let mut last = 0;
    for (start, end, repl) in edits {
        out.push_str(&source[last..start]);
        out.push_str(&repl);
        last = end;
    }
    out.push_str(&source[last..]);
    Cow::Owned(out)
}

pub(crate) fn check(source: &str, path: &Path, source_type: SourceType) -> JsResult<()> {
    if !source.contains("using") && !source.contains("...") {
        return Ok(());
    }
    let preprocessed = preprocess_await_using(source);
    let source = preprocessed.as_ref();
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
