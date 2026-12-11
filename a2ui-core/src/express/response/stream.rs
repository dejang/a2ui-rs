use serde_json::Value;

use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;

use super::super::ast::Program;
use super::super::catalog::CatalogSet;
use super::super::compile::CompileOptions;
use super::super::error::ExpressError;
use super::super::macros::MacroRegistry;
use super::super::parser::parse;
use super::SentinelTags;

#[derive(Debug, Clone)]
pub enum StreamEvent {
    Text(String),
    Messages(Vec<AgentToRendererMessage>),
}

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
    tags: SentinelTags,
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
            tags: SentinelTags::default(),
        }
    }

    pub fn with_tags(mut self, tags: SentinelTags) -> Self {
        self.tags = tags;
        self
    }

    pub fn feed(&mut self, chunk: &str) -> Result<Vec<StreamEvent>, ExpressError> {
        self.buffer.push_str(chunk);
        let mut events = Vec::new();
        loop {
            if !self.in_block {
                if let Some((open, open_end)) = self.tags.find_open(&self.buffer) {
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
                let hold = self.tags.hold_back_len();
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

            if let Some(close) = self.tags.find_close(&self.buffer) {
                let rest = self.buffer[..close].to_string();
                self.buffer.drain(..close + self.tags.close_len());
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

    pub fn finish(&mut self) -> Result<Vec<StreamEvent>, ExpressError> {
        let mut events = Vec::new();
        if self.in_block {
            let rest = std::mem::take(&mut self.buffer);
            if let Some(close) = self.tags.find_close(&rest) {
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
        let compiled = options.compile(&program, &self.catalogs, self.macros.as_ref())?;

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
        for mut message in compiled.messages {
            if let Some(create) = &message.create_surface {
                saw_create = true;
                if let Some(components) = &create.components {
                    for component in components {
                        if let Some(id) = component.get("id").and_then(Value::as_str) {
                            self.emitted_components.insert(id.to_string());
                        }
                    }
                }
                if let Some(data) = &create.data_model {
                    collect_data_paths("", data, &mut self.emitted_data_paths);
                }
                new_messages.push(message);
            } else if let Some(update) = message.update_components.as_mut() {
                if initial_update_allowed {
                    if self.surface_created {
                        update.components.retain(|component| {
                            component
                                .get("id")
                                .and_then(Value::as_str)
                                .map_or(true, |id| !self.emitted_components.contains(id))
                        });
                    }
                    if !update.components.is_empty() {
                        for component in &update.components {
                            if let Some(id) = component.get("id").and_then(Value::as_str) {
                                self.emitted_components.insert(id.to_string());
                            }
                        }
                        new_messages.push(message);
                    }
                }
            } else if let Some(update) = &message.update_data_model {
                if initial_update_allowed {
                    let path = update.path.as_deref().unwrap_or("/");
                    if self.emitted_data_paths.get(path) != Some(&update.value) {
                        self.emitted_data_paths
                            .insert(path.to_string(), update.value.clone());
                        new_messages.push(message);
                    }
                }
            } else if (message.delete_surface.is_some() || message.call_renderer_function.is_some())
                && (initial_update_allowed || self.surface_created)
            {
                tail_index += 1;
                if tail_index > self.emitted_tails {
                    new_messages.push(message);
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

    #[test]
    fn stream_splits_prose_and_payload() {
        let catalogs = CatalogSet::from_json([json!({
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
        .unwrap();
        let mut stream = ExpressStream::new(catalogs, None, CompileOptions::default());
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
