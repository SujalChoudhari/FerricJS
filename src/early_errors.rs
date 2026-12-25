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

fn is_binding_token(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::IdentifierName(_)
            | TokenKind::Keyword((
                Keyword::Await | Keyword::Yield | Keyword::Let | Keyword::Async | Keyword::Of,
                _
            ))
    )
}

fn find_matching_delim(tokens: &[boa_parser::lexer::Token], open_idx: usize, open: Punctuator, close: Punctuator) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open_idx) {
        match tok.kind() {
            TokenKind::Punctuator(p) if p == &open => depth += 1,
            TokenKind::Punctuator(p) if p == &close => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_statement_end(tokens: &[boa_parser::lexer::Token], start_idx: usize) -> Option<usize> {
    let mut idx = start_idx;
    while idx < tokens.len() && matches!(tokens[idx].kind(), TokenKind::LineTerminator) {
        idx += 1;
    }
    if idx >= tokens.len() {
        return None;
    }
    if matches!(tokens[idx].kind(), TokenKind::Punctuator(Punctuator::OpenBlock)) {
        return find_matching_delim(tokens, idx, Punctuator::OpenBlock, Punctuator::CloseBlock);
    }
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    while idx < tokens.len() {
        match tokens[idx].kind() {
            TokenKind::Punctuator(Punctuator::OpenParen) => paren += 1,
            TokenKind::Punctuator(Punctuator::CloseParen) => paren = paren.saturating_sub(1),
            TokenKind::Punctuator(Punctuator::OpenBracket) => bracket += 1,
            TokenKind::Punctuator(Punctuator::CloseBracket) => bracket = bracket.saturating_sub(1),
            TokenKind::Punctuator(Punctuator::OpenBlock) => brace += 1,
            TokenKind::Punctuator(Punctuator::CloseBlock) => brace = brace.saturating_sub(1),
            TokenKind::Punctuator(Punctuator::Semicolon) if paren == 0 && bracket == 0 && brace == 0 => {
                return Some(idx);
            }
            _ => {}
        }
        idx += 1;
    }
    tokens.len().checked_sub(1)
}

fn preprocess_for_using(source: &str) -> Cow<'_, str> {
    if !source.contains("for") || !source.contains("using") {
        return Cow::Borrowed(source);
    }
    let mut lexer = Lexer::from(source.as_bytes());
    let mut interner = Interner::default();
    let mut tokens = Vec::new();
    while let Ok(Some(tok)) = lexer.next(&mut interner) {
        tokens.push(tok);
    }
    let next_sig = |mut k: usize| -> Option<usize> {
        while k < tokens.len() && matches!(tokens[k].kind(), TokenKind::LineTerminator) {
            k += 1;
        }
        (k < tokens.len()).then_some(k)
    };
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut tmp_counter = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        if !matches!(tokens[i].kind(), TokenKind::Keyword((Keyword::For, false))) {
            i += 1;
            continue;
        }
        let Some(after_for) = next_sig(i + 1) else { break };
        let open_paren = if matches!(tokens[after_for].kind(), TokenKind::Keyword((Keyword::Await, false))) {
            let Some(p) = next_sig(after_for + 1) else { break };
            p
        } else {
            after_for
        };
        if !matches!(tokens[open_paren].kind(), TokenKind::Punctuator(Punctuator::OpenParen)) {
            i += 1;
            continue;
        }
        let Some(close_paren) = find_matching_delim(&tokens, open_paren, Punctuator::OpenParen, Punctuator::CloseParen) else {
            i += 1;
            continue;
        };
        let Some(head_start) = next_sig(open_paren + 1) else {
            i += 1;
            continue;
        };
        let (is_await, using_idx) = if matches!(tokens[head_start].kind(), TokenKind::Keyword((Keyword::Await, false))) {
            let Some(u) = next_sig(head_start + 1) else {
                i += 1;
                continue;
            };
            // [no LineTerminator here] between await and using
            if u != head_start + 1 || !matches!(tokens[u].kind(), TokenKind::Keyword((Keyword::Using, false))) {
                i += 1;
                continue;
            }
            (true, u)
        } else if matches!(tokens[head_start].kind(), TokenKind::Keyword((Keyword::Using, false))) {
            (false, head_start)
        } else {
            i += 1;
            continue;
        };
        let Some(ident_idx) = next_sig(using_idx + 1) else {
            i += 1;
            continue;
        };
        if !is_binding_token(tokens[ident_idx].kind()) {
            i += 1;
            continue;
        }
        // `for (using of ...)` (without `await`) is identifier `using` followed by `of`, not a using-declaration.
        if !is_await
            && matches!(tokens[ident_idx].kind(), TokenKind::Keyword((Keyword::Of, _)))
            && let Some(after_ident) = next_sig(ident_idx + 1)
            && matches!(tokens[after_ident].kind(), TokenKind::Keyword((Keyword::Of, _)))
        {
            i += 1;
            continue;
        }
        // Find `;` or `of` at depth 0 inside `for (...)`.
        let mut semi_idx = None;
        let mut of_idx = None;
        let mut p = 0usize;
        let mut b = 0usize;
        let mut br = 0usize;
        for k in (ident_idx + 1)..close_paren {
            match tokens[k].kind() {
                TokenKind::Punctuator(Punctuator::OpenParen) => p += 1,
                TokenKind::Punctuator(Punctuator::CloseParen) => p = p.saturating_sub(1),
                TokenKind::Punctuator(Punctuator::OpenBracket) => b += 1,
                TokenKind::Punctuator(Punctuator::CloseBracket) => b = b.saturating_sub(1),
                TokenKind::Punctuator(Punctuator::OpenBlock) => br += 1,
                TokenKind::Punctuator(Punctuator::CloseBlock) => br = br.saturating_sub(1),
                TokenKind::Punctuator(Punctuator::Semicolon) if p == 0 && b == 0 && br == 0 => {
                    semi_idx = Some(k);
                    break;
                }
                TokenKind::Keyword((Keyword::Of, false)) if p == 0 && b == 0 && br == 0 && k == ident_idx + 1 => {
                    of_idx = Some(k);
                    break;
                }
                _ => {}
            }
        }
        let Some(body_start) = next_sig(close_paren + 1) else {
            i += 1;
            continue;
        };
        let Some(body_end) = find_statement_end(&tokens, body_start) else {
            i += 1;
            continue;
        };
        if let Some(semi) = semi_idx {
            if let (Some(for_byte), Some(head_byte), Some(semi_byte), Some(body_end_byte)) = (
                position_to_byte(source, tokens[i].span().start()),
                position_to_byte(source, tokens[head_start].span().start()),
                position_to_byte(source, tokens[semi].span().start()),
                position_to_byte(source, tokens[body_end].span().end()),
            ) {
                let decl = &source[head_byte..semi_byte];
                let for_prefix = &source[for_byte..head_byte];
                edits.push((for_byte, semi_byte + 1, format!("{{ {decl}; {for_prefix};")));
                edits.push((body_end_byte, body_end_byte, " }".to_owned()));
                i = body_end + 1;
                continue;
            }
        } else if of_idx.is_some() {
            if let (Some(head_byte), Some(ident_start_byte), Some(ident_end_byte), Some(body_start_byte), Some(body_end_byte)) = (
                position_to_byte(source, tokens[head_start].span().start()),
                position_to_byte(source, tokens[ident_idx].span().start()),
                position_to_byte(source, tokens[ident_idx].span().end()),
                position_to_byte(source, tokens[body_start].span().start()),
                position_to_byte(source, tokens[body_end].span().end()),
            ) {
                let tmp = format!("_ferric_using_{tmp_counter}");
                tmp_counter += 1;
                let ident_text = &source[ident_start_byte..ident_end_byte];
                let kw = if is_await { "await using" } else { "using" };
                edits.push((head_byte, ident_end_byte, format!("const {tmp}")));
                if matches!(tokens[body_start].kind(), TokenKind::Punctuator(Punctuator::OpenBlock)) {
                    edits.push((body_start_byte + 1, body_start_byte + 1, format!(" {kw} {ident_text} = {tmp};")));
                } else {
                    edits.push((body_start_byte, body_start_byte, format!("{{ {kw} {ident_text} = {tmp}; ")));
                    edits.push((body_end_byte, body_end_byte, " }".to_owned()));
                }
                i = body_end + 1;
                continue;
            }
        }
        i += 1;
    }
    if edits.is_empty() {
        return Cow::Borrowed(source);
    }
    edits.sort_by_key(|(start, end, _)| (*start, *end));
    let mut out = String::with_capacity(source.len() + edits.len() * 24);
    let mut last = 0;
    for (start, end, repl) in edits {
        if start < last {
            continue;
        }
        out.push_str(&source[last..start]);
        out.push_str(&repl);
        last = end;
    }
    out.push_str(&source[last..]);
    Cow::Owned(out)
}

/// Work around a boa_parser 0.22 quirk where `await using` preceded by a line
/// terminator fails statement/declaration lookahead (`peek_no_skip_line_term(1)`),
/// and desugar `for ([await] using ...)` loop heads unsupported by boa_parser 0.22.
pub fn preprocess_await_using(source: &str) -> Cow<'_, str> {
    let for_desugared = preprocess_for_using(source);
    let source_ref = for_desugared.as_ref();
    if !source_ref.contains("await") || !source_ref.contains("using") {
        return for_desugared;
    }
    let mut lexer = Lexer::from(source_ref.as_bytes());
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
                    position_to_byte(source_ref, lt_start_pos),
                    position_to_byte(source_ref, tokens[j].span().start()),
                    position_to_byte(source_ref, tokens[j + 1].span().end()),
                ) {
                    let prefix = if needs_semi { "; " } else { " " };
                    let moved_ws = &source_ref[lt_byte..await_byte];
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
        return for_desugared;
    }
    let mut out = String::with_capacity(source_ref.len() + edits.len() * 2);
    let mut last = 0;
    for (start, end, repl) in edits {
        out.push_str(&source_ref[last..start]);
        out.push_str(&repl);
        last = end;
    }
    out.push_str(&source_ref[last..]);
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
