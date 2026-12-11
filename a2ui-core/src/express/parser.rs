//! A hand-written lexer and parser for the A2UI Express v1.0 grammar.
//!
//! The parser follows the pinned `Express.g4` grammar and the upstream
//! conformance compiler cases, with the documented compile-time repairs: `--`
//! line comments, semicolons as whitespace, trailing commas, and line breaks in
//! the middle of tokens outside strings.

use super::ast::*;
use super::error::ExpressError;

/// Parse one Express block. Outer `<a2ui>` sentinel tags are tolerated.
pub fn parse(source: &str) -> Result<Program, ExpressError> {
    let trimmed = source.trim();
    let source = if trimmed.starts_with("<a2ui>") && trimmed.ends_with("</a2ui>") {
        &trimmed["<a2ui>".len()..trimmed.len() - "</a2ui>".len()]
    } else {
        source
    };
    let tokens = Lexer::new(source).tokenize()?;
    let mut parser = Parser {
        source,
        tokens,
        index: 0,
    };
    parser.parse_program()
}

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Ident(String),
    String(String),
    Number(serde_json::Number),
    Path(String),
    Punct(char),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
struct Token {
    kind: TokenKind,
    span: Span,
}

struct Lexer<'a> {
    source: &'a str,
    chars: Vec<(usize, char)>,
    index: usize,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            chars: source.char_indices().collect(),
            index: 0,
        }
    }

    fn tokenize(mut self) -> Result<Vec<Token>, ExpressError> {
        let mut tokens = Vec::new();

        while self.index < self.chars.len() {
            let (offset, character) = self.chars[self.index];

            if character.is_whitespace() || character == ';' {
                self.index += 1;
                continue;
            }

            if character == '#'
                || (character == '-'
                    && self.index + 1 < self.chars.len()
                    && self.chars[self.index + 1].1 == '-')
            {
                while self.index < self.chars.len() && self.chars[self.index].1 != '\n' {
                    self.index += 1;
                }
                continue;
            }

            if character == '/' && self.index + 1 < self.chars.len() {
                match self.chars[self.index + 1].1 {
                    '/' => {
                        while self.index < self.chars.len() && self.chars[self.index].1 != '\n' {
                            self.index += 1;
                        }
                        continue;
                    }
                    '*' => {
                        self.index += 2;
                        let mut closed = false;
                        while self.index + 1 < self.chars.len() {
                            if self.chars[self.index].1 == '*'
                                && self.chars[self.index + 1].1 == '/'
                            {
                                self.index += 2;
                                closed = true;
                                break;
                            }
                            self.index += 1;
                        }
                        if !closed {
                            return Err(ExpressError::parse("unterminated block comment")
                                .at(self.source, (offset, self.source.len())));
                        }
                        continue;
                    }
                    _ => {}
                }
            }

            if character == '"'
                && self.index + 2 < self.chars.len()
                && self.chars[self.index + 1].1 == '"'
                && self.chars[self.index + 2].1 == '"'
            {
                let value = self.read_triple_string()?;
                tokens.push(Token {
                    kind: TokenKind::String(value),
                    span: Span::new(offset, self.char_offset(self.index)),
                });
                continue;
            }

            if character == '"' || character == '\'' {
                let value = self.read_string(character, false)?;
                tokens.push(Token {
                    kind: TokenKind::String(value),
                    span: Span::new(offset, self.char_offset(self.index)),
                });
                continue;
            }

            if character == 'r'
                && self.index + 1 < self.chars.len()
                && self.chars[self.index + 1].1 == '"'
            {
                self.index += 1;
                let value = self.read_string('"', true)?;
                tokens.push(Token {
                    kind: TokenKind::String(value),
                    span: Span::new(offset, self.char_offset(self.index)),
                });
                continue;
            }

            if character == '$' {
                self.index += 1;
                let mut path = String::new();
                while self.index < self.chars.len() {
                    let next = self.chars[self.index].1;
                    if next.is_alphanumeric() || next == '_' || next == '/' {
                        path.push(next);
                        self.index += 1;
                    } else {
                        break;
                    }
                }
                while path.ends_with('/') {
                    let mut next = self.index;
                    while next < self.chars.len() && self.chars[next].1.is_whitespace() {
                        next += 1;
                    }
                    let mut lookahead = next;
                    while lookahead < self.chars.len()
                        && (self.chars[lookahead].1.is_alphanumeric()
                            || self.chars[lookahead].1 == '_')
                    {
                        lookahead += 1;
                    }
                    while lookahead < self.chars.len() && self.chars[lookahead].1.is_whitespace() {
                        lookahead += 1;
                    }
                    if lookahead < self.chars.len() && self.chars[lookahead].1 == '=' {
                        break;
                    }
                    if next < self.chars.len()
                        && (self.chars[next].1.is_alphanumeric() || self.chars[next].1 == '_')
                    {
                        self.index = next;
                        while self.index < self.chars.len() {
                            let ch = self.chars[self.index].1;
                            if ch.is_alphanumeric() || ch == '_' || ch == '/' {
                                path.push(ch);
                                self.index += 1;
                            } else {
                                break;
                            }
                        }
                    } else {
                        break;
                    }
                }
                tokens.push(Token {
                    kind: TokenKind::Path(path),
                    span: Span::new(offset, self.char_offset(self.index)),
                });
                continue;
            }

            if self.is_number_start() {
                let mut text = String::new();
                if self.chars[self.index].1 == '+' || self.chars[self.index].1 == '-' {
                    text.push(self.chars[self.index].1);
                    self.index += 1;
                }
                let mut seen_dot = false;
                while self.index < self.chars.len() {
                    let next = self.chars[self.index].1;
                    if next.is_ascii_digit() {
                        text.push(next);
                        self.index += 1;
                    } else if next == '.' && !seen_dot {
                        seen_dot = true;
                        text.push(next);
                        self.index += 1;
                    } else {
                        break;
                    }
                }
                if self.index < self.chars.len()
                    && (self.chars[self.index].1 == 'e' || self.chars[self.index].1 == 'E')
                {
                    text.push(self.chars[self.index].1);
                    self.index += 1;
                    if self.index < self.chars.len()
                        && (self.chars[self.index].1 == '+' || self.chars[self.index].1 == '-')
                    {
                        text.push(self.chars[self.index].1);
                        self.index += 1;
                    }
                    while self.index < self.chars.len() && self.chars[self.index].1.is_ascii_digit()
                    {
                        text.push(self.chars[self.index].1);
                        self.index += 1;
                    }
                }
                let value = match text.parse::<i64>() {
                    Ok(integer)
                        if !text.contains('.') && !text.contains('e') && !text.contains('E') =>
                    {
                        serde_json::Number::from(integer)
                    }
                    _ => {
                        let float: f64 = text.parse().map_err(|_| {
                            ExpressError::parse(format!("invalid number literal {text:?}"))
                                .at(self.source, (offset, self.char_offset(self.index)))
                        })?;
                        if !float.is_finite() {
                            return Err(ExpressError::parse(format!(
                                "number literal {text:?} is outside the range of a double"
                            ))
                            .at(self.source, (offset, self.char_offset(self.index))));
                        }
                        let number = serde_json::Number::from_f64(float).ok_or_else(|| {
                            ExpressError::parse(format!(
                                "number literal {text:?} is outside the range of a double"
                            ))
                            .at(self.source, (offset, self.char_offset(self.index)))
                        })?;
                        if matches!(float.fract().classify(), std::num::FpCategory::Zero)
                            && float >= i64::MIN as f64
                            && float <= i64::MAX as f64
                        {
                            serde_json::Number::from(float as i64)
                        } else {
                            number
                        }
                    }
                };
                tokens.push(Token {
                    kind: TokenKind::Number(value),
                    span: Span::new(offset, self.char_offset(self.index)),
                });
                continue;
            }

            if self.is_ident_start() {
                let start = self.index;
                self.index += 1;
                while self.index < self.chars.len() && self.is_ident_continue_at(self.index) {
                    self.index += 1;
                }
                let mut ident: String = self.chars[start..self.index]
                    .iter()
                    .map(|(_, c)| *c)
                    .collect();
                while ident.ends_with('_') {
                    let mut next = self.index;
                    while next < self.chars.len() && self.chars[next].1.is_whitespace() {
                        next += 1;
                    }
                    if next < self.chars.len() && self.is_ident_continue_at(next) {
                        self.index = next;
                        while self.index < self.chars.len() && self.is_ident_continue_at(self.index)
                        {
                            ident.push(self.chars[self.index].1);
                            self.index += 1;
                        }
                    } else {
                        break;
                    }
                }
                tokens.push(Token {
                    kind: TokenKind::Ident(ident),
                    span: Span::new(offset, self.char_offset(self.index)),
                });
                continue;
            }

            if "()[]{},:?=".contains(character) {
                tokens.push(Token {
                    kind: TokenKind::Punct(character),
                    span: Span::new(offset, self.char_offset(self.index + 1)),
                });
                self.index += 1;
                continue;
            }

            return Err(
                ExpressError::parse(format!("unexpected character {character:?}"))
                    .at(self.source, (offset, self.char_offset(self.index + 1))),
            );
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.source.len(), self.source.len()),
        });
        Ok(tokens)
    }

    fn read_string(&mut self, quote: char, raw: bool) -> Result<String, ExpressError> {
        let start = self.chars[self.index].0;
        self.index += 1;
        let mut value = String::new();
        while self.index < self.chars.len() {
            let character = self.chars[self.index].1;
            if character == quote {
                if !raw {
                    value = value
                        .trim_start_matches(['\n', '\r'])
                        .trim_end_matches(['\n', '\r'])
                        .to_string();
                }
                self.index += 1;
                return Ok(value);
            }
            if character == '\n' && !raw {
                value.push('\n');
                self.index += 1;
                continue;
            }
            if character == '\\' && !raw {
                self.index += 1;
                if self.index >= self.chars.len() {
                    break;
                }
                let escaped = self.chars[self.index].1;
                match escaped {
                    'n' => value.push('\n'),
                    't' => value.push('\t'),
                    'r' => value.push('\r'),
                    'b' => value.push('\u{0008}'),
                    'f' => value.push('\u{000c}'),
                    '\\' => value.push('\\'),
                    '"' => value.push('"'),
                    '\'' => value.push('\''),
                    '/' => value.push('/'),
                    'u' => {
                        let mut hex = String::new();
                        self.index += 1;
                        while self.index < self.chars.len() && hex.len() < 4 {
                            hex.push(self.chars[self.index].1);
                            self.index += 1;
                        }
                        let code = u32::from_str_radix(&hex, 16).map_err(|_| {
                            ExpressError::parse("invalid \\u escape")
                                .at(self.source, (start, start + 1))
                        })?;
                        value.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        continue;
                    }
                    other => value.push(other),
                }
                self.index += 1;
                continue;
            }
            value.push(character);
            self.index += 1;
        }
        Err(ExpressError::parse("unterminated string literal")
            .at(self.source, (start, self.source.len())))
    }

    fn read_triple_string(&mut self) -> Result<String, ExpressError> {
        let start = self.chars[self.index].0;
        self.index += 3;
        let mut value = String::new();
        while self.index + 2 < self.chars.len() {
            if self.chars[self.index].1 == '"'
                && self.chars[self.index + 1].1 == '"'
                && self.chars[self.index + 2].1 == '"'
            {
                self.index += 3;
                return Ok(value);
            }
            value.push(self.chars[self.index].1);
            self.index += 1;
        }
        Err(ExpressError::parse("unterminated triple-quoted string")
            .at(self.source, (start, self.source.len())))
    }

    fn is_ident_start(&self) -> bool {
        let character = self.chars[self.index].1;
        character == '_' || character == '@' || character.is_alphabetic() || !character.is_ascii()
    }

    fn is_ident_continue_at(&self, index: usize) -> bool {
        let character = self.chars[index].1;
        character == '_' || character == '@' || character.is_alphanumeric() || !character.is_ascii()
    }

    fn is_number_start(&self) -> bool {
        let character = self.chars[self.index].1;
        if character.is_ascii_digit() {
            return true;
        }
        if character == '.' {
            return self.index + 1 < self.chars.len()
                && self.chars[self.index + 1].1.is_ascii_digit();
        }
        if character == '+' || character == '-' {
            return self.index + 1 < self.chars.len()
                && (self.chars[self.index + 1].1.is_ascii_digit()
                    || (self.chars[self.index + 1].1 == '.'
                        && self.index + 2 < self.chars.len()
                        && self.chars[self.index + 2].1.is_ascii_digit()));
        }
        false
    }

    fn char_offset(&self, index: usize) -> usize {
        self.chars
            .get(index)
            .map(|(offset, _)| *offset)
            .unwrap_or(self.source.len())
    }
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    index: usize,
}

impl Parser<'_> {
    fn parse_program(&mut self) -> Result<Program, ExpressError> {
        let mut statements = Vec::new();
        while !self.at_eof() {
            statements.push(self.parse_statement()?);
        }
        Ok(Program { statements })
    }

    fn parse_statement(&mut self) -> Result<Stmt, ExpressError> {
        let start = self.peek().span.start;
        let token = self.peek().clone();

        if let TokenKind::Path(path) = &token.kind {
            let path = path.clone();
            self.advance();
            self.expect_punct('=', token.span)?;
            let value = self.parse_expr()?;
            return Ok(Stmt::Assign {
                target: AssignTarget::Path(path),
                value,
                span: Span::new(start, self.previous_end()),
            });
        }

        if let TokenKind::Ident(name) = &token.kind {
            if name == "surface" && self.peek_n(1).kind == TokenKind::Punct('(') {
                self.advance();
                let args = self.parse_arguments()?;
                let surface_id = surface_id_from_args(self.source, &args)?;
                return Ok(Stmt::Surface {
                    surface_id,
                    args,
                    span: Span::new(start, self.previous_end()),
                });
            }
            if name == "deleteSurface" && self.peek_n(1).kind == TokenKind::Punct('(') {
                self.advance();
                let args = self.parse_arguments()?;
                let surface_id = surface_id_from_args(self.source, &args)?;
                return Ok(Stmt::DeleteSurface {
                    surface_id,
                    span: Span::new(start, self.previous_end()),
                });
            }
            if self.peek_n(1).kind == TokenKind::Punct('=') {
                let name = name.clone();
                self.advance();
                self.advance();
                let value = self.parse_expr()?;
                return Ok(Stmt::Assign {
                    target: AssignTarget::Variable(name),
                    value,
                    span: Span::new(start, self.previous_end()),
                });
            }
            let call = self.parse_call()?;
            return Ok(Stmt::Call {
                call,
                span: Span::new(start, self.previous_end()),
            });
        }

        Err(self.error_here("expected a statement"))
    }

    fn parse_expr(&mut self) -> Result<Expr, ExpressError> {
        let start = self.peek().span.start;
        let token = self.peek().clone();
        let kind = match token.kind {
            TokenKind::String(value) => {
                self.advance();
                ExprKind::String(value)
            }
            TokenKind::Number(value) => {
                self.advance();
                ExprKind::Number(value)
            }
            TokenKind::Path(path) => {
                self.advance();
                ExprKind::Path(path)
            }
            TokenKind::Punct('[') => self.parse_list()?,
            TokenKind::Punct('{') => self.parse_map()?,
            TokenKind::Punct('?') => {
                let start = token.span.start;
                self.advance();
                let name = match self.peek().kind.clone() {
                    TokenKind::Ident(name) => {
                        self.advance();
                        name
                    }
                    _ => return Err(self.error_here("expected a check function name after `?`")),
                };
                let args = if self.peek().kind == TokenKind::Punct('(') {
                    self.parse_arguments()?
                } else {
                    Vec::new()
                };
                ExprKind::Check(CheckExpr {
                    name,
                    args,
                    span: Span::new(start, self.previous_end()),
                })
            }
            TokenKind::Ident(name) => {
                if name == "true" {
                    self.advance();
                    ExprKind::Bool(true)
                } else if name == "false" {
                    self.advance();
                    ExprKind::Bool(false)
                } else if name == "null" {
                    self.advance();
                    ExprKind::Null
                } else if self.peek_n(1).kind == TokenKind::Punct('(') {
                    ExprKind::Call(self.parse_call()?)
                } else {
                    self.advance();
                    ExprKind::Variable(name)
                }
            }
            _ => return Err(self.error_here("expected a value")),
        };

        let mut expr = Expr {
            kind,
            span: Span::new(start, self.previous_end()),
        };
        expr.span = Span::new(start, self.previous_end());
        Ok(expr)
    }

    fn parse_list(&mut self) -> Result<ExprKind, ExpressError> {
        self.expect_punct('[', self.peek().span)?;
        let mut items = Vec::new();
        while self.peek().kind != TokenKind::Punct(']') {
            if self.at_eof() {
                return Err(self.error_here("unterminated list"));
            }
            items.push(self.parse_expr()?);
            if self.peek().kind == TokenKind::Punct(',') {
                self.advance();
            } else if self.peek().kind != TokenKind::Punct(']') {
                return Err(self.error_here("expected `,` or `]`"));
            }
        }
        self.advance();
        Ok(ExprKind::List(items))
    }

    fn parse_map(&mut self) -> Result<ExprKind, ExpressError> {
        self.expect_punct('{', self.peek().span)?;
        let mut entries = Vec::new();
        while self.peek().kind != TokenKind::Punct('}') {
            if self.at_eof() {
                return Err(self.error_here("unterminated map"));
            }
            let mut key = match self.peek().kind.clone() {
                TokenKind::String(value) => {
                    self.advance();
                    value
                }
                TokenKind::Ident(value) => {
                    self.advance();
                    value
                }
                _ => return Err(self.error_here("expected a map key")),
            };
            if let Some(unescaped) = key.strip_prefix("@@") {
                key = format!("@{unescaped}");
            } else if key.starts_with('@') {
                return Err(ExpressError::validation(
                    "literal map keys starting with `@` must be escaped as `@@`",
                )
                .at(self.source, (self.peek().span.start, self.peek().span.end)));
            }
            self.expect_punct(':', self.peek().span)?;
            let value = self.parse_expr()?;
            entries.push((key, value));
            if self.peek().kind == TokenKind::Punct(',') {
                self.advance();
            } else if self.peek().kind != TokenKind::Punct('}') {
                return Err(self.error_here("expected `,` or `}`"));
            }
        }
        self.advance();
        Ok(ExprKind::Map(entries))
    }

    fn parse_call(&mut self) -> Result<CallExpr, ExpressError> {
        let start = self.peek().span.start;
        let name = match self.peek().kind.clone() {
            TokenKind::Ident(name) => {
                self.advance();
                name
            }
            _ => return Err(self.error_here("expected a component or function name")),
        };
        let args = self.parse_arguments()?;
        let mut check = None;
        if self.peek().kind == TokenKind::Punct('?') {
            let check_start = self.peek().span.start;
            self.advance();
            match self.peek().kind.clone() {
                TokenKind::Ident(kind) if kind == "check" => {
                    self.advance();
                    let args = if self.peek().kind == TokenKind::Punct('(') {
                        self.parse_arguments()?
                    } else {
                        Vec::new()
                    };
                    check = Some(CheckSuffix {
                        args,
                        span: Span::new(check_start, self.previous_end()),
                    });
                }
                _ => return Err(self.error_here("expected `check` after `?`")),
            }
        }
        Ok(CallExpr {
            name,
            args,
            check,
            span: Span::new(start, self.previous_end()),
        })
    }

    fn parse_arguments(&mut self) -> Result<Vec<Arg>, ExpressError> {
        self.expect_punct('(', self.peek().span)?;
        let mut args = Vec::new();
        while self.peek().kind != TokenKind::Punct(')') {
            if self.at_eof() {
                return Err(self.error_here("unterminated argument list"));
            }
            let token = self.peek().clone();
            if let TokenKind::Ident(name) = &token.kind {
                if name == "_"
                    && matches!(
                        self.peek_n(1).kind,
                        TokenKind::Punct(',') | TokenKind::Punct(')')
                    )
                {
                    self.advance();
                    if self.peek().kind == TokenKind::Punct(',') {
                        self.advance();
                    }
                    args.push(Arg::Skipped);
                    continue;
                }
                if self.peek_n(1).kind == TokenKind::Punct('=') {
                    let name = name.clone();
                    self.advance();
                    self.advance();
                    args.push(Arg::Named(name, self.parse_expr()?));
                    if self.peek().kind == TokenKind::Punct(',') {
                        self.advance();
                    } else if self.peek().kind != TokenKind::Punct(')') {
                        return Err(self.error_here("expected `,` or `)`"));
                    }
                    continue;
                }
            }
            args.push(Arg::Positional(self.parse_expr()?));
            if self.peek().kind == TokenKind::Punct(',') {
                self.advance();
            } else if self.peek().kind != TokenKind::Punct(')') {
                return Err(self.error_here("expected `,` or `)`"));
            }
        }
        self.advance();
        Ok(args)
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.index.min(self.tokens.len() - 1)]
    }

    fn peek_n(&self, n: usize) -> &Token {
        &self.tokens[(self.index + n).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) {
        if self.index + 1 < self.tokens.len() {
            self.index += 1;
        }
    }

    fn at_eof(&self) -> bool {
        self.peek().kind == TokenKind::Eof
    }

    fn previous_end(&self) -> usize {
        if self.index == 0 {
            self.tokens[0].span.end
        } else {
            self.tokens[self.index - 1].span.end
        }
    }

    fn expect_punct(&mut self, punct: char, span: Span) -> Result<(), ExpressError> {
        if self.peek().kind == TokenKind::Punct(punct) {
            self.advance();
            Ok(())
        } else {
            Err(ExpressError::parse(format!("expected `{punct}`"))
                .at(self.source, (span.start, span.end)))
        }
    }

    fn error_here(&self, message: &str) -> ExpressError {
        let token = self.peek();
        ExpressError::parse(message).at(self.source, (token.span.start, token.span.end))
    }
}

fn surface_id_from_args(source: &str, args: &[Arg]) -> Result<String, ExpressError> {
    for arg in args {
        match arg {
            Arg::Positional(Expr {
                kind: ExprKind::String(value),
                ..
            }) => return Ok(value.clone()),
            Arg::Named(
                name,
                Expr {
                    kind: ExprKind::String(value),
                    ..
                },
            ) if name == "surfaceId" || name == "id" => return Ok(value.clone()),
            _ => {}
        }
    }
    if let Some(other) = args.first() {
        return Err(
            ExpressError::validation("surface id must be a string literal")
                .at(source, (other_span(other).start, other_span(other).end)),
        );
    }
    Err(ExpressError::validation("missing surface id"))
}

fn other_span(arg: &Arg) -> Span {
    match arg {
        Arg::Positional(expr) | Arg::Named(_, expr) => expr.span,
        Arg::Skipped => Span::new(0, 0),
    }
}
