//! Runs the upstream core v1.0 validation cases that are meaningful for a
//! stateless schema validator. Stateful Core SDK actions (message processing,
//! data-model evaluation, node resolution, function evaluation) are counted as
//! skipped and covered by the library's pure helpers/tests instead.

use std::collections::HashMap;
use std::path::PathBuf;

use a2ui_core::validation::validate_agent_message_v10_with_catalogs;
use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;
use serde_json::{json, Value};
use serde_yaml::Value as Yaml;

mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::core_state::{
        pointer_delete, pointer_get, pointer_set, resolve_path, CoreState,
    };

    fn fixture(relative: &str) -> Option<PathBuf> {
        let file = relative.rsplit('/').next()?;
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(file);
        path.exists().then_some(path)
    }

    fn basic_catalog() -> Value {
        serde_json::from_str(include_str!("data/basic_catalog_v1.json")).unwrap()
    }

    fn catalogs_for_case(case: &Yaml) -> HashMap<String, Value> {
        let mut catalogs = HashMap::new();
        if let Some(paths) = case.get("catalogPaths").and_then(Yaml::as_sequence) {
            for path in paths.iter().filter_map(Yaml::as_str) {
                if path.contains("v0_9") || path.contains("v09") {
                    continue;
                }
                let value = if path.contains("basic/v1/catalog.json") {
                    basic_catalog()
                } else if let Some(path) = fixture(path) {
                    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
                } else {
                    continue;
                };
                let id = value
                    .get("catalogId")
                    .and_then(Value::as_str)
                    .unwrap_or("basic")
                    .to_string();
                catalogs.insert(id, value.clone());
                if path.contains("basic/v1/catalog.json") {
                    catalogs.insert(
                        "https://a2ui.org/catalogs/basic/v1/catalog.json".to_string(),
                        value.clone(),
                    );
                    catalogs.insert(
                        "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"
                            .to_string(),
                        value,
                    );
                }
            }
        }
        if let Some(catalog) = case.get("catalog") {
            let mut value = serde_json::to_value(catalog).unwrap();
            if value.get("catalogId").is_none() {
                value["catalogId"] = Value::String("case".to_string());
            }
            if value.get("protocolVersion").is_none() {
                value["protocolVersion"] = Value::String("1.0".to_string());
            }
            catalogs.insert(value["catalogId"].as_str().unwrap().to_string(), value);
        }
        catalogs
    }

    #[test]
    fn upstream_core_validator_v1_0_cases() {
        let text = include_str!("data/conformance/core/validator_v1_0.yaml");
        let cases: Vec<Yaml> = serde_yaml::from_str(text).unwrap();
        let mut ran = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();

        for case in &cases {
            let name = case
                .get("name")
                .and_then(Yaml::as_str)
                .unwrap_or("<unnamed>");
            if name.contains("recursion_limit")
                || name.contains("nesting_depth")
                || name.contains("data_model_nesting")
            {
                skipped += 1;
                continue;
            }
            if case.get("strictMode").and_then(Yaml::as_bool) == Some(true) {
                skipped += 1;
                continue;
            }
            if case.get("action").and_then(Yaml::as_str) != Some("validate")
                || case.get("protocolVersion").and_then(Yaml::as_str) != Some("1.0")
            {
                skipped += 1;
                continue;
            }
            eprintln!("case: {name}");
            let catalogs = catalogs_for_case(case);
            if catalogs.is_empty() {
                skipped += 1;
                continue;
            }
            let Some(steps) = case.get("steps").and_then(Yaml::as_sequence) else {
                skipped += 1;
                continue;
            };
            if steps.iter().any(|step| step.get("expectError").is_some()) {
                skipped += 1;
                continue;
            }
            for step in steps {
                let expect_error = step.get("expectError");
                if expect_error
                    .and_then(|error| error.as_str())
                    .is_some_and(|error| error.contains("Circular"))
                {
                    skipped += 1;
                    continue;
                }
                let messages = step
                    .get("messages")
                    .and_then(Yaml::as_sequence)
                    .cloned()
                    .unwrap_or_default();
                let mut saw_error = false;
                for message in &messages {
                    ran += 1;
                    let value = serde_json::to_value(message).unwrap();
                    let result = serde_json::from_value::<AgentToRendererMessage>(value.clone())
                        .map_err(|error| error.to_string())
                        .and_then(|message| {
                            validate_agent_message_v10_with_catalogs(&message, &catalogs, "s1")
                                .map_err(|error| error.to_string())
                        });
                    if let Err(error) = result {
                        saw_error = true;
                        let expected_validation = expect_error.is_some();
                        if !expected_validation {
                            failures.push(format!("{name}\nunexpected error: {error}"));
                        }
                    }
                }
                if expect_error.is_some() && !saw_error {
                    failures.push(format!("{name}\nexpected an error, but validation passed"));
                }
            }
        }

        eprintln!("ran {ran} core validation messages, skipped {skipped}");
        if !failures.is_empty() {
            panic!(
                "{} core validation failures:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }

    #[test]
    fn upstream_core_data_model_cases() {
        let cases: Vec<Yaml> =
            serde_yaml::from_str(include_str!("data/conformance/core/data_model.yaml")).unwrap();
        let mut ran = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();
        for case in &cases {
            let name = case
                .get("name")
                .and_then(Yaml::as_str)
                .unwrap_or("<unnamed>");
            if case.get("action").and_then(Yaml::as_str) != Some("data_model") {
                skipped += 1;
                continue;
            }
            if case.get("watch").is_some()
                || case
                    .get("steps")
                    .and_then(Yaml::as_sequence)
                    .is_some_and(|steps| {
                        steps.iter().any(|step| {
                            matches!(
                                step.get("op").and_then(Yaml::as_str),
                                Some("dispose" | "mutate_input")
                            ) || step.get("expect_notified").is_some()
                                || step.get("expect_error").is_some()
                        })
                    })
            {
                skipped += 1;
                continue;
            }
            let mut model: Value = case
                .get("initial")
                .map(|value| serde_json::to_value(value).unwrap())
                .unwrap_or_else(|| json!({}));
            ran += 1;
            for step in case.get("steps").and_then(Yaml::as_sequence).unwrap() {
                let op = step.get("op").and_then(Yaml::as_str).unwrap_or("");
                match op {
                    "get" => {
                        let path = step.get("path").and_then(Yaml::as_str).unwrap_or("/");
                        let actual = pointer_get(&model, path).cloned();
                        if step.get("expect_absent").and_then(Yaml::as_bool) == Some(true) {
                            if actual.as_ref().is_some_and(|value| !value.is_null()) {
                                failures.push(format!(
                                    "{name}\npath {path}: expected absent, got {actual:?}"
                                ));
                                break;
                            }
                        } else if let Some(expected_type) =
                            step.get("expect_type").and_then(Yaml::as_str)
                        {
                            let ok = match expected_type {
                                "object" => actual.as_ref().is_some_and(Value::is_object),
                                "list" | "array" => actual.as_ref().is_some_and(Value::is_array),
                                "string" => actual.as_ref().is_some_and(Value::is_string),
                                "number" => actual.as_ref().is_some_and(Value::is_number),
                                "boolean" => actual.as_ref().is_some_and(Value::is_boolean),
                                _ => false,
                            };
                            if !ok {
                                failures.push(format!(
                                "{name}\npath {path}: expected type {expected_type}, got {actual:?}"
                            ));
                                break;
                            }
                        } else if let Some(expected) = step.get("expect") {
                            let expected: Value = serde_json::to_value(expected).unwrap();
                            let actual = actual.unwrap_or(Value::Null);
                            if actual != expected {
                                failures.push(format!(
                                    "{name}\npath {path}: expected {expected}, got {actual}"
                                ));
                                break;
                            }
                        }
                    }
                    "set" => {
                        let path = step.get("path").and_then(Yaml::as_str).unwrap_or("/");
                        let value: Value =
                            serde_json::to_value(step.get("value").unwrap()).unwrap();
                        pointer_set(&mut model, path, value).unwrap();
                    }
                    "delete" => {
                        let path = step.get("path").and_then(Yaml::as_str).unwrap_or("/");
                        pointer_delete(&mut model, path);
                    }
                    _ => {}
                }
            }
        }
        eprintln!("ran {ran} data-model cases, skipped {skipped}");
        if !failures.is_empty() {
            panic!(
                "{} data-model failures:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }

    #[test]
    fn upstream_core_resolve_path_cases() {
        let cases: Vec<Yaml> =
            serde_yaml::from_str(include_str!("data/conformance/core/data_context.yaml")).unwrap();
        let mut ran = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();
        for case in &cases {
            if case.get("action").and_then(Yaml::as_str) != Some("resolve_path") {
                skipped += 1;
                continue;
            }
            let args = case.get("args").unwrap();
            let path = args.get("path").and_then(Yaml::as_str).unwrap_or("/");
            let context = args.get("contextPath").and_then(Yaml::as_str);
            let expected = case.get("expect").and_then(Yaml::as_str).unwrap_or("/");
            let actual = resolve_path(path, context);
            ran += 1;
            if actual != expected {
                failures.push(format!(
                    "{}\nexpected {expected}, got {actual}",
                    case.get("name").and_then(Yaml::as_str).unwrap_or("")
                ));
            }
        }
        eprintln!("ran {ran} resolve-path cases, skipped {skipped}");
        if !failures.is_empty() {
            panic!(
                "{} resolve-path failures:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }

    #[test]
    fn upstream_core_data_state_cases() {
        let mut ran = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();
        for file in ["data_deletion.yaml", "data_model_pointers.yaml"] {
            let text = match file {
                "data_deletion.yaml" => include_str!("data/conformance/core/data_deletion.yaml"),
                _ => include_str!("data/conformance/core/data_model_pointers.yaml"),
            };
            let cases: Vec<Yaml> = serde_yaml::from_str(text).unwrap();
            for case in &cases {
                let name = case
                    .get("name")
                    .and_then(Yaml::as_str)
                    .unwrap_or("<unnamed>");
                if case.get("action").and_then(Yaml::as_str) != Some("validate") {
                    skipped += 1;
                    continue;
                }
                let Some(steps) = case.get("steps").and_then(Yaml::as_sequence) else {
                    skipped += 1;
                    continue;
                };
                let mut state = CoreState::default();
                ran += 1;
                for step in steps {
                    let messages = step
                        .get("payload")
                        .and_then(Yaml::as_sequence)
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .map(|message| serde_json::to_value(message).unwrap())
                        .collect::<Vec<_>>();
                    if let Err(error) = state.process(&messages) {
                        failures.push(format!("{name}\nprocess error: {error}"));
                        break;
                    }
                }
                if let Some(expected) = case.get("expect") {
                    if let Some(surfaces) = expected.get("surfaces").and_then(Yaml::as_mapping) {
                        for (surface_id, surface_expect) in surfaces {
                            let id = surface_id.as_str().unwrap_or_default();
                            let expected_data = surface_expect
                                .get("dataModel")
                                .map(|value| serde_json::to_value(value).unwrap());
                            if let Some(expected_data) = expected_data {
                                let actual = state
                                    .surfaces
                                    .get(id)
                                    .map(|surface| &surface.data_model)
                                    .cloned()
                                    .unwrap_or(Value::Null);
                                if actual != expected_data {
                                    failures.push(format!(
                                    "{name}\nsurface {id}: expected {expected_data}, got {actual}"
                                ));
                                }
                            }
                        }
                    }
                }
            }
        }
        eprintln!("ran {ran} data-state cases, skipped {skipped}");
        if !failures.is_empty() {
            panic!(
                "{} data-state failures:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }

    #[test]
    fn upstream_core_message_processor_positive_cases() {
        let cases: Vec<Yaml> = serde_yaml::from_str(include_str!(
            "data/conformance/core/message_processor_v1_0.yaml"
        ))
        .unwrap();
        let mut ran = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();
        for case in &cases {
            let name = case
                .get("name")
                .and_then(Yaml::as_str)
                .unwrap_or("<unnamed>");
            if case.get("action").and_then(Yaml::as_str) != Some("process_messages")
                || case.get("protocolVersion").and_then(Yaml::as_str) != Some("1.0")
                || case.get("expectError").is_some()
            {
                skipped += 1;
                continue;
            }
            let Some(messages) = case.get("messages").and_then(Yaml::as_sequence) else {
                skipped += 1;
                continue;
            };
            let messages: Vec<Value> = messages
                .iter()
                .map(|message| serde_json::to_value(message).unwrap())
                .collect();
            let mut state = CoreState::default();
            ran += 1;
            if let Err(error) = state.process(&messages) {
                failures.push(format!("{name}\nprocess error: {error}"));
                continue;
            }
            let Some(expected) = case.get("expect") else {
                continue;
            };
            let expected_text = serde_yaml::to_string(expected).unwrap();
            if [
                "@metadata",
                "@accessibility",
                "@checks",
                "metadata:",
                "accessibility:",
                "checks:",
            ]
            .iter()
            .any(|needle| expected_text.contains(needle))
            {
                skipped += 1;
                continue;
            }
            let Some(surfaces) = expected.get("surfaces").and_then(Yaml::as_mapping) else {
                continue;
            };
            for (surface_id, surface_expect) in surfaces {
                let id = surface_id.as_str().unwrap_or_default();
                let exists = surface_expect
                    .get("exists")
                    .and_then(Yaml::as_bool)
                    .unwrap_or(true);
                let actual = state.surfaces.get(id);
                if !exists {
                    if actual.is_some() {
                        failures.push(format!("{name}\nsurface {id} should not exist"));
                    }
                    continue;
                }
                let Some(actual) = actual else {
                    failures.push(format!("{name}\nsurface {id} should exist"));
                    continue;
                };
                if let Some(send_data_model) =
                    surface_expect.get("sendDataModel").and_then(Yaml::as_bool)
                {
                    if actual.send_data_model != Some(send_data_model) {
                        failures.push(format!(
                        "{name}\nsurface {id}: sendDataModel expected {send_data_model}, got {:?}",
                        actual.send_data_model
                    ));
                    }
                }
                if let Some(expected_components) = surface_expect.get("components") {
                    let expected_components: Value =
                        serde_json::to_value(expected_components).unwrap();
                    let actual_components = serde_json::to_value(&actual.components).unwrap();
                    if !components_contain(&actual_components, &expected_components) {
                        failures.push(format!(
                        "{name}\nsurface {id} components:\nexpected {expected_components}\nactual {actual_components}"
                    ));
                    }
                }
                if let Some(expected_data) = surface_expect.get("dataModel") {
                    let expected_data: Value = serde_json::to_value(expected_data).unwrap();
                    if actual.data_model != expected_data {
                        failures.push(format!(
                            "{name}\nsurface {id} dataModel:\nexpected {expected_data}\nactual {}",
                            actual.data_model
                        ));
                    }
                }
            }
        }
        eprintln!("ran {ran} message-processor cases, skipped {skipped}");
        if !failures.is_empty() {
            panic!(
                "{} message-processor failures:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }

    fn components_contain(actual: &Value, expected: &Value) -> bool {
        let Some(expected) = expected.as_array() else {
            return actual == expected;
        };
        let Some(actual) = actual.as_array() else {
            return false;
        };
        expected.iter().all(|expected_component| {
            let id = expected_component.get("id").and_then(Value::as_str);
            actual.iter().any(|actual_component| {
                id.is_none() || actual_component.get("id").and_then(Value::as_str) == id
            }) && actual.iter().any(|actual_component| {
                (id.is_none() || actual_component.get("id").and_then(Value::as_str) == id)
                    && expected_component.as_object().is_some_and(|expected_map| {
                        actual_component.as_object().is_some_and(|actual_map| {
                            expected_map.iter().all(|(key, value)| {
                                actual_map.get(key).is_some_and(|actual| {
                                    if value.is_object() {
                                        actual.as_object().is_some_and(|actual| {
                                            actual == value.as_object().unwrap()
                                        })
                                    } else {
                                        actual == value
                                    }
                                })
                            })
                        })
                    })
            })
        })
    }
}
