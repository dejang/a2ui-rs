#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use a2ui_core::express::*;

    fn catalogs() -> CatalogSet {
        let raw: Value =
            serde_json::from_str(include_str!("data/simplified_catalog_v1_0.json")).unwrap();
        CatalogSet::from_json([raw]).unwrap()
    }

    fn compile_block(source: &str) -> CompiledBlock {
        compile_str(source, &catalogs(), None, &CompileOptions::default()).unwrap()
    }

    fn messages(block: &CompiledBlock) -> Vec<Value> {
        block
            .messages
            .iter()
            .map(|message| serde_json::to_value(message).unwrap())
            .collect()
    }

    fn basic_catalogs() -> CatalogSet {
        let raw: Value = serde_json::from_str(include_str!("data/basic_catalog_v1.json")).unwrap();
        CatalogSet::from_json([raw]).unwrap()
    }

    #[test]
    fn minimal_root_compiles_to_one_create_surface() {
        let block = compile_block(r#"root = Text("Hello")"#);
        assert_eq!(block.surface_id, "default_surface");
        assert_eq!(
            messages(&block),
            vec![json!({
                "version": "1.0",
                "createSurface": {
                    "surfaceId": "default_surface",
                    "catalogId": "conformance/simplified",
                    "components": [
                        { "id": "root", "component": "Text", "text": "Hello" }
                    ]
                }
            })]
        );
    }

    #[test]
    fn forward_variable_references_resolve() {
        let block = compile_block(
            r#"root = Card(body)
body = Text("Hello")"#,
        );
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components")
                .unwrap(),
            &json!([
                { "id": "root", "component": "Card", "child": "body" },
                { "id": "body", "component": "Text", "text": "Hello" }
            ])
        );
    }

    #[test]
    fn inline_components_are_hoisted_after_their_parent() {
        let block = compile_block(r#"root = Card(Text("Hello"))"#);
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components")
                .unwrap(),
            &json!([
                { "id": "root", "component": "Card", "child": "root_child" },
                { "id": "root_child", "component": "Text", "text": "Hello" }
            ])
        );
    }

    #[test]
    fn keyword_and_positional_arguments_mix() {
        let block = compile_block(r#"root = Text("Hello", variant="caption")"#);
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components/0")
                .unwrap(),
            &json!({ "id": "root", "component": "Text", "text": "Hello", "variant": "caption" })
        );
    }

    #[test]
    fn template_children_compile_to_the_protocol_shape() {
        let block = compile_block(
            r#"root = Column(_template($/items, itemRow))
itemRow = Text($label)"#,
        );
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components")
                .unwrap(),
            &json!([
                {
                    "id": "root",
                    "component": "Column",
                    "children": { "componentId": "itemRow", "path": "/items" }
                },
                { "id": "itemRow", "component": "Text", "text": { "@path": "label" } }
            ])
        );
    }

    #[test]
    fn data_assignments_fold_into_create_surface() {
        let block = compile_block(
            r#"$/title = "Hello"
root = Text($/title)"#,
        );
        let value = &messages(&block)[0];
        assert_eq!(
            value.pointer("/createSurface/dataModel").unwrap(),
            &json!({"title": "Hello"})
        );
        assert_eq!(
            value.pointer("/createSurface/components/0/text").unwrap(),
            &json!({"@path": "/title"})
        );
    }

    #[test]
    fn data_only_block_emits_update_data_model() {
        let block = compile_block(
            r#"$/icon = "check"
$/title = "Enable notifications""#,
        );
        assert_eq!(
            messages(&block),
            vec![
                json!({
                    "version": "1.0",
                    "updateDataModel": {
                        "surfaceId": "default_surface",
                        "path": "/icon",
                        "value": "check"
                    }
                }),
                json!({
                    "version": "1.0",
                    "updateDataModel": {
                        "surfaceId": "default_surface",
                        "path": "/title",
                        "value": "Enable notifications"
                    }
                })
            ]
        );
    }

    #[test]
    fn standalone_function_call_emits_call_renderer_function() {
        let raw: Value = serde_json::from_str(include_str!(
            "data/conformance/catalogs/agent_functions_catalog_v1_0.json"
        ))
        .unwrap();
        let catalogs = CatalogSet::from_json([raw]).unwrap();
        let block = compile_str(
            r#"notify("Saved")"#,
            &catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        assert_eq!(
            messages(&block),
            vec![json!({
                "version": "1.0",
                "callRendererFunction": {
                    "functionCallId": "call_1",
                    "callFunction": {
                        "@call": "notify",
                        "catalogId": "conformance/agent_functions",
                        "args": { "message": "Saved" }
                    }
                }
            })]
        );
    }

    #[test]
    fn renderer_only_standalone_calls_are_rejected() {
        let error = compile_str(
            r#"openUrl("https://example.com")"#,
            &catalogs(),
            None,
            &CompileOptions::default(),
        )
        .unwrap_err();
        assert!(
            error.message.contains("rendererOnly") || error.message.contains("user activation"),
            "{error}"
        );
    }

    #[test]
    fn system_index_function_compiles_without_a_catalog() {
        let block = compile_block(
            r#"root = Column(_template($/items, itemRow))
itemRow = Text(@index())"#,
        );
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components/1/text")
                .unwrap(),
            &json!({"@call": "@index"})
        );
    }

    #[test]
    fn delete_surface_compiles() {
        let block = compile_block(r#"deleteSurface("s1")"#);
        assert_eq!(
            messages(&block),
            vec![json!({ "version": "1.0", "deleteSurface": { "surfaceId": "s1" } })]
        );
    }

    #[test]
    fn basic_catalog_checks_compile() {
        let block = compile_str(
            r#"root = TextField("Email", $/email, "you@example.com")?check(required)"#,
            &basic_catalogs(),
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        let all = messages(&block);
        let component = all[0].pointer("/createSurface/components/0").unwrap();
        assert_eq!(component["component"], "TextField");
        assert_eq!(component["label"], "Email");
        assert_eq!(component["value"], json!({"@path": "/email"}));
        assert_eq!(component["placeholder"], "you@example.com");
        assert_eq!(
            component["@checks"],
            json!([{
                "condition": {
                    "@call": "required",
                    "args": { "value": {"@path": "/email"} }
                }
            }])
        );
    }

    #[test]
    fn actions_compile_to_events() {
        let block = compile_str(
            r#"root = Button(Text("Go"), action=Event("submit", {id: "42"}))"#,
            &basic_catalogs(),
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        let components = messages(&block)[0]
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(components[1]["component"], "Text");
        assert_eq!(
            components[0]["action"],
            json!({"event": {"name": "submit", "context": {"id": "42"}}})
        );
    }

    #[test]
    fn compiled_messages_validate_against_the_stable_schemas() {
        let raw: Value = serde_json::from_str(include_str!("data/basic_catalog_v1.json")).unwrap();
        let catalogs = CatalogSet::from_json([raw.clone()]).unwrap();
        let block = compile_str(
            r#"$/title = "Hello"
root = Text($/title)"#,
            &catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        for message in &block.messages {
            a2ui_core::validation::validate_agent_message_v10(message, &raw, "default_surface")
                .unwrap();
        }
    }

    #[test]
    fn compiled_check_messages_validate_against_the_stable_schemas() {
        let raw: Value = serde_json::from_str(include_str!("data/basic_catalog_v1.json")).unwrap();
        let catalogs = CatalogSet::from_json([raw.clone()]).unwrap();
        let block = compile_str(
            r#"root = TextField("Email", $/email, "you@example.com")?check(required)"#,
            &catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        a2ui_core::validation::validate_agent_message_v10(
            &block.messages[0],
            &raw,
            "default_surface",
        )
        .unwrap();
    }

    #[test]
    fn update_surface_emits_update_components_not_create() {
        let block = compile_block(
            r#"surface("s1", update=true)
root = Text("Hi")"#,
        );
        assert_eq!(
            messages(&block),
            vec![json!({
                "version": "1.0",
                "updateComponents": {
                    "surfaceId": "s1",
                    "components": [{ "id": "root", "component": "Text", "text": "Hi" }]
                }
            })]
        );
    }

    #[test]
    fn comments_semicolons_and_trailing_commas_are_tolerated() {
        let block = compile_block(
            r#"// leading comment
root = Column([
  Text("a"), // child
  Text("b"),
])
-- trailing comment"#,
        );
        let components = messages(&block)[0]
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(components[0]["id"], "root");
        assert_eq!(
            components[0]["children"],
            json!(["root_children_0", "root_children_1"])
        );
        assert_eq!(components.as_array().unwrap().len(), 3);
    }

    #[test]
    fn function_call_action_wraps_the_local_action_branch() {
        let block = compile_block(
            r#"root = Button(label, openUrl("https://example.com"))
label = Text("Open the docs")"#,
        );
        let components = messages(&block)[0]
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(components[0]["child"], "label");
        assert_eq!(
            components[0]["action"],
            json!({"functionCall": {"@call": "openUrl", "args": {"url": "https://example.com"}}})
        );
    }

    #[test]
    fn event_context_can_come_from_a_map_variable() {
        let block = compile_block(
            r#"ctx = {itemId: "42"}
root = Button(label, Event("submit", ctx))
label = Text("Submit")"#,
        );
        let components = messages(&block)[0]
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(
            components[0]["action"],
            json!({"event": {"name": "submit", "context": {"itemId": "42"}}})
        );
    }

    #[test]
    fn raw_strings_compile() {
        let block = compile_block(r#"root = Text(r"C:\temp\notes")"#);
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components/0/text")
                .unwrap(),
            "C:\\temp\\notes"
        );
    }

    #[test]
    fn index_offsets_compile_inside_templates() {
        let block = compile_block(
            r#"root = Column(_template($/items, itemRow))
itemRow = Text(@index(1))"#,
        );
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components/1/text")
                .unwrap(),
            &json!({"@call": "@index", "args": {"offset": 1}})
        );
    }
}
