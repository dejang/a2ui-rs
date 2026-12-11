mod catalog;
mod composition;
mod messages;

use std::collections::HashMap;

use jsonschema::{Retrieve, Uri};
use serde_json::{json, Value};

use crate::ValidationError;

use self::catalog::{normalize_catalog, permissive_catalog, CatalogValidator};
use self::composition::CompositionValidator;
use self::messages::AgentMessageValidator;

#[derive(Clone)]
pub struct StableSchemaRegistry {
    base_uri: String,
    catalog_placeholder: String,
    documents: HashMap<String, Value>,
    catalog: Value,
}

struct LocalRetriever {
    base_uri: String,
    catalog_placeholder: String,
    documents: HashMap<String, Value>,
    catalog: Value,
}

impl Retrieve for LocalRetriever {
    fn retrieve(&self, uri: &Uri<&str>) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let raw = uri.as_str();
        if let Some(doc) = self.documents.get(raw) {
            return Ok(doc.clone());
        }
        let file = raw.rsplit('/').next().unwrap_or(raw);
        if file.starts_with(&self.catalog_placeholder) {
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
                    .get(&format!("{}{name}", self.base_uri))
                    .cloned()
                    .ok_or_else(|| format!("vendored schema not registered: {name}").into());
            }
        }
        Err(format!("refusing to resolve non-local schema reference: {raw}").into())
    }
}

impl StableSchemaRegistry {
    pub fn new() -> Self {
        let base_uri = "https://a2ui.org/specification/v1_0/".to_string();
        let catalog_placeholder = "catalog.json".to_string();
        let mut documents = HashMap::new();
        for (name, text) in [
            (
                "agent_to_renderer.json",
                include_str!("../../schemas/v1_0/agent_to_renderer.json"),
            ),
            (
                "renderer_to_agent.json",
                include_str!("../../schemas/v1_0/renderer_to_agent.json"),
            ),
            (
                "common_types.json",
                include_str!("../../schemas/v1_0/common_types.json"),
            ),
            (
                "catalog_definition.json",
                include_str!("../../schemas/v1_0/catalog_definition.json"),
            ),
            (
                "renderer_data_model.json",
                include_str!("../../schemas/v1_0/renderer_data_model.json"),
            ),
            (
                "agent_capabilities.json",
                include_str!("../../schemas/v1_0/agent_capabilities.json"),
            ),
            (
                "renderer_capabilities.json",
                include_str!("../../schemas/v1_0/renderer_capabilities.json"),
            ),
        ] {
            let value: Value = match serde_json::from_str(text) {
                Ok(value) => value,
                Err(err) => panic!("vendored schema {name} is not valid JSON: {err}"),
            };
            documents.insert(format!("{base_uri}{name}"), value);
        }
        let catalog = permissive_catalog(&base_uri, &catalog_placeholder, json!({}), json!({}));
        Self {
            base_uri,
            catalog_placeholder,
            documents,
            catalog,
        }
    }

    pub fn with_catalog(mut self, catalog: Value) -> Result<Self, Vec<ValidationError>> {
        self.catalog = catalog;
        normalize_catalog(&mut self.catalog);
        let catalog = self.catalog.clone();
        self.validate_catalog(&catalog, "")?;
        Ok(self)
    }

    pub(super) fn base_uri(&self) -> &str {
        &self.base_uri
    }

    pub(super) fn catalog(&self) -> &Value {
        &self.catalog
    }

    pub(super) fn with_catalog_override(&self, catalog: Value) -> Self {
        let mut registry = self.clone();
        registry.catalog = catalog;
        normalize_catalog(&mut registry.catalog);
        registry
    }

    pub(super) fn with_permissive_catalog(&self) -> Self {
        let catalog = permissive_catalog(
            &self.base_uri,
            &self.catalog_placeholder,
            json!({"type": "object", "additionalProperties": true}),
            json!({"type": "object", "additionalProperties": true}),
        );
        self.with_catalog_override(catalog)
    }

    fn retriever(&self) -> LocalRetriever {
        LocalRetriever {
            base_uri: self.base_uri.clone(),
            catalog_placeholder: self.catalog_placeholder.clone(),
            documents: self.documents.clone(),
            catalog: self.catalog.clone(),
        }
    }

    pub(super) fn document(&self, name: &str) -> Result<&Value, Vec<ValidationError>> {
        self.documents
            .get(&format!("{}{name}", self.base_uri))
            .ok_or_else(|| {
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

    pub(super) fn run(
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

    pub fn validate_catalog(
        &self,
        catalog: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        CatalogValidator::new(self).validate(catalog, surface_id)
    }

    pub fn validate_agent_to_renderer(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolve_catalog: &dyn Fn(Option<&str>) -> Option<Value>,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        AgentMessageValidator::new(self, surface_id).validate_message(
            message,
            surface_default,
            resolve_catalog,
        )
    }

    pub fn validate_component(
        &self,
        component: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        AgentMessageValidator::new(self, surface_id).validate_component(component)
    }

    pub fn validate_function_call(
        &self,
        call: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        AgentMessageValidator::new(self, surface_id).validate_function_call(call)
    }

    pub fn validate_composition(
        &self,
        components: &[Value],
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let catalog = self.catalog.clone();
        self.validate_composition_with(components, &|_| Some(catalog.clone()), surface_id)
    }

    pub fn validate_composition_with(
        &self,
        components: &[Value],
        resolve: &dyn Fn(&str) -> Option<Value>,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        CompositionValidator::new(resolve, surface_id).validate(components)
    }

    pub fn validate_renderer_to_agent(
        &self,
        message: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let envelope = self.document("renderer_to_agent.json")?.clone();
        self.run(&envelope, message, surface_id)
    }

    pub fn validate_renderer_to_agent_with_catalog(
        &self,
        message: &Value,
        catalog: Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        self.validate_renderer_to_agent(message, surface_id)?;
        if let Some(call) = message.pointer("/callAgentFunction/callFunction") {
            let registry = self.with_catalog_override(catalog);
            registry.validate_function_call(call, surface_id)?;
        }
        Ok(())
    }

    pub fn validate_renderer_data_model(
        &self,
        message: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = self.document("renderer_data_model.json")?.clone();
        self.run(&schema, message, surface_id)
    }

    pub fn validate_renderer_capabilities(
        &self,
        capabilities: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = self.document("renderer_capabilities.json")?.clone();
        self.run(&schema, capabilities, surface_id)
    }

    pub fn validate_agent_capabilities(
        &self,
        capabilities: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let schema = self.document("agent_capabilities.json")?.clone();
        self.run(&schema, capabilities, surface_id)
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
        let result = registry.validate_agent_to_renderer(
            &message,
            message
                .pointer("/createSurface/catalogId")
                .and_then(Value::as_str),
            &|_| Some(catalog()),
            "s1",
        );
        assert!(result.is_ok(), "expected valid createSurface: {result:?}");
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

    fn catalog_without_defs() -> Value {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "https://example.com/no-defs-catalog.json",
            "catalogId": "https://example.com/no-defs-catalog.json",
            "protocolVersion": "1.0",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": { "const": "Text" },
                        "text": { "$ref": "common_types.json#/$defs/DynamicString" }
                    },
                    "required": ["component", "text"]
                }
            },
            "functions": {
                "ping": {
                    "type": "object",
                    "returnType": "void",
                    "properties": {
                        "@call": { "const": "ping" }
                    },
                    "required": ["@call"]
                }
            }
        })
    }

    #[test]
    fn validates_agent_to_renderer_with_catalog_omitting_defs() {
        let registry = StableSchemaRegistry::new();
        let catalog_id = "https://example.com/no-defs-catalog.json";
        let update_components = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [
                    { "id": "greeting", "component": "Text", "text": "Hello" }
                ]
            }
        });
        let update_result = registry.validate_agent_to_renderer(
            &update_components,
            Some(catalog_id),
            &|_| Some(catalog_without_defs()),
            "s1",
        );
        assert!(
            update_result.is_ok(),
            "expected valid updateComponents: {update_result:?}"
        );

        let call_renderer = json!({
            "version": "1.0",
            "callRendererFunction": {
                "functionCallId": "fc_1",
                "callFunction": {
                    "@call": "ping",
                    "catalogId": catalog_id
                }
            }
        });
        let call_result = registry.validate_agent_to_renderer(
            &call_renderer,
            Some(catalog_id),
            &|_| Some(catalog_without_defs()),
            "s1",
        );
        assert!(
            call_result.is_ok(),
            "expected valid callRendererFunction: {call_result:?}"
        );
    }

    #[test]
    fn validates_renderer_to_agent_with_catalog_omitting_defs() {
        let registry = StableSchemaRegistry::new();
        let catalog_id = "https://example.com/no-defs-catalog.json";
        let valid_call = json!({
            "version": "1.0",
            "callAgentFunction": {
                "surfaceId": "s1",
                "functionCallId": "fc_1",
                "callFunction": {
                    "@call": "ping",
                    "catalogId": catalog_id
                }
            }
        });
        let valid_result = registry.validate_renderer_to_agent_with_catalog(
            &valid_call,
            catalog_without_defs(),
            "s1",
        );
        assert!(
            valid_result.is_ok(),
            "expected valid callAgentFunction: {valid_result:?}"
        );

        let undeclared_call = json!({
            "version": "1.0",
            "callAgentFunction": {
                "surfaceId": "s1",
                "functionCallId": "fc_2",
                "callFunction": {
                    "@call": "unknownFn",
                    "catalogId": catalog_id
                }
            }
        });
        let errors = registry
            .validate_renderer_to_agent_with_catalog(&undeclared_call, catalog_without_defs(), "s1")
            .unwrap_err();
        assert!(!errors.is_empty());
        assert!(
            errors.iter().all(|error| error.code == "VALIDATION_FAILED"),
            "expected VALIDATION_FAILED errors, got: {errors:?}"
        );
    }
}
