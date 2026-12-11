#[cfg(test)]
mod tests {
    use a2ui_validation::{StableSchemaRegistry, ValidationError};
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
            no_fn_errors.iter().all(|e| {
                e.code == "INVALID_FUNCTION_CALL"
                    && e.surface_id.is_empty()
                    && e.function_call_id.as_deref() == Some("fc_1")
                    && e.path == "/callFunction"
            }),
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

    fn multi_catalog(id: Option<&str>) -> Option<Value> {
        let primary = "https://example.com/primary.json";
        let secondary = "https://example.com/secondary.json";
        let ds = json!({ "$ref": "common_types.json#/$defs/DynamicString" });
        let dn = json!({ "$ref": "common_types.json#/$defs/DynamicNumber" });
        let ea = json!({ "type": "object", "unevaluatedProperties": false });
        match id {
            Some(v) if v == primary => Some(json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": primary, "catalogId": primary, "protocolVersion": "1.0",
                "components": {
                    "Text": { "type": "object", "properties": { "component": { "const": "Text" }, "text": ds }, "required": ["component", "text"] },
                    "Button": { "type": "object", "properties": { "component": { "const": "Button" }, "label": ds, "action": { "$ref": "common_types.json#/$defs/Action" } }, "required": ["component", "label", "action"] },
                    "Panel": { "type": "object", "properties": { "component": { "const": "Panel" }, "a/b~c": ds, "items": { "type": "array", "items": { "$ref": "common_types.json#/$defs/DynamicValue" } } }, "required": ["component"] }
                },
                "functions": {
                    "format": { "type": "object", "returnType": "string", "allowedCallers": "rendererOrAgent", "properties": { "@call": { "const": "format" }, "args": { "type": "object", "properties": { "value": ds, "count": dn }, "required": ["value"], "unevaluatedProperties": false } }, "required": ["@call", "args"] },
                    "rendererOnlyFn": { "type": "object", "returnType": "void", "allowedCallers": "rendererOnly", "properties": { "@call": { "const": "rendererOnlyFn" }, "args": { "type": "object", "properties": { "target": { "type": "string" } }, "required": ["target"], "unevaluatedProperties": false } }, "required": ["@call", "args"] },
                    "untypedArgsFn": { "type": "object", "returnType": "string", "allowedCallers": "rendererOrAgent", "properties": { "@call": { "const": "untypedArgsFn" }, "args": {} }, "required": ["@call"] },
                    "secretAgentFn": { "type": "object", "returnType": "string", "allowedCallers": "agentOnly", "properties": { "@call": { "const": "secretAgentFn" }, "args": ea }, "required": ["@call"] }
                }
            })),
            Some(v) if v == secondary => Some(json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": secondary, "catalogId": secondary, "protocolVersion": "1.0",
                "components": {
                    "Badge": { "type": "object", "properties": { "component": { "const": "Badge" }, "text": ds }, "required": ["component", "text"] }
                },
                "functions": {
                    "crossHelper": { "type": "object", "returnType": "string", "allowedCallers": "rendererOrAgent", "properties": { "@call": { "const": "crossHelper" }, "args": { "type": "object", "properties": { "input": ds }, "required": ["input"], "unevaluatedProperties": false } }, "required": ["@call", "args"] },
                    "onlyInSecondary": { "type": "object", "returnType": "string", "allowedCallers": "rendererOnly", "properties": { "@call": { "const": "onlyInSecondary" }, "args": ea }, "required": ["@call"] },
                    "crossSecret": { "type": "object", "returnType": "string", "allowedCallers": "agentOnly", "properties": { "@call": { "const": "crossSecret" }, "args": ea }, "required": ["@call"] }
                }
            })),
            _ => None,
        }
    }

    fn has_err(errs: &[ValidationError], code: &str, path: &str, exact: bool, sub: &str) -> bool {
        errs.iter().any(|e| {
            e.code == code
                && if exact {
                    e.path == path
                } else {
                    e.path.starts_with(path)
                }
                && e.message.contains(sub)
        })
    }

    #[test]
    fn validates_agent_to_renderer_accumulation_and_nested_function_calls() {
        let registry = StableSchemaRegistry::new();
        let p = "https://example.com/primary.json";
        let s = "https://example.com/secondary.json";

        let multi_msg = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [
                    { "id": "123invalid_id", "component": "Text", "text": "a" },
                    { "id": "c1", "component": "\u{1F600}", "text": "b" },
                    { "id": "c2", "component": "Text", "@catalogId": "https://example.com/missing.json", "text": "c" },
                    { "id": "c3", "component": "Text" },
                    { "id": "c4", "component": "Panel", "a/b~c": { "@call": "unknownEscaped" }, "items": ["literal", { "@call": "unknownInArray" }] },
                    { "id": "c5", "component": "Text", "text": { "@call": "format", "catalogId": "https://example.com/missing.json", "args": { "value": { "@call": "unknownInner" } } } },
                    { "id": "c6", "component": "Text", "text": { "@call": "format", "catalogId": 42, "args": { "value": { "@call": "secretAgentFn" } } } }
                ]
            }
        });
        let errs = registry
            .validate_agent_to_renderer(&multi_msg, Some(p), &multi_catalog, "s1")
            .unwrap_err();
        assert!(errs.iter().all(|e| e.surface_id == "s1"), "{errs:?}");
        let vf = "VALIDATION_FAILED";
        let cnf = "CATALOG_NOT_FOUND";
        for (code, path, exact, sub) in [
            (
                vf,
                "/components/0/id",
                true,
                "Component id '123invalid_id' must be a valid UAX #31 identifier",
            ),
            (
                vf,
                "/components/1/component",
                true,
                "Component type '\u{1F600}' must be a valid UAX #31 identifier",
            ),
            (cnf, "/components/2", false, ""),
            (vf, "/components/3", false, ""),
            (vf, "/components/4/a~1b~0c", true, "unknownEscaped"),
            (vf, "/components/4/items/1", true, "unknownInArray"),
            (cnf, "/components/5/text", true, ""),
            (vf, "/components/5/text/args/value", true, "unknownInner"),
            (vf, "/components/6/text", true, ""),
            (vf, "/components/6/text/args/value", true, "agentOnly"),
        ] {
            assert!(
                has_err(&errs, code, path, exact, sub),
                "missing ({code}, {path}, {sub:?}) in {errs:?}"
            );
        }

        let valid_components = json!([
            [p, { "id": "t1", "component": "Text", "text": { "@call": "crossHelper", "catalogId": s, "args": { "input": "direct" } } }],
            [p, { "id": "t2", "component": "Text", "text": { "@call": "format", "args": { "value": { "@call": "crossHelper", "catalogId": s, "args": { "input": "nested" } } } } }],
            [p, { "id": "b1", "component": "Button", "label": "Go", "action": { "functionCall": { "@call": "onlyInSecondary", "catalogId": s } } }],
            [p, { "id": "b2", "component": "Badge", "@catalogId": s, "text": { "@call": "format", "args": { "value": "default" } } }],
            [p, { "id": "t3", "component": "Text", "text": { "@call": "crossHelper", "catalogId": s, "args": { "input": { "@call": "format", "args": { "value": "ok" } } } } }],
            [null, { "id": "b3", "component": "Badge", "@catalogId": s, "text": { "@call": "onlyInSecondary" } }],
            [p, { "id": "t4", "component": "Text", "text": { "@call": "format", "args": { "value": "row", "count": { "@call": "@index", "args": { "offset": 1 } } } } }]
        ]);
        for c in valid_components.as_array().unwrap() {
            let msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [c[1]] } });
            let res =
                registry.validate_agent_to_renderer(&msg, c[0].as_str(), &multi_catalog, "s1");
            assert!(res.is_ok(), "expected valid case to pass: {res:?}");
        }

        let err_cases = json!([
            ["s1", "/components/0/action/functionCall", true, "unknownFunc", { "id": "b", "component": "Button", "label": "Go", "action": { "functionCall": { "@call": "unknownFunc" } } }],
            ["s1", "/components/0/text", true, "agentOnly", { "id": "t", "component": "Text", "text": { "@call": "secretAgentFn" } }],
            ["s2", "/components/0/action/functionCall", true, "agentOnly", { "id": "b", "component": "Button", "label": "Run", "action": { "functionCall": { "@call": "secretAgentFn" } } }],
            ["s1", "/components/0/text", true, "agentOnly", { "id": "t", "component": "Text", "text": { "@call": "crossSecret", "catalogId": s } }],
            ["s2", "/components/0/text/args/value", true, "agentOnly", { "id": "t", "component": "Text", "text": { "@call": "format", "args": { "value": { "@call": "crossSecret", "catalogId": s } } } }],
            ["s1", "/components/0/text/args/value", false, "", { "id": "t", "component": "Text", "text": { "@call": "format", "args": { "value": { "@call": "crossHelper", "catalogId": s, "args": { "input": 42 } } } } }],
            ["s1", "/components/0/text/args/input", true, "onlyInSecondary", { "id": "t", "component": "Text", "text": { "@call": "crossHelper", "catalogId": s, "args": { "input": { "@call": "onlyInSecondary" } } } }],
            ["s1", "/components/0/text", false, "", { "id": "t", "component": "Text", "text": { "@call": "untypedArgsFn", "args": "bad" } }]
        ]);
        for c in err_cases.as_array().unwrap() {
            let sid = c[0].as_str().unwrap();
            let msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": sid, "components": [c[4]] } });
            let errs = registry
                .validate_agent_to_renderer(&msg, Some(p), &multi_catalog, sid)
                .unwrap_err();
            assert!(
                errs.iter().all(|e| e.surface_id == sid)
                    && has_err(
                        &errs,
                        vf,
                        c[1].as_str().unwrap(),
                        c[2].as_bool().unwrap(),
                        c[3].as_str().unwrap()
                    ),
                "{errs:?}"
            );
        }

        let create_a11y = json!({ "version": "1.0", "createSurface": { "surfaceId": "s1", "catalogId": p, "components": [{ "id": "t", "component": "Text", "text": "ok", "@accessibility": { "label": { "@call": "secretAgentFn" } } }] } });
        let a11y_errs = registry
            .validate_agent_to_renderer(&create_a11y, Some(p), &multi_catalog, "s1")
            .unwrap_err();
        assert!(
            has_err(
                &a11y_errs,
                vf,
                "/components/0/@accessibility/label",
                true,
                "agentOnly"
            ),
            "{a11y_errs:?}"
        );
    }

    #[test]
    fn validates_system_functions_renderer_calls_and_direct_apis() {
        let registry = StableSchemaRegistry::new();
        let p = "https://example.com/primary.json";
        let s = "https://example.com/secondary.json";
        let forbidden = "https://example.com/must-not-be-resolved.json";
        let resolver = |id: Option<&str>| {
            assert_ne!(
                id,
                Some(forbidden),
                "system function must not consult resolve_catalog"
            );
            multi_catalog(id)
        };
        let sys_msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [
            { "id": "t1", "component": "Text", "text": { "@call": "@index", "catalogId": forbidden } },
            { "id": "t2", "component": "Text", "text": { "@call": "@foo" } },
            { "id": "t3", "component": "Text", "text": { "@call": "format", "args": { "value": "row", "count": { "@call": "@index", "args": { "offset": "bad" } } } } }
        ] } });
        let sys_errs = registry
            .validate_agent_to_renderer(&sys_msg, Some(p), &resolver, "s1")
            .unwrap_err();
        let vf = "VALIDATION_FAILED";
        assert!(
            has_err(&sys_errs, vf, "/components/0/text", true, ""),
            "{sys_errs:?}"
        );
        assert!(
            has_err(&sys_errs, vf, "/components/1/text", true, "@foo"),
            "{sys_errs:?}"
        );
        assert!(
            has_err(&sys_errs, vf, "/components/2/text/args/count", false, ""),
            "{sys_errs:?}"
        );

        let valid_rf = json!({ "version": "1.0", "callRendererFunction": { "functionCallId": "f0", "callFunction": { "@call": "format", "catalogId": p, "args": { "value": { "@call": "crossHelper", "catalogId": s, "args": { "input": "ok" } } } } } });
        assert!(registry
            .validate_agent_to_renderer(&valid_rf, Some(p), &multi_catalog, "s1")
            .is_ok());

        let call_cases = json!([
            ["INVALID_FUNCTION_CALL", "/callFunction/catalogId", true, "f1", { "version": "1.0", "callRendererFunction": { "functionCallId": "f1", "callFunction": { "@call": "rendererOnlyFn", "catalogId": "https://example.com/missing.json", "args": { "target": "x" } } } }],
            ["INVALID_FUNCTION_CALL", "/callFunction", false, "f2", { "version": "1.0", "callRendererFunction": { "functionCallId": "f2", "callFunction": { "@call": "unknownRendererFn", "catalogId": p } } }],
            ["INVALID_FUNCTION_CALL", "/callFunction", false, "f3", { "version": "1.0", "callRendererFunction": { "functionCallId": "f3", "callFunction": { "@call": "rendererOnlyFn", "catalogId": p, "args": { "target": 123 } } } }],
            ["INVALID_FUNCTION_CALL", "/callFunction/args/value", true, "f4", { "version": "1.0", "callRendererFunction": { "functionCallId": "f4", "callFunction": { "@call": "format", "catalogId": p, "args": { "value": { "@call": "crossSecret", "catalogId": s } } } } }],
            ["VALIDATION_FAILED", "/path", true, null, { "version": "1.0", "updateDataModel": { "surfaceId": "s1", "path": "no_leading_slash", "value": 1 } }]
        ]);
        for c in call_cases.as_array().unwrap() {
            let errs = registry
                .validate_agent_to_renderer(&c[4], Some(p), &multi_catalog, "s1")
                .unwrap_err();
            let expected_fc = c[3].as_str();
            assert!(
                has_err(
                    &errs,
                    c[0].as_str().unwrap(),
                    c[1].as_str().unwrap(),
                    c[2].as_bool().unwrap(),
                    ""
                ) && errs.iter().all(|e| {
                    e.function_call_id.as_deref() == expected_fc
                        && (expected_fc.is_none() || e.surface_id.is_empty())
                }),
                "{errs:?}"
            );
        }

        let mut restricted = multi_catalog(Some(p)).unwrap();
        restricted["$defs"] = json!({ "anyComponent": { "oneOf": [{ "$ref": "#/components/Text" }] }, "anyFunction": { "oneOf": [{ "$ref": "#/functions/format" }] } });
        let restricted_msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [{ "id": "t", "component": "Text", "text": { "@call": "untypedArgsFn" } }] } });
        assert!(registry
            .validate_agent_to_renderer(
                &restricted_msg,
                Some(p),
                &|_| Some(restricted.clone()),
                "s1"
            )
            .is_err());

        let configured = StableSchemaRegistry::new()
            .with_catalog(multi_catalog(Some(p)).unwrap())
            .unwrap();
        assert!(configured.validate_component(&json!({ "id": "t1", "component": "Text", "text": { "@call": "format", "args": { "value": "hi" } } }), "s1").is_ok());
        for bad in json!([{ "id": "t2", "component": "Text" }, { "id": "t3", "component": "Text", "text": { "@call": "doesNotExist" } }]).as_array().unwrap() {
            assert!(configured.validate_component(bad, "s1").unwrap_err().iter().all(|e| e.code == vf));
        }
        for ok in json!([{ "@call": "format", "args": { "value": "hello" } }, { "@call": "@index", "args": { "offset": 1 } }]).as_array().unwrap() {
            assert!(configured.validate_function_call(ok, "s1").is_ok());
        }
        for bad in json!([{ "@call": "format", "args": { "value": 99 } }, { "@call": "doesNotExist" }, { "@call": "untypedArgsFn", "args": "bad" }]).as_array().unwrap() {
            assert!(configured.validate_function_call(bad, "s1").unwrap_err().iter().all(|e| e.code == vf));
        }
    }
}
