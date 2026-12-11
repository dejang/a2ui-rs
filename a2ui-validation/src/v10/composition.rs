use std::collections::HashMap;

use serde_json::Value;

use crate::ValidationError;

use super::escape_json_pointer;

pub(super) struct CompositionValidator<'a> {
    resolve: &'a dyn Fn(&str) -> Option<Value>,
    surface_id: &'a str,
}

impl<'a> CompositionValidator<'a> {
    pub(super) fn new(resolve: &'a dyn Fn(&str) -> Option<Value>, surface_id: &'a str) -> Self {
        Self {
            resolve,
            surface_id,
        }
    }

    pub(super) fn validate(&self, components: &[Value]) -> Result<(), Vec<ValidationError>> {
        let mut by_id: HashMap<String, (usize, String)> = HashMap::new();
        for (index, component) in components.iter().enumerate() {
            if let (Some(id), Some(component_type)) = (
                component.get("id").and_then(Value::as_str),
                component.get("component").and_then(Value::as_str),
            ) {
                by_id.insert(id.to_string(), (index, component_type.to_string()));
            }
        }

        let mut errors = Vec::new();
        for (parent_index, component) in components.iter().enumerate() {
            let Some(parent_type) = component.get("component").and_then(Value::as_str) else {
                continue;
            };
            let parent_id = component.get("id").and_then(Value::as_str).unwrap_or("");
            let parent_catalog = (self.resolve)(parent_type);
            let parent_def = parent_catalog.as_ref().and_then(|catalog| {
                catalog
                    .get("components")
                    .and_then(Value::as_object)
                    .and_then(|map| map.get(parent_type))
            });
            let parent_allowed_children = parent_def
                .and_then(|definition| definition.get("allowedChildren"))
                .and_then(Value::as_array);

            let children = parent_def
                .map(|def| ComponentSchema(def).child_references(component))
                .unwrap_or_default();
            for (child_id, field_path) in children {
                let Some((child_index, child_type)) = by_id.get(&child_id) else {
                    continue;
                };
                let child_catalog = (self.resolve)(child_type);
                let child_def = child_catalog.as_ref().and_then(|catalog| {
                    catalog
                        .get("components")
                        .and_then(Value::as_object)
                        .and_then(|map| map.get(child_type.as_str()))
                });
                let child_allowed_parents = child_def
                    .and_then(|definition| definition.get("allowedParents"))
                    .and_then(Value::as_array);

                if let Some(allowed) = child_allowed_parents {
                    let parent_allowed = allowed
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|allowed_parent| allowed_parent == parent_type);
                    if !parent_allowed {
                        errors.push(ValidationError {
                            code: "UNALLOWED_PARENT".to_string(),
                            surface_id: self.surface_id.to_string(),
                            path: format!("/components/{child_index}"),
                            message: format!(
                                "Component '{child_id}' ({child_type}) cannot be placed under parent '{parent_id}' ({parent_type}). Allowed parents: {}.",
                                format_allowed_list(allowed)
                            ),
                            function_call_id: None,
                        });
                    }
                }

                if let Some(allowed) = parent_allowed_children {
                    let child_allowed = allowed
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|allowed_child| allowed_child == child_type);
                    if !child_allowed {
                        errors.push(ValidationError {
                            code: "UNALLOWED_CHILD".to_string(),
                            surface_id: self.surface_id.to_string(),
                            path: format!("/components/{parent_index}{field_path}"),
                            message: format!(
                                "Container '{parent_id}' ({parent_type}) cannot contain child '{child_id}' ({child_type}). Allowed children: {}.",
                                format_allowed_list(allowed)
                            ),
                            function_call_id: None,
                        });
                    }
                }
            }
        }

        if let Some((root_index, root_type)) = by_id.get("root") {
            let root_catalog = (self.resolve)(root_type);
            let root_allowed = root_catalog
                .as_ref()
                .and_then(|catalog| {
                    catalog
                        .get("components")
                        .and_then(Value::as_object)
                        .and_then(|map| map.get(root_type.as_str()))
                })
                .and_then(|definition| definition.get("allowedParents"))
                .and_then(Value::as_array);
            if let Some(allowed) = root_allowed {
                let surface_allowed = allowed
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|parent| parent == "Surface");
                if !surface_allowed {
                    errors.push(ValidationError {
                        code: "UNALLOWED_PARENT".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: format!("/components/{root_index}"),
                        message: format!(
                            "Component 'root' ({root_type}) cannot be placed under parent 'Surface' (Surface). Allowed parents: {}.",
                            format_allowed_list(allowed)
                        ),
                        function_call_id: None,
                    });
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

struct ComponentSchema<'a>(&'a Value);

impl<'a> ComponentSchema<'a> {
    fn properties(&self) -> Vec<(&'a str, &'a Value)> {
        let mut properties = Vec::new();
        if let Some(branches) = self.0.get("allOf").and_then(Value::as_array) {
            for branch in branches {
                properties.extend(ComponentSchema(branch).properties());
            }
        }
        if let Some(map) = self.0.get("properties").and_then(Value::as_object) {
            for (name, schema) in map {
                properties.push((name.as_str(), schema));
            }
        }
        properties
    }

    fn child_references(&self, component: &Value) -> Vec<(String, String)> {
        let mut children = Vec::new();
        for (name, schema) in self.properties() {
            let is_child = schema
                .get("$ref")
                .and_then(Value::as_str)
                .is_some_and(|reference| {
                    reference.ends_with("/Child") || reference.ends_with("/ChildList")
                })
                || (schema.get("type").and_then(Value::as_str) == Some("array")
                    && schema
                        .get("items")
                        .and_then(|items| items.get("$ref"))
                        .and_then(Value::as_str)
                        .is_some_and(|reference| reference.ends_with("/ComponentId")));
            if !is_child {
                continue;
            }
            if let Some(value) = component.get(name) {
                let field_base = format!("/{}", escape_json_pointer(name));
                collect_child_reference(value, &field_base, &mut children);
            }
        }
        children
    }
}

fn collect_child_reference(value: &Value, base_path: &str, children: &mut Vec<(String, String)>) {
    match value {
        Value::String(id) => children.push((id.clone(), base_path.to_string())),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{base_path}/{index}");
                if let Value::String(id) = item {
                    children.push((id.clone(), item_path));
                } else {
                    collect_child_reference(item, &item_path, children);
                }
            }
        }
        Value::Object(map) => {
            if let Some(component_id) = map.get("componentId").and_then(Value::as_str) {
                children.push((component_id.to_string(), format!("{base_path}/componentId")));
            }
        }
        _ => {}
    }
}

fn format_allowed_list(allowed: &[Value]) -> String {
    let mut out = String::from("[");
    for (index, item) in allowed.iter().filter_map(Value::as_str).enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('\'');
        out.push_str(item);
        out.push('\'');
    }
    out.push(']');
    out
}

#[cfg(test)]
mod composition_tests {
    use serde_json::json;

    use super::super::StableSchemaRegistry;

    #[test]
    fn enforces_allowed_parents_and_root() {
        let catalog = json!({
            "catalogId": "c",
            "protocolVersion": "1.0",
            "components": {
                "Column": {
                    "type": "object",
                    "properties": {
                        "component": {"const": "Column"},
                        "children": {"$ref": "common_types.json#/$defs/ChildList"}
                    },
                    "allowedParents": ["Surface"]
                },
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": {"const": "Text"},
                        "text": {"$ref": "common_types.json#/$defs/DynamicString"}
                    },
                    "allowedParents": ["Column"]
                }
            },
            "$defs": {
                "anyComponent": {"oneOf": [
                    {"$ref": "#/components/Column"},
                    {"$ref": "#/components/Text"}
                ]},
                "anyFunction": {"not": {}}
            }
        });
        let registry = StableSchemaRegistry::new().with_catalog(catalog).unwrap();
        registry
            .validate_composition(
                &[
                    json!({"id": "root", "component": "Column", "children": ["t"]}),
                    json!({"id": "t", "component": "Text", "text": "Hi"}),
                ],
                "s1",
            )
            .unwrap();

        let errors = registry
            .validate_composition(
                &[
                    json!({"id": "t", "component": "Text", "text": "Hi"}),
                    json!({"id": "root", "component": "Text", "text": "Hi"}),
                ],
                "s1",
            )
            .unwrap_err();
        assert!(errors.iter().any(|error| error.code == "UNALLOWED_PARENT"));
    }
}
