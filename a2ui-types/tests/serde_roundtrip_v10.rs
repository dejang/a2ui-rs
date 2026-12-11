#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use a2ui_types::v10::agent_to_renderer::*;
    use a2ui_types::v10::capabilities::*;
    use a2ui_types::v10::catalog::*;
    use a2ui_types::v10::common_types::*;
    use a2ui_types::v10::renderer_data_model::RendererDataModel;
    use a2ui_types::v10::renderer_to_agent::*;

    #[test]
    fn v10_wire_envelopes_roundtrip_and_enforce_shape_invariants() {
        let create_raw = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "user_profile_card",
                "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
                "components": [
                    { "id": "root", "component": "Column", "children": ["user_name"] },
                    { "id": "user_name", "component": "Text", "text": { "@path": "/name" } }
                ],
                "dataModel": { "name": "John Doe" }
            }
        });
        let create_msg: AgentToRendererMessage =
            serde_json::from_value(create_raw.clone()).unwrap();
        assert_eq!(create_msg.version, "1.0");
        assert!(create_msg.validate_shape().is_ok());
        let cs = create_msg.create_surface.as_ref().unwrap();
        assert_eq!(cs.surface_id.as_str(), "user_profile_card");
        assert_eq!(cs.components.as_ref().unwrap().len(), 2);
        assert!(cs.data_model.is_some());
        assert_eq!(serde_json::to_value(&create_msg).unwrap(), create_raw);

        let update_dm_raw = json!({
            "version": "1.0",
            "updateDataModel": {
                "surfaceId": "user_profile_card",
                "path": "/user/name",
                "value": "Jane Doe"
            }
        });
        let update_dm: AgentToRendererMessage =
            serde_json::from_value(update_dm_raw.clone()).unwrap();
        assert!(update_dm.validate_shape().is_ok());
        let udm = update_dm.update_data_model.as_ref().unwrap();
        assert_eq!(udm.path.as_deref(), Some("/user/name"));
        assert_eq!(udm.value, json!("Jane Doe"));
        assert_eq!(serde_json::to_value(&update_dm).unwrap(), update_dm_raw);

        let call_renderer_raw = json!({
            "version": "1.0",
            "callRendererFunction": {
                "functionCallId": "get_device_resolution_123",
                "callFunction": {
                    "@call": "getScreenResolution",
                    "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
                    "args": { "screenIndex": 0 }
                }
            }
        });
        let call_renderer: AgentToRendererMessage =
            serde_json::from_value(call_renderer_raw.clone()).unwrap();
        assert!(call_renderer.validate_shape().is_ok());
        let crf = call_renderer.call_renderer_function.as_ref().unwrap();
        assert_eq!(crf.function_call_id, "get_device_resolution_123");
        assert_eq!(crf.call_function.call, "getScreenResolution");
        assert_eq!(
            crf.call_function.catalog_id.as_deref(),
            Some("https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json")
        );
        assert_eq!(
            serde_json::to_value(&call_renderer).unwrap(),
            call_renderer_raw
        );

        let resp_value_raw = json!({
            "version": "1.0",
            "agentFunctionResponse": {
                "functionCallId": "verify_provider_99",
                "value": { "valid": true }
            }
        });
        let resp_value: AgentToRendererMessage =
            serde_json::from_value(resp_value_raw.clone()).unwrap();
        assert!(resp_value.validate_shape().is_ok());
        let resp = resp_value.agent_function_response.as_ref().unwrap();
        assert_eq!(resp.function_call_id, "verify_provider_99");
        assert_eq!(resp.value, Some(json!({ "valid": true })));
        assert_eq!(serde_json::to_value(&resp_value).unwrap(), resp_value_raw);

        let resp_err_raw = json!({
            "version": "1.0",
            "agentFunctionResponse": {
                "functionCallId": "verify_provider_99",
                "error": { "code": "PROVIDER_NOT_FOUND", "message": "not found" }
            }
        });
        let resp_err: AgentToRendererMessage =
            serde_json::from_value(resp_err_raw.clone()).unwrap();
        assert!(resp_err.validate_shape().is_ok());
        assert_eq!(
            resp_err
                .agent_function_response
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .code,
            "PROVIDER_NOT_FOUND"
        );
        assert_eq!(serde_json::to_value(&resp_err).unwrap(), resp_err_raw);

        let action_raw = json!({
            "version": "1.0",
            "action": {
                "name": "submit_reservation",
                "userMessage": "Submitted a reservation",
                "surfaceId": "booking-surface",
                "sourceComponentId": "submit-btn",
                "timestamp": "2026-02-25T10:40:00Z",
                "context": { "size": 4 }
            }
        });
        let action_msg: RendererToAgentMessage =
            serde_json::from_value(action_raw.clone()).unwrap();
        assert!(action_msg.validate_shape().is_ok());
        let action = action_msg.action.as_ref().unwrap();
        assert_eq!(action.name, "submit_reservation");
        assert_eq!(
            action.user_message.as_deref(),
            Some("Submitted a reservation")
        );
        assert_eq!(serde_json::to_value(&action_msg).unwrap(), action_raw);

        let call_agent_raw = json!({
            "version": "1.0",
            "callAgentFunction": {
                "surfaceId": "s1",
                "functionCallId": "fc_1",
                "callFunction": {
                    "@call": "verifyProvider",
                    "args": { "providerId": "PRV-102" }
                }
            }
        });
        let call_agent: RendererToAgentMessage =
            serde_json::from_value(call_agent_raw.clone()).unwrap();
        assert!(call_agent.validate_shape().is_ok());
        assert_eq!(
            call_agent
                .call_agent_function
                .as_ref()
                .unwrap()
                .call_function
                .call,
            "verifyProvider"
        );
        assert_eq!(serde_json::to_value(&call_agent).unwrap(), call_agent_raw);

        let renderer_resp_raw = json!({
            "version": "1.0",
            "rendererFunctionResponse": {
                "functionCallId": "get_device_resolution_123",
                "value": [1920, 1080]
            }
        });
        let renderer_resp: RendererToAgentMessage =
            serde_json::from_value(renderer_resp_raw.clone()).unwrap();
        assert!(renderer_resp.validate_shape().is_ok());
        assert!(renderer_resp.renderer_function_response.is_some());
        assert_eq!(
            serde_json::to_value(&renderer_resp).unwrap(),
            renderer_resp_raw
        );

        let validation_err_raw = json!({
            "version": "1.0",
            "error": {
                "code": "VALIDATION_FAILED",
                "surfaceId": "s1",
                "path": "/components/0/text",
                "message": "Missing required property"
            }
        });
        let validation_err: RendererToAgentMessage =
            serde_json::from_value(validation_err_raw.clone()).unwrap();
        assert!(validation_err.validate_shape().is_ok());
        assert!(matches!(
            validation_err.error.as_ref(),
            Some(RendererError::ValidationFailed { surface_id, .. }) if surface_id.as_str() == "s1"
        ));
        assert_eq!(
            serde_json::to_value(&validation_err).unwrap(),
            validation_err_raw
        );

        let generic_err_raw = json!({
            "version": "1.0",
            "error": {
                "code": "INVALID_FUNCTION_CALL",
                "message": "Function is rendererOnly",
                "functionCallId": "fc_1"
            }
        });
        let generic_err: RendererToAgentMessage =
            serde_json::from_value(generic_err_raw.clone()).unwrap();
        assert!(generic_err.validate_shape().is_ok());
        assert!(matches!(
            generic_err.error.as_ref(),
            Some(RendererError::Generic { function_call_id, .. }) if function_call_id.as_deref() == Some("fc_1")
        ));
        assert_eq!(serde_json::to_value(&generic_err).unwrap(), generic_err_raw);

        let unscoped_error = RendererToAgentMessage {
            version: "1.0".to_string(),
            action: None,
            call_agent_function: None,
            renderer_function_response: None,
            error: Some(RendererError::Generic {
                code: "INVALID_FUNCTION_CALL".to_string(),
                message: "nope".to_string(),
                surface_id: None,
                function_call_id: None,
            }),
        };
        assert!(unscoped_error.validate_shape().is_err());
    }

    #[test]
    fn v10_capabilities_catalog_data_model_and_common_types_roundtrip() {
        let renderer_caps_raw = json!({
            "1.0": {
                "supportedCatalogIds": [
                    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"
                ]
            }
        });
        let renderer_caps: RendererCapabilities =
            serde_json::from_value(renderer_caps_raw.clone()).unwrap();
        assert_eq!(renderer_caps.v10.supported_catalog_ids.len(), 1);
        assert_eq!(
            serde_json::to_value(&renderer_caps).unwrap(),
            renderer_caps_raw
        );

        let agent_caps_raw = json!({
            "1.0": {
                "supportedCatalogIds": [
                    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"
                ],
                "acceptsInlineCatalogs": true
            }
        });
        let agent_caps: AgentCapabilities = serde_json::from_value(agent_caps_raw.clone()).unwrap();
        assert_eq!(agent_caps.v10.accepts_inline_catalogs, Some(true));
        assert_eq!(serde_json::to_value(&agent_caps).unwrap(), agent_caps_raw);

        let catalog_raw = json!({
            "catalogId": "https://example.com/catalog.json",
            "protocolVersion": "1.0",
            "components": {
                "Text": { "type": "object" }
            }
        });
        let catalog: Catalog = serde_json::from_value(catalog_raw.clone()).unwrap();
        assert_eq!(catalog.catalog_id, "https://example.com/catalog.json");
        assert_eq!(catalog.protocol_version.as_deref(), Some("1.0"));
        assert!(catalog.components.is_some());
        assert_eq!(serde_json::to_value(&catalog).unwrap(), catalog_raw);

        let data_model_raw = json!({
            "version": "1.0",
            "surfaces": {
                "main": { "name": "Alice" }
            }
        });
        let data_model: RendererDataModel = serde_json::from_value(data_model_raw.clone()).unwrap();
        assert_eq!(data_model.surfaces.len(), 1);
        assert_eq!(serde_json::to_value(&data_model).unwrap(), data_model_raw);
        assert_eq!(RendererDataModel::new().version, "1.0");

        let binding_raw = json!({ "@path": "/user/name" });
        let binding: DataBinding = serde_json::from_value(binding_raw.clone()).unwrap();
        assert_eq!(binding.path, "/user/name");
        assert_eq!(serde_json::to_value(&binding).unwrap(), binding_raw);

        let ds: DynamicString = serde_json::from_value(binding_raw.clone()).unwrap();
        assert!(matches!(&ds, DynamicString::Binding(b) if b.path == "/user/name"));
        assert_eq!(serde_json::to_value(&ds).unwrap(), binding_raw);

        let fc_raw = json!({
            "@call": "formatString",
            "args": { "value": "Hello" }
        });
        let fc: FunctionCall = serde_json::from_value(fc_raw.clone()).unwrap();
        assert_eq!(fc.call, "formatString");
        assert_eq!(serde_json::to_value(&fc).unwrap(), fc_raw);
        let with_catalog = fc.with_default_catalog_id("cat/basic");
        assert_eq!(with_catalog.catalog_id.as_deref(), Some("cat/basic"));

        let null_response_raw = json!({
            "functionCallId": "call_1",
            "value": null
        });
        let null_response: FunctionResponse =
            serde_json::from_value(null_response_raw.clone()).unwrap();
        assert_eq!(null_response.value, Some(Value::Null));
        assert!(null_response.is_valid());
        assert_eq!(
            serde_json::to_value(&null_response).unwrap(),
            null_response_raw
        );

        let both: FunctionResponse = serde_json::from_value(json!({
            "functionCallId": "c",
            "value": 1,
            "error": { "code": "E", "message": "m" }
        }))
        .unwrap();
        assert!(!both.is_valid());

        let neither: FunctionResponse =
            serde_json::from_value(json!({ "functionCallId": "c" })).unwrap();
        assert!(!neither.is_valid());
    }
}
