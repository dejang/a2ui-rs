use serde_json::{json, Value};

use crate::ValidationError;

use super::StableSchemaRegistry;

pub(super) struct AgentMessageValidator<'a> {
    registry: &'a StableSchemaRegistry,
    surface_id: &'a str,
}

impl<'a> AgentMessageValidator<'a> {
    pub(super) fn new(registry: &'a StableSchemaRegistry, surface_id: &'a str) -> Self {
        Self {
            registry,
            surface_id,
        }
    }

    pub(super) fn validate_message(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolve_catalog: &dyn Fn(Option<&str>) -> Option<Value>,
    ) -> Result<(), Vec<ValidationError>> {
        let envelope = self.registry.document("agent_to_renderer.json")?.clone();
        let envelope_registry = self.registry.with_permissive_catalog();
        envelope_registry.run(&envelope, message, self.surface_id)?;

        let mut errors = Vec::new();
        if let Some(path) = message
            .pointer("/updateDataModel/path")
            .and_then(Value::as_str)
        {
            if !path.starts_with('/') {
                errors.push(ValidationError {
                    code: "INVALID_PATH".to_string(),
                    surface_id: self.surface_id.to_string(),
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
                        surface_id: self.surface_id.to_string(),
                        path: format!("/components/{index}/id"),
                        message: format!("component id {id:?} is not a UAX #31 identifier"),
                    });
                }
            }
            if let Some(component_type) = component.get("component").and_then(Value::as_str) {
                if !is_uax31_identifier(component_type) {
                    errors.push(ValidationError {
                        code: "INVALID_IDENTIFIER".to_string(),
                        surface_id: self.surface_id.to_string(),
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
                    surface_id: self.surface_id.to_string(),
                    path: format!("/components/{index}/@catalogId"),
                    message: format!(
                        "no catalog resolved for component {:?}",
                        component.get("component").and_then(Value::as_str)
                    ),
                }]
            })?;
            let registry = self.registry.with_catalog_override(catalog);
            let scoped = AgentMessageValidator::new(&registry, self.surface_id);
            scoped.validate_component(component).map_err(|mut errors| {
                for error in &mut errors {
                    error.path = format!("/components/{index}{}", error.path);
                }
                errors
            })?;
            scoped.validate_function_calls_in(component)?;
        }

        if let Some(call) = message
            .pointer("/callRendererFunction/callFunction")
            .filter(|_| message.get("callRendererFunction").is_some())
        {
            let explicit = call.get("catalogId").and_then(Value::as_str);
            let catalog = resolve_catalog(explicit.or(surface_default)).ok_or_else(|| {
                vec![ValidationError {
                    code: "CATALOG_NOT_FOUND".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: "/callRendererFunction/callFunction/catalogId".to_string(),
                    message: "callRendererFunction requires a resolvable catalogId".to_string(),
                }]
            })?;
            let registry = self.registry.with_catalog_override(catalog);
            AgentMessageValidator::new(&registry, self.surface_id).validate_function_call(call)?;
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub(super) fn validate_component(&self, component: &Value) -> Result<(), Vec<ValidationError>> {
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{}__component.json", self.registry.base_uri()),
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
        self.registry.run(&schema, component, self.surface_id)
    }

    pub(super) fn validate_function_call(&self, call: &Value) -> Result<(), Vec<ValidationError>> {
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{}__function_call.json", self.registry.base_uri()),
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
        self.registry.run(&schema, call, self.surface_id)
    }

    fn validate_function_calls_in(&self, value: &Value) -> Result<(), Vec<ValidationError>> {
        match value {
            Value::Object(map) => {
                if let Some(call) = map.get("@call").and_then(Value::as_str) {
                    if !call.starts_with('@') {
                        let allowed = self
                            .registry
                            .catalog()
                            .pointer(&format!("/functions/{call}/allowedCallers"))
                            .and_then(Value::as_str);
                        if allowed == Some("agentOnly") {
                            return Err(vec![ValidationError {
                                code: "INVALID_FUNCTION_CALL".to_string(),
                                surface_id: self.surface_id.to_string(),
                                path: "/@call".to_string(),
                                message: format!(
                                    "function {call:?} is agentOnly and cannot be bound to a component"
                                ),
                            }]);
                        }
                    }
                    self.validate_function_call(value)?;
                }
                for nested in map.values() {
                    self.validate_function_calls_in(nested)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.validate_function_calls_in(item)?;
                }
            }
            _ => {}
        }
        Ok(())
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
