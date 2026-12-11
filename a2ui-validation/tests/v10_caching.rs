#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use a2ui_validation::{SchemaValidator, StableSchemaRegistry, ValidationError};
    use serde_json::{json, Value};

    fn assert_send_sync_clone<T: Send + Sync + Clone>() {}

    fn widget_catalog(catalog_id: &str, numeric: bool, include_defs: bool) -> Value {
        let (prop_name, prop_ref, arg_name, arg_type) = if numeric {
            (
                "count",
                "common_types.json#/$defs/DynamicNumber",
                "num",
                "number",
            )
        } else {
            (
                "label",
                "common_types.json#/$defs/DynamicString",
                "text",
                "string",
            )
        };
        let ds = json!({ "$ref": "common_types.json#/$defs/DynamicString" });
        let dn = json!({ "$ref": "common_types.json#/$defs/DynamicNumber" });
        let ea = json!({ "type": "object", "unevaluatedProperties": false });
        let mut catalog = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": catalog_id, "catalogId": catalog_id, "protocolVersion": "1.0",
            "components": {
                "Widget": {
                    "type": "object",
                    "properties": { "component": { "const": "Widget" }, prop_name: { "$ref": prop_ref } },
                    "required": ["component", prop_name]
                },
                "Field": {
                    "allOf": [
                        { "$ref": "common_types.json#/$defs/Checkable" },
                        { "type": "object", "properties": { "component": { "const": "Field" }, "value": ds, "offset": dn }, "required": ["component", "value"] }
                    ]
                }
            },
            "functions": {
                "compute": {
                    "type": "object", "returnType": "string", "allowedCallers": "rendererOrAgent",
                    "properties": {
                        "@call": { "const": "compute" },
                        "args": { "type": "object", "properties": { arg_name: { "type": arg_type } }, "required": [arg_name], "unevaluatedProperties": false }
                    },
                    "required": ["@call", "args"]
                },
                "checkOk": {
                    "type": "object", "returnType": "boolean", "allowedCallers": "rendererOnly",
                    "properties": { "@call": { "const": "checkOk" }, "args": ea },
                    "required": ["@call"]
                }
            }
        });
        if include_defs {
            catalog["$defs"] = json!({
                "anyComponent": { "oneOf": [{ "$ref": "#/components/Widget" }, { "$ref": "#/components/Field" }] },
                "anyFunction": { "oneOf": [{ "$ref": "#/functions/compute" }, { "$ref": "#/functions/checkOk" }] }
            });
        }
        catalog
    }

    fn secondary_catalog(catalog_id: &str) -> Value {
        let ds = json!({ "$ref": "common_types.json#/$defs/DynamicString" });
        let ea = json!({ "type": "object", "unevaluatedProperties": false });
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": catalog_id, "catalogId": catalog_id, "protocolVersion": "1.0",
            "components": {
                "Badge": { "type": "object", "properties": { "component": { "const": "Badge" }, "title": ds }, "required": ["component", "title"] }
            },
            "functions": {
                "secText": {
                    "type": "object", "returnType": "string", "allowedCallers": "rendererOrAgent",
                    "properties": {
                        "@call": { "const": "secText" },
                        "args": { "type": "object", "properties": { "input": ds }, "required": ["input"], "unevaluatedProperties": false }
                    },
                    "required": ["@call", "args"]
                },
                "secCheck": { "type": "object", "returnType": "boolean", "allowedCallers": "rendererOnly", "properties": { "@call": { "const": "secCheck" }, "args": ea }, "required": ["@call"] },
                "secNum": { "type": "object", "returnType": "number", "allowedCallers": "rendererOnly", "properties": { "@call": { "const": "secNum" }, "args": ea }, "required": ["@call"] },
                "secAgentOnly": { "type": "object", "returnType": "string", "allowedCallers": "agentOnly", "properties": { "@call": { "const": "secAgentOnly" }, "args": ea }, "required": ["@call"] }
            }
        })
    }

    fn assert_all_surface(errs: &[ValidationError], expected_surface: &str) {
        assert!(!errs.is_empty());
        assert!(
            errs.iter().all(|e| e.surface_id == expected_surface),
            "expected surface_id {expected_surface}, got {errs:?}"
        );
    }

    #[test]
    fn schema_validator_compile_and_new_preserve_surface_id_and_compile_errors() {
        assert_send_sync_clone::<SchemaValidator>();
        let schema = json!({ "type": "object", "properties": { "count": { "type": "integer" } }, "required": ["count"] });
        let validator = SchemaValidator::compile(&schema).unwrap();
        let cloned = validator.clone();

        for sid in ["surface-a", "surface-b"] {
            assert!(validator.validate(&json!({ "count": 3 }), sid).is_ok());
            let errs = cloned
                .validate(&json!({ "count": "bad" }), sid)
                .unwrap_err();
            assert_all_surface(&errs, sid);
            assert!(errs.iter().all(|e| e.code == "VALIDATION_FAILED"));
        }

        let invalid_schema = json!({ "type": 123 });
        let compile_err = SchemaValidator::compile(&invalid_schema)
            .err()
            .expect("expected schema compilation error");
        assert_eq!(compile_err.code, "SCHEMA_COMPILATION_ERROR");
        assert_eq!(compile_err.path, "/");

        let deferred = SchemaValidator::new(invalid_schema);
        for sid in ["s1", "s2"] {
            let errs = deferred.validate(&json!({}), sid).unwrap_err();
            assert_eq!(errs.len(), 1);
            assert_eq!(errs[0].code, "SCHEMA_COMPILATION_ERROR");
            assert_eq!(errs[0].path, "/");
            assert_eq!(errs[0].surface_id, sid);
        }
    }

    #[test]
    fn stable_registry_supports_concurrent_reuse_with_distinct_surface_ids() {
        assert_send_sync_clone::<StableSchemaRegistry>();
        let cid = "https://example.com/concurrent.json";
        let catalog = widget_catalog(cid, false, true);
        let registry = Arc::new(
            StableSchemaRegistry::new()
                .with_catalog(catalog.clone())
                .unwrap(),
        );

        thread::scope(|scope| {
            for tid in 0..4 {
                let reg = Arc::clone(&registry);
                let cat = catalog.clone();
                scope.spawn(move || {
                    let cloned = (*reg).clone();
                    for iter in 0..3 {
                        let sid = format!("t{tid}-i{iter}");
                        let ok_msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": sid, "components": [{ "id": "w1", "component": "Widget", "label": "ok" }] } });
                        let bad_msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": sid, "components": [{ "id": "w1", "component": "Widget" }] } });
                        assert!(reg.validate_agent_to_renderer(&ok_msg, Some(cid), &|_| Some(cat.clone()), &sid).is_ok());
                        assert_all_surface(&cloned.validate_agent_to_renderer(&bad_msg, Some(cid), &|_| Some(cat.clone()), &sid).unwrap_err(), &sid);

                        assert!(reg.validate_component(&json!({ "id": "w1", "component": "Widget", "label": "ok" }), &sid).is_ok());
                        assert_all_surface(&cloned.validate_component(&json!({ "id": "w1", "component": "Widget" }), &sid).unwrap_err(), &sid);

                        assert!(reg.validate_function_call(&json!({ "@call": "compute", "args": { "text": "v" } }), &sid).is_ok());
                        assert_all_surface(&cloned.validate_function_call(&json!({ "@call": "compute", "args": { "text": 5 } }), &sid).unwrap_err(), &sid);

                        assert!(reg.validate_catalog(&cat, &sid).is_ok());
                        assert_all_surface(&cloned.validate_catalog(&json!({ "catalogId": cid }), &sid).unwrap_err(), &sid);

                        assert!(reg.validate_renderer_data_model(&json!({ "version": "1.0", "surfaces": {} }), &sid).is_ok());
                        assert_all_surface(&cloned.validate_renderer_data_model(&json!({ "version": "v1.0" }), &sid).unwrap_err(), &sid);

                        assert!(reg.validate_renderer_capabilities(&json!({ "1.0": { "supportedCatalogIds": [cid] } }), &sid).is_ok());
                        assert_all_surface(&cloned.validate_renderer_capabilities(&json!({ "1.0": {} }), &sid).unwrap_err(), &sid);

                        assert!(reg.validate_agent_capabilities(&json!({ "1.0": { "supportedCatalogIds": [cid], "acceptsInlineCatalogs": true } }), &sid).is_ok());
                        assert_all_surface(&cloned.validate_agent_capabilities(&json!({}), &sid).unwrap_err(), &sid);

                        let ok_r2a = json!({ "version": "1.0", "callAgentFunction": { "surfaceId": sid, "functionCallId": "f1", "callFunction": { "@call": "compute", "catalogId": cid, "args": { "text": "hi" } } } });
                        let bad_r2a = json!({ "version": "1.0", "callAgentFunction": { "surfaceId": sid, "functionCallId": "f2", "callFunction": { "@call": "compute", "catalogId": cid, "args": { "text": 9 } } } });
                        assert!(reg.validate_renderer_to_agent(&ok_r2a, &sid).is_ok());
                        assert_all_surface(&cloned.validate_renderer_to_agent(&bad_r2a, &sid).unwrap_err(), &sid);
                    }
                });
            }
        });
    }

    #[test]
    fn derived_registries_do_not_leak_cached_catalog_validators() {
        let shared_id = "https://example.com/shared-catalog.json";
        let cat_a = widget_catalog(shared_id, false, true);
        let cat_b = widget_catalog(shared_id, true, true);

        let base = StableSchemaRegistry::new();
        let reg_a = base.clone().with_catalog(cat_a).unwrap();

        let comp_a = json!({ "id": "w1", "component": "Widget", "label": "hello" });
        let comp_b = json!({ "id": "w1", "component": "Widget", "count": 42 });
        let fn_a = json!({ "@call": "compute", "args": { "text": "hello" } });
        let fn_b = json!({ "@call": "compute", "args": { "num": 42 } });
        let r2a_a = json!({ "version": "1.0", "callAgentFunction": { "surfaceId": "sa", "functionCallId": "fa", "callFunction": { "@call": "compute", "catalogId": shared_id, "args": { "text": "hello" } } } });
        let r2a_b = json!({ "version": "1.0", "callAgentFunction": { "surfaceId": "sb", "functionCallId": "fb", "callFunction": { "@call": "compute", "catalogId": shared_id, "args": { "num": 42 } } } });

        assert!(reg_a.validate_component(&comp_a, "sa").is_ok());
        assert!(reg_a.validate_function_call(&fn_a, "sa").is_ok());
        assert!(reg_a.validate_renderer_to_agent(&r2a_a, "sa").is_ok());

        let reg_b_from_base = base.clone().with_catalog(cat_b.clone()).unwrap();
        let reg_b_from_a = reg_a.clone().with_catalog(cat_b).unwrap();

        for reg_b in [&reg_b_from_base, &reg_b_from_a] {
            assert!(reg_b.validate_component(&comp_b, "sb").is_ok());
            assert!(reg_b.validate_component(&comp_a, "sb").is_err());
            assert!(reg_b.validate_function_call(&fn_b, "sb").is_ok());
            assert!(reg_b.validate_function_call(&fn_a, "sb").is_err());
            assert!(reg_b.validate_renderer_to_agent(&r2a_b, "sb").is_ok());
            assert!(reg_b.validate_renderer_to_agent(&r2a_a, "sb").is_err());
        }

        assert!(reg_a.validate_component(&comp_a, "sa").is_ok());
        assert!(reg_a.validate_component(&comp_b, "sa").is_err());
        assert!(reg_a.validate_function_call(&fn_a, "sa").is_ok());
        assert!(reg_a.validate_function_call(&fn_b, "sa").is_err());
        assert!(reg_a.validate_renderer_to_agent(&r2a_a, "sa").is_ok());
        assert!(reg_a.validate_renderer_to_agent(&r2a_b, "sa").is_err());
    }

    #[test]
    fn envelope_mode_and_normal_mode_caches_are_isolated() {
        let primary_id = "https://example.com/primary-iso.json";
        let secondary_id = "https://example.com/secondary-iso.json";
        let primary = widget_catalog(primary_id, false, false);
        let secondary = secondary_catalog(secondary_id);
        let reg = StableSchemaRegistry::new()
            .with_catalog(primary.clone())
            .unwrap();

        let resolve = |id: Option<&str>| match id {
            Some(v) if v == primary_id => Some(primary.clone()),
            Some(v) if v == secondary_id => Some(secondary.clone()),
            _ => None,
        };

        let cross_catalog_msg = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [{
                    "id": "f1",
                    "component": "Field",
                    "value": { "@call": "secText", "catalogId": secondary_id, "args": { "input": "ok" } },
                    "offset": { "@call": "@index", "args": { "offset": { "@call": "secNum", "catalogId": secondary_id } } },
                    "@accessibility": { "label": { "@call": "secText", "catalogId": secondary_id, "args": { "input": "lbl" } } },
                    "@checks": [{ "condition": { "@call": "secCheck", "catalogId": secondary_id }, "message": "bad" }]
                }]
            }
        });
        assert!(reg
            .validate_agent_to_renderer(&cross_catalog_msg, Some(primary_id), &resolve, "s1")
            .is_ok());

        let direct_valid = json!({
            "id": "f1", "component": "Field",
            "value": { "@call": "compute", "args": { "text": "ok" } },
            "offset": { "@call": "@index", "args": { "offset": 1 } },
            "@accessibility": { "label": { "@call": "compute", "args": { "text": "lbl" } } },
            "@checks": [{ "condition": { "@call": "checkOk" }, "message": "bad" }]
        });
        assert!(reg.validate_component(&direct_valid, "s2").is_ok());

        let direct_invalid_components = [
            json!({ "id": "f_prop", "component": "Field", "value": { "@call": "secText", "catalogId": secondary_id, "args": { "input": "ok" } } }),
            json!({ "id": "f_a11y", "component": "Field", "value": "ok", "@accessibility": { "label": { "@call": "notInCatalog" } } }),
            json!({ "id": "f_checks", "component": "Field", "value": "ok", "@checks": [{ "condition": { "@call": "notInCatalog" } }] }),
            json!({ "id": "f_index", "component": "Field", "value": "ok", "offset": { "@call": "@index", "args": { "offset": { "@call": "notInCatalog" } } } }),
        ];
        for invalid in &direct_invalid_components {
            assert_all_surface(&reg.validate_component(invalid, "s2").unwrap_err(), "s2");
        }

        let bad_index_call =
            json!({ "@call": "@index", "args": { "offset": { "@call": "notInCatalog" } } });
        assert_all_surface(
            &reg.validate_function_call(&bad_index_call, "s3")
                .unwrap_err(),
            "s3",
        );

        assert!(reg
            .validate_agent_to_renderer(&cross_catalog_msg, Some(primary_id), &resolve, "s4")
            .is_ok());
    }

    #[test]
    fn multi_catalog_agent_to_renderer_validates_raw_normalized_and_secondary_catalogs() {
        let primary_id = "https://example.com/primary-multi.json";
        let secondary_id = "https://example.com/secondary-multi.json";
        let primary_raw = widget_catalog(primary_id, false, false);
        let secondary = secondary_catalog(secondary_id);
        let reg = StableSchemaRegistry::new()
            .with_catalog(primary_raw.clone())
            .unwrap();
        let primary_normalized = reg.catalog().clone();
        assert_ne!(primary_raw, primary_normalized);

        let valid_msg = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "s1",
                "catalogId": primary_id,
                "components": [
                    { "id": "w1", "component": "Widget", "label": { "@call": "secText", "catalogId": secondary_id, "args": { "input": { "@call": "compute", "args": { "text": "nested" } } } } },
                    { "id": "b1", "component": "Badge", "@catalogId": secondary_id, "title": { "@call": "compute", "args": { "text": "from-primary" } } }
                ]
            }
        });
        let invalid_msg = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s_err",
                "components": [
                    { "id": "w_missing", "component": "Widget" },
                    { "id": "w_bad_fn", "component": "Widget", "label": { "@call": "compute", "args": { "text": 123 } } },
                    { "id": "b_missing", "component": "Badge", "@catalogId": secondary_id },
                    { "id": "b_bad_fn", "component": "Badge", "@catalogId": secondary_id, "title": { "@call": "secAgentOnly", "catalogId": secondary_id } }
                ]
            }
        });

        for (label, primary_candidate) in [("raw", primary_raw), ("normalized", primary_normalized)]
        {
            let resolve = |id: Option<&str>| match id {
                Some(v) if v == primary_id => Some(primary_candidate.clone()),
                Some(v) if v == secondary_id => Some(secondary.clone()),
                _ => None,
            };
            assert!(
                reg.validate_agent_to_renderer(&valid_msg, Some(primary_id), &resolve, "s1")
                    .is_ok(),
                "{label} primary valid message failed"
            );
            let errs = reg
                .validate_agent_to_renderer(&invalid_msg, Some(primary_id), &resolve, "s_err")
                .unwrap_err();
            assert_all_surface(&errs, "s_err");
            for expected_prefix in [
                "/components/0",
                "/components/1/label",
                "/components/2",
                "/components/3/title",
            ] {
                assert!(
                    errs.iter().any(|e| e.path.starts_with(expected_prefix)),
                    "{label}: missing error under {expected_prefix} in {errs:?}"
                );
            }
        }

        let same_id_different = widget_catalog(primary_id, true, false);
        let numeric_msg = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s_override",
                "components": [{ "id": "w1", "component": "Widget", "count": 7 }]
            }
        });
        assert!(reg
            .validate_agent_to_renderer(
                &numeric_msg,
                Some(primary_id),
                &|id| (id == Some(primary_id)).then(|| same_id_different.clone()),
                "s_override",
            )
            .is_ok());
        assert!(reg
            .validate_component(
                &json!({ "id": "w1", "component": "Widget", "count": 7 }),
                "s_orig"
            )
            .is_err());
    }

    #[test]
    fn renderer_to_agent_with_catalog_validates_strictly_against_passed_catalog() {
        let shared_id = "https://example.com/r2a-shared.json";
        let cat_text = widget_catalog(shared_id, false, false);
        let cat_num = widget_catalog(shared_id, true, false);
        let call_text = json!({ "version": "1.0", "callAgentFunction": { "surfaceId": "s1", "functionCallId": "f1", "callFunction": { "@call": "compute", "catalogId": shared_id, "args": { "text": "ok" } } } });
        let call_num = json!({ "version": "1.0", "callAgentFunction": { "surfaceId": "s2", "functionCallId": "f2", "callFunction": { "@call": "compute", "catalogId": shared_id, "args": { "num": 7 } } } });

        let base = StableSchemaRegistry::new();
        assert!(base
            .validate_renderer_to_agent_with_catalog(&call_text, cat_text.clone(), "s1")
            .is_ok());
        assert_all_surface(
            &base
                .validate_renderer_to_agent_with_catalog(&call_text, cat_num.clone(), "s2")
                .unwrap_err(),
            "s2",
        );
        assert!(base
            .validate_renderer_to_agent_with_catalog(&call_num, cat_num.clone(), "s3")
            .is_ok());
        assert_all_surface(
            &base
                .validate_renderer_to_agent_with_catalog(&call_num, cat_text.clone(), "s4")
                .unwrap_err(),
            "s4",
        );

        let configured = base.with_catalog(cat_text).unwrap();
        assert!(configured
            .validate_renderer_to_agent_with_catalog(&call_num, cat_num, "s5")
            .is_ok());
        assert_all_surface(
            &configured
                .validate_renderer_to_agent_with_catalog(
                    &call_text,
                    secondary_catalog(shared_id),
                    "s6",
                )
                .unwrap_err(),
            "s6",
        );
        assert!(configured
            .validate_renderer_to_agent(&call_text, "s7")
            .is_ok());
        assert_all_surface(
            &configured
                .validate_renderer_to_agent(&call_num, "s8")
                .unwrap_err(),
            "s8",
        );
    }

    #[test]
    fn validate_common_type_unknown_definition_and_function_call_id_serde() {
        let reg = StableSchemaRegistry::new();
        let errs = reg
            .validate_common_type("NoSuchDefinition", &json!({}), "surf_1")
            .unwrap_err();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, "SCHEMA_NOT_FOUND");
        assert_eq!(errs[0].surface_id, "surf_1");
        assert_eq!(errs[0].path, "");
        assert_eq!(errs[0].function_call_id, None);

        let without_fc = serde_json::to_value(&errs[0]).unwrap();
        assert!(without_fc.get("functionCallId").is_none());

        let with_fc = ValidationError {
            code: "INVALID_FUNCTION_CALL".to_string(),
            surface_id: String::new(),
            path: "/callFunction/args".to_string(),
            message: "invalid args".to_string(),
            function_call_id: Some("fc-99".to_string()),
        };
        let serialized = serde_json::to_value(&with_fc).unwrap();
        assert_eq!(serialized["functionCallId"], "fc-99");
        let roundtrip: ValidationError = serde_json::from_value(serialized).unwrap();
        assert_eq!(roundtrip, with_fc);
        assert_eq!(
            with_fc.to_string(),
            "[INVALID_FUNCTION_CALL] /callFunction/args: invalid args"
        );
    }
}
