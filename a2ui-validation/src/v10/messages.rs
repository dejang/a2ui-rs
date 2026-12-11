use serde_json::{json, Map, Value};

use crate::ValidationError;

use super::catalog::encode_ref_segment;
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
        let envelope_registry = self
            .registry
            .with_permissive_catalog()
            .with_envelope_function_call();
        envelope_registry.run(&envelope, message, self.surface_id)?;

        let mut errors = Vec::new();
        if let Some(path) = message
            .pointer("/updateDataModel/path")
            .and_then(Value::as_str)
        {
            if !path.starts_with('/') {
                errors.push(ValidationError {
                    code: "VALIDATION_FAILED".to_string(),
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
            self.validate_component_identifiers(*index, component, &mut errors);
        }

        for (index, component) in components {
            self.validate_indexed_component(
                index,
                component,
                surface_default,
                resolve_catalog,
                &mut errors,
            );
        }

        if let Some(call) = message
            .pointer("/callRendererFunction/callFunction")
            .filter(|_| message.get("callRendererFunction").is_some())
        {
            self.validate_renderer_function_call(
                call,
                surface_default,
                resolve_catalog,
                &mut errors,
            );
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn validate_component_identifiers(
        &self,
        index: usize,
        component: &Value,
        errors: &mut Vec<ValidationError>,
    ) {
        if let Some(id) = component.get("id").and_then(Value::as_str) {
            if !is_uax31_identifier(id) {
                errors.push(ValidationError {
                    code: "VALIDATION_FAILED".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: format!("/components/{index}/id"),
                    message: format!("Component id '{id}' must be a valid UAX #31 identifier"),
                });
            }
        }
        if let Some(component_type) = component.get("component").and_then(Value::as_str) {
            if !is_uax31_identifier(component_type) {
                errors.push(ValidationError {
                    code: "VALIDATION_FAILED".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: format!("/components/{index}/component"),
                    message: format!(
                        "Component type '{component_type}' must be a valid UAX #31 identifier"
                    ),
                });
            }
        }
    }

    fn validate_indexed_component(
        &self,
        index: usize,
        component: &Value,
        surface_default: Option<&str>,
        resolve_catalog: &dyn Fn(Option<&str>) -> Option<Value>,
        errors: &mut Vec<ValidationError>,
    ) {
        let explicit = component.get("@catalogId").and_then(Value::as_str);
        let Some(catalog) = resolve_catalog(explicit.or(surface_default)) else {
            errors.push(ValidationError {
                code: "CATALOG_NOT_FOUND".to_string(),
                surface_id: self.surface_id.to_string(),
                path: format!("/components/{index}/@catalogId"),
                message: format!(
                    "no catalog resolved for component {:?}",
                    component.get("component").and_then(Value::as_str)
                ),
            });
            return;
        };
        let component_path = format!("/components/{index}");
        let registry = self
            .registry
            .with_catalog_override(catalog.clone())
            .with_envelope_function_call();
        let scoped = AgentMessageValidator::new(&registry, self.surface_id);
        if let Err(mut component_errors) = scoped.validate_component(component) {
            rebase_errors(&mut component_errors, &component_path);
            errors.extend(component_errors);
        }
        let mut walk = FunctionCallWalk {
            registry: self.registry,
            surface_id: self.surface_id,
            surface_default,
            component_catalog: &catalog,
            resolve_catalog,
            errors,
        };
        walk.walk_component(component, &component_path);
    }

    fn validate_renderer_function_call(
        &self,
        call: &Value,
        surface_default: Option<&str>,
        resolve_catalog: &dyn Fn(Option<&str>) -> Option<Value>,
        errors: &mut Vec<ValidationError>,
    ) {
        let call_path = "/callRendererFunction/callFunction";
        let catalog_id = match call.get("catalogId") {
            Some(Value::String(id)) => Some(id.as_str()),
            Some(_) => {
                errors.push(ValidationError {
                    code: "VALIDATION_FAILED".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: format!("{call_path}/catalogId"),
                    message: "callRendererFunction catalogId must be a string".to_string(),
                });
                return;
            }
            None => surface_default,
        };
        let Some(catalog) = resolve_catalog(catalog_id) else {
            errors.push(ValidationError {
                code: "CATALOG_NOT_FOUND".to_string(),
                surface_id: self.surface_id.to_string(),
                path: format!("{call_path}/catalogId"),
                message: "callRendererFunction requires a resolvable catalogId".to_string(),
            });
            return;
        };
        let registry = self
            .registry
            .with_catalog_override(catalog.clone())
            .with_envelope_function_call();
        if let Err(mut call_errors) =
            AgentMessageValidator::new(&registry, self.surface_id).validate_function_call(call)
        {
            rebase_errors(&mut call_errors, call_path);
            errors.extend(call_errors);
        }
        if let Some(map) = call.as_object() {
            let mut walk = FunctionCallWalk {
                registry: self.registry,
                surface_id: self.surface_id,
                surface_default,
                component_catalog: &catalog,
                resolve_catalog,
                errors,
            };
            walk.walk_object_children(map, call_path, &["@call", "catalogId"]);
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
        let Some(call_name) = call.get("@call").and_then(Value::as_str) else {
            let schema = json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": format!("{}__function_call.json", self.registry.base_uri()),
                "$ref": "common_types.json#/$defs/FunctionCommon"
            });
            return self.registry.run(&schema, call, self.surface_id);
        };
        if call_name.starts_with('@') {
            return self.validate_system_function_call(call, call_name);
        }
        if self
            .registry
            .catalog()
            .get("functions")
            .and_then(|functions| functions.get(call_name))
            .is_none()
        {
            return Err(vec![ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: String::new(),
                message: format!("Unrecognized function '{call_name}'"),
            }]);
        }
        let encoded = encode_ref_segment(call_name);
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{}__function_call.json", self.registry.base_uri()),
            "allOf": [
                { "$ref": "common_types.json#/$defs/FunctionCommon" },
                { "$ref": format!("catalog.json#/functions/{encoded}") }
            ],
            "unevaluatedProperties": false
        });
        let mut errors = match self.registry.run(&schema, call, self.surface_id) {
            Ok(()) => Vec::new(),
            Err(schema_errors) => schema_errors,
        };
        if call.get("args").is_some_and(|args| !args.is_object())
            && !errors.iter().any(|error| error.path == "/args")
        {
            errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: "/args".to_string(),
                message: format!("Function call '{call_name}' 'args' must be an object."),
            });
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let any_schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{}__function_call_any.json", self.registry.base_uri()),
            "allOf": [
                { "$ref": "common_types.json#/$defs/FunctionCommon" },
                { "$ref": "catalog.json#/$defs/anyFunction" }
            ],
            "unevaluatedProperties": false
        });
        self.registry.run(&any_schema, call, self.surface_id)
    }

    fn validate_system_function_call(
        &self,
        call: &Value,
        call_name: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();
        if call.get("catalogId").is_some() {
            errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: String::new(),
                message: format!(
                    "System function '{call_name}' belongs to no catalog and must not name a catalogId."
                ),
            });
        }
        if call_name != "@index" {
            errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: String::new(),
                message: format!("Unrecognized function '{call_name}'"),
            });
        } else if errors.is_empty() {
            let schema = json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": format!("{}__function_call.json", self.registry.base_uri()),
                "$ref": "common_types.json#/$defs/IndexSystemFunction"
            });
            return self.registry.run(&schema, call, self.surface_id);
        }
        Err(errors)
    }
}

struct FunctionCallWalk<'a> {
    registry: &'a StableSchemaRegistry,
    surface_id: &'a str,
    surface_default: Option<&'a str>,
    component_catalog: &'a Value,
    resolve_catalog: &'a dyn Fn(Option<&str>) -> Option<Value>,
    errors: &'a mut Vec<ValidationError>,
}

impl<'a> FunctionCallWalk<'a> {
    fn walk_component(&mut self, component: &Value, component_path: &str) {
        let Some(map) = component.as_object() else {
            return;
        };
        self.walk_object_children(
            map,
            component_path,
            &["id", "component", "@catalogId", "@metadata"],
        );
    }

    fn walk_object_children(&mut self, map: &Map<String, Value>, base_path: &str, skip: &[&str]) {
        for (key, value) in map {
            if skip.contains(&key.as_str()) {
                continue;
            }
            let escaped = key.replace('~', "~0").replace('/', "~1");
            let child_path = format!("{base_path}/{escaped}");
            self.walk_value(value, &child_path);
        }
    }

    fn walk_value(&mut self, value: &Value, current_path: &str) {
        match value {
            Value::Object(map) => {
                if map.contains_key("@call") {
                    self.validate_call(value, map, current_path);
                    self.walk_object_children(map, current_path, &["@call", "catalogId"]);
                } else {
                    self.walk_object_children(map, current_path, &[]);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let item_path = format!("{current_path}/{index}");
                    self.walk_value(item, &item_path);
                }
            }
            _ => {}
        }
    }

    fn validate_call(&mut self, value: &Value, map: &Map<String, Value>, current_path: &str) {
        let Some(call_name) = map.get("@call").and_then(Value::as_str) else {
            self.errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: current_path.to_string(),
                message: "Function call '@call' must be a string.".to_string(),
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
        let Some(fn_catalog) = self.resolve_call_catalog(call_name, map, current_path) else {
            return;
        };
        if fn_catalog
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
            });
        }
        let registry = self
            .registry
            .with_catalog_override(fn_catalog)
            .with_envelope_function_call();
        if let Err(mut call_errors) =
            AgentMessageValidator::new(&registry, self.surface_id).validate_function_call(value)
        {
            rebase_errors(&mut call_errors, current_path);
            self.errors.extend(call_errors);
        }
    }

    fn resolve_call_catalog(
        &mut self,
        call_name: &str,
        map: &Map<String, Value>,
        current_path: &str,
    ) -> Option<Value> {
        match map.get("catalogId") {
            Some(Value::String(id)) => match (self.resolve_catalog)(Some(id)) {
                Some(catalog) => Some(catalog),
                None => {
                    self.errors.push(ValidationError {
                        code: "CATALOG_NOT_FOUND".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: current_path.to_string(),
                        message: format!(
                            "Catalog '{id}' not found for function call '{call_name}'."
                        ),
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
                });
                None
            }
            None => match self.surface_default {
                Some(default_id) => match (self.resolve_catalog)(Some(default_id)) {
                    Some(catalog) => Some(catalog),
                    None => {
                        self.errors.push(ValidationError {
                            code: "CATALOG_NOT_FOUND".to_string(),
                            surface_id: self.surface_id.to_string(),
                            path: current_path.to_string(),
                            message: format!(
                                "Catalog '{default_id}' not found for function call '{call_name}'."
                            ),
                        });
                        None
                    }
                },
                None => Some(self.component_catalog.clone()),
            },
        }
    }
}

fn rebase_errors(errors: &mut [ValidationError], base: &str) {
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
