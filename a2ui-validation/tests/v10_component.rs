#[cfg(test)]
mod tests {
    use a2ui_validation::{StableSchemaRegistry, ValidationError};
    use serde_json::{json, Value};

    fn catalogs(id: Option<&str>) -> Option<Value> {
        let primary = "https://example.com/primary.json";
        let secondary = "https://example.com/secondary.json";
        let ds = json!({ "$ref": "common_types.json#/$defs/DynamicString" });
        let cl = json!({ "$ref": "common_types.json#/$defs/ChildList" });
        let ea = json!({ "type": "object", "unevaluatedProperties": false });
        match id {
            Some(v) if v == primary => Some(json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": primary, "catalogId": primary, "protocolVersion": "1.0",
                "components": {
                    "Text": { "type": "object", "properties": { "component": { "const": "Text" }, "text": ds }, "required": ["component", "text"] },
                    "Button": { "type": "object", "properties": { "component": { "const": "Button" }, "label": ds }, "required": ["component", "label"] },
                    "Chart": { "type": "object", "properties": { "component": { "const": "Chart" }, "title": ds, "chartType": { "type": "string", "enum": ["line", "pie"] } }, "required": ["component", "chartType"] },
                    "Canvas": { "type": "object", "properties": { "component": { "const": "Canvas" }, "children": cl }, "required": ["component", "children"] },
                    "Dialog": { "type": "object", "properties": { "component": { "const": "Dialog" }, "title": ds, "trigger": cl, "children": cl }, "required": ["component", "trigger", "children"] },
                    "TextField": {
                        "allOf": [
                            { "$ref": "common_types.json#/$defs/Checkable" },
                            { "type": "object", "properties": { "component": { "const": "TextField" }, "value": ds }, "required": ["component", "value"] }
                        ]
                    },
                    "CustomBox": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string", "minLength": 4 },
                            "component": { "const": "CustomBox" },
                            "metadata": { "type": "string" },
                            "checks": { "type": "boolean" },
                            "@@escaped": { "type": "string" }
                        },
                        "required": ["id", "component"]
                    }
                },
                "functions": {
                    "isValid": { "type": "object", "returnType": "boolean", "allowedCallers": "rendererOnly", "properties": { "@call": { "const": "isValid" }, "args": ea }, "required": ["@call"] }
                }
            })),
            Some(v) if v == secondary => Some(json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": secondary, "catalogId": secondary, "protocolVersion": "1.0",
                "components": {
                    "Spacer": { "type": "object", "properties": { "component": { "const": "Spacer" } }, "required": ["component"] }
                },
                "functions": {
                    "crossText": { "type": "object", "returnType": "string", "allowedCallers": "rendererOrAgent", "properties": { "@call": { "const": "crossText" }, "args": ea }, "required": ["@call"] },
                    "crossCheck": { "type": "object", "returnType": "boolean", "allowedCallers": "rendererOnly", "properties": { "@call": { "const": "crossCheck" }, "args": ea }, "required": ["@call"] },
                    "crossSecret": { "type": "object", "returnType": "string", "allowedCallers": "agentOnly", "properties": { "@call": { "const": "crossSecret" }, "args": ea }, "required": ["@call"] }
                }
            })),
            _ => None,
        }
    }

    fn has_err(errs: &[ValidationError], path: &str, exact: bool, subs: &[&str]) -> bool {
        errs.iter().any(|e| {
            e.code == "VALIDATION_FAILED"
                && if exact {
                    e.path == path
                } else {
                    e.path.starts_with(path)
                }
                && subs.iter().all(|s| e.message.contains(s))
        })
    }

    #[test]
    fn validates_component_identity_dispatch_and_any_component_restrictions() {
        let p = "https://example.com/primary.json";
        let base_registry = StableSchemaRegistry::new();
        let configured = StableSchemaRegistry::new()
            .with_catalog(catalogs(Some(p)).unwrap())
            .unwrap();

        let cases: [(&str, &[&str], Value); 10] = [
            ("/id", &["Component 'Text' is missing an 'id'; entries require a valid string 'id'."], json!({ "component": "Text", "text": "a" })),
            ("/id", &["Component 'Text' is missing an 'id'; entries require a valid string 'id'."], json!({ "id": "", "component": "Text", "text": "a" })),
            ("/id", &["Component 'Text' is missing an 'id'; entries require a valid string 'id'."], json!({ "id": 42, "component": "Text", "text": "a" })),
            ("/id", &["Component id '123invalid_id' must be a valid UAX #31 identifier"], json!({ "id": "123invalid_id", "component": "Text", "text": "a" })),
            ("/component", &["Cannot create component c1 without a type."], json!({ "id": "c1", "text": "a" })),
            ("/component", &["Cannot create component c2 without a type."], json!({ "id": "c2", "component": "" })),
            ("/component", &["Cannot create component c3 without a type."], json!({ "id": "c3", "component": 99 })),
            ("/component", &["\u{1F600}", "UAX #31"], json!({ "id": "c4", "component": "\u{1F600}", "text": "a" })),
            ("/component", &["Surface"], json!({ "id": "c5", "component": "Surface" })),
            ("/component", &["Unknown component type 'UnknownWidget' not found in catalog 'https://example.com/primary.json'."], json!({ "id": "c6", "component": "UnknownWidget" })),
        ];

        for (rel_path, subs, comp) in &cases {
            let direct_errs = configured.validate_component(comp, "s1").unwrap_err();
            assert!(
                has_err(&direct_errs, rel_path, true, subs),
                "direct missing ({rel_path}, {subs:?}) in {direct_errs:?}"
            );

            let msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [comp] } });
            let msg_errs = base_registry
                .validate_agent_to_renderer(&msg, Some(p), &catalogs, "s1")
                .unwrap_err();
            let msg_path = format!("/components/0{rel_path}");
            let matching_count = msg_errs
                .iter()
                .filter(|e| e.code == "VALIDATION_FAILED" && e.path == msg_path)
                .count();
            assert_eq!(
                matching_count, 1,
                "expected exactly 1 error at {msg_path}, got {msg_errs:?}"
            );
            assert!(
                has_err(&msg_errs, &msg_path, true, subs),
                "msg missing ({msg_path}, {subs:?}) in {msg_errs:?}"
            );
        }

        let mut restricted = catalogs(Some(p)).unwrap();
        restricted["components"]["Hidden"] = json!({
            "type": "object",
            "properties": { "component": { "const": "Hidden" } },
            "required": ["component"]
        });
        restricted["$defs"] = json!({
            "anyComponent": { "oneOf": [{ "$ref": "#/components/Text" }] },
            "anyFunction": { "not": {} }
        });
        let hidden_comp = json!({ "id": "h1", "component": "Hidden" });
        let restricted_reg = StableSchemaRegistry::new()
            .with_catalog(restricted.clone())
            .unwrap();
        let direct_hidden = restricted_reg
            .validate_component(&hidden_comp, "s1")
            .unwrap_err();
        assert!(
            has_err(&direct_hidden, "/component", true, &["Hidden"]),
            "{direct_hidden:?}"
        );

        let hidden_msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [hidden_comp] } });
        let msg_hidden = base_registry
            .validate_agent_to_renderer(&hidden_msg, Some(p), &|_| Some(restricted.clone()), "s1")
            .unwrap_err();
        assert!(
            has_err(&msg_hidden, "/components/0/component", true, &["Hidden"]),
            "{msg_hidden:?}"
        );

        let mut none_allowed = catalogs(Some(p)).unwrap();
        none_allowed["$defs"] =
            json!({ "anyComponent": { "not": {} }, "anyFunction": { "not": {} } });
        let text_comp = json!({ "id": "t1", "component": "Text", "text": "hi" });
        let none_reg = StableSchemaRegistry::new()
            .with_catalog(none_allowed)
            .unwrap();
        let none_errs = none_reg.validate_component(&text_comp, "s1").unwrap_err();
        assert!(
            has_err(&none_errs, "/component", true, &["Text"]),
            "{none_errs:?}"
        );

        let mut enum_allowed = catalogs(Some(p)).unwrap();
        enum_allowed["$defs"] = json!({
            "anyComponent": { "properties": { "component": { "enum": ["Text"] } } },
            "anyFunction": { "not": {} }
        });
        let enum_reg = StableSchemaRegistry::new()
            .with_catalog(enum_allowed)
            .unwrap();
        assert!(enum_reg.validate_component(&text_comp, "s1").is_ok());
        let btn_errs = enum_reg
            .validate_component(
                &json!({ "id": "b1", "component": "Button", "label": "Go" }),
                "s1",
            )
            .unwrap_err();
        assert!(
            has_err(&btn_errs, "/component", true, &["Button"]),
            "{btn_errs:?}"
        );

        for bad_list in [
            json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [] } }),
            json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": ["not-an-object"] } }),
        ] {
            assert!(
                base_registry
                    .validate_agent_to_renderer(&bad_list, Some(p), &catalogs, "s1")
                    .is_err(),
                "expected invalid components list to fail: {bad_list}"
            );
        }
    }

    #[test]
    fn reports_field_level_diagnostics_without_false_unevaluated_properties() {
        let p = "https://example.com/primary.json";
        let base_registry = StableSchemaRegistry::new();
        let configured = StableSchemaRegistry::new()
            .with_catalog(catalogs(Some(p)).unwrap())
            .unwrap();

        let dialog_bad_trigger = json!({
            "id": "dlg1",
            "component": "Dialog",
            "title": "Confirm",
            "trigger": "not_a_child_list",
            "children": ["c1"]
        });
        for (errs, expected_path) in [
            (configured.validate_component(&dialog_bad_trigger, "s1").unwrap_err(), "/trigger"),
            (
                base_registry
                    .validate_agent_to_renderer(
                        &json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [dialog_bad_trigger] } }),
                        Some(p),
                        &catalogs,
                        "s1",
                    )
                    .unwrap_err(),
                "/components/0/trigger",
            ),
        ] {
            assert!(has_err(&errs, expected_path, true, &["Dialog", "dlg1"]), "{errs:?}");
            assert!(
                errs.iter().all(|e| !e.message.contains("unevaluated") && !e.path.ends_with("/title") && !e.path.ends_with("/children") && !e.path.ends_with("/id")),
                "unexpected sibling or unevaluated noise: {errs:?}"
            );
        }

        let chart_bad_enum =
            json!({ "id": "ch1", "component": "Chart", "title": "Sales", "chartType": "bar" });
        let chart_errs = base_registry
            .validate_agent_to_renderer(
                &json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [chart_bad_enum] } }),
                Some(p),
                &catalogs,
                "s1",
            )
            .unwrap_err();
        assert!(
            has_err(
                &chart_errs,
                "/components/0/chartType",
                true,
                &["Chart", "ch1", "line", "pie"]
            ),
            "{chart_errs:?}"
        );
        assert!(
            chart_errs
                .iter()
                .all(|e| !e.message.contains("unevaluated")),
            "{chart_errs:?}"
        );

        let chart_enum_and_real_typo =
            json!({ "id": "ch2", "component": "Chart", "chartType": "bar", "bogusKey": 1 });
        let both_errs = configured
            .validate_component(&chart_enum_and_real_typo, "s1")
            .unwrap_err();
        assert!(
            has_err(&both_errs, "/chartType", true, &["Chart", "ch2"]),
            "{both_errs:?}"
        );
        assert!(
            has_err(&both_errs, "", true, &["Chart", "bogusKey"]),
            "{both_errs:?}"
        );

        let canvas_missing_children = json!({ "id": "cv1", "component": "Canvas" });
        let direct_cv = configured
            .validate_component(&canvas_missing_children, "s1")
            .unwrap_err();
        assert!(
            has_err(&direct_cv, "/children", true, &["Canvas", "children"]),
            "{direct_cv:?}"
        );
        let msg_cv = base_registry
            .validate_agent_to_renderer(
                &json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [canvas_missing_children] } }),
                Some(p),
                &catalogs,
                "s1",
            )
            .unwrap_err();
        assert!(
            has_err(
                &msg_cv,
                "/components/0/children",
                true,
                &["Canvas", "children"]
            ),
            "{msg_cv:?}"
        );

        for (bad_btn, has_label) in [
            (
                json!({ "id": "b1", "component": "Button", "label": "Save", "unknownAttribute": true }),
                true,
            ),
            (
                json!({ "id": "b2", "component": "Button", "unknownAttribute": true }),
                false,
            ),
        ] {
            let direct = configured.validate_component(&bad_btn, "s1").unwrap_err();
            let direct_extra_path = if has_label { "/unknownAttribute" } else { "" };
            let msg_extra_path = if has_label {
                "/components/0/unknownAttribute"
            } else {
                "/components/0"
            };
            assert!(
                has_err(
                    &direct,
                    direct_extra_path,
                    true,
                    &["Button", "unknownAttribute"]
                ),
                "{direct:?}"
            );
            assert!(
                direct
                    .iter()
                    .filter(|e| e.path == direct_extra_path)
                    .all(|e| !e.message.contains("'component'") && !e.message.contains("'label'")),
                "must not blame valid declared properties: {direct:?}"
            );
            if has_label {
                assert!(
                    direct.iter().all(|e| e.path != "/label"),
                    "unexpected label error when label is present: {direct:?}"
                );
            } else {
                assert!(
                    has_err(&direct, "/label", true, &["Button", "label"]),
                    "missing required label error: {direct:?}"
                );
            }
            let msg_errs = base_registry
                .validate_agent_to_renderer(
                    &json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [bad_btn] } }),
                    Some(p),
                    &catalogs,
                    "s1",
                )
                .unwrap_err();
            assert!(
                has_err(
                    &msg_errs,
                    msg_extra_path,
                    true,
                    &["Button", "unknownAttribute"]
                ),
                "{msg_errs:?}"
            );
        }

        assert!(configured
            .validate_component(&json!({ "id": "abcd", "component": "CustomBox" }), "s1")
            .is_ok());
        let short_id = configured
            .validate_component(&json!({ "id": "ab", "component": "CustomBox" }), "s1")
            .unwrap_err();
        assert!(
            has_err(&short_id, "/id", true, &["CustomBox"]),
            "{short_id:?}"
        );
    }

    #[test]
    fn validates_envelope_mixins_directives_and_cross_catalog_calls() {
        let p = "https://example.com/primary.json";
        let s = "https://example.com/secondary.json";
        let base_registry = StableSchemaRegistry::new();
        let configured = StableSchemaRegistry::new()
            .with_catalog(catalogs(Some(p)).unwrap())
            .unwrap();

        let valid_components = json!([
            {
                "id": "tf1",
                "component": "TextField",
                "value": "ok",
                "@catalogId": p,
                "@metadata": { "extensions": { "vendor_flag": true } },
                "@accessibility": { "label": "Name", "live": "polite" },
                "@checks": [{ "condition": { "@call": "isValid" }, "message": "bad" }]
            },
            {
                "id": "tf2",
                "component": "TextField",
                "value": "legacy",
                "catalogId": p,
                "metadata": { "extensions": { "legacy_ext": 1 } },
                "accessibility": { "label": "Legacy" },
                "checks": [{ "condition": { "@path": "/valid" } }]
            },
            {
                "id": "box1",
                "component": "CustomBox",
                "@metadata": { "extensions": { "ext_a": 1 } },
                "metadata": "custom-string",
                "checks": true,
                "@@escaped": "literal"
            }
        ]);
        for comp in valid_components.as_array().unwrap() {
            assert!(
                configured.validate_component(comp, "s1").is_ok(),
                "direct failed: {comp}"
            );
            let msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [comp] } });
            assert!(
                base_registry
                    .validate_agent_to_renderer(&msg, Some(p), &catalogs, "s1")
                    .is_ok(),
                "message failed: {comp}"
            );
        }

        let invalid_cases = json!([
            ["/@metadata", true, { "id": "t1", "component": "Text", "text": "x", "@metadata": { "extensions": {} }, "metadata": { "extensions": {} } }],
            ["/@accessibility", true, { "id": "t2", "component": "Text", "text": "x", "@accessibility": { "label": "a" }, "accessibility": { "label": "b" } }],
            ["/@catalogId", true, { "id": "t3", "component": "Text", "text": "x", "@catalogId": p, "catalogId": p }],
            ["/@checks", true, { "id": "tf3", "component": "TextField", "value": "x", "@checks": [], "checks": [] }],
            ["/@metadata", false, { "id": "m1", "component": "Text", "text": "x", "@metadata": "bad" }],
            ["/metadata", false, { "id": "m2", "component": "Text", "text": "x", "metadata": { "extra": 1 } }],
            ["/@metadata", false, { "id": "m3", "component": "Text", "text": "x", "@metadata": { "extensions": [] } }],
            ["/@metadata", false, { "id": "m4", "component": "Text", "text": "x", "@metadata": { "extensions": { "com.example.invalid": 1 } } }],
            ["/metadata", false, { "id": "m5", "component": "Text", "text": "x", "metadata": { "extensions": { "com-example-invalid": 1 } } }],
            ["/@catalogId", true, { "id": "c1", "component": "Text", "text": "x", "@catalogId": 123 }],
            ["/catalogId", true, { "id": "c2", "component": "Text", "text": "x", "catalogId": true }],
            ["/@accessibility", false, { "id": "a1", "component": "Text", "text": "x", "@accessibility": { "live": "bogus" } }],
            ["/accessibility", false, { "id": "a2", "component": "Text", "text": "x", "accessibility": { "unknown": 1 } }],
            ["/@checks", true, { "id": "k1", "component": "Text", "text": "x", "@checks": [{ "condition": { "@path": "/ok" } }] }],
            ["/@checks", false, { "id": "k2", "component": "TextField", "value": "x", "@checks": [{ "message": "missing condition" }] }],
            ["/@unknown", true, { "id": "d1", "component": "Text", "text": "x", "@unknown": 1 }],
            ["/metadata", true, { "id": "box2", "component": "CustomBox", "metadata": 123 }],
            ["/checks", true, { "id": "box3", "component": "CustomBox", "checks": "not_bool" }]
        ]);
        for c in invalid_cases.as_array().unwrap() {
            let path = c[0].as_str().unwrap();
            let exact = c[1].as_bool().unwrap();
            let comp = &c[2];
            let direct_errs = configured.validate_component(comp, "s1").unwrap_err();
            assert!(
                has_err(&direct_errs, path, exact, &[]),
                "direct missing {path} for {comp}: {direct_errs:?}"
            );
            let msg = json!({ "version": "1.0", "updateComponents": { "surfaceId": "s1", "components": [comp] } });
            let msg_errs = base_registry
                .validate_agent_to_renderer(&msg, Some(p), &catalogs, "s1")
                .unwrap_err();
            let msg_path = format!("/components/0{path}");
            assert!(
                has_err(&msg_errs, &msg_path, exact, &[]),
                "msg missing {msg_path} for {comp}: {msg_errs:?}"
            );
        }

        let escaped_undeclared = configured
            .validate_component(
                &json!({ "id": "e1", "component": "Text", "text": "x", "@@escaped": 1 }),
                "s1",
            )
            .unwrap_err();
        assert!(
            has_err(
                &escaped_undeclared,
                "/@@escaped",
                true,
                &["Text", "@@escaped"]
            ),
            "{escaped_undeclared:?}"
        );

        let cross_valid = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [{
                    "id": "tf_cross",
                    "component": "TextField",
                    "value": { "@call": "crossText", "catalogId": s },
                    "@accessibility": { "label": { "@call": "crossText", "catalogId": s } },
                    "@checks": [{ "condition": { "@call": "crossCheck", "catalogId": s } }]
                }]
            }
        });
        assert!(base_registry
            .validate_agent_to_renderer(&cross_valid, Some(p), &catalogs, "s1")
            .is_ok());

        let cross_invalid = json!({
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "s1",
                "components": [{
                    "id": "tf_bad",
                    "component": "TextField",
                    "value": { "@call": "crossSecret", "catalogId": s },
                    "@accessibility": { "label": { "@call": "crossSecret", "catalogId": s } },
                    "@checks": [{ "condition": { "@call": "crossSecret", "catalogId": s } }]
                }]
            }
        });
        let cross_errs = base_registry
            .validate_agent_to_renderer(&cross_invalid, Some(p), &catalogs, "s1")
            .unwrap_err();
        for path in [
            "/components/0/value",
            "/components/0/@accessibility/label",
            "/components/0/@checks/0/condition",
        ] {
            assert!(
                has_err(&cross_errs, path, true, &["agentOnly"]),
                "missing {path} in {cross_errs:?}"
            );
        }
    }
}
