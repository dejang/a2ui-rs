//! Write stable A2UI messages back into Express notation.
//!
//! Decompilation is the inverse of compilation and is used to author prompt
//! examples in the notation the model is asked to produce.

use std::collections::HashMap;

use serde_json::Value;

use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;

use super::catalog::CatalogSet;
use super::error::ExpressError;

/// Decompile a sequence of messages into one Express block (without sentinels).
pub fn decompile(
    messages: &[AgentToRendererMessage],
    catalogs: &CatalogSet,
) -> Result<String, ExpressError> {
    let mut lines = Vec::new();
    for message in messages {
        if let Some(create) = &message.create_surface {
            let names = var_names(create.components.as_deref().unwrap_or_default());
            if create.surface_id.as_str() != "default_surface" {
                lines.push(format!("surface({})", quote(create.surface_id.as_str())));
            }
            for component in create.components.as_deref().unwrap_or_default() {
                lines.push(component_line(component, catalogs, &names)?);
            }
            if let Some(data_model) = &create.data_model {
                flatten_data_model("", data_model, &mut lines);
            }
        } else if let Some(update) = &message.update_components {
            let names = var_names(&update.components);
            for component in &update.components {
                lines.push(component_line(component, catalogs, &names)?);
            }
        } else if let Some(update) = &message.update_data_model {
            let path = update.path.as_deref().unwrap_or("/");
            let path = if path == "/" {
                String::new()
            } else {
                path.to_string()
            };
            flatten_data_model(&path, &update.value, &mut lines);
        } else if let Some(delete) = &message.delete_surface {
            lines.push(format!(
                "deleteSurface({})",
                quote(delete.surface_id.as_str())
            ));
        } else if let Some(call) = &message.call_renderer_function {
            let mut line = format!("{}(", call.call_function.call);
            let empty = HashMap::new();
            if let Some(args) = call.call_function.args.as_ref().and_then(Value::as_object) {
                for (index, (key, value)) in args.iter().enumerate() {
                    if index > 0 {
                        line.push_str(", ");
                    }
                    line.push_str(key);
                    line.push('=');
                    line.push_str(&value_expr(value, &empty));
                }
            }
            line.push(')');
            lines.push(line);
        }
    }
    Ok(lines.join("\n"))
}

fn var_names(components: &[Value]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut used = std::collections::HashSet::new();
    for (index, component) in components.iter().enumerate() {
        let id = component
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("root");
        let mut name = if id == "root" {
            "root".to_string()
        } else if is_ident(id) {
            id.to_string()
        } else {
            format!("v_{index}")
        };
        while !used.insert(name.clone()) {
            name.push('_');
        }
        names.insert(id.to_string(), name);
    }
    names
}

fn component_line(
    component: &Value,
    catalogs: &CatalogSet,
    names: &HashMap<String, String>,
) -> Result<String, ExpressError> {
    let id = component
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("root");
    let name = names.get(id).cloned().unwrap_or_else(|| id.to_string());
    let component_type = component
        .get("component")
        .and_then(Value::as_str)
        .ok_or_else(|| ExpressError::validation("component has no \"component\" field"))?;
    let definition = catalogs.component(component_type, None).ok();

    let mut args = Vec::new();
    if let Some(definition) = definition {
        for property in &definition.properties {
            if let Some(value) = component.get(&property.name) {
                args.push(format!("{}={}", property.name, value_expr(value, names)));
            }
        }
    } else if let Some(map) = component.as_object() {
        for (key, value) in map {
            if key == "id" || key == "component" || key.starts_with('@') {
                continue;
            }
            args.push(format!("{key}={}", value_expr(value, names)));
        }
    }

    Ok(format!("{name} = {component_type}({})", args.join(", ")))
}

fn value_expr(value: &Value, names: &HashMap<String, String>) -> String {
    match value {
        Value::String(value) => names.get(value).cloned().unwrap_or_else(|| quote(value)),
        Value::Number(number) => number.to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Null => "null".to_string(),
        Value::Array(items) => {
            let mut out = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&value_expr(item, names));
            }
            out.push(']');
            out
        }
        Value::Object(map) => {
            if let Some(path) = map.get("@path").and_then(Value::as_str) {
                return format!(
                    "${}",
                    if path == "/" {
                        String::new()
                    } else {
                        path.to_string()
                    }
                );
            }
            if let Some(call) = map.get("@call").and_then(Value::as_str) {
                let mut out = format!("{call}(");
                if let Some(args) = map.get("args").and_then(Value::as_object) {
                    for (index, (key, value)) in args.iter().enumerate() {
                        if index > 0 {
                            out.push_str(", ");
                        }
                        out.push_str(key);
                        out.push('=');
                        out.push_str(&value_expr(value, names));
                    }
                }
                out.push(')');
                return out;
            }
            if let Some(event) = map.get("event") {
                let name = event
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let context = event.get("context").filter(|context| !context.is_null());
                return match context {
                    Some(context) => {
                        format!("Event({}, {})", quote(name), value_expr(context, names))
                    }
                    None => format!("Event({})", quote(name)),
                };
            }
            if let (Some(component_id), Some(path)) = (
                map.get("componentId").and_then(Value::as_str),
                map.get("path").and_then(Value::as_str),
            ) {
                return format!(
                    "_template({}, {})",
                    quote(path),
                    names
                        .get(component_id)
                        .cloned()
                        .unwrap_or_else(|| component_id.to_string())
                );
            }
            let mut out = String::from("{");
            for (index, (key, value)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                if is_ident(key) {
                    out.push_str(key);
                } else {
                    out.push_str(&quote(key));
                }
                out.push_str(": ");
                out.push_str(&value_expr(value, names));
            }
            out.push('}');
            out
        }
    }
}

fn flatten_data_model(prefix: &str, value: &Value, lines: &mut Vec<String>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, value) in map {
                let path = format!("{prefix}/{key}");
                flatten_data_model(&path, value, lines);
            }
        }
        value => {
            let path = if prefix.is_empty() {
                "/".to_string()
            } else {
                prefix.to_string()
            };
            lines.push(format!(
                "${} = {}",
                path,
                value_expr(value, &HashMap::new())
            ));
        }
    }
}

fn quote(value: &str) -> String {
    let mut output = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            character => output.push(character),
        }
    }
    output.push('"');
    output
}

fn is_ident(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first == '_' || first.is_alphabetic() => {}
        _ => return false,
    }
    chars.all(|character| character == '_' || character.is_alphanumeric())
}
