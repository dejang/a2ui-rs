use super::super::ast::Span;
use super::super::error::ExpressError;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum TokenKind {
    Ident(String),
    String(String),
    Number(serde_json::Number),
    Path(String),
    Punct(char),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Token {
    pub(super) kind: TokenKind,
    pub(super) span: Span,
}

pub(super) struct Lexer<'a> {
    source: &'a str,
    chars: Vec<(usize, char)>,
    index: usize,
}

impl<'a> Lexer<'a> {
    #[inline]
    pub(super) fn new(source: &'a str) -> Self {
        Self {
            source,
            chars: source.char_indices().collect(),
            index: 0,
        }
    }

    #[inline]
    pub(super) fn tokenize(mut self) -> Result<Vec<Token>, ExpressError> {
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
                self.index += 1;
                while self.index < self.chars.len() && self.is_ident_continue_at(self.index) {
                    self.index += 1;
                }
                let mut ident = self.source[offset..self.char_offset(self.index)].to_string();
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
