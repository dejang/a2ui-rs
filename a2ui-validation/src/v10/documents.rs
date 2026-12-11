use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jsonschema::{Resource, Retrieve, Uri};
use serde_json::{json, Value};

use crate::ValidationError;

use super::catalog::permissive_catalog;

pub(super) type CompiledValidator = Result<Arc<jsonschema::Validator>, Vec<ValidationError>>;

pub(super) struct RegistryDocuments {
    base_uri: String,
    catalog_placeholder: String,
    documents: HashMap<String, Value>,
    envelope_documents: HashMap<String, Value>,
    permissive_catalog: Value,
    checks_root_schema: Value,
    common_type_names: HashSet<String>,
}

impl RegistryDocuments {
    pub(super) fn new() -> Self {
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
        let mut envelope_documents = documents.clone();
        let common_types_key = format!("{base_uri}common_types.json");
        if let Some(function_call) = envelope_documents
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
        let common_type_names: HashSet<String> = documents
            .get(&common_types_key)
            .and_then(|doc| doc.get("$defs"))
            .and_then(Value::as_object)
            .map(|defs| defs.keys().cloned().collect())
            .unwrap_or_default();
        let permissive = permissive_catalog(
            &base_uri,
            &catalog_placeholder,
            json!({"type": "object", "additionalProperties": true}),
            json!({"type": "object", "additionalProperties": true}),
        );
        let checks_root_schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{base_uri}__checks.json"),
            "type": "array",
            "items": { "$ref": "common_types.json#/$defs/CheckRule" }
        });
        Self {
            base_uri,
            catalog_placeholder,
            documents,
            envelope_documents,
            permissive_catalog: permissive,
            checks_root_schema,
            common_type_names,
        }
    }

    pub(super) fn base_uri(&self) -> &str {
        &self.base_uri
    }

    pub(super) fn common_type_names(&self) -> &HashSet<String> {
        &self.common_type_names
    }

    pub(super) fn default_catalog(&self) -> Value {
        permissive_catalog(
            &self.base_uri,
            &self.catalog_placeholder,
            json!({}),
            json!({
                "type": "object",
                "properties": {
                    "@call": { "not": { "const": "@index" } },
                    "args": { "type": "object" }
                }
            }),
        )
    }

    pub(super) fn checks_root_schema(&self) -> &Value {
        &self.checks_root_schema
    }

    pub(super) fn document(
        &self,
        name: &str,
        envelope_function_call: bool,
    ) -> Result<&Value, Vec<ValidationError>> {
        let documents = if envelope_function_call {
            &self.envelope_documents
        } else {
            &self.documents
        };
        documents
            .get(&format!("{}{name}", self.base_uri))
            .ok_or_else(|| {
                vec![ValidationError {
                    code: "SCHEMA_NOT_FOUND".to_string(),
                    surface_id: String::new(),
                    path: String::new(),
                    message: format!("vendored schema not registered: {name}"),
                    function_call_id: None,
                }]
            })
    }

    pub(super) fn compile(
        self: &Arc<Self>,
        schema: &Value,
        catalog: Option<Arc<Value>>,
        envelope_function_call: bool,
    ) -> CompiledValidator {
        let documents = if envelope_function_call {
            &self.envelope_documents
        } else {
            &self.documents
        };
        let root_id = schema.get("$id").and_then(Value::as_str);
        let mut options = jsonschema::options();
        for (uri, doc) in documents {
            if root_id == Some(uri.as_str()) {
                continue;
            }
            if let Ok(resource) = Resource::from_contents(doc.clone()) {
                options.with_resource(uri.clone(), resource);
            }
        }
        let retriever = LocalRetriever {
            docs: Arc::clone(self),
            catalog,
            envelope_function_call,
        };
        options
            .with_retriever(retriever)
            .build(schema)
            .map(Arc::new)
            .map_err(|error| {
                vec![ValidationError {
                    code: "SCHEMA_COMPILATION_ERROR".to_string(),
                    surface_id: String::new(),
                    path: "/".to_string(),
                    message: error.to_string(),
                    function_call_id: None,
                }]
            })
    }
}

struct LocalRetriever {
    docs: Arc<RegistryDocuments>,
    catalog: Option<Arc<Value>>,
    envelope_function_call: bool,
}

impl Retrieve for LocalRetriever {
    fn retrieve(&self, uri: &Uri<&str>) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let raw = uri.as_str();
        let documents = if self.envelope_function_call {
            &self.docs.envelope_documents
        } else {
            &self.docs.documents
        };
        if let Some(doc) = documents.get(raw) {
            return Ok(doc.clone());
        }
        let file = raw.rsplit('/').next().unwrap_or(raw);
        if file.starts_with(&self.docs.catalog_placeholder) {
            return match &self.catalog {
                Some(catalog) => Ok(catalog.as_ref().clone()),
                None => Ok(self.docs.permissive_catalog.clone()),
            };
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
                return documents
                    .get(&format!("{}{name}", self.docs.base_uri))
                    .cloned()
                    .ok_or_else(|| format!("vendored schema not registered: {name}").into());
            }
        }
        Err(format!("refusing to resolve non-local schema reference: {raw}").into())
    }
}
