use serde_json::{json, Value};

use crate::ValidationError;

use super::StableSchemaRegistry;

pub(super) struct CatalogValidator<'a> {
    registry: &'a StableSchemaRegistry,
}

impl<'a> CatalogValidator<'a> {
    pub(super) fn new(registry: &'a StableSchemaRegistry) -> Self {
        Self { registry }
    }

    pub(super) fn validate(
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
        if let Some(reference) = self.find_forbidden_ref(catalog) {
            return Err(vec![ValidationError {
                code: "CATALOG_ERROR".to_string(),
                surface_id: surface_id.to_string(),
                path: "/$ref".to_string(),
                message: format!(
                    "catalog $ref {reference:?} is not local, its own components/functions, or common_types.json"
                ),
            }]);
        }
        let schema = self.registry.document("catalog_definition.json")?.clone();
        self.registry
            .run(&schema, catalog, surface_id)
            .map_err(|mut errors| {
                for error in &mut errors {
                    error.code = "CATALOG_ERROR".to_string();
                }
                errors
            })
    }

    fn find_forbidden_ref(&self, value: &Value) -> Option<String> {
        let common_types_url = format!("{}common_types.json", self.registry.base_uri());
        let common_types_prefix = format!("{common_types_url}#");
        match value {
            Value::Object(map) => {
                if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                    let allowed = reference.starts_with('#')
                        || reference == "common_types.json"
                        || reference.starts_with("common_types.json#")
                        || reference == common_types_url
                        || reference.starts_with(&common_types_prefix);
                    if !allowed {
                        return Some(reference.to_string());
                    }
                }
                for nested in map.values() {
                    if let Some(reference) = self.find_forbidden_ref(nested) {
                        return Some(reference);
                    }
                }
                None
            }
            Value::Array(items) => items.iter().find_map(|item| self.find_forbidden_ref(item)),
            _ => None,
        }
    }
}

pub(super) fn normalize_catalog(catalog: &mut Value) {
    let Some(object) = catalog.as_object_mut() else {
        return;
    };
    let (has_any_component, has_any_function) = object
        .get("$defs")
        .and_then(Value::as_object)
        .map(|defs| {
            (
                defs.contains_key("anyComponent"),
                defs.contains_key("anyFunction"),
            )
        })
        .unwrap_or((false, false));
    if has_any_component && has_any_function {
        return;
    }
    let components = (!has_any_component).then(|| {
        object
            .get("components")
            .and_then(Value::as_object)
            .map(|components| {
                components
                    .keys()
                    .map(|name| json!({"$ref": format!("#/components/{name}")}))
                    .collect::<Vec<Value>>()
            })
            .unwrap_or_default()
    });
    let functions = (!has_any_function).then(|| {
        object
            .get("functions")
            .and_then(Value::as_object)
            .map(|functions| {
                functions
                    .keys()
                    .map(|name| json!({"$ref": format!("#/functions/{name}")}))
                    .collect::<Vec<Value>>()
            })
            .unwrap_or_default()
    });
    let defs = object
        .entry("$defs".to_string())
        .or_insert_with(|| json!({}));
    if let Some(defs) = defs.as_object_mut() {
        if let Some(components) = components {
            defs.insert(
                "anyComponent".to_string(),
                if components.is_empty() {
                    json!({"not": {}})
                } else {
                    json!({"oneOf": components})
                },
            );
        }
        if let Some(functions) = functions {
            defs.insert(
                "anyFunction".to_string(),
                if functions.is_empty() {
                    json!({"not": {}})
                } else {
                    json!({"oneOf": functions})
                },
            );
        }
    }
}

pub(super) fn permissive_catalog(
    base_uri: &str,
    placeholder: &str,
    any_component: Value,
    any_function: Value,
) -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": format!("{base_uri}{placeholder}"),
        "catalogId": "a2ui-rs/permissive",
        "protocolVersion": "1.0",
        "$defs": {
            "anyComponent": any_component,
            "anyFunction": any_function
        }
    })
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
        let result = StableSchemaRegistry::new().with_catalog(catalog);
        assert!(result.is_ok());
    }
}
