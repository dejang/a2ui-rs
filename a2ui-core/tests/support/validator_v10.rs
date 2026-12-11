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

#[derive(Default)]
struct CatalogLoader {
    catalogs: HashMap<String, Value>,
    unique_ids: HashSet<String>,
}

fn load_basic_v1() -> Value {
    serde_json::from_str(include_str!("../data/basic_catalog_v1.json"))
        .unwrap_or_else(|err| panic!("invalid basic_catalog_v1.json: {err}"))
}

impl CatalogLoader {
    fn register_basic_v1(&mut self) {
        let value = load_basic_v1();
        let id = value
            .get("catalogId")
            .and_then(Value::as_str)
            .unwrap_or("basic")
            .to_string();
        self.unique_ids.insert(id.clone());
        self.catalogs.insert(id, value.clone());
        self.catalogs.insert("basic".to_string(), value.clone());
        self.catalogs.insert(
            "https://a2ui.org/catalogs/basic/v1/catalog.json".to_string(),
            value.clone(),
        );
        self.catalogs.insert(
            "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json".to_string(),
            value,
        );
    }

    fn load_path(&mut self, path: &str) {
        if path.contains("basic/v1/catalog.json") {
            self.register_basic_v1();
            return;
        }
        let value: Value = if path.contains("basic/v0_9/catalog.json") {
            serde_json::from_str(include_str!("../data/basic_catalog_v0_9.json"))
                .unwrap_or_else(|err| panic!("invalid basic_catalog_v0_9.json: {err}"))
        } else {
            let Some(file) = path.rsplit('/').next() else {
                panic!("catalog path has no filename: {path}");
            };
            let full = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data")
                .join(file);
            let raw = std::fs::read_to_string(&full)
                .unwrap_or_else(|err| panic!("missing catalog fixture {}: {err}", full.display()));
            serde_json::from_str(&raw)
                .unwrap_or_else(|err| panic!("invalid JSON in {}: {err}", full.display()))
        };
        let id = value
            .get("catalogId")
            .and_then(Value::as_str)
            .unwrap_or("basic")
            .to_string();
        self.unique_ids.insert(id.clone());
        self.catalogs.insert(id, value);
    }

    fn insert_inline(&mut self, raw: &Yaml) {
        let source = if let Some(schema) = raw.get("catalogSchema") {
            schema
        } else if raw.get("components").is_none()
            && raw.get("functions").is_none()
            && raw.get("catalogId").is_none()
        {
            return;
        } else {
            raw
        };
        let mut value = serde_json::to_value(source)
            .unwrap_or_else(|err| panic!("inline catalog YAML conversion failed: {err}"));
        if value.get("catalogId").is_none() {
            value["catalogId"] = Value::String("case".to_string());
        }
        if value.get("protocolVersion").is_none() {
            value["protocolVersion"] = Value::String("1.0".to_string());
        }
        let id = value["catalogId"].as_str().unwrap_or("case").to_string();
        self.unique_ids.insert(id.clone());
        self.catalogs.insert(id, value);
    }

    fn build_registries(
        &self,
        base_registry: &StableSchemaRegistry,
        basic_registry: Option<&StableSchemaRegistry>,
    ) -> Option<HashMap<String, StableSchemaRegistry>> {
        let mut validated_by_id: HashMap<String, (Value, StableSchemaRegistry)> = HashMap::new();
        if let Some(basic) = basic_registry {
            if let Some(id) = basic.catalog().get("catalogId").and_then(Value::as_str) {
                validated_by_id.insert(id.to_string(), (load_basic_v1(), basic.clone()));
            }
        }
        let mut built = HashMap::with_capacity(self.catalogs.len());
        for (key, catalog) in &self.catalogs {
            let id = catalog.get("catalogId").and_then(Value::as_str);
            if let Some(id) = id {
                if let Some((existing, registry)) = validated_by_id.get(id) {
                    if existing == catalog || registry.catalog() == catalog {
                        built.insert(key.clone(), registry.clone());
                        continue;
                    }
                }
            }
            let validated = base_registry.clone().with_catalog(catalog.clone()).ok()?;
            if let Some(id) = id {
                validated_by_id
                    .entry(id.to_string())
                    .or_insert_with(|| (catalog.clone(), validated.clone()));
            }
            built.insert(key.clone(), validated);
        }
        Some(built)
    }
}

fn assert_error_spec(
    case_name: &str,
    label: &str,
    spec: &Yaml,
    errors: &[ValidationError],
) -> Result<(), String> {
    let code = spec.get("code").and_then(Yaml::as_str);
    let surface_id = spec.get("surfaceId").and_then(Yaml::as_str);
    let function_call_id = spec.get("functionCallId").and_then(Yaml::as_str);
    let path = spec.get("path").and_then(Yaml::as_str);
    let msg = spec.get("message").and_then(Yaml::as_str);
    if code.is_none()
        && surface_id.is_none()
        && function_call_id.is_none()
        && path.is_none()
        && msg.is_none()
    {
        return Ok(());
    }
    let require_empty_surface = label == "rendererError";
    let hit = errors.iter().any(|e| {
        code.map_or(true, |c| e.code == c)
            && surface_id.map_or(true, |s| e.surface_id == s)
            && function_call_id.map_or(true, |fc| e.function_call_id.as_deref() == Some(fc))
            && (!require_empty_surface
                || function_call_id.is_none()
                || surface_id.is_some()
                || e.surface_id.is_empty())
            && path.map_or(true, |p| e.path == p)
            && msg.map_or(true, |m| e.message.contains(m))
    });
    if !hit {
        return Err(format!(
            "{case_name}\nexpected {label} (code={code:?}, surfaceId={surface_id:?}, functionCallId={function_call_id:?}, path={path:?}, message~={msg:?}), got {errors:?}"
        ));
    }
    Ok(())
}

impl V10ValidatorRunner {
    pub fn from_case_with_base(
        case: &Yaml,
        base_registry: &StableSchemaRegistry,
        basic_registry: Option<&StableSchemaRegistry>,
    ) -> Self {
        let mut loader = CatalogLoader::default();
        let has_catalog_paths = case
            .get("catalogPaths")
            .and_then(Yaml::as_sequence)
            .is_some();
        if let Some(paths) = case.get("catalogPaths").and_then(Yaml::as_sequence) {
            for path in paths.iter().filter_map(Yaml::as_str) {
                loader.load_path(path);
            }
        }
        let has_catalog = case.get("catalog").is_some();
        if let Some(catalog) = case.get("catalog") {
            loader.insert_inline(catalog);
        }
        let has_catalogs_array = case.get("catalogs").and_then(Yaml::as_sequence).is_some();
        if let Some(list) = case.get("catalogs").and_then(Yaml::as_sequence) {
            for entry in list {
                loader.insert_inline(entry);
            }
        }
        if !has_catalog_paths
            && ((has_catalog && loader.catalogs.is_empty())
                || (has_catalogs_array && !loader.catalogs.contains_key("basic")))
        {
            loader.register_basic_v1();
        }
        let registries = loader.build_registries(base_registry, basic_registry);
        Self {
            catalogs: loader.catalogs,
            registries,
            base_registry: base_registry.clone(),
            surface_defaults: HashMap::new(),
            unique_catalog_count: loader.unique_ids.len(),
        }
    }

    pub fn run_step(
        &mut self,
        case_name: &str,
        step: &Yaml,
        fallback_expect_error: Option<&Yaml>,
    ) -> Result<usize, String> {
        let messages = step
            .get("messages")
            .or_else(|| step.get("payload"))
            .and_then(Yaml::as_sequence)
            .cloned()
            .unwrap_or_default();
        self.run_payload(
            case_name,
            &messages,
            step.get("expectError").or(fallback_expect_error),
        )
    }

    pub fn run_payload(
        &mut self,
        case_name: &str,
        messages: &[Yaml],
        expect_error: Option<&Yaml>,
    ) -> Result<usize, String> {
        let mut ran = 0usize;
        let mut validation_errors: Vec<ValidationError> = Vec::new();
        let mut other_errors: Vec<String> = Vec::new();

        for message in messages {
            ran += 1;
            let value = serde_json::to_value(message).unwrap_or_else(|err| {
                panic!("case {case_name} message YAML conversion failed: {err}")
            });
            let surface_id = value
                .pointer("/createSurface/surfaceId")
                .or_else(|| value.pointer("/updateComponents/surfaceId"))
                .or_else(|| value.pointer("/updateDataModel/surfaceId"))
                .or_else(|| value.pointer("/deleteSurface/surfaceId"))
                .or_else(|| value.pointer("/callRendererFunction/surfaceId"))
                .and_then(Value::as_str)
                .unwrap_or("");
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
            assert_error_spec(case_name, "rendererError", renderer_err, &validation_errors)?;
        }
        assert_error_spec(case_name, "expectError", expected, &validation_errors)?;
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
            registry
                .validate_agent_to_renderer_with_registries(
                    value,
                    surface_default,
                    &resolve,
                    surface_id,
                )
                .map_err(A2uiError::Validation)?;
            return self.validate_components_composition(registry, value, surface_id);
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
            .map_err(A2uiError::Validation)?;
        self.validate_components_composition(&self.base_registry, value, surface_id)
    }

    fn validate_components_composition(
        &self,
        registry: &StableSchemaRegistry,
        value: &Value,
        surface_id: &str,
    ) -> Result<(), A2uiError> {
        let components = value
            .pointer("/createSurface/components")
            .or_else(|| value.pointer("/updateComponents/components"))
            .and_then(Value::as_array);
        let Some(components) = components else {
            return Ok(());
        };
        if self.unique_catalog_count == 1 {
            return registry
                .validate_composition(components, surface_id)
                .map_err(A2uiError::Validation);
        }
        let resolve_type = |component_type: &str| -> Option<Value> {
            self.catalogs.values().find_map(|catalog| {
                catalog
                    .get("components")
                    .and_then(|comps| comps.get(component_type))
                    .map(|_| catalog.clone())
            })
        };
        registry
            .validate_composition_with(components, &resolve_type, surface_id)
            .map_err(A2uiError::Validation)
    }
}
