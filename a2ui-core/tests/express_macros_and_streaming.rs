#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use a2ui_core::express::*;
    use a2ui_types::v10::agent_to_renderer::AgentToRendererMessage;

    fn simplified_catalogs() -> (Value, CatalogSet) {
        let raw: Value =
            serde_json::from_str(include_str!("data/simplified_catalog_v1_0.json")).unwrap();
        let set = CatalogSet::from_json([raw.clone()]).unwrap();
        (raw, set)
    }

    fn first_message_json(block: &CompiledBlock) -> Value {
        serde_json::to_value(&block.messages[0]).unwrap()
    }

    #[test]
    fn macros_expand_to_catalog_components() {
        let (_, catalogs) = simplified_catalogs();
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
            &catalogs,
            Some(&registry),
            &CompileOptions::default(),
        )
        .unwrap();

        let message = first_message_json(&block);
        let components = message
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
        assert!(message
            .pointer("/createSurface/components/0/component")
            .is_some_and(|component| component == "Card"));
    }

    #[test]
    fn decompile_round_trips_a_simple_block() {
        let (_, catalogs) = simplified_catalogs();
        let block = compile_str(
            r#"$/title = "Hi"
root = Text($/title)"#,
            &catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        let text = decompile(&block.messages, &catalogs).unwrap();
        assert!(text.contains("root = Text(text=$/title)"), "{text}");
        assert!(text.contains("$/title = \"Hi\""), "{text}");
    }

    #[test]
    fn decompile_output_recompiles_without_errors() {
        let (_, catalogs) = simplified_catalogs();
        let block = compile_str(
            r#"root = Card(Text("Hello"))"#,
            &catalogs,
            None,
            &CompileOptions::default(),
        )
        .unwrap();
        let text = decompile(&block.messages, &catalogs).unwrap();
        let recompiled = compile_str(&text, &catalogs, None, &CompileOptions::default()).unwrap();
        assert_eq!(recompiled.components.len(), 2);
    }

    #[test]
    fn response_parser_handles_prose_and_payloads() {
        let (_, catalogs) = simplified_catalogs();
        let parsed = parse_response(
            "Here you go.\n<a2ui>\nroot = Text(\"Hi\")\n</a2ui>\nEnjoy!",
            &catalogs,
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
        let (_, catalogs) = simplified_catalogs();
        let mut stream = ExpressStream::new(catalogs, None, CompileOptions::default());
        let mut events = stream.feed("Ready: <a2ui>root = Text(\"Hi\")").unwrap();
        events.extend(stream.feed("</a2ui> done").unwrap());
        events.extend(stream.finish().unwrap());
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::Text(text) if text.contains("Ready"))));
        assert!(events.iter().any(|event| matches!(event, StreamEvent::Messages(messages) if matches!(&messages[0], AgentToRendererMessage { .. }))));
    }

    #[test]
    fn inference_catalog_and_prompt_advertise_macros() {
        let (base, _) = simplified_catalogs();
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
        let inference = registry.inference_catalog(&base).unwrap();
        let catalogs = CatalogSet::from_json([inference]).unwrap();
        let prompt = build_express_prompt(&catalogs, Some(&registry), &[]);
        assert!(prompt.contains("FlightCard(status)"), "{prompt}");
        assert!(prompt.contains("Summary card for a flight."), "{prompt}");
    }

    #[test]
    fn macro_argument_types_are_checked() {
        let (_, catalogs) = simplified_catalogs();
        let macro_def = MacroDef::new(
            "Count",
            TemplateComponent::new("Text").arg("text", TemplateValue::param("value")),
        )
        .param(MacroParam::required("value", MacroParamType::Number));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        let error = compile_str(
            r#"root = Count("nope")"#,
            &catalogs,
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
        let (_, catalogs) = simplified_catalogs();
        let mut stream = ExpressStream::new(catalogs, None, CompileOptions::default());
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
    fn stream_handles_raw_strings_with_braces() {
        let (_, catalogs) = simplified_catalogs();
        let mut stream = ExpressStream::new(catalogs, None, CompileOptions::default());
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
        let (_, catalogs) = simplified_catalogs();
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
            &catalogs,
            Some(&registry),
            &CompileOptions::default(),
        )
        .unwrap();
        assert_eq!(
            first_message_json(&block)
                .pointer("/createSurface/components/1/text")
                .unwrap(),
            "STATUS: BOARDING"
        );
    }

    #[test]
    fn macro_passthrough_leaves_the_call_unexpanded() {
        let (_, catalogs) = simplified_catalogs();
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
            &catalogs,
            Some(&registry),
            &options,
        )
        .unwrap();
        let components = first_message_json(&block)
            .pointer("/createSurface/components")
            .unwrap()
            .clone();
        assert_eq!(components[0]["id"], "root");
        assert_eq!(components[0]["component"], "Count");
    }

    #[test]
    fn macro_errors_raise_by_default() {
        let (_, catalogs) = simplified_catalogs();
        let macro_def = MacroDef::new(
            "Count",
            TemplateComponent::new("Text").arg("text", TemplateValue::param("value")),
        )
        .param(MacroParam::required("value", MacroParamType::Number));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        assert!(compile_str(
            r#"root = Count("nope")"#,
            &catalogs,
            Some(&registry),
            &CompileOptions::default(),
        )
        .is_err());
    }
}
