use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::ValidationError;

use super::cache::AgentActionSchema;
use super::catalog::custom_envelope_keys;
use super::component::ComponentValidator;
use super::diagnostics::run_formatted;
use super::functions::FunctionCallWalk;
use super::{rebase_errors, StableSchemaRegistry};

enum CatalogResolver<'a> {
    Values(&'a dyn Fn(Option<&str>) -> Option<Value>),
    Registries(&'a dyn Fn(Option<&str>) -> Option<StableSchemaRegistry>),
}

pub(super) struct CatalogRegistryCache<'a> {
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

    pub(super) fn resolve(&mut self, catalog_id: Option<&str>) -> Option<StableSchemaRegistry> {
        let key = catalog_id.map(str::to_string);
        if let Some(cached) = self.by_id.get(&key) {
            return cached.clone();
        }
        let resolved = match self.resolver {
            CatalogResolver::Registries(resolve) => resolve(catalog_id)
                .filter(|registry| {
                    registry
                        .catalog()
                        .get("protocolVersion")
                        .and_then(Value::as_str)
                        == Some("1.0")
                })
                .map(|registry| registry.with_envelope_function_call()),
            CatalogResolver::Values(resolve) => resolve(catalog_id).and_then(|catalog| {
                if catalog.get("protocolVersion").and_then(Value::as_str) != Some("1.0") {
                    return None;
                }
                if self.base.matches_catalog(&catalog) {
                    return Some(self.base.with_envelope_function_call());
                }
                let bucket_key = catalog
                    .get("catalogId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let bucket = self.by_value.entry(bucket_key).or_default();
                if let Some(existing) = bucket.iter().find(|reg| reg.matches_catalog(&catalog)) {
                    return Some(existing.clone());
                }
                let registry = self
                    .base
                    .with_catalog_override(catalog)
                    .with_envelope_function_call();
                bucket.push(registry.clone());
                Some(registry)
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
                function_call_id: None,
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
                function_call_id: None,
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
        let mut walk = FunctionCallWalk::new(
            self.registry,
            self.surface_id,
            self.surface_default,
            &registry,
        );
        walk.walk_component(
            component,
            &component_path,
            routed_legacy_catalog_id,
            &mut self.cache,
        );
        self.errors.extend(walk.into_errors());
    }

    fn validate_renderer_function_call(&mut self, call: &Value, function_call_id: Option<&str>) {
        let call_path = "/callFunction";
        let mut call_errors = Vec::new();
        let catalog_id = match call.get("catalogId") {
            Some(Value::String(id)) => Some(id.as_str()),
            Some(_) => {
                call_errors.push(ValidationError {
                    code: "INVALID_FUNCTION_CALL".to_string(),
                    surface_id: String::new(),
                    path: format!("{call_path}/catalogId"),
                    message: "callRendererFunction catalogId must be a string".to_string(),
                    function_call_id: function_call_id.map(str::to_string),
                });
                self.errors.extend(call_errors);
                return;
            }
            None => self.surface_default,
        };
        let Some(registry) = self.cache.resolve(catalog_id) else {
            call_errors.push(ValidationError {
                code: "INVALID_FUNCTION_CALL".to_string(),
                surface_id: String::new(),
                path: format!("{call_path}/catalogId"),
                message: match catalog_id {
                    Some(id) => format!("Catalog '{id}' not found for callRendererFunction."),
                    None => "callRendererFunction requires a resolvable catalogId".to_string(),
                },
                function_call_id: function_call_id.map(str::to_string),
            });
            self.errors.extend(call_errors);
            return;
        };
        if let Err(mut fn_errors) =
            AgentMessageValidator::new(&registry, "").validate_function_call(call)
        {
            rebase_errors(&mut fn_errors, call_path);
            call_errors.extend(fn_errors);
        }
        if let Some(map) = call.as_object() {
            let mut walk =
                FunctionCallWalk::new(self.registry, "", self.surface_default, &registry);
            walk.walk_object_children(map, call_path, &["@call", "catalogId"], &mut self.cache);
            call_errors.extend(walk.into_errors());
        }
        apply_renderer_function_error_mapping(&mut call_errors, function_call_id);
        self.errors.extend(call_errors);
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

    fn validate_envelope(&self, message: &Value) -> Result<(), Vec<ValidationError>> {
        let actions = [
            ("createSurface", AgentActionSchema::CreateSurface),
            ("updateComponents", AgentActionSchema::UpdateComponents),
            ("updateDataModel", AgentActionSchema::UpdateDataModel),
            ("deleteSurface", AgentActionSchema::DeleteSurface),
            (
                "callRendererFunction",
                AgentActionSchema::CallRendererFunction,
            ),
            (
                "agentFunctionResponse",
                AgentActionSchema::AgentFunctionResponse,
            ),
        ];
        let single_action = message.as_object().and_then(|map| {
            let mut found = None;
            for (key, schema) in actions {
                if map.contains_key(key) {
                    if found.is_some() {
                        return None;
                    }
                    found = Some((key, schema));
                }
            }
            found
        });
        let Some((action_key, action_schema)) = single_action else {
            return self.registry.run_cached(
                self.registry.agent_to_renderer_envelope_validator(),
                message,
                self.surface_id,
            );
        };
        let compiled = self.registry.agent_action_validator(action_schema);
        match run_formatted(compiled, message, self.surface_id) {
            Ok(()) => Ok(()),
            Err(mut errors) => {
                let exact = format!("/{action_key}");
                let prefix = format!("/{action_key}/");
                for error in &mut errors {
                    if error.path == exact {
                        error.path.clear();
                    } else if let Some(rest) = error.path.strip_prefix(&prefix) {
                        error.path = format!("/{rest}");
                    }
                }
                if action_key == "callRendererFunction" {
                    let function_call_id = message
                        .pointer("/callRendererFunction/functionCallId")
                        .and_then(Value::as_str);
                    apply_renderer_function_error_mapping(&mut errors, function_call_id);
                }
                Err(errors)
            }
        }
    }

    fn validate_message_with_resolver(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolver: CatalogResolver<'_>,
    ) -> Result<(), Vec<ValidationError>> {
        self.validate_envelope(message)?;

        let mut state =
            MessageValidationState::new(self.registry, self.surface_id, surface_default, resolver);

        if let Some(catalog_id) = message
            .pointer("/createSurface/catalogId")
            .and_then(Value::as_str)
        {
            if state.cache.resolve(Some(catalog_id)).is_none() {
                state.errors.push(ValidationError {
                    code: "CATALOG_NOT_FOUND".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: "/catalogId".to_string(),
                    message: format!("Catalog '{catalog_id}' not found."),
                    function_call_id: None,
                });
            }
        }

        if let Some(path) = message
            .pointer("/updateDataModel/path")
            .and_then(Value::as_str)
        {
            self.validate_update_data_model_path(path, &mut state.errors);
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

        let mut seen_ids = HashSet::new();
        for (index, component) in components {
            if let Some(id) = component
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            {
                if !seen_ids.insert(id) {
                    state.errors.push(ValidationError {
                        code: "INTEGRITY_ERROR".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: format!("/components/{index}/id"),
                        message: format!("Duplicate component id '{id}' in batch."),
                        function_call_id: None,
                    });
                }
            }
            state.validate_indexed_component(index, component);
        }

        if let Some(call) = message
            .pointer("/callRendererFunction/callFunction")
            .filter(|_| message.get("callRendererFunction").is_some())
        {
            let function_call_id = message
                .pointer("/callRendererFunction/functionCallId")
                .and_then(Value::as_str);
            state.validate_renderer_function_call(call, function_call_id);
        }

        if state.errors.is_empty() {
            Ok(())
        } else {
            Err(state.errors)
        }
    }

    fn validate_update_data_model_path(&self, path: &str, errors: &mut Vec<ValidationError>) {
        if !path.starts_with('/') {
            errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: "/path".to_string(),
                message: format!("Invalid JSON Pointer path {path:?}: must start with '/'"),
                function_call_id: None,
            });
            return;
        }
        let bytes = path.as_bytes();
        let mut idx = 0;
        while idx < bytes.len() {
            if bytes[idx] == b'~' {
                let valid_escape = bytes
                    .get(idx + 1)
                    .is_some_and(|next| *next == b'0' || *next == b'1');
                if !valid_escape {
                    errors.push(ValidationError {
                        code: "VALIDATION_FAILED".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: "/path".to_string(),
                        message: format!("Invalid JSON Pointer escape sequence in path {path:?}"),
                        function_call_id: None,
                    });
                    return;
                }
                idx += 2;
            } else {
                idx += 1;
            }
        }
        for raw_segment in path[1..].split('/') {
            let segment = raw_segment.replace("~1", "/").replace("~0", "~");
            if matches!(segment.as_str(), "__proto__" | "constructor" | "prototype") {
                errors.push(ValidationError {
                    code: "DATA_ERROR".to_string(),
                    surface_id: self.surface_id.to_string(),
                    path: "/path".to_string(),
                    message: format!(
                        "Forbidden prototype-pollution segment '{segment}' in updateDataModel path {path:?}"
                    ),
                    function_call_id: None,
                });
                return;
            }
        }
    }

    pub(super) fn validate_component(&self, component: &Value) -> Result<(), Vec<ValidationError>> {
        ComponentValidator::new(self.registry, self.surface_id).validate(component)
    }

    pub(super) fn validate_function_call(&self, call: &Value) -> Result<(), Vec<ValidationError>> {
        let Some(call_name) = call.get("@call").and_then(Value::as_str) else {
            return run_formatted(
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
                function_call_id: None,
            }]);
        }
        let compiled = self.registry.function_validator(call_name);
        let mut errors = match run_formatted(&compiled, call, self.surface_id) {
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
                function_call_id: None,
            });
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        run_formatted(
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
                function_call_id: None,
            });
        }
        if call_name != "@index" {
            errors.push(ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: self.surface_id.to_string(),
                path: String::new(),
                message: format!("Unrecognized function '{call_name}'"),
                function_call_id: None,
            });
        } else if errors.is_empty() {
            return run_formatted(
                self.registry.index_system_function_validator(),
                call,
                self.surface_id,
            );
        }
        Err(errors)
    }
}

fn apply_renderer_function_error_mapping(
    errors: &mut [ValidationError],
    function_call_id: Option<&str>,
) {
    for error in errors {
        error.code = "INVALID_FUNCTION_CALL".to_string();
        error.surface_id.clear();
        error.function_call_id = function_call_id.map(str::to_string);
    }
}
