use std::collections::HashSet;

use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Value};

use crate::ValidationError;

use super::{escape_json_pointer, StableSchemaRegistry};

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
                    function_call_id: None,
                }]);
            }
            None => {
                return Err(vec![ValidationError {
                    code: "CATALOG_ERROR".to_string(),
                    surface_id: surface_id.to_string(),
                    path: "/protocolVersion".to_string(),
                    message: "A2UI 1.0 catalogs must declare \"protocolVersion\": \"1.0\""
                        .to_string(),
                    function_call_id: None,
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
                function_call_id: None,
            }]);
        }
        let compiled = self.registry.catalog_definition_validator();
        self.registry
            .run_cached(compiled, catalog, surface_id)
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

pub(super) fn encode_ref_segment(name: &str) -> String {
    let pointer = name.replace('~', "~0").replace('/', "~1");
    utf8_percent_encode(&pointer, NON_ALPHANUMERIC).to_string()
}

fn build_ref_union(object: &serde_json::Map<String, Value>, section: &str) -> Value {
    let refs: Vec<Value> = object
        .get(section)
        .and_then(Value::as_object)
        .map(|entries| {
            entries
                .keys()
                .map(|name| {
                    let encoded = encode_ref_segment(name);
                    json!({"$ref": format!("#/{section}/{encoded}")})
                })
                .collect()
        })
        .unwrap_or_default();
    if refs.is_empty() {
        json!({"not": {}})
    } else {
        json!({"oneOf": refs})
    }
}

fn has_rewritable_common_ref(
    value: &Value,
    local_defs: &HashSet<&str>,
    common_defs: &HashSet<String>,
) -> bool {
    match value {
        Value::Object(map) => {
            if let Some(rest) = map
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|reference| reference.strip_prefix("#/$defs/"))
            {
                let def_name = rest.split('/').next().unwrap_or("");
                if !local_defs.contains(def_name) && common_defs.contains(def_name) {
                    return true;
                }
            }
            map.values()
                .any(|nested| has_rewritable_common_ref(nested, local_defs, common_defs))
        }
        Value::Array(items) => items
            .iter()
            .any(|item| has_rewritable_common_ref(item, local_defs, common_defs)),
        _ => false,
    }
}

fn rewrite_local_common_refs(
    value: &mut Value,
    local_defs: &HashSet<String>,
    common_defs: &HashSet<String>,
) {
    match value {
        Value::Object(map) => {
            if let Some(ref_val) = map.get_mut("$ref") {
                if let Some(rest) = ref_val
                    .as_str()
                    .and_then(|reference| reference.strip_prefix("#/$defs/"))
                {
                    let def_name = rest.split('/').next().unwrap_or("");
                    if !local_defs.contains(def_name) && common_defs.contains(def_name) {
                        *ref_val = Value::String(format!("common_types.json#/$defs/{rest}"));
                    }
                }
            }
            for nested in map.values_mut() {
                rewrite_local_common_refs(nested, local_defs, common_defs);
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_local_common_refs(item, local_defs, common_defs);
            }
        }
        _ => {}
    }
}

pub(super) fn needs_normalization(catalog: &Value, common_defs: &HashSet<String>) -> bool {
    let Some(object) = catalog.as_object() else {
        return false;
    };
    let local_defs: HashSet<&str> = object
        .get("$defs")
        .and_then(Value::as_object)
        .map(|defs| defs.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let missing_defs = match object.get("$defs") {
        Some(Value::Object(defs)) => {
            !defs.contains_key("anyComponent") || !defs.contains_key("anyFunction")
        }
        Some(_) => false,
        None => true,
    };
    missing_defs || has_rewritable_common_ref(catalog, &local_defs, common_defs)
}

pub(super) fn normalize_catalog(catalog: &mut Value, common_defs: &HashSet<String>) {
    let local_defs: HashSet<String> = catalog
        .get("$defs")
        .and_then(Value::as_object)
        .map(|defs| defs.keys().cloned().collect())
        .unwrap_or_default();
    rewrite_local_common_refs(catalog, &local_defs, common_defs);

    let Some(object) = catalog.as_object_mut() else {
        return;
    };
    let (has_any_component, has_any_function) = match object.get("$defs") {
        Some(Value::Object(defs)) => (
            defs.contains_key("anyComponent"),
            defs.contains_key("anyFunction"),
        ),
        Some(_) => return,
        None => (false, false),
    };
    if has_any_component && has_any_function {
        return;
    }
    let any_component = (!has_any_component).then(|| build_ref_union(object, "components"));
    let any_function = (!has_any_function).then(|| build_ref_union(object, "functions"));
    let defs = object
        .entry("$defs".to_string())
        .or_insert_with(|| json!({}));
    if let Some(defs) = defs.as_object_mut() {
        if let Some(union) = any_component {
            defs.insert("anyComponent".to_string(), union);
        }
        if let Some(union) = any_function {
            defs.insert("anyFunction".to_string(), union);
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

pub(super) struct ComponentSchemaInfo {
    pub(super) custom_keys: HashSet<&'static str>,
    pub(super) checkable: bool,
    pub(super) declares_id: bool,
    pub(super) declares_component: bool,
    pub(super) known_properties: HashSet<String>,
    pub(super) allows_additional: bool,
}

impl ComponentSchemaInfo {
    pub(super) fn inspect(comp_schema: &Value, catalog: &Value) -> Self {
        let mut info = Self {
            custom_keys: HashSet::new(),
            checkable: false,
            declares_id: false,
            declares_component: false,
            known_properties: HashSet::new(),
            allows_additional: false,
        };
        let local_defs = catalog.get("$defs").and_then(Value::as_object);
        let mut visited = HashSet::new();
        let mut stack = vec![comp_schema];
        while let Some(schema) = stack.pop() {
            let Some(map) = schema.as_object() else {
                continue;
            };
            if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                if reference.ends_with("/Checkable") {
                    info.checkable = true;
                    info.known_properties.insert("@checks".to_string());
                } else if reference.ends_with("/ComponentCommon") {
                    info.declares_id = true;
                    for key in ["id", "@catalogId", "@accessibility", "@metadata"] {
                        info.known_properties.insert(key.to_string());
                    }
                } else if let Some(def_name) = reference
                    .strip_prefix("#/$defs/")
                    .or_else(|| reference.strip_prefix("catalog.json#/$defs/"))
                    .and_then(|rest| rest.split('/').next())
                    .filter(|name| !name.is_empty())
                {
                    if visited.insert(def_name.to_string()) {
                        if let Some(def) = local_defs.and_then(|defs| defs.get(def_name)) {
                            stack.push(def);
                        }
                    }
                }
            }
            if let Some(props) = map.get("properties").and_then(Value::as_object) {
                let has_inline_id = props.contains_key("id");
                if has_inline_id {
                    info.declares_id = true;
                }
                if props.contains_key("component") {
                    info.declares_component = true;
                }
                for (key, prop_schema) in props {
                    info.known_properties.insert(key.clone());
                    match key.as_str() {
                        "@checks" => info.checkable = true,
                        "checks" => {
                            if is_standard_mixin_property("checks", prop_schema, has_inline_id) {
                                info.checkable = true;
                            } else {
                                info.custom_keys.insert("checks");
                            }
                        }
                        "metadata"
                            if !is_standard_mixin_property(
                                "metadata",
                                prop_schema,
                                has_inline_id,
                            ) =>
                        {
                            info.custom_keys.insert("metadata");
                        }
                        "catalogId"
                            if !is_standard_mixin_property(
                                "catalogId",
                                prop_schema,
                                has_inline_id,
                            ) =>
                        {
                            info.custom_keys.insert("catalogId");
                        }
                        "accessibility"
                            if !is_standard_mixin_property(
                                "accessibility",
                                prop_schema,
                                has_inline_id,
                            ) =>
                        {
                            info.custom_keys.insert("accessibility");
                        }
                        _ => {}
                    }
                }
            }
            if !info.declares_id || !info.declares_component {
                if let Some(required) = map.get("required").and_then(Value::as_array) {
                    for item in required {
                        if item.as_str() == Some("id") {
                            info.declares_id = true;
                        } else if item.as_str() == Some("component") {
                            info.declares_component = true;
                        }
                    }
                }
            }
            if map
                .get("additionalProperties")
                .is_some_and(|value| value != &Value::Bool(false))
                || map.contains_key("patternProperties")
            {
                info.allows_additional = true;
            }
            for combiner in ["allOf", "anyOf", "oneOf"] {
                if let Some(branches) = map.get(combiner).and_then(Value::as_array) {
                    stack.extend(branches);
                }
            }
        }
        info
    }
}

pub(super) fn custom_envelope_keys(catalog: &Value, component_type: &str) -> HashSet<&'static str> {
    let Some(comp_schema) = catalog
        .get("components")
        .and_then(Value::as_object)
        .and_then(|components| components.get(component_type))
    else {
        return HashSet::new();
    };
    ComponentSchemaInfo::inspect(comp_schema, catalog).custom_keys
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum AnyComponentCheck {
    Allowed,
    Disallowed,
    NeedsSchemaCheck,
}

pub(super) fn check_any_component(catalog: &Value, component_type: &str) -> AnyComponentCheck {
    let Some(any_comp) = catalog.pointer("/$defs/anyComponent") else {
        return AnyComponentCheck::Allowed;
    };
    if any_comp == &Value::Bool(false) || any_comp.get("not") == Some(&json!({})) {
        return AnyComponentCheck::Disallowed;
    }
    if let Some(reference) = any_comp.get("$ref").and_then(Value::as_str) {
        return match component_ref_segment(reference) {
            Some(segment) => {
                if segment_matches_component(segment, component_type) {
                    AnyComponentCheck::Allowed
                } else {
                    AnyComponentCheck::Disallowed
                }
            }
            None => AnyComponentCheck::NeedsSchemaCheck,
        };
    }
    let Some(branches) = any_comp
        .get("oneOf")
        .or_else(|| any_comp.get("anyOf"))
        .and_then(Value::as_array)
    else {
        return AnyComponentCheck::NeedsSchemaCheck;
    };
    if branches.is_empty() {
        return AnyComponentCheck::Disallowed;
    }
    let mut matched = false;
    for branch in branches {
        let Some(segment) = branch
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(component_ref_segment)
        else {
            return AnyComponentCheck::NeedsSchemaCheck;
        };
        if segment_matches_component(segment, component_type) {
            matched = true;
        }
    }
    if matched {
        AnyComponentCheck::Allowed
    } else {
        AnyComponentCheck::Disallowed
    }
}

fn is_standard_mixin_property(prop_name: &str, prop_schema: &Value, has_inline_id: bool) -> bool {
    let Some(map) = prop_schema.as_object() else {
        return false;
    };
    let reference = map.get("$ref").and_then(Value::as_str);
    match prop_name {
        "accessibility" | "@accessibility" => {
            reference.is_some_and(|r| r.ends_with("/AccessibilityAttributes"))
        }
        "checks" | "@checks" => {
            if reference.is_some_and(|r| r.ends_with("/Checkable")) {
                return true;
            }
            map.get("items")
                .and_then(|items| items.get("$ref"))
                .and_then(Value::as_str)
                .is_some_and(|r| r.ends_with("/CheckRule"))
        }
        "metadata" | "@metadata" => {
            if reference.is_some_and(|r| r.ends_with("/ComponentCommonMetadata")) {
                return true;
            }
            let props = map.get("properties").and_then(Value::as_object);
            (has_inline_id || prop_name == "@metadata")
                && map.get("type").and_then(Value::as_str) == Some("object")
                && props.is_some_and(|p| p.len() == 1 && p.contains_key("extensions"))
        }
        "catalogId" | "@catalogId" => {
            (has_inline_id || prop_name == "@catalogId")
                && map.get("type").and_then(Value::as_str) == Some("string")
        }
        _ => false,
    }
}

fn component_ref_segment(reference: &str) -> Option<&str> {
    reference
        .strip_prefix("#/components/")
        .or_else(|| reference.strip_prefix("catalog.json#/components/"))
}

fn segment_matches_component(segment: &str, component_type: &str) -> bool {
    if segment == component_type
        || segment == encode_ref_segment(component_type)
        || segment == escape_json_pointer(component_type)
    {
        return true;
    }
    percent_decode_str(segment)
        .decode_utf8()
        .ok()
        .is_some_and(|decoded| decoded.replace("~1", "/").replace("~0", "~") == component_type)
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
