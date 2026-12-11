#[cfg(test)]
mod tests {
    use a2ui_validation::StableSchemaRegistry;
    use serde_json::{json, Value};

    fn catalog() -> Value {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "https://example.com/catalog.json",
            "catalogId": "https://example.com/catalog.json",
            "protocolVersion": "1.0",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": { "const": "Text" },
                        "text": { "$ref": "common_types.json#/$defs/DynamicString" }
                    },
                    "required": ["component", "text"]
                },
                "Column": {
                    "type": "object",
                    "properties": {
                        "component": { "const": "Column" },
                        "children": { "$ref": "common_types.json#/$defs/ChildList" }
                    },
                    "required": ["component", "children"]
                }
            },
            "$defs": {
                "anyComponent": {
                    "oneOf": [
                        { "$ref": "#/components/Text" },
                        { "$ref": "#/components/Column" }
                    ]
                },
                "anyFunction": { "not": {} }
            }
        })
    }

    #[test]
    fn validates_stable_create_surface() {
        let registry = StableSchemaRegistry::new().with_catalog(catalog()).unwrap();
        let message = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "s1",
                "catalogId": "https://example.com/catalog.json",
                "components": [
                    { "id": "root", "component": "Column", "children": ["greeting"] },
                    { "id": "greeting", "component": "Text", "text": {"@path": "/greeting"} }
                ],
                "dataModel": { "greeting": "Hello" }
            }
        });
        let result = registry.validate_agent_to_renderer(
            &message,
            message
                .pointer("/createSurface/catalogId")
                .and_then(Value::as_str),
            &|_| Some(catalog()),
            "s1",
        );
        assert!(result.is_ok(), "expected valid createSurface: {result:?}");
    }

    #[test]
    fn rejects_draft_version_and_unknown_properties() {
        let registry = StableSchemaRegistry::new().with_catalog(catalog()).unwrap();
        let message = json!({
            "version": "v1.0",
            "createSurface": { "surfaceId": "s1", "catalogId": "https://example.com/catalog.json" }
        });
        assert!(registry
            .validate_agent_to_renderer(
                &message,
                Some("https://example.com/catalog.json"),
                &|_| Some(catalog()),
                "s1"
            )
            .is_err());

        let message = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "s1",
                "catalogId": "https://example.com/catalog.json",
                "components": [
                    { "id": "root", "component": "Text", "text": "Hi", "bogus": true }
                ]
            }
        });
        assert!(registry
            .validate_agent_to_renderer(
                &message,
                Some("https://example.com/catalog.json"),
                &|_| Some(catalog()),
                "s1"
            )
            .is_err());
    }

    #[test]
    fn validates_renderer_data_model() {
        let registry = StableSchemaRegistry::new();
        registry
            .validate_renderer_data_model(
                &json!({"version": "1.0", "surfaces": {"s1": {"name": "Alice"}}}),
                "s1",
            )
            .unwrap();
        assert!(registry
            .validate_renderer_data_model(&json!({"version": "v1.0", "surfaces": {}}), "s1")
            .is_err());
    }

    fn catalog_without_defs() -> Value {
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "https://example.com/no-defs-catalog.json",
            "catalogId": "https://example.com/no-defs-catalog.json",
            "protocolVersion": "1.0",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": { "const": "Text" },
                        "text": { "$ref": "common_types.json#/$defs/DynamicString" }
                    },
                    "required": ["component", "text"]
                },
                "\u{1D465}Label": {
                    "type": "object",
                    "properties": {
                        "component": { "const": "\u{1D465}Label" },
                        "text": { "$ref": "common_types.json#/$defs/DynamicString" }
                    },
                    "required": ["component", "text"]
                }
            },
            "functions": {
                "ping": {
                    "type": "object",
                    "returnType": "void",
                    "properties": {
                        "@call": { "const": "ping" },
                        "args": {
                            "type": "object",
                            "properties": { "target": { "type": "string" } },
                            "required": ["target"],
                            "additionalProperties": false
                        }
                    },
                    "required": ["@call", "args"]
                },
                "ns/check~1%20%": {
                    "type": "object",
                    "returnType": "boolean",
                    "properties": { "@call": { "const": "ns/check~1%20%" } },
                    "required": ["@call"]
                }
            }
        })
    }

    #[test]
    fn validates_agent_to_renderer_with_catalog_omitting_defs() {
        let registry = StableSchemaRegistry::new();
        let catalog_id = "https://example.com/no-defs-catalog.json";
        let base_catalog = catalog_without_defs();
        let validate = |message: &Value, catalog: &Value| {
            registry.validate_agent_to_renderer(
                message,
                Some(catalog_id),
                &|_| Some(catalog.clone()),
                "s1",
            )
        };
        let update_text = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [{ "id": "greeting", "component": "Text", "text": "Hello" }]
            }
        });
        let update_unicode = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [{ "id": "formula", "component": "\u{1D465}Label", "text": "x" }]
            }
        });
        let call_ping = json!({
            "version": "1.0",
            "callRendererFunction": {
                "functionCallId": "fc_1",
                "callFunction": { "@call": "ping", "catalogId": catalog_id, "args": { "target": "health" } }
            }
        });
        let call_escaped = json!({
            "version": "1.0",
            "callRendererFunction": {
                "functionCallId": "fc_2",
                "callFunction": { "@call": "ns/check~1%20%", "catalogId": catalog_id }
            }
        });

        let text_result = validate(&update_text, &base_catalog);
        assert!(text_result.is_ok(), "{text_result:?}");
        let unicode_result = validate(&update_unicode, &base_catalog);
        assert!(unicode_result.is_ok(), "{unicode_result:?}");
        let ping_result = validate(&call_ping, &base_catalog);
        assert!(ping_result.is_ok(), "{ping_result:?}");
        let escaped_result = validate(&call_escaped, &base_catalog);
        assert!(escaped_result.is_ok(), "{escaped_result:?}");

        let mut without_functions = base_catalog.clone();
        without_functions
            .as_object_mut()
            .unwrap()
            .remove("functions");
        assert!(validate(&update_text, &without_functions).is_ok());
        let no_fn_errors = validate(&call_ping, &without_functions).unwrap_err();
        assert!(!no_fn_errors.is_empty());
        assert!(
            no_fn_errors.iter().all(|e| e.code == "VALIDATION_FAILED"),
            "{no_fn_errors:?}"
        );

        let mut partial_defs = base_catalog.clone();
        partial_defs["components"]["Hidden"] = json!({
            "type": "object",
            "properties": {
                "component": { "const": "Hidden" },
                "label": { "$ref": "common_types.json#/$defs/DynamicString" }
            },
            "required": ["component", "label"]
        });
        partial_defs["$defs"] = json!({
            "anyComponent": { "oneOf": [{ "$ref": "#/components/Text" }] }
        });
        let update_hidden = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [{ "id": "secret", "component": "Hidden", "label": "Secret" }]
            }
        });
        assert!(validate(&update_text, &partial_defs).is_ok());
        let hidden_errors = validate(&update_hidden, &partial_defs).unwrap_err();
        assert!(!hidden_errors.is_empty());
        assert!(
            hidden_errors.iter().all(|e| e.code == "VALIDATION_FAILED"),
            "{hidden_errors:?}"
        );
        assert!(validate(&call_ping, &partial_defs).is_ok());
    }

    #[test]
    fn validates_renderer_to_agent_with_catalog_omitting_defs() {
        let registry = StableSchemaRegistry::new();
        let catalog_id = "https://example.com/no-defs-catalog.json";
        let valid_call = json!({
            "version": "1.0",
            "callAgentFunction": {
                "surfaceId": "s1",
                "functionCallId": "fc_1",
                "callFunction": { "@call": "ping", "catalogId": catalog_id, "args": { "target": "health" } }
            }
        });
        let valid_result = registry.validate_renderer_to_agent_with_catalog(
            &valid_call,
            catalog_without_defs(),
            "s1",
        );
        assert!(
            valid_result.is_ok(),
            "expected valid callAgentFunction: {valid_result:?}"
        );

        let configured_registry = StableSchemaRegistry::new().with_catalog(catalog()).unwrap();
        let override_result = configured_registry.validate_renderer_to_agent_with_catalog(
            &valid_call,
            catalog_without_defs(),
            "s1",
        );
        assert!(
            override_result.is_ok(),
            "expected valid callAgentFunction with override: {override_result:?}"
        );

        let undeclared_call = json!({
            "version": "1.0",
            "callAgentFunction": {
                "surfaceId": "s1",
                "functionCallId": "fc_2",
                "callFunction": { "@call": "unknownFn", "catalogId": catalog_id }
            }
        });
        let errors = registry
            .validate_renderer_to_agent_with_catalog(&undeclared_call, catalog_without_defs(), "s1")
            .unwrap_err();
        assert!(!errors.is_empty());
        assert!(
            errors.iter().all(|e| e.code == "VALIDATION_FAILED"),
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .any(|e| e.path.contains("/callAgentFunction/callFunction")),
            "expected error path containing /callAgentFunction/callFunction, got: {errors:?}"
        );
    }
}
