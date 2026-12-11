use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use a2ui_core::error::A2uiError;
use a2ui_core::validation::{
    validate_agent_message_v10_with_catalog_registries, validate_agent_message_v10_with_catalogs,
};
use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;
use a2ui_validation::{StableSchemaRegistry, ValidationError};
use serde_json::Value;
use serde_yaml::Value as Yaml;

pub struct V10ValidatorRunner {
    catalogs: HashMap<String, Value>,
    registries: Option<HashMap<String, StableSchemaRegistry>>,
    base_registry: StableSchemaRegistry,
    surface_defaults: HashMap<String, String>,
    unique_catalog_count: usize,
}

impl V10ValidatorRunner {
    pub fn from_case_with_base(
        case: &Yaml,
        base_registry: &StableSchemaRegistry,
        basic_registry: Option<&StableSchemaRegistry>,
    ) -> Self {
        let mut catalogs = HashMap::new();
        let mut unique_ids = HashSet::new();
        if let Some(paths) = case.get("catalogPaths").and_then(Yaml::as_sequence) {
            for path in paths.iter().filter_map(Yaml::as_str) {
                if path.contains("v0_9") || path.contains("v09") {
                    continue;
                }
                let value: Value = if path.contains("basic/v1/catalog.json") {
                    serde_json::from_str(include_str!("../data/basic_catalog_v1.json"))
                        .unwrap_or_else(|err| panic!("invalid basic_catalog_v1.json: {err}"))
                } else {
                    let Some(file) = path.rsplit('/').next() else {
                        panic!("catalog path has no filename: {path}");
                    };
                    let full = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/data")
                        .join(file);
                    let raw = std::fs::read_to_string(&full).unwrap_or_else(|err| {
                        panic!("missing catalog fixture {}: {err}", full.display())
                    });
                    serde_json::from_str(&raw)
                        .unwrap_or_else(|err| panic!("invalid JSON in {}: {err}", full.display()))
                };
                let id = value
                    .get("catalogId")
                    .and_then(Value::as_str)
                    .unwrap_or("basic")
                    .to_string();
                unique_ids.insert(id.clone());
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
            let mut value = serde_json::to_value(catalog)
                .unwrap_or_else(|err| panic!("inline catalog YAML conversion failed: {err}"));
            if value.get("catalogId").is_none() {
                value["catalogId"] = Value::String("case".to_string());
            }
            if value.get("protocolVersion").is_none() {
                value["protocolVersion"] = Value::String("1.0".to_string());
            }
            let id = value["catalogId"].as_str().unwrap_or("case").to_string();
            unique_ids.insert(id.clone());
            catalogs.insert(id, value);
        }
        let mut validated_by_id: HashMap<String, (Value, StableSchemaRegistry)> = HashMap::new();
        if let Some(basic) = basic_registry {
            if let Some(id) = basic.catalog().get("catalogId").and_then(Value::as_str) {
                validated_by_id.insert(id.to_string(), (basic.catalog().clone(), basic.clone()));
            }
        }
        let mut built_registries = HashMap::with_capacity(catalogs.len());
        let mut all_valid = true;
        for (key, catalog) in &catalogs {
            let id = catalog.get("catalogId").and_then(Value::as_str);
            if let Some(id) = id {
                if let Some((existing, registry)) = validated_by_id.get(id) {
                    if existing == catalog {
                        built_registries.insert(key.clone(), registry.clone());
                        continue;
                    }
                }
            }
            match base_registry.clone().with_catalog(catalog.clone()) {
                Ok(validated) => {
                    if let Some(id) = id {
                        validated_by_id
                            .entry(id.to_string())
                            .or_insert_with(|| (catalog.clone(), validated.clone()));
                    }
                    built_registries.insert(key.clone(), validated);
                }
                Err(_) => {
                    all_valid = false;
                    break;
                }
            }
        }
        Self {
            catalogs,
            registries: all_valid.then_some(built_registries),
            base_registry: base_registry.clone(),
            surface_defaults: HashMap::new(),
            unique_catalog_count: unique_ids.len(),
        }
    }

    pub fn run_step(&mut self, case_name: &str, step: &Yaml) -> Result<usize, String> {
        let expect_error = step.get("expectError");
        let messages = step
            .get("messages")
            .and_then(Yaml::as_sequence)
            .cloned()
            .unwrap_or_default();
        let mut ran = 0usize;
        let mut validation_errors: Vec<ValidationError> = Vec::new();
        let mut other_errors: Vec<String> = Vec::new();

        for message in &messages {
            ran += 1;
            let value = serde_json::to_value(message).unwrap_or_else(|err| {
                panic!("case {case_name} message YAML conversion failed: {err}")
            });
            let surface_id = [
                "/createSurface/surfaceId",
                "/updateComponents/surfaceId",
                "/updateDataModel/surfaceId",
                "/deleteSurface/surfaceId",
                "/callRendererFunction/surfaceId",
            ]
            .iter()
            .find_map(|ptr| value.pointer(ptr).and_then(Value::as_str))
            .unwrap_or("s1");
            if let Some(catalog_id) = value
                .pointer("/createSurface/catalogId")
                .and_then(Value::as_str)
            {
                self.surface_defaults
                    .insert(surface_id.to_string(), catalog_id.to_string());
            }
            if let Err(err) = self.validate_message(&value, surface_id) {
                match err {
                    A2uiError::Validation(errs) => validation_errors.extend(errs),
                    other => other_errors.push(other.to_string()),
                }
            }
        }

        let Some(expected) = expect_error else {
            if !validation_errors.is_empty() || !other_errors.is_empty() {
                return Err(format!(
                    "{case_name}\nunexpected errors: validation={validation_errors:?}, other={other_errors:?}"
                ));
            }
            return Ok(ran);
        };
        if validation_errors.is_empty() {
            return Err(format!(
                "{case_name}\nexpected A2uiError::Validation matching {expected:?}, got validation=[] other={other_errors:?}"
            ));
        }
        if let Some(needle) = expected.as_str() {
            if !validation_errors.iter().any(|e| e.message.contains(needle)) {
                return Err(format!(
                    "{case_name}\nexpected message containing {needle:?}, got {validation_errors:?}"
                ));
            }
            return Ok(ran);
        }
        if let Some(renderer_err) = expected.get("rendererError").and_then(|re| re.get("error")) {
            let code = renderer_err.get("code").and_then(Yaml::as_str);
            let surface_id = renderer_err.get("surfaceId").and_then(Yaml::as_str);
            let path = renderer_err.get("path").and_then(Yaml::as_str);
            let msg = renderer_err.get("message").and_then(Yaml::as_str);
            let hit = validation_errors.iter().any(|e| {
                code.map_or(true, |c| e.code == c)
                    && surface_id.map_or(true, |s| e.surface_id == s)
                    && path.map_or(true, |p| e.path == p)
                    && msg.map_or(true, |m| e.message.contains(m))
            });
            if !hit {
                return Err(format!(
                    "{case_name}\nexpected rendererError (code={code:?}, surfaceId={surface_id:?}, path={path:?}, message~={msg:?}), got {validation_errors:?}"
                ));
            }
        }
        let top_surface = expected.get("surfaceId").and_then(Yaml::as_str);
        let top_path = expected.get("path").and_then(Yaml::as_str);
        let top_msg = expected.get("message").and_then(Yaml::as_str);
        if top_path.is_some() || top_msg.is_some() {
            let hit = validation_errors.iter().any(|e| {
                top_surface.map_or(true, |s| e.surface_id == s)
                    && top_path.map_or(true, |p| e.path == p)
                    && top_msg.map_or(true, |m| e.message.contains(m))
            });
            if !hit {
                return Err(format!(
                    "{case_name}\nexpected error (surfaceId={top_surface:?}, path={top_path:?}, message~={top_msg:?}), got {validation_errors:?}"
                ));
            }
        }
        Ok(ran)
    }

    fn validate_message(&self, value: &Value, surface_id: &str) -> Result<(), A2uiError> {
        if self.unique_catalog_count == 1 {
            if let Ok(typed) = serde_json::from_value::<AgentToRendererMessage>(value.clone()) {
                if let Some(registries) = &self.registries {
                    return validate_agent_message_v10_with_catalog_registries(
                        &typed, registries, surface_id,
                    );
                }
                return validate_agent_message_v10_with_catalogs(
                    &typed,
                    &self.catalogs,
                    surface_id,
                );
            }
        }
        let surface_default = value
            .pointer("/createSurface/catalogId")
            .and_then(Value::as_str)
            .or_else(|| self.surface_defaults.get(surface_id).map(String::as_str));
        if let Some(map) = &self.registries {
            let sole = (self.unique_catalog_count == 1)
                .then(|| map.values().next().cloned())
                .flatten();
            let registry = surface_default
                .and_then(|id| map.get(id))
                .or(sole.as_ref())
                .unwrap_or(&self.base_registry);
            let resolve = |catalog_id: Option<&str>| -> Option<StableSchemaRegistry> {
                match catalog_id {
                    Some(id) => map.get(id).cloned(),
                    None => surface_default
                        .and_then(|id| map.get(id).cloned())
                        .or_else(|| sole.clone()),
                }
            };
            return registry
                .validate_agent_to_renderer_with_registries(
                    value,
                    surface_default,
                    &resolve,
                    surface_id,
                )
                .map_err(A2uiError::Validation);
        }
        let sole = (self.unique_catalog_count == 1)
            .then(|| self.catalogs.values().next().cloned())
            .flatten();
        let resolve = |catalog_id: Option<&str>| -> Option<Value> {
            match catalog_id {
                Some(id) => self.catalogs.get(id).cloned(),
                None => surface_default
                    .and_then(|id| self.catalogs.get(id).cloned())
                    .or_else(|| sole.clone()),
            }
        };
        self.base_registry
            .validate_agent_to_renderer(value, surface_default, &resolve, surface_id)
            .map_err(A2uiError::Validation)
    }
}
