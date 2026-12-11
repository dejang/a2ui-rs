mod catalog;
mod component;
mod composition;
mod diagnostics;
mod messages;

use std::collections::HashMap;

use jsonschema::{Resource, Retrieve, Uri};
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

    pub(super) fn with_envelope_function_call(&self) -> Self {
        let mut registry = self.clone();
        let common_types_key = format!("{}common_types.json", self.base_uri);
        if let Some(function_call) = registry
            .documents
            .get_mut(&common_types_key)
            .and_then(|doc| doc.pointer_mut("/$defs/FunctionCall"))
        {
            *function_call = json!({
                "type": "object",
                "properties": {
                    "@call": { "type": "string" },
                    "args": {},
                    "catalogId": {}
                },
                "required": ["@call"],
                "additionalProperties": false
            });
        }
        registry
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

    pub(super) fn compile(
        &self,
        schema: &Value,
    ) -> Result<jsonschema::Validator, Vec<ValidationError>> {
        let root_id = schema.get("$id").and_then(Value::as_str);
        let mut options = jsonschema::options();
        for (uri, doc) in &self.documents {
            if root_id == Some(uri.as_str()) {
                continue;
            }
            if let Ok(resource) = Resource::from_contents(doc.clone()) {
                options.with_resource(uri.clone(), resource);
            }
        }
        options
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
        let registry = self.with_catalog_override(catalog);
        registry.validate_renderer_to_agent(message, surface_id)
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

pub(super) fn escape_json_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

pub(super) fn rebase_errors(errors: &mut [ValidationError], base: &str) {
    for error in errors {
        error.path = if error.path.is_empty() || error.path == "/" {
            base.to_string()
        } else if error.path.starts_with('/') {
            format!("{base}{}", error.path)
        } else {
            format!("{base}/{}", error.path)
        };
    }
}

pub(super) fn is_uax31_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '_' && !unicode_ident::is_xid_start(first) {
        return false;
    }
    chars.all(|character| character == '_' || unicode_ident::is_xid_continue(character))
}
