mod stream;

use std::borrow::Cow;

use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;

use super::catalog::CatalogSet;
use super::compile::CompileOptions;
use super::error::ExpressError;
use super::macros::MacroRegistry;
use super::parser::parse;

pub use stream::{ExpressStream, StreamEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentinelTags {
    pub open_prefix: Cow<'static, str>,
    pub open: Cow<'static, str>,
    pub close: Cow<'static, str>,
}

impl Default for SentinelTags {
    fn default() -> Self {
        Self {
            open_prefix: Cow::Borrowed("<a2ui"),
            open: Cow::Borrowed("<a2ui>"),
            close: Cow::Borrowed("</a2ui>"),
        }
    }
}

impl SentinelTags {
    pub(super) fn find_open(&self, text: &str) -> Option<(usize, usize)> {
        let mut from = 0usize;
        let open_prefix = self.open_prefix.as_ref();
        let close_prefix = self.close.trim_end_matches('>');
        while let Some(offset) = text[from..].find(open_prefix) {
            let start = from + offset;
            if text[start..].starts_with(close_prefix) {
                from = start + 1;
                continue;
            }
            if let Some(end) = text[start..].find('>') {
                return Some((start, start + end + 1));
            }
            return None;
        }
        None
    }

    pub(super) fn find_close(&self, text: &str) -> Option<usize> {
        let close = self.close.as_ref();
        let close_first = close.chars().next();
        let mut chars = text.char_indices();
        let mut in_string = false;
        let mut raw_string = false;
        let mut triple = false;
        let mut quote = '\0';
        let mut line_comment = false;
        let mut block_comment = false;
        let mut previous = '\0';

        while let Some((offset, character)) = chars.next() {
            if line_comment {
                if Some(character) == close_first && text[offset..].starts_with(close) {
                    return Some(offset);
                }
                if character == '\n' {
                    line_comment = false;
                }
                previous = character;
                continue;
            }
            if block_comment {
                if previous == '*' && character == '/' {
                    block_comment = false;
                }
                previous = character;
                continue;
            }
            if in_string {
                if triple {
                    if text[offset..].starts_with("\"\"\"") {
                        in_string = false;
                        triple = false;
                        chars.next();
                        chars.next();
                        previous = '"';
                        continue;
                    }
                } else if !raw_string && character == '\\' {
                    chars.next();
                    previous = '\0';
                    continue;
                } else if character == quote {
                    in_string = false;
                }
                previous = character;
                continue;
            }

            if Some(character) == close_first && text[offset..].starts_with(close) {
                return Some(offset);
            }
            match character {
                '"' => {
                    in_string = true;
                    quote = '"';
                    triple = text[offset..].starts_with("\"\"\"");
                    raw_string = previous == 'r';
                    previous = '"';
                    continue;
                }
                '\'' => {
                    in_string = true;
                    quote = '\'';
                    raw_string = false;
                    triple = false;
                    previous = '\'';
                    continue;
                }
                '#' => line_comment = true,
                '-' if previous == '-' => line_comment = true,
                '/' => {
                    if text[offset..].starts_with("//") {
                        line_comment = true;
                        chars.next();
                        previous = '\0';
                        continue;
                    }
                    if text[offset..].starts_with("/*") {
                        block_comment = true;
                        chars.next();
                        previous = '\0';
                        continue;
                    }
                }
                _ => {}
            }
            previous = character;
        }
        None
    }

    pub(super) fn hold_back_len(&self) -> usize {
        self.open.len().saturating_sub(1)
    }

    pub(super) fn close_len(&self) -> usize {
        self.close.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Payload(String),
}

#[derive(Debug, Clone)]
pub struct ParsedResponse {
    pub parts: Vec<Part>,
    pub messages: Vec<AgentToRendererMessage>,
}

pub fn unwrap_response(response: &str) -> Vec<Part> {
    ResponseUnwrapper::new(response, SentinelTags::default()).into_parts()
}

struct ResponseUnwrapper<'a> {
    rest: &'a str,
    parts: Vec<Part>,
    tags: SentinelTags,
}

impl<'a> ResponseUnwrapper<'a> {
    fn new(response: &'a str, tags: SentinelTags) -> Self {
        Self {
            rest: response,
            parts: Vec::new(),
            tags,
        }
    }

    fn into_parts(mut self) -> Vec<Part> {
        loop {
            if let Some((open_start, open_end)) = self.tags.find_open(self.rest) {
                self.push_text(&self.rest[..open_start]);
                let after_open = &self.rest[open_end..];
                if let Some(close) = self.tags.find_close(after_open) {
                    self.push_payload(&after_open[..close]);
                    self.rest = &after_open[close + self.tags.close_len()..];
                    continue;
                }
                self.push_payload(after_open);
                break;
            }

            if let Some((start, close)) = self.find_bare_payload() {
                self.push_text(&self.rest[..start]);
                self.push_payload(&self.rest[start..close]);
                self.rest = &self.rest[close + self.tags.close_len()..];
                continue;
            }

            self.push_text(self.rest);
            break;
        }
        self.parts
    }

    fn find_bare_payload(&self) -> Option<(usize, usize)> {
        let mut offset = 0usize;
        for line in self.rest.split_inclusive('\n') {
            let end = offset + line.len();
            if self.starts_express_statement(offset, end) {
                if let Some(close) = self.tags.find_close(&self.rest[offset..]) {
                    return Some((offset, offset + close));
                }
            }
            offset = end;
        }
        None
    }

    fn starts_express_statement(&self, start: usize, end: usize) -> bool {
        let line = self.rest[start..end].trim_start();
        if line.starts_with("surface(")
            || line.starts_with("deleteSurface(")
            || line.starts_with("```a2ui")
            || line.starts_with('$')
        {
            return true;
        }
        let mut chars = line.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !(first == '_' || first.is_alphabetic()) {
            return false;
        }
        let rest = chars.as_str();
        if let Some(index) = rest.find('=') {
            let before = rest[..index].trim();
            return !before.is_empty()
                && before
                    .chars()
                    .all(|character| character == '_' || character.is_alphanumeric());
        }
        false
    }

    fn push_payload(&mut self, payload: &str) {
        let mut payload = payload.trim();
        if let Some(rest) = payload.strip_prefix("```a2ui") {
            payload = rest.trim_start_matches(['\r', '\n']).trim_start();
        } else if let Some(rest) = payload.strip_prefix("```") {
            payload = rest.trim_start_matches(['\r', '\n']).trim_start();
        }
        if let Some(rest) = payload.strip_suffix("```") {
            payload = rest.trim_end();
        }
        self.parts.push(Part::Payload(
            payload.trim().trim_matches('`').trim().to_string(),
        ));
    }

    fn push_text(&mut self, text: &str) {
        let trimmed = text.trim();
        let trimmed = trimmed.trim_matches('`').trim();
        if !trimmed.is_empty() {
            self.parts.push(Part::Text(trimmed.to_string()));
        }
    }
}

pub fn wrap_response(parts: &[Part]) -> String {
    let tags = SentinelTags::default();
    let mut output = String::new();
    for part in parts {
        match part {
            Part::Text(text) => {
                let text = text.trim();
                if text.is_empty() {
                    continue;
                }
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(text);
            }
            Part::Payload(payload) => {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(tags.open.as_ref());
                output.push('\n');
                output.push_str(payload.trim());
                output.push('\n');
                output.push_str(tags.close.as_ref());
            }
        }
    }
    output
}

pub fn parse_response(
    response: &str,
    catalogs: &CatalogSet,
    macros: Option<&MacroRegistry>,
    options: &CompileOptions,
    wrapped: bool,
) -> Result<ParsedResponse, ExpressError> {
    let parts = unwrap_response(response);
    let mut messages = Vec::new();
    let mut saw_payload = false;
    for part in &parts {
        if let Part::Payload(payload) = part {
            saw_payload = true;
            let program = parse(payload)?;
            messages.extend(options.compile(&program, catalogs, macros)?.messages);
        }
    }
    if !saw_payload && !wrapped {
        let program = parse(response)?;
        messages.extend(options.compile(&program, catalogs, macros)?.messages);
    }
    Ok(ParsedResponse { parts, messages })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalogs() -> CatalogSet {
        CatalogSet::from_json([json!({
            "catalogId": "c",
            "protocolVersion": "1.0",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": {"const": "Text"},
                        "text": {"$ref": "common_types.json#/$defs/DynamicString"}
                    },
                    "required": ["component", "text"]
                }
            }
        })])
        .unwrap()
    }

    #[test]
    fn unwraps_text_and_payloads() {
        let parts = unwrap_response("Hello\n<a2ui>\nroot = Text(\"Hi\")\n</a2ui>\nBye");
        assert_eq!(
            parts,
            vec![
                Part::Text("Hello".to_string()),
                Part::Payload("root = Text(\"Hi\")".to_string()),
                Part::Text("Bye".to_string())
            ]
        );
    }

    #[test]
    fn close_tag_inside_strings_and_comments_is_not_a_boundary() {
        let parts =
            unwrap_response("<a2ui>\n/* </a2ui> */\nroot = Text(\"Literal </a2ui>\")\n</a2ui>");
        assert_eq!(parts.len(), 1);
        assert!(matches!(&parts[0], Part::Payload(payload) if payload.contains("Literal </a2ui>")));
    }

    #[test]
    fn parses_response_into_messages() {
        let parsed = parse_response(
            "<a2ui>root = Text(\"Hi\")</a2ui>",
            &catalogs(),
            None,
            &CompileOptions::default(),
            true,
        )
        .unwrap();
        assert_eq!(parsed.messages.len(), 1);
    }
}
