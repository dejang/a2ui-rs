use std::collections::HashMap;

use serde_json::Value;

use crate::ValidationError;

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
        let mut types = HashMap::new();
        for component in components {
            if let (Some(id), Some(component_type)) = (
                component.get("id").and_then(Value::as_str),
                component.get("component").and_then(Value::as_str),
            ) {
                types.insert(id.to_string(), component_type.to_string());
            }
        }

        let mut errors = Vec::new();
        for component in components {
            let Some(parent_type) = component.get("component").and_then(Value::as_str) else {
                continue;
            };
            let parent_id = component.get("id").and_then(Value::as_str).unwrap_or("");
            let parent_catalog = (self.resolve)(parent_type);
            let parent_def = parent_catalog
                .as_ref()
                .and_then(|catalog| catalog.pointer(&format!("/components/{parent_type}")));
            let parent_allowed_children = parent_def
                .and_then(|definition| definition.get("allowedChildren"))
                .and_then(Value::as_array);

            let children = parent_def
                .map(|def| ComponentSchema(def).child_references(component))
                .unwrap_or_default();
            for child_id in children {
                let Some(child_type) = types.get(&child_id) else {
                    continue;
                };
                let child_catalog = (self.resolve)(child_type);
                let child_def = child_catalog
                    .as_ref()
                    .and_then(|catalog| catalog.pointer(&format!("/components/{child_type}")));
                let child_allowed_parents = child_def
                    .and_then(|definition| definition.get("allowedParents"))
                    .and_then(Value::as_array);

                let parent_allowed = child_allowed_parents.map_or(true, |allowed| {
                    allowed
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|allowed| allowed == parent_type)
                });
                if !parent_allowed {
                    errors.push(ValidationError {
                        code: "UNALLOWED_PARENT".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: format!("/components/{parent_id}"),
                        message: format!(
                            "component type {child_type:?} is not allowed under {parent_type:?}"
                        ),
                    });
                }

                let child_allowed = parent_allowed_children.map_or(true, |allowed| {
                    allowed
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|allowed| allowed == child_type)
                });
                if !child_allowed {
                    errors.push(ValidationError {
                        code: "UNALLOWED_CHILD".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: format!("/components/{parent_id}"),
                        message: format!(
                            "component type {child_type:?} is not allowed inside {parent_type:?}"
                        ),
                    });
                }
            }
        }

        if let Some(root_type) = types.get("root") {
            let root_catalog = (self.resolve)(root_type);
            let root_allowed = root_catalog
                .as_ref()
                .and_then(|catalog| catalog.pointer(&format!("/components/{root_type}")))
                .and_then(|definition| definition.get("allowedParents"))
                .and_then(Value::as_array);
            if let Some(allowed) = root_allowed {
                let allowed = allowed
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|parent| parent == "Surface");
                if !allowed {
                    errors.push(ValidationError {
                        code: "UNALLOWED_PARENT".to_string(),
                        surface_id: self.surface_id.to_string(),
                        path: "/components/root".to_string(),
                        message: format!(
                            "component type {root_type:?} is not allowed as the surface root"
                        ),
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

    fn child_references(&self, component: &Value) -> Vec<String> {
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
                collect_child_reference(value, &mut children);
            }
        }
        children
    }
}

fn collect_child_reference(value: &Value, children: &mut Vec<String>) {
    match value {
        Value::String(id) => children.push(id.clone()),
        Value::Array(items) => {
            for item in items {
                if let Value::String(id) = item {
                    children.push(id.clone());
                } else {
                    collect_child_reference(item, children);
                }
            }
        }
        Value::Object(map) => {
            if let Some(component_id) = map.get("componentId").and_then(Value::as_str) {
                children.push(component_id.to_string());
            }
        }
        _ => {}
    }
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
