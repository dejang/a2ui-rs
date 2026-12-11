//! Offline validation for the stable A2UI 1.0 schemas.
//!
//! The official schemas are vendored under `schemas/v1_0/` so validation never
//! needs the network. References are resolved by a local retriever; a catalog
//! is supplied by the caller and registered under the schema's placeholder
//! `catalog.json` URI.

use std::collections::HashMap;

use jsonschema::{Retrieve, Uri};
use serde_json::{json, Value};

use crate::ValidationError;

const AGENT_TO_RENDERER: &str = include_str!("../schemas/v1_0/agent_to_renderer.json");
const RENDERER_TO_AGENT: &str = include_str!("../schemas/v1_0/renderer_to_agent.json");
const COMMON_TYPES: &str = include_str!("../schemas/v1_0/common_types.json");
const CATALOG_DEFINITION: &str = include_str!("../schemas/v1_0/catalog_definition.json");
const RENDERER_DATA_MODEL: &str = include_str!("../schemas/v1_0/renderer_data_model.json");
const AGENT_CAPABILITIES: &str = include_str!("../schemas/v1_0/agent_capabilities.json");
const RENDERER_CAPABILITIES: &str = include_str!("../schemas/v1_0/renderer_capabilities.json");

const BASE: &str = "https://a2ui.org/specification/v1_0/";
const CATALOG_PLACEHOLDER: &str = "catalog.json";

/// A set of the vendored stable schemas plus one caller-supplied catalog.
#[derive(Clone)]
pub struct StableSchemaRegistry {
    documents: HashMap<String, Value>,
    catalog: Value,
}

struct LocalRetriever {
    documents: HashMap<String, Value>,
    catalog: Value,
}

impl Retrieve for LocalRetriever {
    fn retrieve(&self, uri: &Uri<&str>) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let raw = uri.as_str();
        if let Some(doc) = self.documents.get(raw) {
            return Ok(doc.clone());
        }
        // Relative references resolve against a catalog's own `$id`, which may
        // live outside the specification directory. Match the well-known file
        // names regardless of the base so catalogs remain self-contained.
        let file = raw.rsplit('/').next().unwrap_or(raw);
        if file.starts_with("catalog.json") {
            return Ok(self.catalog.clone());
        }
        for name in [
            "common_types.json",
            "agent_to_renderer.json",
            "renderer_to_agent.json",
            "catalog_definition.json",
            "renderer_data_model.json",
            "agent_capabilities.json",
            "renderer_capabilities.json",
        ] {
            if file.starts_with(name) {
                return self
                    .documents
                    .get(&format!("{BASE}{name}"))
                    .cloned()
                    .ok_or_else(|| format!("vendored schema not registered: {name}").into());
            }
        }
        Err(format!("refusing to resolve non-local schema reference: {raw}").into())
    }
}

impl StableSchemaRegistry {
    /// Create a registry with the stable schemas and no catalog.
    pub fn new() -> Self {
        let mut documents = HashMap::new();
        for (name, text) in [
            ("agent_to_renderer.json", AGENT_TO_RENDERER),
            ("renderer_to_agent.json", RENDERER_TO_AGENT),
            ("common_types.json", COMMON_TYPES),
            ("catalog_definition.json", CATALOG_DEFINITION),
            ("renderer_data_model.json", RENDERER_DATA_MODEL),
            ("agent_capabilities.json", AGENT_CAPABILITIES),
            ("renderer_capabilities.json", RENDERER_CAPABILITIES),
        ] {
            let value: Value = match serde_json::from_str(text) {
                Ok(value) => value,
                Err(err) => panic!("vendored schema {name} is not valid JSON: {err}"),
            };
            documents.insert(format!("{BASE}{name}"), value);
        }
        Self {
            documents,
            catalog: json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": format!("{BASE}{CATALOG_PLACEHOLDER}"),
                "catalogId": "a2ui-rs/permissive",
                "protocolVersion": "1.0",
                "$defs": {
                    "anyComponent": {},
                    "anyFunction": {}
                }
            }),
        }
    }

    /// Register a catalog definition. The catalog must validate against the
    /// stable `catalog_definition.json` schema.
    pub fn with_catalog(mut self, catalog: Value) -> Result<Self, Vec<ValidationError>> {
        self.catalog = catalog;
        self.normalize_catalog();
        let catalog = self.catalog.clone();
        self.validate_catalog(&catalog, "")?;
        Ok(self)
    }

    fn retriever(&self) -> LocalRetriever {
        LocalRetriever {
            documents: self.documents.clone(),
            catalog: self.catalog.clone(),
        }
    }

    fn document(&self, name: &str) -> Result<&Value, Vec<ValidationError>> {
        self.documents.get(&format!("{BASE}{name}")).ok_or_else(|| {
            vec![ValidationError {
                code: "SCHEMA_NOT_FOUND".to_string(),
                surface_id: String::new(),
                path: String::new(),
                message: format!("vendored schema not registered: {name}"),
            }]
        })
    }

    fn compile(&self, schema: &Value) -> Result<jsonschema::Validator, Vec<ValidationError>> {
        jsonschema::options()
            .with_retriever(self.retriever())
            .build(schema)
            .map_err(|error| {
                vec![ValidationError {
                    code: "SCHEMA_COMPILATION_ERROR".to_string(),
                    surface_id: String::new(),
                    path: "/".to_string(),
                    message: error.to_string(),
                }]
            })
    }

    fn run(
        &self,
        schema: &Value,
        instance: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let validator = self.compile(schema)?;
        let errors: Vec<ValidationError> = validator
            .iter_errors(instance)
            .map(|error| ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: surface_id.to_string(),
                path: error.instance_path.to_string(),
                message: error.to_string(),
            })
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Validate a catalog definition against the stable catalog schema.
    pub fn validate_catalog(
        &self,
        catalog: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        match catalog.get("protocolVersion").and_then(Value::as_str) {
            Some("1.0") => {}
            Some(other) => {
                return Err(vec![ValidationError {
                    code: "CATALOG_ERROR".to_string(),
                    surface_id: surface_id.to_string(),
                    path: "/protocolVersion".to_string(),
                    message: format!("A2UI 1.0 validation requires a 1.0 catalog, found {other:?}"),
                }]);
            }
            None => {
                return Err(vec![ValidationError {
                    code: "CATALOG_ERROR".to_string(),
                    surface_id: surface_id.to_string(),
                    path: "/protocolVersion".to_string(),
                    message: "A2UI 1.0 catalogs must declare \"protocolVersion\": \"1.0\""
                        .to_string(),
                }]);
            }
        }
        if let Some(reference) = find_forbidden_ref(catalog) {
            return Err(vec![ValidationError {
                code: "CATALOG_ERROR".to_string(),
                surface_id: surface_id.to_string(),
                path: "/$ref".to_string(),
                message: format!(
                    "catalog $ref {reference:?} is not local, its own components/functions, or common_types.json"
                ),
            }]);
        }
        let schema = self.document("catalog_definition.json")?.clone();
        self.run(&schema, catalog, surface_id)
            .map_err(|mut errors| {
                for error in &mut errors {
                    error.code = "CATALOG_ERROR".to_string();
                }
                errors
            })
    }

    /// Validate an agent-to-renderer envelope structurally, then validate each
    /// component and function call against its resolved catalog.
    ///
    /// `resolve_catalog` returns the catalog document for the given explicit
    /// catalog ID, or the surface default when `None`. Return `None` for an
    /// unknown catalog. `surface_default` is the `createSurface.catalogId`.
    pub fn validate_agent_to_renderer(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolve_catalog: &dyn Fn(Option<&str>) -> Option<Value>,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let envelope = self.document("agent_to_renderer.json")?.clone();
        let envelope_registry = self.with_permissive_catalog();
        envelope_registry.run(&envelope, message, surface_id)?;

        let mut errors = Vec::new();
        if let Some(path) = message
            .pointer("/updateDataModel/path")
            .and_then(Value::as_str)
        {
            if !path.starts_with('/') {
                errors.push(ValidationError {
                    code: "INVALID_PATH".to_string(),
                    surface_id: surface_id.to_string(),
                    path: "/updateDataModel/path".to_string(),
                    message: format!("JSON Pointer path {path:?} must start with `/`"),
                });
            }
        }

        let mut components: Vec<(usize, &Value)> = Vec::new();
        if let Some(list) = message
            .pointer("/createSurface/components")
            .and_then(Value::as_array)
        {
            components.extend(list.iter().enumerate());
        }
        if let Some(list) = message
            .pointer("/updateComponents/components")
            .and_then(Value::as_array)
        {
            components.extend(list.iter().enumerate());
        }

        for (index, component) in &components {
            if let Some(id) = component.get("id").and_then(Value::as_str) {
                if !is_uax31_identifier(id) {
                    errors.push(ValidationError {
                        code: "INVALID_IDENTIFIER".to_string(),
                        surface_id: surface_id.to_string(),
                        path: format!("/components/{index}/id"),
                        message: format!("component id {id:?} is not a UAX #31 identifier"),
                    });
                }
            }
            if let Some(component_type) = component.get("component").and_then(Value::as_str) {
                if !is_uax31_identifier(component_type) {
                    errors.push(ValidationError {
                        code: "INVALID_IDENTIFIER".to_string(),
                        surface_id: surface_id.to_string(),
                        path: format!("/components/{index}/component"),
                        message: format!(
                            "component type {component_type:?} is not a UAX #31 identifier"
                        ),
                    });
                }
            }
        }

        for (index, component) in components {
            let explicit = component.get("@catalogId").and_then(Value::as_str);
            let catalog = resolve_catalog(explicit.or(surface_default)).ok_or_else(|| {
                vec![ValidationError {
                    code: "CATALOG_NOT_FOUND".to_string(),
                    surface_id: surface_id.to_string(),
                    path: format!("/components/{index}/@catalogId"),
                    message: format!(
                        "no catalog resolved for component {:?}",
                        component.get("component").and_then(Value::as_str)
                    ),
                }]
            })?;
            let mut registry = self.clone();
            registry.catalog = catalog.clone();
            registry
                .validate_component(component, surface_id)
                .map_err(|mut errors| {
                    for error in &mut errors {
                        error.path = format!("/components/{index}{}", error.path);
                    }
                    errors
                })?;
            registry.validate_function_calls_in(component, surface_id)?;
        }

        if let Some(call) = message
            .pointer("/callRendererFunction/callFunction")
            .filter(|_| message.get("callRendererFunction").is_some())
        {
            let explicit = call.get("catalogId").and_then(Value::as_str);
            let catalog = resolve_catalog(explicit.or(surface_default)).ok_or_else(|| {
                vec![ValidationError {
                    code: "CATALOG_NOT_FOUND".to_string(),
                    surface_id: surface_id.to_string(),
                    path: "/callRendererFunction/callFunction/catalogId".to_string(),
                    message: "callRendererFunction requires a resolvable catalogId".to_string(),
                }]
            })?;
            let mut registry = self.clone();
            registry.catalog = catalog;
            registry.validate_function_call(call, surface_id)?;
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Validate a single component against its catalog, including envelope
    /// properties and `unevaluatedProperties` from `agent_to_renderer.json`.
    pub fn validate_component(
        &self,
        component: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{BASE}__component.json"),
            "allOf": [
                { "$ref": "common_types.json#/$defs/ComponentCommon" },
                { "$ref": "catalog.json#/$defs/anyComponent" },
                {
                    "type": "object",
                    "properties": { "component": { "not": { "const": "Surface" } } }
                }
            ],
            "unevaluatedProperties": false
        });
        self.run(&schema, component, surface_id)
    }

    /// Validate a function call against its catalog and the built-in
    /// `@index` system function.
    pub fn validate_function_call(
        &self,
        call: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{BASE}__function_call.json"),
            "allOf": [
                { "$ref": "common_types.json#/$defs/FunctionCommon" },
                {
                    "oneOf": [
                        { "$ref": "catalog.json#/$defs/anyFunction" },
                        { "$ref": "common_types.json#/$defs/IndexSystemFunction" }
                    ]
                }
            ],
            "unevaluatedProperties": false
        });
        self.run(&schema, call, surface_id)
    }

    fn validate_function_calls_in(
        &self,
        value: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        match value {
            Value::Object(map) => {
                if let Some(call) = map.get("@call").and_then(Value::as_str) {
                    if !call.starts_with('@') {
                        let allowed = self
                            .catalog
                            .pointer(&format!("/functions/{call}/allowedCallers"))
                            .and_then(Value::as_str);
                        if allowed == Some("agentOnly") {
                            return Err(vec![ValidationError {
                                code: "INVALID_FUNCTION_CALL".to_string(),
                                surface_id: surface_id.to_string(),
                                path: "/@call".to_string(),
                                message: format!(
                                    "function {call:?} is agentOnly and cannot be bound to a component"
                                ),
                            }]);
                        }
                    }
                    self.validate_function_call(value, surface_id)?;
                }
                for nested in map.values() {
                    self.validate_function_calls_in(nested, surface_id)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.validate_function_calls_in(item, surface_id)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Check catalog composition constraints (`allowedParents` /
    /// `allowedChildren`) across a component list. References that are not
    /// present yet are skipped so progressive updates remain valid.
    pub fn validate_composition(
        &self,
        components: &[Value],
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let catalog = self.catalog.clone();
        self.validate_composition_with(components, &|_| Some(catalog.clone()), surface_id)
    }

    /// Check catalog composition constraints using a per-component-type
    /// catalog resolver. This supports mixed surfaces where types come from
    /// different catalogs.
    pub fn validate_composition_with(
        &self,
        components: &[Value],
        resolve: &dyn Fn(&str) -> Option<Value>,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let mut types = HashMap::new();
        for component in components {
            if let (Some(id), Some(component_type)) = (
                component.get("id").and_then(Value::as_str),
                component.get("component").and_then(Value::as_str),
            ) {
                types.insert(id.to_string(), component_type.to_string());
            }
        }

        let mut errors = Vec::new();
        for component in components {
            let Some(parent_type) = component.get("component").and_then(Value::as_str) else {
                continue;
            };
            let parent_id = component.get("id").and_then(Value::as_str).unwrap_or("");
            let parent_catalog = resolve(parent_type);
            let parent_def = parent_catalog
                .as_ref()
                .and_then(|catalog| catalog.pointer(&format!("/components/{parent_type}")));
            let parent_allowed_children = parent_def
                .and_then(|definition| definition.get("allowedChildren"))
                .and_then(Value::as_array);

            let children = parent_def
                .map(|def| ComponentSchema(def).child_references(component))
                .unwrap_or_default();
            for child_id in children {
                let Some(child_type) = types.get(&child_id) else {
                    continue;
                };
                let child_catalog = resolve(child_type);
                let child_def = child_catalog
                    .as_ref()
                    .and_then(|catalog| catalog.pointer(&format!("/components/{child_type}")));
                let child_allowed_parents = child_def
                    .and_then(|definition| definition.get("allowedParents"))
                    .and_then(Value::as_array);

                let parent_allowed = child_allowed_parents.map_or(true, |allowed| {
                    allowed
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|allowed| allowed == parent_type)
                });
                if !parent_allowed {
                    errors.push(ValidationError {
                        code: "UNALLOWED_PARENT".to_string(),
                        surface_id: surface_id.to_string(),
                        path: format!("/components/{parent_id}"),
                        message: format!(
                            "component type {child_type:?} is not allowed under {parent_type:?}"
                        ),
                    });
                }

                let child_allowed = parent_allowed_children.map_or(true, |allowed| {
                    allowed
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|allowed| allowed == child_type)
                });
                if !child_allowed {
                    errors.push(ValidationError {
                        code: "UNALLOWED_CHILD".to_string(),
                        surface_id: surface_id.to_string(),
                        path: format!("/components/{parent_id}"),
                        message: format!(
                            "component type {child_type:?} is not allowed inside {parent_type:?}"
                        ),
                    });
                }
            }
        }

        if let Some(root_type) = types.get("root") {
            let root_catalog = resolve(root_type);
            let root_allowed = root_catalog
                .as_ref()
                .and_then(|catalog| catalog.pointer(&format!("/components/{root_type}")))
                .and_then(|definition| definition.get("allowedParents"))
                .and_then(Value::as_array);
            if let Some(allowed) = root_allowed {
                let allowed = allowed
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|parent| parent == "Surface");
                if !allowed {
                    errors.push(ValidationError {
                        code: "UNALLOWED_PARENT".to_string(),
                        surface_id: surface_id.to_string(),
                        path: "/components/root".to_string(),
                        message: format!(
                            "component type {root_type:?} is not allowed as the surface root"
                        ),
                    });
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Validate a renderer-to-agent envelope.
    pub fn validate_renderer_to_agent(
        &self,
        message: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let envelope = self.document("renderer_to_agent.json")?.clone();
        self.run(&envelope, message, surface_id)
    }

    /// Validate a renderer-to-agent envelope and, when present, a
    /// `callAgentFunction` against the supplied catalog.
    pub fn validate_renderer_to_agent_with_catalog(
        &self,
        message: &Value,
        catalog: Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        self.validate_renderer_to_agent(message, surface_id)?;
        if let Some(call) = message.pointer("/callAgentFunction/callFunction") {
            let mut registry = self.clone();
            registry.catalog = catalog;
            registry.validate_function_call(call, surface_id)?;
        }
        Ok(())
    }

    /// Validate a renderer data-model metadata snapshot.
    pub fn validate_renderer_data_model(
        &self,
        message: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = self.document("renderer_data_model.json")?.clone();
        self.run(&schema, message, surface_id)
    }

    /// Validate renderer capabilities (the version-keyed object).
    pub fn validate_renderer_capabilities(
        &self,
        capabilities: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = self.document("renderer_capabilities.json")?.clone();
        self.run(&schema, capabilities, surface_id)
    }

    /// Validate agent capabilities (the version-keyed object).
    pub fn validate_agent_capabilities(
        &self,
        capabilities: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = self.document("agent_capabilities.json")?.clone();
        self.run(&schema, capabilities, surface_id)
    }

    fn normalize_catalog(&mut self) {
        let Some(object) = self.catalog.as_object_mut() else {
            return;
        };
        let components: Vec<Value> = object
            .get("components")
            .and_then(Value::as_object)
            .map(|components| {
                components
                    .keys()
                    .map(|name| json!({"$ref": format!("#/components/{name}")}))
                    .collect()
            })
            .unwrap_or_default();
        let functions: Vec<Value> = object
            .get("functions")
            .and_then(Value::as_object)
            .map(|functions| {
                functions
                    .keys()
                    .map(|name| json!({"$ref": format!("#/functions/{name}")}))
                    .collect()
            })
            .unwrap_or_default();
        let defs = object
            .entry("$defs".to_string())
            .or_insert_with(|| json!({}));
        if let Some(defs) = defs.as_object_mut() {
            defs.entry("anyComponent".to_string()).or_insert_with(|| {
                if components.is_empty() {
                    json!({"not": {}})
                } else {
                    json!({"oneOf": components})
                }
            });
            defs.entry("anyFunction".to_string()).or_insert_with(|| {
                if functions.is_empty() {
                    json!({"not": {}})
                } else {
                    json!({"oneOf": functions})
                }
            });
        }
    }

    fn with_permissive_catalog(&self) -> Self {
        let mut registry = self.clone();
        registry.catalog = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{BASE}{CATALOG_PLACEHOLDER}"),
            "catalogId": "a2ui-rs/permissive",
            "protocolVersion": "1.0",
            "$defs": {
                "anyComponent": {"type": "object", "additionalProperties": true},
                "anyFunction": {"type": "object", "additionalProperties": true}
            }
        });
        registry
    }
}

struct ComponentSchema<'a>(&'a Value);

impl<'a> ComponentSchema<'a> {
    fn properties(&self) -> Vec<(&'a str, &'a Value)> {
        let mut properties = Vec::new();
        if let Some(branches) = self.0.get("allOf").and_then(Value::as_array) {
            for branch in branches {
                properties.extend(ComponentSchema(branch).properties());
            }
        }
        if let Some(map) = self.0.get("properties").and_then(Value::as_object) {
            for (name, schema) in map {
                properties.push((name.as_str(), schema));
            }
        }
        properties
    }

    fn child_references(&self, component: &Value) -> Vec<String> {
        let mut children = Vec::new();
        for (name, schema) in self.properties() {
            let is_child = schema
                .get("$ref")
                .and_then(Value::as_str)
                .is_some_and(|reference| {
                    reference.ends_with("/Child") || reference.ends_with("/ChildList")
                })
                || (schema.get("type").and_then(Value::as_str) == Some("array")
                    && schema
                        .get("items")
                        .and_then(|items| items.get("$ref"))
                        .and_then(Value::as_str)
                        .is_some_and(|reference| reference.ends_with("/ComponentId")));
            if !is_child {
                continue;
            }
            if let Some(value) = component.get(name) {
                collect_child_reference(value, &mut children);
            }
        }
        children
    }
}

fn is_uax31_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '_' && !unicode_ident::is_xid_start(first) {
        return false;
    }
    chars.all(|character| character == '_' || unicode_ident::is_xid_continue(character))
}

fn collect_child_reference(value: &Value, children: &mut Vec<String>) {
    match value {
        Value::String(id) => children.push(id.clone()),
        Value::Array(items) => {
            for item in items {
                if let Value::String(id) = item {
                    children.push(id.clone());
                } else {
                    collect_child_reference(item, children);
                }
            }
        }
        Value::Object(map) => {
            if let Some(component_id) = map.get("componentId").and_then(Value::as_str) {
                children.push(component_id.to_string());
            }
        }
        _ => {}
    }
}

fn find_forbidden_ref(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                let allowed = reference.starts_with('#')
                    || reference == "common_types.json"
                    || reference.starts_with("common_types.json#")
                    || reference == "https://a2ui.org/specification/v1_0/common_types.json"
                    || reference
                        .starts_with("https://a2ui.org/specification/v1_0/common_types.json#");
                if !allowed {
                    return Some(reference.to_string());
                }
            }
            for nested in map.values() {
                if let Some(reference) = find_forbidden_ref(nested) {
                    return Some(reference);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(find_forbidden_ref),
        _ => None,
    }
}

impl Default for StableSchemaRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Value {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "https://example.com/catalog.json",
            "catalogId": "https://example.com/catalog.json",
            "protocolVersion": "1.0",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": { "const": "Text" },
                        "text": { "$ref": "common_types.json#/$defs/DynamicString" }
                    },
                    "required": ["component", "text"]
                },
                "Column": {
                    "type": "object",
                    "properties": {
                        "component": { "const": "Column" },
                        "children": { "$ref": "common_types.json#/$defs/ChildList" }
                    },
                    "required": ["component", "children"]
                }
            },
            "$defs": {
                "anyComponent": {
                    "oneOf": [
                        { "$ref": "#/components/Text" },
                        { "$ref": "#/components/Column" }
                    ]
                },
                "anyFunction": { "not": {} }
            }
        })
    }

    #[test]
    fn validates_stable_create_surface() {
        let registry = StableSchemaRegistry::new().with_catalog(catalog()).unwrap();
        let message = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "s1",
                "catalogId": "https://example.com/catalog.json",
                "components": [
                    { "id": "root", "component": "Column", "children": ["greeting"] },
                    { "id": "greeting", "component": "Text", "text": {"@path": "/greeting"} }
                ],
                "dataModel": { "greeting": "Hello" }
            }
        });
        registry
            .validate_agent_to_renderer(
                &message,
                message
                    .pointer("/createSurface/catalogId")
                    .and_then(Value::as_str),
                &|_| Some(catalog()),
                "s1",
            )
            .unwrap();
    }

    #[test]
    fn rejects_draft_version_and_unknown_properties() {
        let registry = StableSchemaRegistry::new().with_catalog(catalog()).unwrap();
        let message = json!({
            "version": "v1.0",
            "createSurface": { "surfaceId": "s1", "catalogId": "https://example.com/catalog.json" }
        });
        assert!(registry
            .validate_agent_to_renderer(
                &message,
                Some("https://example.com/catalog.json"),
                &|_| Some(catalog()),
                "s1"
            )
            .is_err());

        let message = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "s1",
                "catalogId": "https://example.com/catalog.json",
                "components": [
                    { "id": "root", "component": "Text", "text": "Hi", "bogus": true }
                ]
            }
        });
        assert!(registry
            .validate_agent_to_renderer(
                &message,
                Some("https://example.com/catalog.json"),
                &|_| Some(catalog()),
                "s1"
            )
            .is_err());
    }

    #[test]
    fn validates_renderer_data_model() {
        let registry = StableSchemaRegistry::new();
        registry
            .validate_renderer_data_model(
                &json!({"version": "1.0", "surfaces": {"s1": {"name": "Alice"}}}),
                "s1",
            )
            .unwrap();
        assert!(registry
            .validate_renderer_data_model(&json!({"version": "v1.0", "surfaces": {}}), "s1")
            .is_err());
    }
}

#[cfg(test)]
mod composition_tests {
    use super::*;

    #[test]
    fn enforces_allowed_parents_and_root() {
        let catalog = json!({
            "catalogId": "c",
            "protocolVersion": "1.0",
            "components": {
                "Column": {
                    "type": "object",
                    "properties": {
                        "component": {"const": "Column"},
                        "children": {"$ref": "common_types.json#/$defs/ChildList"}
                    },
                    "allowedParents": ["Surface"]
                },
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": {"const": "Text"},
                        "text": {"$ref": "common_types.json#/$defs/DynamicString"}
                    },
                    "allowedParents": ["Column"]
                }
            },
            "$defs": {
                "anyComponent": {"oneOf": [
                    {"$ref": "#/components/Column"},
                    {"$ref": "#/components/Text"}
                ]},
                "anyFunction": {"not": {}}
            }
        });
        let registry = StableSchemaRegistry::new().with_catalog(catalog).unwrap();
        registry
            .validate_composition(
                &[
                    json!({"id": "root", "component": "Column", "children": ["t"]}),
                    json!({"id": "t", "component": "Text", "text": "Hi"}),
                ],
                "s1",
            )
            .unwrap();

        let errors = registry
            .validate_composition(
                &[
                    json!({"id": "t", "component": "Text", "text": "Hi"}),
                    json!({"id": "root", "component": "Text", "text": "Hi"}),
                ],
                "s1",
            )
            .unwrap_err();
        assert!(errors.iter().any(|error| error.code == "UNALLOWED_PARENT"));
    }
}

#[cfg(test)]
mod catalog_ref_tests {
    use super::*;

    #[test]
    fn rejects_absolute_catalog_refs() {
        let catalog = json!({
            "catalogId": "c",
            "protocolVersion": "1.0",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "text": {"$ref": "https://evil.example/common_types.json#/$defs/DynamicString"}
                    }
                }
            }
        });
        let error = StableSchemaRegistry::new()
            .with_catalog(catalog)
            .err()
            .expect("catalog must be rejected");
        assert!(error.iter().any(|error| error.code == "CATALOG_ERROR"));
    }

    #[test]
    fn accepts_relative_common_type_refs() {
        let catalog = json!({
            "catalogId": "c",
            "protocolVersion": "1.0",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "text": {"$ref": "common_types.json#/$defs/DynamicString"}
                    }
                }
            }
        });
        StableSchemaRegistry::new().with_catalog(catalog).unwrap();
    }
}
