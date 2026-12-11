use serde_json::{Map, Value};

use crate::ValidationError;

use super::catalog::custom_envelope_keys;
use super::messages::{AgentMessageValidator, CatalogRegistryCache};
use super::{escape_json_pointer, rebase_errors, StableSchemaRegistry};

pub(super) struct FunctionCallWalk<'a, 'b> {
    registry: &'a StableSchemaRegistry,
    surface_id: &'a str,
    surface_default: Option<&'a str>,
    component_registry: &'b StableSchemaRegistry,
    errors: Vec<ValidationError>,
}

impl<'a, 'b> FunctionCallWalk<'a, 'b> {
    pub(super) fn new(
        registry: &'a StableSchemaRegistry,
        surface_id: &'a str,
        surface_default: Option<&'a str>,
        component_registry: &'b StableSchemaRegistry,
    ) -> Self {
        Self {
            registry,
            surface_id,
            surface_default,
            component_registry,
            errors: Vec::new(),
        }
    }

    pub(super) fn into_errors(self) -> Vec<ValidationError> {
        self.errors
    }

    pub(super) fn walk_component(
        &mut self,
        component: &Value,
        component_path: &str,
        routed_legacy_catalog_id: bool,
        cache: &mut CatalogRegistryCache<'_>,
    ) {
        let Some(map) = component.as_object() else {
            return;
        };
        let custom = map
            .get("component")
            .and_then(Value::as_str)
            .map(|ty| custom_envelope_keys(self.component_registry.catalog(), ty))
            .unwrap_or_default();
        let mut skip = vec!["id", "component", "@catalogId", "@metadata"];
        if routed_legacy_catalog_id || !custom.contains("catalogId") {
            skip.push("catalogId");
        }
        if !custom.contains("metadata") {
            skip.push("metadata");
        }
        self.walk_object_children(map, component_path, &skip, cache);
    }

    pub(super) fn walk_object_children(
        &mut self,
        map: &Map<String, Value>,
        base_path: &str,
        skip: &[&str],
        cache: &mut CatalogRegistryCache<'_>,
    ) {
        for (key, value) in map {
            if skip.contains(&key.as_str()) {
                continue;
            }
            let escaped = escape_json_pointer(key);
            let child_path = format!("{base_path}/{escaped}");
            self.walk_value(value, &child_path, cache);
        }
    }

    fn walk_value(
        &mut self,
        value: &Value,
        current_path: &str,
        cache: &mut CatalogRegistryCache<'_>,
    ) {
        match value {
            Value::Object(map) => {
                if map.contains_key("@call") {
                    self.validate_call(value, map, current_path, cache);
                    self.walk_object_children(map, current_path, &["@call", "catalogId"], cache);
                } else {
                    self.walk_object_children(map, current_path, &[], cache);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let item_path = format!("{current_path}/{index}");
                    self.walk_value(item, &item_path, cache);
                }
            }
            _ => {}
        }
    }

    fn validate_call(
        &mut self,
        value: &Value,
        map: &Map<String, Value>,
        current_path: &str,
        cache: &mut CatalogRegistryCache<'_>,
    ) {
        let Some(call_name) = map.get("@call").and_then(Value::as_str) else {
            self.errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: current_path.to_string(),
                message: "Function call '@call' must be a string.".to_string(),
                function_call_id: None,
            });
            return;
        };
        if call_name.starts_with('@') {
            let registry = self.registry.with_envelope_function_call();
            if let Err(mut call_errors) =
                AgentMessageValidator::new(&registry, self.surface_id).validate_function_call(value)
            {
                rebase_errors(&mut call_errors, current_path);
                self.errors.extend(call_errors);
            }
            return;
        }
        let Some(fn_registry) = self.resolve_call_registry(call_name, map, current_path, cache)
        else {
            return;
        };
        if fn_registry
            .catalog()
            .get("functions")
            .and_then(|functions| functions.get(call_name))
            .and_then(|definition| definition.get("allowedCallers"))
            .and_then(Value::as_str)
            == Some("agentOnly")
        {
            self.errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: current_path.to_string(),
                message: format!(
                    "Function '{call_name}' cannot be called by renderer (allowedCallers is agentOnly)."
                ),
                function_call_id: None,
            });
        }
        if let Err(mut call_errors) =
            AgentMessageValidator::new(&fn_registry, self.surface_id).validate_function_call(value)
        {
            rebase_errors(&mut call_errors, current_path);
            self.errors.extend(call_errors);
        }
    }

    fn resolve_call_registry(
        &mut self,
        call_name: &str,
        map: &Map<String, Value>,
        current_path: &str,
        cache: &mut CatalogRegistryCache<'_>,
    ) -> Option<StableSchemaRegistry> {
        match map.get("catalogId") {
            Some(Value::String(id)) => match cache.resolve(Some(id)) {
                Some(registry) => Some(registry),
                None => {
                    self.errors.push(ValidationError {
                        code: "CATALOG_NOT_FOUND".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: current_path.to_string(),
                        message: format!(
                            "Catalog '{id}' not found for function call '{call_name}'."
                        ),
                        function_call_id: None,
                    });
                    None
                }
            },
            Some(_) => {
                self.errors.push(ValidationError {
                    code: "VALIDATION_FAILED".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: current_path.to_string(),
                    message: format!("Function call '{call_name}' has a non-string 'catalogId'."),
                    function_call_id: None,
                });
                None
            }
            None => match self.surface_default {
                Some(default_id) => match cache.resolve(Some(default_id)) {
                    Some(registry) => Some(registry),
                    None => {
                        self.errors.push(ValidationError {
                            code: "CATALOG_NOT_FOUND".to_string(),
                            surface_id: self.surface_id.to_string(),
                            path: current_path.to_string(),
                            message: format!(
                                "Catalog '{default_id}' not found for function call '{call_name}'."
                            ),
                            function_call_id: None,
                        });
                        None
                    }
                },
                None => Some(self.component_registry.clone()),
            },
        }
    }
}
