#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use a2ui_core::express::*;
    use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;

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

    fn agent_function_catalogs() -> CatalogSet {
        let raw: Value = serde_json::from_str(include_str!(
            "data/conformance/catalogs/agent_functions_catalog_v1_0.json"
        ))
        .unwrap();
        CatalogSet::from_json([raw]).unwrap()
    }

    #[test]
    fn standalone_function_call_emits_call_renderer_function() {
        let block = compile_str(
            r#"notify("Saved")"#,
            &agent_function_catalogs(),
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
    fn macros_expand_to_catalog_components() {
        let macro_def = MacroDef::new(
            "FlightCard",
            TemplateComponent::new("Card").arg(
                "child",
                TemplateValue::component(TemplateComponent::new("Column").arg(
                    "children",
                    TemplateValue::List(vec![
                        TemplateValue::component(
                            TemplateComponent::new("Text")
                                .arg("text", TemplateValue::Literal(json!("# OS 87"))),
                        ),
                        TemplateValue::component(
                            TemplateComponent::new("Text")
                                .arg("text", TemplateValue::param("status")),
                        ),
                    ]),
                )),
            ),
        )
        .described("Summary card for a flight.")
        .param(MacroParam::required("status", MacroParamType::Any));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        let block = compile_str(
            r#"$/flight/status = "Boarding"
root = FlightCard($/flight/status)"#,
            &catalogs(),
            Some(&registry),
            &CompileOptions::default(),
        )
        .unwrap();

        let components = messages(&block)[0]
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(components[0]["id"], "root");
        assert_eq!(components[0]["component"], "Card");
        assert_eq!(components[0]["child"], "root_child");
        assert_eq!(components[1]["id"], "root_child");
        assert_eq!(components[1]["component"], "Column");
        assert_eq!(
            components[1]["children"],
            json!(["root_child_children_0", "root_child_children_1"])
        );
        assert_eq!(components[3]["text"], json!({"@path": "/flight/status"}));
        assert!(messages(&block)[0]
            .pointer("/createSurface/components/0/component")
            .is_some_and(|component| component == "Card"));
    }

    #[test]
    fn decompile_round_trips_a_simple_block() {
        let block = compile_block(
            r#"$/title = "Hi"
root = Text($/title)"#,
        );
        let text = decompile(&block.messages, &catalogs()).unwrap();
        assert!(text.contains("root = Text(text=$/title)"), "{text}");
        assert!(text.contains("$/title = \"Hi\""), "{text}");
    }

    #[test]
    fn decompile_output_recompiles_without_errors() {
        let block = compile_block(r#"root = Card(Text("Hello"))"#);
        let text = decompile(&block.messages, &catalogs()).unwrap();
        let recompiled = compile_str(&text, &catalogs(), None, &CompileOptions::default()).unwrap();
        assert_eq!(recompiled.components.len(), 2);
    }

    #[test]
    fn response_parser_handles_prose_and_payloads() {
        let parsed = parse_response(
            "Here you go.\n<a2ui>\nroot = Text(\"Hi\")\n</a2ui>\nEnjoy!",
            &catalogs(),
            None,
            &CompileOptions::default(),
            true,
        )
        .unwrap();
        assert_eq!(parsed.parts.len(), 3);
        assert_eq!(parsed.messages.len(), 1);
    }

    #[test]
    fn stream_compiles_when_the_block_closes() {
        let mut stream = ExpressStream::new(catalogs(), None, CompileOptions::default());
        let mut events = stream.feed("Ready: <a2ui>root = Text(\"Hi\")").unwrap();
        events.extend(stream.feed("</a2ui> done").unwrap());
        events.extend(stream.finish().unwrap());
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::Text(text) if text.contains("Ready"))));
        assert!(events.iter().any(|event| matches!(event, StreamEvent::Messages(messages) if matches!(&messages[0], AgentToRendererMessage { .. }))));
    }

    fn basic_catalogs() -> CatalogSet {
        let raw: Value = serde_json::from_str(include_str!("data/basic_catalog_v1.json")).unwrap();
        CatalogSet::from_json([raw]).unwrap()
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
    fn inference_catalog_and_prompt_advertise_macros() {
        let macro_def = MacroDef::new(
            "FlightCard",
            TemplateComponent::new("Card").arg(
                "child",
                TemplateValue::component(
                    TemplateComponent::new("Text").arg("text", TemplateValue::param("status")),
                ),
            ),
        )
        .described("Summary card for a flight.")
        .param(MacroParam::required("status", MacroParamType::String));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        let base: Value =
            serde_json::from_str(include_str!("data/simplified_catalog_v1_0.json")).unwrap();
        let inference = registry.inference_catalog(&base).unwrap();
        let catalogs = CatalogSet::from_json([inference]).unwrap();
        let prompt = build_express_prompt(&catalogs, Some(&registry), &[]);
        assert!(prompt.contains("FlightCard(status)"), "{prompt}");
        assert!(prompt.contains("Summary card for a flight."), "{prompt}");
    }

    #[test]
    fn macro_argument_types_are_checked() {
        let macro_def = MacroDef::new(
            "Count",
            TemplateComponent::new("Text").arg("text", TemplateValue::param("value")),
        )
        .param(MacroParam::required("value", MacroParamType::Number));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        let error = compile_str(
            r#"root = Count("nope")"#,
            &catalogs(),
            Some(&registry),
            &CompileOptions::default(),
        )
        .unwrap_err();
        assert!(error.message.contains("expects Number"), "{error}");
    }

    #[test]
    fn duplicate_macros_are_rejected() {
        let macro_def = MacroDef::new("X", TemplateComponent::new("Text"));
        let registry = MacroRegistry::new().with(macro_def.clone()).unwrap();
        assert!(registry.with(macro_def).is_err());
    }

    #[test]
    fn stream_emits_create_then_deltas() {
        let mut stream = ExpressStream::new(catalogs(), None, CompileOptions::default());
        let mut events = stream.feed("<a2ui>\n$/title = \"Hi\"\n").unwrap();
        assert!(
            events.is_empty(),
            "pre-root statements are buffered: {events:?}"
        );
        events.extend(stream.feed("root = Text($/title)\n").unwrap());
        events.extend(stream.feed("extra = Text(\"Later\")\n").unwrap());
        events.extend(stream.feed("$/other = 1\n").unwrap());
        events.extend(stream.feed("</a2ui>").unwrap());

        let messages: Vec<Value> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Messages(messages) => Some(
                    messages
                        .iter()
                        .map(|message| serde_json::to_value(message).unwrap())
                        .collect::<Vec<_>>(),
                ),
                StreamEvent::Text(_) => None,
            })
            .flatten()
            .collect();
        assert_eq!(messages[0]["createSurface"]["surfaceId"], "default_surface");
        assert_eq!(
            messages[0]["createSurface"]["dataModel"],
            json!({"title": "Hi"})
        );
        assert!(messages.iter().any(|message| {
            message
                .pointer("/updateComponents/components/0/id")
                .is_some_and(|id| id == "extra")
        }));
        assert!(messages.iter().any(|message| {
            message
                .pointer("/updateDataModel/path")
                .is_some_and(|path| path == "/other")
        }));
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

    #[test]
    fn stream_handles_raw_strings_with_braces() {
        let mut stream = ExpressStream::new(catalogs(), None, CompileOptions::default());
        let mut events = stream
            .feed("<a2ui>\nroot = Text(r\"C:\\temp\\\")\n")
            .unwrap();
        events.extend(stream.feed("</a2ui>").unwrap());
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::Messages(_))));
    }

    #[test]
    fn macro_templates_interpolate_and_transform_values() {
        let macro_def = MacroDef::new(
            "Badge",
            TemplateComponent::new("Card").arg(
                "child",
                TemplateValue::component(TemplateComponent::new("Text").arg(
                    "text",
                    TemplateValue::transform(
                        TemplateValue::Literal(json!("Status: ${status}")),
                        TransformOp::Upper,
                    ),
                )),
            ),
        )
        .param(MacroParam::required("status", MacroParamType::String));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        let block = compile_str(
            r#"root = Badge("boarding")"#,
            &catalogs(),
            Some(&registry),
            &CompileOptions::default(),
        )
        .unwrap();
        assert_eq!(
            messages(&block)[0]
                .pointer("/createSurface/components/1/text")
                .unwrap(),
            "STATUS: BOARDING"
        );
    }

    #[test]
    fn macro_passthrough_leaves_the_call_unexpanded() {
        let macro_def = MacroDef::new(
            "Count",
            TemplateComponent::new("Text").arg("text", TemplateValue::param("value")),
        )
        .param(MacroParam::required("value", MacroParamType::Number));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        let options = CompileOptions {
            macro_error_policy: MacroErrorPolicy::Passthrough,
            ..CompileOptions::default()
        };
        let block = compile_str(
            r#"root = Count("nope")"#,
            &catalogs(),
            Some(&registry),
            &options,
        )
        .unwrap();
        let components = messages(&block)[0]
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(components[0]["id"], "root");
        assert_eq!(components[0]["component"], "Count");
    }

    #[test]
    fn macro_errors_raise_by_default() {
        let macro_def = MacroDef::new(
            "Count",
            TemplateComponent::new("Text").arg("text", TemplateValue::param("value")),
        )
        .param(MacroParam::required("value", MacroParamType::Number));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        assert!(compile_str(
            r#"root = Count("nope")"#,
            &catalogs(),
            Some(&registry),
            &CompileOptions::default(),
        )
        .is_err());
    }
}
