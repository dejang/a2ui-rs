#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use a2ui_core::express::*;

    fn load_catalog(raw: &str) -> (Value, CatalogSet) {
        let value: Value = serde_json::from_str(raw).unwrap();
        let catalogs = CatalogSet::from_json([value.clone()]).unwrap();
        (value, catalogs)
    }

    fn compile_simplified(source: &str) -> CompiledBlock {
        let (_, catalogs) = load_catalog(include_str!("data/simplified_catalog_v1_0.json"));
        compile_str(source, &catalogs, None, &CompileOptions::default()).unwrap()
    }

    #[test]
    fn compiles_surfaces_components_data_and_templates_to_valid_v10_messages() {
        let minimal = compile_simplified(r#"root = Text("Hello")"#);
        assert_eq!(minimal.surface_id, "default_surface");
        assert_eq!(
            serde_json::to_value(&minimal.messages).unwrap(),
            json!([{
                "version": "1.0",
                "createSurface": {
                    "surfaceId": "default_surface",
                    "catalogId": "conformance/simplified",
                    "components": [
                        { "id": "root", "component": "Text", "text": "Hello" }
                    ]
                }
            }])
        );

        let component_cases = [
            (
                "forward references",
                "root = Card(body)\nbody = Text(\"Hello\")",
                "/createSurface/components",
                json!([
                    { "id": "root", "component": "Card", "child": "body" },
                    { "id": "body", "component": "Text", "text": "Hello" }
                ]),
            ),
            (
                "inline component hoisting",
                r#"root = Card(Text("Hello"))"#,
                "/createSurface/components",
                json!([
                    { "id": "root", "component": "Card", "child": "root_child" },
                    { "id": "root_child", "component": "Text", "text": "Hello" }
                ]),
            ),
            (
                "positional and keyword arguments",
                r#"root = Text("Hello", variant="caption")"#,
                "/createSurface/components/0",
                json!({ "id": "root", "component": "Text", "text": "Hello", "variant": "caption" }),
            ),
            (
                "raw strings",
                r#"root = Text(r"C:\temp\notes")"#,
                "/createSurface/components/0/text",
                json!("C:\\temp\\notes"),
            ),
            (
                "template children",
                "root = Column(_template($/items, itemRow))\nitemRow = Text($label)",
                "/createSurface/components",
                json!([
                    {
                        "id": "root",
                        "component": "Column",
                        "children": { "componentId": "itemRow", "path": "/items" }
                    },
                    { "id": "itemRow", "component": "Text", "text": { "@path": "label" } }
                ]),
            ),
            (
                "system @index without catalog",
                "root = Column(_template($/items, itemRow))\nitemRow = Text(@index())",
                "/createSurface/components/1/text",
                json!({ "@call": "@index" }),
            ),
            (
                "system @index with offset",
                "root = Column(_template($/items, itemRow))\nitemRow = Text(@index(1))",
                "/createSurface/components/1/text",
                json!({ "@call": "@index", "args": { "offset": 1 } }),
            ),
        ];

        for (label, source, pointer, expected) in component_cases {
            let block = compile_simplified(source);
            let first = serde_json::to_value(&block.messages[0]).unwrap();
            assert_eq!(first.pointer(pointer).unwrap(), &expected, "{label}");
        }

        let commented = compile_simplified(
            "// leading comment\nroot = Column([\n  Text(\"a\"), // child\n  Text(\"b\"),\n])\n-- trailing comment",
        );
        let commented_components = serde_json::to_value(&commented.messages[0])
            .unwrap()
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(commented_components[0]["id"], "root");
        assert_eq!(
            commented_components[0]["children"],
            json!(["root_children_0", "root_children_1"])
        );
        assert_eq!(commented_components.as_array().unwrap().len(), 3);

        let folded = compile_simplified("$/title = \"Hello\"\nroot = Text($/title)");
        let folded_msg = serde_json::to_value(&folded.messages[0]).unwrap();
        assert_eq!(
            folded_msg.pointer("/createSurface/dataModel").unwrap(),
            &json!({ "title": "Hello" })
        );
        assert_eq!(
            folded_msg
                .pointer("/createSurface/components/0/text")
                .unwrap(),
            &json!({ "@path": "/title" })
        );

        let data_only =
            compile_simplified("$/icon = \"check\"\n$/title = \"Enable notifications\"");
        assert_eq!(
            serde_json::to_value(&data_only.messages).unwrap(),
            json!([
                {
                    "version": "1.0",
                    "updateDataModel": {
                        "surfaceId": "default_surface",
                        "path": "/icon",
                        "value": "check"
                    }
                },
                {
                    "version": "1.0",
                    "updateDataModel": {
                        "surfaceId": "default_surface",
                        "path": "/title",
                        "value": "Enable notifications"
                    }
                }
            ])
        );

        let updated = compile_simplified("surface(\"s1\", update=true)\nroot = Text(\"Hi\")");
        assert_eq!(
            serde_json::to_value(&updated.messages).unwrap(),
            json!([{
                "version": "1.0",
                "updateComponents": {
                    "surfaceId": "s1",
                    "components": [{ "id": "root", "component": "Text", "text": "Hi" }]
                }
            }])
        );

        let deleted = compile_simplified(r#"deleteSurface("s1")"#);
        assert_eq!(
            serde_json::to_value(&deleted.messages).unwrap(),
            json!([{ "version": "1.0", "deleteSurface": { "surfaceId": "s1" } }])
        );

        let (basic_raw, basic_catalogs) = load_catalog(include_str!("data/basic_catalog_v1.json"));
        let schema_block = compile_str(
            "$/title = \"Hello\"\nroot = Text($/title)",
            &basic_catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        assert_eq!(schema_block.messages.len(), 1);
        for message in &schema_block.messages {
            let validation = a2ui_core::validation::validate_agent_message_v10(
                message,
                &basic_raw,
                "default_surface",
            );
            assert!(
                validation.is_ok(),
                "compiled createSurface should satisfy stable v1.0 schema: {validation:?}"
            );
        }
    }

    #[test]
    fn compiles_actions_checks_and_function_calls_with_schema_and_policy_enforcement() {
        let (basic_raw, basic_catalogs) = load_catalog(include_str!("data/basic_catalog_v1.json"));

        let check_block = compile_str(
            r#"root = TextField("Email", $/email, "you@example.com")?check(required)"#,
            &basic_catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        let check_msg = serde_json::to_value(&check_block.messages[0]).unwrap();
        let component = check_msg.pointer("/createSurface/components/0").unwrap();
        assert_eq!(component["component"], "TextField");
        assert_eq!(component["label"], "Email");
        assert_eq!(component["value"], json!({ "@path": "/email" }));
        assert_eq!(component["placeholder"], "you@example.com");
        assert_eq!(
            component["@checks"],
            json!([{
                "condition": {
                    "@call": "required",
                    "args": { "value": { "@path": "/email" } }
                }
            }])
        );
        let check_validation = a2ui_core::validation::validate_agent_message_v10(
            &check_block.messages[0],
            &basic_raw,
            "default_surface",
        );
        assert!(
            check_validation.is_ok(),
            "compiled check message should satisfy stable v1.0 schema: {check_validation:?}"
        );

        let event_block = compile_str(
            r#"root = Button(Text("Go"), action=Event("submit", {id: "42"}))"#,
            &basic_catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        let event_msg = serde_json::to_value(&event_block.messages[0]).unwrap();
        let event_components = event_msg.pointer("/createSurface/components").unwrap();
        assert_eq!(event_components[1]["component"], "Text");
        assert_eq!(
            event_components[0]["action"],
            json!({ "event": { "name": "submit", "context": { "id": "42" } } })
        );
        let event_validation = a2ui_core::validation::validate_agent_message_v10(
            &event_block.messages[0],
            &basic_raw,
            "default_surface",
        );
        assert!(
            event_validation.is_ok(),
            "compiled event action should satisfy stable v1.0 schema: {event_validation:?}"
        );

        let ctx_block = compile_simplified(
            "ctx = {itemId: \"42\"}\nroot = Button(label, Event(\"submit\", ctx))\nlabel = Text(\"Submit\")",
        );
        let ctx_msg = serde_json::to_value(&ctx_block.messages[0]).unwrap();
        assert_eq!(
            ctx_msg
                .pointer("/createSurface/components/0/action")
                .unwrap(),
            &json!({ "event": { "name": "submit", "context": { "itemId": "42" } } })
        );

        let local_action_block = compile_simplified(
            "root = Button(label, openUrl(\"https://example.com\"))\nlabel = Text(\"Open the docs\")",
        );
        let local_msg = serde_json::to_value(&local_action_block.messages[0]).unwrap();
        let local_components = local_msg.pointer("/createSurface/components").unwrap();
        assert_eq!(local_components[0]["child"], "label");
        assert_eq!(
            local_components[0]["action"],
            json!({
                "functionCall": {
                    "@call": "openUrl",
                    "args": { "url": "https://example.com" }
                }
            })
        );

        let (_, agent_fn_catalogs) = load_catalog(include_str!(
            "data/conformance/catalogs/agent_functions_catalog_v1_0.json"
        ));
        let standalone_block = compile_str(
            r#"notify("Saved")"#,
            &agent_fn_catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&standalone_block.messages).unwrap(),
            json!([{
                "version": "1.0",
                "callRendererFunction": {
                    "functionCallId": "call_1",
                    "callFunction": {
                        "@call": "notify",
                        "catalogId": "conformance/agent_functions",
                        "args": { "message": "Saved" }
                    }
                }
            }])
        );

        let (_, simplified_catalogs) =
            load_catalog(include_str!("data/simplified_catalog_v1_0.json"));
        let error = compile_str(
            r#"openUrl("https://example.com")"#,
            &simplified_catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap_err();
        assert!(
            error.message.contains("rendererOnly") || error.message.contains("user activation"),
            "{error}"
        );
    }
}
