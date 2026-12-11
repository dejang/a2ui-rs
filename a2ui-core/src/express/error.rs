//! Errors produced while parsing or compiling Express.

use std::fmt;

/// Whether the input could not be read (`Parse`) or named something the
/// catalog does not declare (`Validation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressErrorKind {
    Parse,
    Validation,
}

/// A structured Express error with an optional source location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpressError {
    pub kind: ExpressErrorKind,
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub span: Option<(usize, usize)>,
    pub signature: Option<String>,
}

impl ExpressError {
    pub fn parse(message: impl Into<String>) -> Self {
        Self {
            kind: ExpressErrorKind::Parse,
            message: message.into(),
            line: None,
            column: None,
            span: None,
            signature: None,
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self {
            kind: ExpressErrorKind::Validation,
            message: message.into(),
            line: None,
            column: None,
            span: None,
            signature: None,
        }
    }

    pub fn at(mut self, source: &str, span: (usize, usize)) -> Self {
        self.span = Some(span);
        let mut line = 1;
        let mut column = 1;
        for (index, character) in source.char_indices() {
            if index >= span.0 {
                break;
            }
            if character == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    pub fn with_signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }

    /// A compact payload a harness can send to a small correction model: the
    /// bad line, the expected signature, and the error.
    pub fn refinement_hint(&self, source: &str) -> RefinementHint {
        let line_text = self
            .line
            .and_then(|line| source.lines().nth(line.saturating_sub(1)))
            .unwrap_or_default()
            .to_string();
        RefinementHint {
            line: self.line,
            line_text,
            signature: self.signature.clone(),
            error: self.message.clone(),
        }
    }
}

impl fmt::Display for ExpressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            ExpressErrorKind::Parse => "parse error",
            ExpressErrorKind::Validation => "validation error",
        };
        if let (Some(line), Some(column)) = (self.line, self.column) {
            write!(f, "{kind} at {line}:{column}: {}", self.message)
        } else {
            write!(f, "{kind}: {}", self.message)
        }
    }
}

impl std::error::Error for ExpressError {}

/// The structured payload used by the upstream micro-refinement loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefinementHint {
    pub line: Option<usize>,
    pub line_text: String,
    pub signature: Option<String>,
    pub error: String,
}
