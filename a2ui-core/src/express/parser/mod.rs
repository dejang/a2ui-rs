mod lexer;

use super::ast::*;
use super::error::ExpressError;

use self::lexer::{Lexer, Token, TokenKind};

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
        let span = self.peek().span;
        let start = span.start;

        if matches!(self.peek().kind, TokenKind::Path(_)) {
            if let TokenKind::Path(path) = self.take_token().kind {
                self.expect_punct('=', span)?;
                let value = self.parse_expr()?;
                return Ok(Stmt::Assign {
                    target: AssignTarget::Path(path),
                    value,
                    span: Span::new(start, self.previous_end()),
                });
            }
        }

        if let TokenKind::Ident(name) = &self.peek().kind {
            let next_kind = &self.peek_n(1).kind;
            if name == "surface" && *next_kind == TokenKind::Punct('(') {
                self.advance();
                let args = self.parse_arguments()?;
                let surface_id = surface_id_from_args(self.source, &args)?;
                return Ok(Stmt::Surface {
                    surface_id,
                    args,
                    span: Span::new(start, self.previous_end()),
                });
            }
            if name == "deleteSurface" && *next_kind == TokenKind::Punct('(') {
                self.advance();
                let args = self.parse_arguments()?;
                let surface_id = surface_id_from_args(self.source, &args)?;
                return Ok(Stmt::DeleteSurface {
                    surface_id,
                    span: Span::new(start, self.previous_end()),
                });
            }
            if *next_kind == TokenKind::Punct('=') {
                if let Some(name) = self.take_ident() {
                    self.advance();
                    let value = self.parse_expr()?;
                    return Ok(Stmt::Assign {
                        target: AssignTarget::Variable(name),
                        value,
                        span: Span::new(start, self.previous_end()),
                    });
                }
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
        let kind = match &self.peek().kind {
            TokenKind::String(_) => match self.take_token().kind {
                TokenKind::String(value) => ExprKind::String(value),
                _ => return Err(self.error_here("expected a value")),
            },
            TokenKind::Number(_) => match self.take_token().kind {
                TokenKind::Number(value) => ExprKind::Number(value),
                _ => return Err(self.error_here("expected a value")),
            },
            TokenKind::Path(_) => match self.take_token().kind {
                TokenKind::Path(path) => ExprKind::Path(path),
                _ => return Err(self.error_here("expected a value")),
            },
            TokenKind::Punct('[') => self.parse_list()?,
            TokenKind::Punct('{') => self.parse_map()?,
            TokenKind::Punct('?') => {
                self.advance();
                let name = self
                    .take_ident()
                    .ok_or_else(|| self.error_here("expected a check function name after `?`"))?;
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
                    let name = self
                        .take_ident()
                        .ok_or_else(|| self.error_here("expected a value"))?;
                    ExprKind::Variable(name)
                }
            }
            _ => return Err(self.error_here("expected a value")),
        };

        Ok(Expr {
            kind,
            span: Span::new(start, self.previous_end()),
        })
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
            let mut key = if matches!(self.peek().kind, TokenKind::String(_) | TokenKind::Ident(_))
            {
                match self.take_token().kind {
                    TokenKind::String(value) | TokenKind::Ident(value) => value,
                    _ => return Err(self.error_here("expected a map key")),
                }
            } else {
                return Err(self.error_here("expected a map key"));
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
        let name = self
            .take_ident()
            .ok_or_else(|| self.error_here("expected a component or function name"))?;
        let args = self.parse_arguments()?;
        let mut check = None;
        if self.peek().kind == TokenKind::Punct('?') {
            let check_start = self.peek().span.start;
            self.advance();
            if matches!(&self.peek().kind, TokenKind::Ident(kind) if kind == "check") {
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
            } else {
                return Err(self.error_here("expected `check` after `?`"));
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
            if let TokenKind::Ident(name) = &self.peek().kind {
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
                    if let Some(name) = self.take_ident() {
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

    fn take_token(&mut self) -> Token {
        let slot = self.index.min(self.tokens.len() - 1);
        let span = self.tokens[slot].span;
        let kind = std::mem::replace(&mut self.tokens[slot].kind, TokenKind::Eof);
        self.advance();
        Token { kind, span }
    }

    fn take_ident(&mut self) -> Option<String> {
        if matches!(self.peek().kind, TokenKind::Ident(_)) {
            if let TokenKind::Ident(name) = self.take_token().kind {
                return Some(name);
            }
        }
        None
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
