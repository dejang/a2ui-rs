//! Find Express payloads in a model response, and stream them incrementally.

use super::ast::Program;
use super::catalog::CatalogSet;
use super::compile::{compile, CompileOptions};
use super::error::ExpressError;
use super::macros::MacroRegistry;
use super::parser::parse;

use serde_json::Value;

use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;

const OPEN: &str = "<a2ui>";
const CLOSE: &str = "</a2ui>";

/// One part of a model response: prose or a raw Express payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Payload(String),
}

/// A parsed model response.
#[derive(Debug, Clone)]
pub struct ParsedResponse {
    pub parts: Vec<Part>,
    pub messages: Vec<AgentToRendererMessage>,
}

/// Tokenize a response into text and raw Express payloads.
pub fn unwrap_response(response: &str) -> Vec<Part> {
    ResponseUnwrapper::new(response).into_parts()
}

struct ResponseUnwrapper<'a> {
    rest: &'a str,
    parts: Vec<Part>,
}

impl<'a> ResponseUnwrapper<'a> {
    fn new(response: &'a str) -> Self {
        Self {
            rest: response,
            parts: Vec::new(),
        }
    }

    fn into_parts(mut self) -> Vec<Part> {
        loop {
            if let Some((open_start, open_end)) = find_open_tag(self.rest) {
                self.push_text(&self.rest[..open_start]);
                let after_open = &self.rest[open_end..];
                if let Some(close) = find_close_tag(after_open) {
                    self.push_payload(&after_open[..close]);
                    self.rest = &after_open[close + CLOSE.len()..];
                    continue;
                }
                self.push_payload(after_open);
                break;
            }

            if let Some((start, close)) = self.find_bare_payload() {
                self.push_text(&self.rest[..start]);
                self.push_payload(&self.rest[start..close]);
                self.rest = &self.rest[close + CLOSE.len()..];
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
                if let Some(close) = find_close_tag(&self.rest[offset..]) {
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

fn find_open_tag(text: &str) -> Option<(usize, usize)> {
    let mut from = 0usize;
    while let Some(offset) = text[from..].find("<a2ui") {
        let start = from + offset;
        if text[start..].starts_with("</a2ui") {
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

/// Write parts back out as a model would emit them.
pub fn wrap_response(parts: &[Part]) -> String {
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
                output.push_str(OPEN);
                output.push('\n');
                output.push_str(payload.trim());
                output.push('\n');
                output.push_str(CLOSE);
            }
        }
    }
    output
}

/// Parse a whole response and compile every Express block.
///
/// With `wrapped: false`, a response that contains no sentinel tags is treated
/// as one Express payload.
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
            messages.extend(compile(&program, catalogs, macros, options)?.messages);
        }
    }
    if !saw_payload && !wrapped {
        let program = parse(response)?;
        messages.extend(compile(&program, catalogs, macros, options)?.messages);
    }
    Ok(ParsedResponse { parts, messages })
}

/// Incremental framing events.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    Text(String),
    Messages(Vec<AgentToRendererMessage>),
}

/// Caller-owned incremental response stream.
///
/// Prose is surfaced immediately (with a small hold-back so a split sentinel is
/// not leaked). Inside a block, complete statements are compiled as they arrive:
/// the first `root` statement emits `createSurface` with the buffered pre-root
/// statements, and later statements emit `updateComponents` / `updateDataModel`
/// deltas.
pub struct ExpressStream {
    buffer: String,
    in_block: bool,
    block_text: String,
    surface_created: bool,
    emitted_components: std::collections::HashSet<String>,
    emitted_data_paths: std::collections::HashMap<String, Value>,
    emitted_tails: usize,
    catalogs: CatalogSet,
    macros: Option<MacroRegistry>,
    options: CompileOptions,
}

impl ExpressStream {
    pub fn new(
        catalogs: CatalogSet,
        macros: Option<MacroRegistry>,
        options: CompileOptions,
    ) -> Self {
        Self {
            buffer: String::new(),
            in_block: false,
            block_text: String::new(),
            surface_created: false,
            emitted_components: std::collections::HashSet::new(),
            emitted_data_paths: std::collections::HashMap::new(),
            emitted_tails: 0,
            catalogs,
            macros,
            options,
        }
    }

    /// Feed one chunk and return the events it completes.
    pub fn feed(&mut self, chunk: &str) -> Result<Vec<StreamEvent>, ExpressError> {
        self.buffer.push_str(chunk);
        let mut events = Vec::new();
        loop {
            if !self.in_block {
                if let Some((open, open_end)) = find_open_tag(&self.buffer) {
                    self.emit_text(&mut events, &self.buffer[..open]);
                    self.buffer.drain(..open_end);
                    self.in_block = true;
                    self.block_text.clear();
                    self.surface_created = false;
                    self.emitted_components.clear();
                    self.emitted_data_paths.clear();
                    self.emitted_tails = 0;
                    continue;
                }
                let hold = OPEN.len().saturating_sub(1);
                if self.buffer.chars().count() > hold {
                    let cut = self
                        .buffer
                        .char_indices()
                        .nth(self.buffer.chars().count() - hold)
                        .map(|(index, _)| index)
                        .unwrap_or(0);
                    self.emit_text(&mut events, &self.buffer[..cut]);
                    self.buffer.drain(..cut);
                }
                break;
            }

            if let Some(close) = find_close_tag(&self.buffer) {
                let rest = self.buffer[..close].to_string();
                self.buffer.drain(..close + CLOSE.len());
                self.block_text.push_str(&rest);
                self.flush_delta(&mut events, true)?;
                self.in_block = false;
                continue;
            }

            let statements = self.take_complete_statements();
            for statement in statements {
                self.block_text.push_str(&statement);
                self.flush_delta(&mut events, false)?;
            }
            break;
        }
        Ok(events)
    }

    /// Finish the stream, flushing any remaining prose or payload.
    pub fn finish(&mut self) -> Result<Vec<StreamEvent>, ExpressError> {
        let mut events = Vec::new();
        if self.in_block {
            let rest = std::mem::take(&mut self.buffer);
            if let Some(close) = find_close_tag(&rest) {
                self.block_text.push_str(&rest[..close]);
            } else {
                self.block_text.push_str(&rest);
            }
            self.flush_delta(&mut events, true)?;
            self.in_block = false;
        } else {
            let rest = std::mem::take(&mut self.buffer);
            self.emit_text(&mut events, &rest);
        }
        Ok(events)
    }

    fn flush_delta(
        &mut self,
        events: &mut Vec<StreamEvent>,
        final_flush: bool,
    ) -> Result<(), ExpressError> {
        if self.block_text.trim().is_empty() {
            return Ok(());
        }
        let program: Program = parse(&self.block_text)?;
        let mut options = self.options.clone();
        options.update = Some(self.surface_created);
        let compiled = compile(&program, &self.catalogs, self.macros.as_ref(), &options)?;

        let has_root = program.has_root();
        let explicit_update = program.updates_surface();
        let initial_update_allowed = self.surface_created
            || explicit_update
            || (final_flush
                && !has_root
                && !program.has_component_assignment(|name| {
                    self.catalogs.has_component(name)
                        || self
                            .macros
                            .as_ref()
                            .is_some_and(|macros| macros.has_macro(name))
                }));

        let mut new_messages = Vec::new();
        let mut saw_create = false;
        let mut tail_index = 0usize;
        for message in &compiled.messages {
            if let Some(create) = &message.create_surface {
                saw_create = true;
                let components = create.components.clone().unwrap_or_default();
                new_messages.push(message.clone());
                for component in components {
                    if let Some(id) = component.get("id").and_then(Value::as_str) {
                        self.emitted_components.insert(id.to_string());
                    }
                }
                if let Some(data) = &create.data_model {
                    collect_data_paths("", data, &mut self.emitted_data_paths);
                }
            } else if let Some(update) = &message.update_components {
                if initial_update_allowed {
                    let fresh: Vec<Value> = if self.surface_created {
                        update
                            .components
                            .iter()
                            .filter(|component| {
                                component
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .map_or(true, |id| !self.emitted_components.contains(id))
                            })
                            .cloned()
                            .collect()
                    } else {
                        update.components.clone()
                    };
                    if !fresh.is_empty() {
                        for component in &fresh {
                            if let Some(id) = component.get("id").and_then(Value::as_str) {
                                self.emitted_components.insert(id.to_string());
                            }
                        }
                        let mut clone = message.clone();
                        if let Some(update) = clone.update_components.as_mut() {
                            update.components = fresh;
                        }
                        new_messages.push(clone);
                    }
                }
            } else if let Some(update) = &message.update_data_model {
                if initial_update_allowed {
                    let path = update.path.clone().unwrap_or_else(|| "/".to_string());
                    if self.emitted_data_paths.get(&path) != Some(&update.value) {
                        self.emitted_data_paths.insert(path, update.value.clone());
                        new_messages.push(message.clone());
                    }
                }
            } else if (message.delete_surface.is_some() || message.call_renderer_function.is_some())
                && (initial_update_allowed || self.surface_created)
            {
                tail_index += 1;
                if tail_index > self.emitted_tails {
                    new_messages.push(message.clone());
                }
            }
        }

        if saw_create || initial_update_allowed {
            self.surface_created = true;
        }
        self.emitted_tails = self.emitted_tails.max(tail_index);
        if !new_messages.is_empty() {
            events.push(StreamEvent::Messages(new_messages));
        }
        Ok(())
    }

    fn emit_text(&self, events: &mut Vec<StreamEvent>, text: &str) {
        if !text.is_empty() {
            events.push(StreamEvent::Text(text.to_string()));
        }
    }

    fn take_complete_statements(&mut self) -> Vec<String> {
        let mut statements = Vec::new();
        let mut start = 0usize;
        let mut depth = 0i32;
        let mut chars = self.buffer.char_indices().peekable();
        let mut in_string = false;
        let mut raw_string = false;
        let mut triple = false;
        let mut in_line_comment = false;
        let mut in_block_comment = false;
        let mut quote = '\0';
        let mut previous = '\0';

        while let Some((index, character)) = chars.next() {
            if in_line_comment {
                if character == '\n' {
                    in_line_comment = false;
                    if depth == 0 {
                        statements.push(self.buffer[start..=index].to_string());
                        start = index + character.len_utf8();
                    }
                }
                continue;
            }
            if in_block_comment {
                if previous == '*' && character == '/' {
                    in_block_comment = false;
                }
                previous = character;
                continue;
            }
            if in_string {
                if triple {
                    if character == '"' && chars.peek().map(|(_, next)| *next) == Some('"') {
                        chars.next();
                        if chars.peek().map(|(_, next)| *next) == Some('"') {
                            chars.next();
                            in_string = false;
                            triple = false;
                        }
                    }
                } else if !raw_string && character == '\\' {
                    chars.next();
                } else if character == quote {
                    in_string = false;
                }
                previous = character;
                continue;
            }
            match character {
                'r' if chars.peek().is_some_and(|(_, next)| *next == '"') => {
                    chars.next();
                    in_string = true;
                    raw_string = true;
                    quote = '"';
                }
                '"' if chars.peek().map(|(_, next)| *next) == Some('"') => {
                    chars.next();
                    if chars.peek().map(|(_, next)| *next) == Some('"') {
                        chars.next();
                        in_string = true;
                        triple = true;
                        raw_string = false;
                        quote = '"';
                    }
                }
                '"' | '\'' => {
                    in_string = true;
                    triple = false;
                    raw_string = false;
                    quote = character;
                }
                '#' => in_line_comment = true,
                '-' if previous == '-' => in_line_comment = true,
                '/' => {
                    if let Some((_, '/')) = chars.peek().copied() {
                        chars.next();
                        in_line_comment = true;
                    } else if let Some((_, '*')) = chars.peek().copied() {
                        chars.next();
                        in_block_comment = true;
                    }
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = (depth - 1).max(0),
                '\n' | ';' if depth == 0 => {
                    statements.push(self.buffer[start..=index].to_string());
                    start = index + character.len_utf8();
                }
                _ => {}
            }
            previous = character;
        }

        self.buffer.drain(..start);
        statements
    }
}

/// Find `</a2ui>` outside strings and comments.
fn find_close_tag(text: &str) -> Option<usize> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut index = 0usize;
    let mut in_string = false;
    let mut raw_string = false;
    let mut triple = false;
    let mut quote = '\0';
    let mut line_comment = false;
    let mut block_comment = false;
    let mut previous = '\0';

    while index < chars.len() {
        let (offset, character) = chars[index];
        if line_comment {
            if text[offset..].starts_with(CLOSE) {
                return Some(offset);
            }
            if character == '\n' {
                line_comment = false;
            }
            index += 1;
            continue;
        }
        if block_comment {
            if previous == '*' && character == '/' {
                block_comment = false;
            }
            previous = character;
            index += 1;
            continue;
        }
        if in_string {
            if triple {
                if character == '"'
                    && chars.get(index + 1).map(|(_, c)| *c) == Some('"')
                    && chars.get(index + 2).map(|(_, c)| *c) == Some('"')
                {
                    in_string = false;
                    triple = false;
                    index += 3;
                    continue;
                }
            } else if !raw_string && character == '\\' {
                index += 2;
                previous = '\0';
                continue;
            } else if character == quote {
                in_string = false;
            }
            previous = character;
            index += 1;
            continue;
        }

        if text[offset..].starts_with(CLOSE) {
            return Some(offset);
        }
        match character {
            '"' => {
                in_string = true;
                quote = '"';
                triple = chars.get(index + 1).map(|(_, c)| *c) == Some('"')
                    && chars.get(index + 2).map(|(_, c)| *c) == Some('"');
                raw_string = index > 0 && chars[index - 1].1 == 'r';
                index += 1;
                continue;
            }
            '\'' => {
                in_string = true;
                quote = '\'';
                raw_string = false;
                triple = false;
                index += 1;
                continue;
            }
            '#' => line_comment = true,
            '-' if previous == '-' => line_comment = true,
            '/' => {
                if chars.get(index + 1).map(|(_, c)| *c) == Some('/') {
                    line_comment = true;
                    index += 2;
                    previous = '\0';
                    continue;
                }
                if chars.get(index + 1).map(|(_, c)| *c) == Some('*') {
                    block_comment = true;
                    index += 2;
                    previous = '\0';
                    continue;
                }
            }
            _ => {}
        }
        previous = character;
        index += 1;
    }
    None
}

fn collect_data_paths(
    prefix: &str,
    value: &Value,
    paths: &mut std::collections::HashMap<String, Value>,
) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, value) in map {
                collect_data_paths(&format!("{prefix}/{key}"), value, paths);
            }
        }
        _ => {
            paths.insert(
                if prefix.is_empty() {
                    "/".to_string()
                } else {
                    prefix.to_string()
                },
                value.clone(),
            );
        }
    }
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

    #[test]
    fn stream_splits_prose_and_payload() {
        let mut stream = ExpressStream::new(catalogs(), None, CompileOptions::default());
        let mut events = stream.feed("Hello <a2ui>root = Text(\"Hi\")").unwrap();
        events.extend(stream.feed("</a2ui> Bye").unwrap());
        events.extend(stream.finish().unwrap());
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::Text(text) if text.contains("Hello"))));
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::Messages(messages) if messages.len() == 1)));
    }
}
