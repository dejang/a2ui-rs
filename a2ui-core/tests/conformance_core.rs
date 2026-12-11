//! Runs the upstream core v1.0 validation cases that are meaningful for a
//! stateless schema validator. Stateful Core SDK actions (message processing,
//! data-model evaluation, node resolution, function evaluation) are counted as
//! skipped and covered by the library's pure helpers/tests instead.

use serde_json::{json, Value};
use serde_yaml::Value as Yaml;

mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::core_state::{
        pointer_delete, pointer_get, pointer_set, resolve_path, CoreState,
    };
    use crate::support::validator_v10::V10ValidatorRunner;

    #[test]
    fn upstream_core_validator_v1_0_cases() {
        let text = include_str!("data/conformance/core/validator_v1_0.yaml");
        let cases: Vec<Yaml> = serde_yaml::from_str(text).unwrap();
        let mut ran_cases = 0usize;
        let mut ran_messages = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();

        let base_registry = a2ui_validation::StableSchemaRegistry::new();
        let basic_catalog: Value =
            serde_json::from_str(include_str!("data/basic_catalog_v1.json")).unwrap();
        let basic_registry = base_registry.clone().with_catalog(basic_catalog).unwrap();

        for case in &cases {
            let name = case
                .get("name")
                .and_then(Yaml::as_str)
                .unwrap_or("<unnamed>");
            if case.get("strictMode").and_then(Yaml::as_bool) == Some(true)
                || case.get("action").and_then(Yaml::as_str) != Some("validate")
                || case.get("protocolVersion").and_then(Yaml::as_str) != Some("1.0")
            {
                skipped += 1;
                continue;
            }
            let Some(steps) = case.get("steps").and_then(Yaml::as_sequence) else {
                skipped += 1;
                continue;
            };
            eprintln!("case: {name}");
            ran_cases += 1;
            let mut runner = V10ValidatorRunner::from_case_with_base(
                case,
                &base_registry,
                Some(&basic_registry),
            );
            for step in steps {
                match runner.run_step(name, step, None) {
                    Ok(count) => ran_messages += count,
                    Err(failure) => failures.push(failure),
                }
            }
        }

        eprintln!(
            "ran {ran_cases} core validation cases ({ran_messages} messages), skipped {skipped}"
        );
        assert_eq!(
            ran_cases, 16,
            "expected all 16 non-strict v1.0 cases to run"
        );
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
        let mut step_messages = Vec::new();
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
                    step_messages.clear();
                    if let Some(payload) = step.get("payload").and_then(Yaml::as_sequence) {
                        step_messages.extend(
                            payload
                                .iter()
                                .map(|message| serde_json::to_value(message).unwrap()),
                        );
                    }
                    if let Err(error) = state.process(&step_messages) {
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
        let mut case_messages = Vec::new();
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
            case_messages.clear();
            case_messages.extend(
                messages
                    .iter()
                    .map(|message| serde_json::to_value(message).unwrap()),
            );
            let mut state = CoreState::default();
            ran += 1;
            if let Err(error) = state.process(&case_messages) {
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
                    if !actual.components_contain(&expected_components) {
                        let actual_components = serde_json::to_value(&actual.components).unwrap();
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

    fn run_v10_suite(
        suite_name: &str,
        text: &str,
        expected_cases: usize,
        filter: impl Fn(&Yaml) -> bool,
    ) {
        let cases: Vec<Yaml> = serde_yaml::from_str(text).unwrap();
        let base_registry = a2ui_validation::StableSchemaRegistry::new();
        let basic_catalog: Value =
            serde_json::from_str(include_str!("data/basic_catalog_v1.json")).unwrap();
        let basic_registry = base_registry.clone().with_catalog(basic_catalog).unwrap();

        let mut ran_cases = 0usize;
        let mut failures = Vec::new();
        for case in &cases {
            if !filter(case) {
                continue;
            }
            let name = case
                .get("name")
                .and_then(Yaml::as_str)
                .unwrap_or("<unnamed>");
            ran_cases += 1;
            let mut runner = V10ValidatorRunner::from_case_with_base(
                case,
                &base_registry,
                Some(&basic_registry),
            );
            if let Some(steps) = case.get("steps").and_then(Yaml::as_sequence) {
                let fallback = (steps.len() == 1)
                    .then(|| case.get("expectError"))
                    .flatten();
                for step in steps {
                    if let Err(failure) = runner.run_step(name, step, fallback) {
                        failures.push(failure);
                    }
                }
            } else if let Some(payload) = case.get("payload").and_then(Yaml::as_sequence) {
                if let Err(failure) = runner.run_payload(name, payload, case.get("expectError")) {
                    failures.push(failure);
                }
            } else {
                failures.push(format!("{name}\ncase has neither steps nor payload"));
            }
        }
        assert_eq!(
            ran_cases, expected_cases,
            "{suite_name}: expected {expected_cases} cases to run, ran {ran_cases}"
        );
        if !failures.is_empty() {
            panic!(
                "{suite_name}: {} failures:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }

    #[test]
    fn upstream_core_common_types_v1_0_cases() {
        let cases: Vec<Yaml> =
            serde_yaml::from_str(include_str!("data/conformance/core/common_types.yaml")).unwrap();
        let registry = a2ui_validation::StableSchemaRegistry::new();
        let mut ran_cases = 0usize;
        let mut ran_steps = 0usize;
        let mut failures = Vec::new();
        for case in &cases {
            if case.get("action").and_then(Yaml::as_str) != Some("validate_common_type")
                || case.get("protocolVersion").and_then(Yaml::as_str) != Some("1.0")
            {
                continue;
            }
            let name = case
                .get("name")
                .and_then(Yaml::as_str)
                .unwrap_or("<unnamed>");
            let definition = case.get("definition").and_then(Yaml::as_str).unwrap();
            let steps = case.get("steps").and_then(Yaml::as_sequence).unwrap();
            ran_cases += 1;
            for (idx, step) in steps.iter().enumerate() {
                ran_steps += 1;
                let value: Value = serde_json::to_value(step.get("value").unwrap()).unwrap();
                let expect_err = step.get("expectError").is_some();
                let res = registry.validate_common_type(definition, &value, "s1");
                match (expect_err, res) {
                    (false, Err(errs)) => failures.push(format!(
                        "{name} step {idx} ({definition}): expected Ok for {value}, got {errs:?}"
                    )),
                    (true, Ok(())) => failures.push(format!(
                        "{name} step {idx} ({definition}): expected Err for {value}, got Ok"
                    )),
                    _ => {}
                }
            }
        }
        assert_eq!(ran_cases, 12, "expected 12 v1.0 common_types cases");
        assert_eq!(ran_steps, 53, "expected 53 v1.0 common_types steps");
        if !failures.is_empty() {
            panic!(
                "common_types: {} failures:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }

    #[test]
    fn upstream_core_composition_constraints_v1_0_cases() {
        run_v10_suite(
            "composition_constraints",
            include_str!("data/conformance/core/composition_constraints.yaml"),
            7,
            |case| {
                case.get("steps")
                    .and_then(Yaml::as_sequence)
                    .is_some_and(|steps| steps.len() == 1)
            },
        );
    }

    #[test]
    fn upstream_core_index_function_v1_0_cases() {
        run_v10_suite(
            "index_function",
            include_str!("data/conformance/core/index_function.yaml"),
            3,
            |case| {
                case.get("action").and_then(Yaml::as_str) == Some("validate")
                    && case
                        .get("steps")
                        .and_then(Yaml::as_sequence)
                        .is_some_and(|steps| steps.iter().all(|s| s.get("expectError").is_none()))
            },
        );
    }

    #[test]
    fn upstream_core_multi_catalog_v1_0_cases() {
        run_v10_suite(
            "multi_catalog",
            include_str!("data/conformance/core/multi_catalog.yaml"),
            2,
            |case| case.get("action").and_then(Yaml::as_str) == Some("validate"),
        );
    }

    #[test]
    fn upstream_core_reserved_keys_v1_0_cases() {
        run_v10_suite(
            "reserved_keys",
            include_str!("data/conformance/core/reserved_keys.yaml"),
            8,
            |case| case.get("action").and_then(Yaml::as_str) == Some("validate"),
        );
    }

    #[test]
    fn upstream_core_error_responses_v1_0_cases() {
        let stateful_cases = [
            "test_error_response_create_surface_duplicate_surface_id",
            "test_error_response_update_components_unknown_surface",
            "test_error_response_update_components_circular_reference",
            "test_error_response_update_components_dangling_child_strict",
            "test_error_response_update_components_orphaned_component_strict",
            "test_error_response_update_data_model_unknown_surface",
        ];
        run_v10_suite(
            "error_responses",
            include_str!("data/conformance/core/error_responses.yaml"),
            17,
            |case| {
                case.get("action").and_then(Yaml::as_str) == Some("validate")
                    && case.get("protocolVersion").and_then(Yaml::as_str) == Some("1.0")
                    && case
                        .get("name")
                        .and_then(Yaml::as_str)
                        .is_some_and(|name| !stateful_cases.contains(&name))
            },
        );
    }
}
