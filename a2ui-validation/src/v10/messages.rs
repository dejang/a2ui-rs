use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::ValidationError;

use super::catalog::custom_envelope_keys;
use super::component::ComponentValidator;
use super::{escape_json_pointer, rebase_errors, StableSchemaRegistry};

enum CatalogResolver<'a> {
    Values(&'a dyn Fn(Option<&str>) -> Option<Value>),
    Registries(&'a dyn Fn(Option<&str>) -> Option<StableSchemaRegistry>),
}

struct CatalogRegistryCache<'a> {
    base: &'a StableSchemaRegistry,
    resolver: CatalogResolver<'a>,
    by_id: HashMap<Option<String>, Option<StableSchemaRegistry>>,
    by_value: HashMap<Option<String>, Vec<StableSchemaRegistry>>,
}

impl<'a> CatalogRegistryCache<'a> {
    fn new(base: &'a StableSchemaRegistry, resolver: CatalogResolver<'a>) -> Self {
        Self {
            base,
            resolver,
            by_id: HashMap::new(),
            by_value: HashMap::new(),
        }
    }

    fn resolve(&mut self, catalog_id: Option<&str>) -> Option<StableSchemaRegistry> {
        let key = catalog_id.map(str::to_string);
        if let Some(cached) = self.by_id.get(&key) {
            return cached.clone();
        }
        let resolved = match self.resolver {
            CatalogResolver::Registries(resolve) => {
                resolve(catalog_id).map(|registry| registry.with_envelope_function_call())
            }
            CatalogResolver::Values(resolve) => resolve(catalog_id).map(|catalog| {
                if self.base.matches_catalog(&catalog) {
                    return self.base.with_envelope_function_call();
                }
                let bucket_key = catalog
                    .get("catalogId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let bucket = self.by_value.entry(bucket_key).or_default();
                if let Some(existing) = bucket.iter().find(|reg| reg.matches_catalog(&catalog)) {
                    return existing.clone();
                }
                let registry = self
                    .base
                    .with_catalog_override(catalog)
                    .with_envelope_function_call();
                bucket.push(registry.clone());
                registry
            }),
        };
        self.by_id.insert(key, resolved.clone());
        resolved
    }
}

struct MessageValidationState<'a> {
    registry: &'a StableSchemaRegistry,
    surface_id: &'a str,
    surface_default: Option<&'a str>,
    cache: CatalogRegistryCache<'a>,
    errors: Vec<ValidationError>,
}

impl<'a> MessageValidationState<'a> {
    fn new(
        registry: &'a StableSchemaRegistry,
        surface_id: &'a str,
        surface_default: Option<&'a str>,
        resolver: CatalogResolver<'a>,
    ) -> Self {
        Self {
            registry,
            surface_id,
            surface_default,
            cache: CatalogRegistryCache::new(registry, resolver),
            errors: Vec::new(),
        }
    }

    fn validate_indexed_component(&mut self, index: usize, component: &Value) {
        let component_path = format!("/components/{index}");
        let Some(map) = component.as_object() else {
            self.errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: component_path,
                message: "Component must be an object.".to_string(),
            });
            return;
        };
        let default_registry = self.cache.resolve(self.surface_default);
        let component_type = map.get("component").and_then(Value::as_str);
        let (catalog_ref, catalog_key, routed_legacy_catalog_id) = match map.get("@catalogId") {
            Some(Value::String(id)) => (Some(id.as_str()), Some("@catalogId"), false),
            Some(_) => (None, Some("@catalogId"), false),
            None => {
                let custom_bare_catalog = default_registry
                    .as_ref()
                    .zip(component_type)
                    .is_some_and(|(reg, ty)| {
                        custom_envelope_keys(reg.catalog(), ty).contains("catalogId")
                    });
                if custom_bare_catalog {
                    (None, None, false)
                } else {
                    match map.get("catalogId") {
                        Some(Value::String(id)) => (Some(id.as_str()), Some("catalogId"), true),
                        Some(_) => (None, Some("catalogId"), true),
                        None => (None, None, false),
                    }
                }
            }
        };

        let component_registry = match catalog_ref {
            Some(id) => self.cache.resolve(Some(id)),
            None => default_registry,
        };

        let Some(registry) = component_registry else {
            let mut header_errors = Vec::new();
            ComponentValidator::new(self.registry, self.surface_id)
                .with_routed_legacy_catalog_id(routed_legacy_catalog_id)
                .validate_header_without_catalog(map, &mut header_errors);
            rebase_errors(&mut header_errors, &component_path);
            self.errors.extend(header_errors);
            let key = catalog_key.unwrap_or("@catalogId");
            self.errors.push(ValidationError {
                code: "CATALOG_NOT_FOUND".to_string(),
                surface_id: self.surface_id.to_string(),
                path: format!("{component_path}/{key}"),
                message: format!("no catalog resolved for component {:?}", component_type),
            });
            return;
        };
        if let Err(mut component_errors) = ComponentValidator::new(&registry, self.surface_id)
            .with_routed_legacy_catalog_id(routed_legacy_catalog_id)
            .validate(component)
        {
            rebase_errors(&mut component_errors, &component_path);
            self.errors.extend(component_errors);
        }
        let mut walk = FunctionCallWalk {
            registry: self.registry,
            surface_id: self.surface_id,
            surface_default: self.surface_default,
            component_registry: &registry,
            cache: &mut self.cache,
            errors: &mut self.errors,
        };
        walk.walk_component(component, &component_path, routed_legacy_catalog_id);
    }

    fn validate_renderer_function_call(&mut self, call: &Value) {
        let call_path = "/callRendererFunction/callFunction";
        let catalog_id = match call.get("catalogId") {
            Some(Value::String(id)) => Some(id.as_str()),
            Some(_) => {
                self.errors.push(ValidationError {
                    code: "VALIDATION_FAILED".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: format!("{call_path}/catalogId"),
                    message: "callRendererFunction catalogId must be a string".to_string(),
                });
                return;
            }
            None => self.surface_default,
        };
        let Some(registry) = self.cache.resolve(catalog_id) else {
            self.errors.push(ValidationError {
                code: "CATALOG_NOT_FOUND".to_string(),
                surface_id: self.surface_id.to_string(),
                path: format!("{call_path}/catalogId"),
                message: "callRendererFunction requires a resolvable catalogId".to_string(),
            });
            return;
        };
        if let Err(mut call_errors) =
            AgentMessageValidator::new(&registry, self.surface_id).validate_function_call(call)
        {
            rebase_errors(&mut call_errors, call_path);
            self.errors.extend(call_errors);
        }
        if let Some(map) = call.as_object() {
            let mut walk = FunctionCallWalk {
                registry: self.registry,
                surface_id: self.surface_id,
                surface_default: self.surface_default,
                component_registry: &registry,
                cache: &mut self.cache,
                errors: &mut self.errors,
            };
            walk.walk_object_children(map, call_path, &["@call", "catalogId"]);
        }
    }
}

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
        self.validate_message_with_resolver(
            message,
            surface_default,
            CatalogResolver::Values(resolve_catalog),
        )
    }

    pub(super) fn validate_message_with_registries(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolve_registry: &dyn Fn(Option<&str>) -> Option<StableSchemaRegistry>,
    ) -> Result<(), Vec<ValidationError>> {
        self.validate_message_with_resolver(
            message,
            surface_default,
            CatalogResolver::Registries(resolve_registry),
        )
    }

    fn validate_message_with_resolver(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolver: CatalogResolver<'_>,
    ) -> Result<(), Vec<ValidationError>> {
        self.registry.run_cached(
            self.registry.agent_to_renderer_envelope_validator(),
            message,
            self.surface_id,
        )?;

        let mut state =
            MessageValidationState::new(self.registry, self.surface_id, surface_default, resolver);
        if let Some(path) = message
            .pointer("/updateDataModel/path")
            .and_then(Value::as_str)
        {
            if !path.starts_with('/') {
                state.errors.push(ValidationError {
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

        for (index, component) in components {
            state.validate_indexed_component(index, component);
        }

        if let Some(call) = message
            .pointer("/callRendererFunction/callFunction")
            .filter(|_| message.get("callRendererFunction").is_some())
        {
            state.validate_renderer_function_call(call);
        }

        if state.errors.is_empty() {
            Ok(())
        } else {
            Err(state.errors)
        }
    }

    pub(super) fn validate_component(&self, component: &Value) -> Result<(), Vec<ValidationError>> {
        ComponentValidator::new(self.registry, self.surface_id).validate(component)
    }

    pub(super) fn validate_function_call(&self, call: &Value) -> Result<(), Vec<ValidationError>> {
        let Some(call_name) = call.get("@call").and_then(Value::as_str) else {
            return self.registry.run_cached(
                self.registry.function_common_validator(),
                call,
                self.surface_id,
            );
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
        let compiled = self.registry.function_validator(call_name);
        let mut errors = match self.registry.run_cached(&compiled, call, self.surface_id) {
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
        self.registry.run_cached(
            self.registry.any_function_validator(),
            call,
            self.surface_id,
        )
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
            return self.registry.run_cached(
                self.registry.index_system_function_validator(),
                call,
                self.surface_id,
            );
        }
        Err(errors)
    }
}

struct FunctionCallWalk<'a, 'b, 'c> {
    registry: &'a StableSchemaRegistry,
    surface_id: &'a str,
    surface_default: Option<&'a str>,
    component_registry: &'b StableSchemaRegistry,
    cache: &'b mut CatalogRegistryCache<'c>,
    errors: &'b mut Vec<ValidationError>,
}

impl<'a, 'b, 'c> FunctionCallWalk<'a, 'b, 'c> {
    fn walk_component(
        &mut self,
        component: &Value,
        component_path: &str,
        routed_legacy_catalog_id: bool,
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
        self.walk_object_children(map, component_path, &skip);
    }

    fn walk_object_children(&mut self, map: &Map<String, Value>, base_path: &str, skip: &[&str]) {
        for (key, value) in map {
            if skip.contains(&key.as_str()) {
                continue;
            }
            let escaped = escape_json_pointer(key);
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
        let Some(fn_registry) = self.resolve_call_registry(call_name, map, current_path) else {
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
    ) -> Option<StableSchemaRegistry> {
        match map.get("catalogId") {
            Some(Value::String(id)) => match self.cache.resolve(Some(id)) {
                Some(registry) => Some(registry),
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
                Some(default_id) => match self.cache.resolve(Some(default_id)) {
                    Some(registry) => Some(registry),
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
                None => Some(self.component_registry.clone()),
            },
        }
    }
}
