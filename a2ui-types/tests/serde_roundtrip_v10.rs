#[cfg(test)]
mod tests {
    use serde_json::json;

    mod v10 {
        use super::*;
        use a2ui_types::v10::agent_to_renderer::*;
        use a2ui_types::v10::capabilities::*;
        use a2ui_types::v10::catalog::*;
        use a2ui_types::v10::common_types::*;
        use a2ui_types::v10::renderer_to_agent::*;

        #[test]
        fn roundtrip_create_surface_with_embedded_tree() {
            let raw = json!({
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

            let msg: AgentToRendererMessage = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(msg.version, "1.0");
            let cs = msg.create_surface.as_ref().unwrap();
            assert_eq!(cs.surface_id.as_str(), "user_profile_card");
            assert_eq!(cs.components.as_ref().unwrap().len(), 2);
            assert!(cs.data_model.is_some());

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_update_data_model_v10() {
            let raw = json!({
                "version": "1.0",
                "updateDataModel": {
                    "surfaceId": "user_profile_card",
                    "path": "/user/name",
                    "value": "Jane Doe"
                }
            });

            let msg: AgentToRendererMessage = serde_json::from_value(raw.clone()).unwrap();
            let udm = msg.update_data_model.as_ref().unwrap();
            assert_eq!(udm.path.as_ref().unwrap(), "/user/name");
            assert_eq!(udm.value, json!("Jane Doe"));

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_call_renderer_function() {
            let raw = json!({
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

            let msg: AgentToRendererMessage = serde_json::from_value(raw.clone()).unwrap();
            let crf = msg.call_renderer_function.as_ref().unwrap();
            assert_eq!(crf.function_call_id, "get_device_resolution_123");
            assert_eq!(crf.call_function.call, "getScreenResolution");
            assert_eq!(
                crf.call_function.catalog_id.as_deref().unwrap(),
                "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"
            );

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_agent_function_response_value() {
            let raw = json!({
                "version": "1.0",
                "agentFunctionResponse": {
                    "functionCallId": "verify_provider_99",
                    "value": { "valid": true }
                }
            });

            let msg: AgentToRendererMessage = serde_json::from_value(raw.clone()).unwrap();
            let resp = msg.agent_function_response.as_ref().unwrap();
            assert_eq!(resp.function_call_id, "verify_provider_99");
            assert_eq!(resp.value.as_ref().unwrap(), &json!({"valid": true}));

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_agent_function_response_error() {
            let raw = json!({
                "version": "1.0",
                "agentFunctionResponse": {
                    "functionCallId": "verify_provider_99",
                    "error": { "code": "PROVIDER_NOT_FOUND", "message": "not found" }
                }
            });

            let msg: AgentToRendererMessage = serde_json::from_value(raw.clone()).unwrap();
            let resp = msg.agent_function_response.as_ref().unwrap();
            assert_eq!(resp.error.as_ref().unwrap().code, "PROVIDER_NOT_FOUND");

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_renderer_action() {
            let raw = json!({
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

            let msg: RendererToAgentMessage = serde_json::from_value(raw.clone()).unwrap();
            let action = msg.action.as_ref().unwrap();
            assert_eq!(action.name, "submit_reservation");
            assert_eq!(
                action.user_message.as_deref().unwrap(),
                "Submitted a reservation"
            );

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_renderer_call_agent_function() {
            let raw = json!({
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

            let msg: RendererToAgentMessage = serde_json::from_value(raw.clone()).unwrap();
            let caf = msg.call_agent_function.as_ref().unwrap();
            assert_eq!(caf.call_function.call, "verifyProvider");

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_renderer_function_response() {
            let raw = json!({
                "version": "1.0",
                "rendererFunctionResponse": {
                    "functionCallId": "get_device_resolution_123",
                    "value": [1920, 1080]
                }
            });

            let msg: RendererToAgentMessage = serde_json::from_value(raw.clone()).unwrap();
            assert!(msg.renderer_function_response.is_some());

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_renderer_validation_error() {
            let raw = json!({
                "version": "1.0",
                "error": {
                    "code": "VALIDATION_FAILED",
                    "surfaceId": "s1",
                    "path": "/components/0/text",
                    "message": "Missing required property"
                }
            });

            let msg: RendererToAgentMessage = serde_json::from_value(raw.clone()).unwrap();
            match msg.error.as_ref().unwrap() {
                RendererError::ValidationFailed { surface_id, .. } => {
                    assert_eq!(surface_id.as_str(), "s1");
                }
                _ => panic!("expected validation failed error"),
            }

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_renderer_generic_error_with_function_call() {
            let raw = json!({
                "version": "1.0",
                "error": {
                    "code": "INVALID_FUNCTION_CALL",
                    "message": "Function is rendererOnly",
                    "functionCallId": "fc_1"
                }
            });

            let msg: RendererToAgentMessage = serde_json::from_value(raw.clone()).unwrap();
            match msg.error.as_ref().unwrap() {
                RendererError::Generic {
                    function_call_id, ..
                } => {
                    assert_eq!(function_call_id.as_deref().unwrap(), "fc_1");
                }
                _ => panic!("expected generic error"),
            }

            let reserialized = serde_json::to_value(&msg).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_data_binding() {
            let raw = json!({ "@path": "/user/name" });
            let binding: DataBinding = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(binding.path, "/user/name");
            let reserialized = serde_json::to_value(&binding).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_function_call() {
            let raw = json!({
                "@call": "formatString",
                "args": { "value": "Hello" }
            });
            let fc: FunctionCall = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(fc.call, "formatString");
            let reserialized = serde_json::to_value(&fc).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_dynamic_string_binding() {
            let raw = json!({ "@path": "/user/name" });
            let ds: DynamicString = serde_json::from_value(raw.clone()).unwrap();
            assert!(matches!(&ds, DynamicString::Binding(b) if b.path == "/user/name"));
            let reserialized = serde_json::to_value(&ds).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_renderer_capabilities() {
            let raw = json!({
                "1.0": {
                    "supportedCatalogIds": [
                        "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"
                    ]
                }
            });

            let caps: RendererCapabilities = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(caps.v10.supported_catalog_ids.len(), 1);

            let reserialized = serde_json::to_value(&caps).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_agent_capabilities() {
            let raw = json!({
                "1.0": {
                    "supportedCatalogIds": [
                        "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"
                    ],
                    "acceptsInlineCatalogs": true
                }
            });

            let caps: AgentCapabilities = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(caps.v10.accepts_inline_catalogs, Some(true));

            let reserialized = serde_json::to_value(&caps).unwrap();
            assert_eq!(reserialized, raw);
        }

        #[test]
        fn roundtrip_catalog() {
            let raw = json!({
                "catalogId": "https://example.com/catalog.json",
                "protocolVersion": "1.0",
                "components": {
                    "Text": { "type": "object" }
                }
            });

            let catalog: Catalog = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(catalog.catalog_id, "https://example.com/catalog.json");
            assert_eq!(catalog.protocol_version.as_deref().unwrap(), "1.0");
            assert!(catalog.components.is_some());

            let reserialized = serde_json::to_value(&catalog).unwrap();
            assert_eq!(reserialized, raw);
        }
    }

    mod v10_shape {
        use super::*;
        use a2ui_types::v10::agent_to_renderer::*;
        use a2ui_types::v10::common_types::*;
        use a2ui_types::v10::renderer_data_model::RendererDataModel;
        use a2ui_types::v10::renderer_to_agent::*;

        #[test]
        fn preserves_explicit_null_function_response_value() {
            let raw = json!({
                "functionCallId": "call_1",
                "value": null
            });
            let response: FunctionResponse = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(response.value, Some(serde_json::Value::Null));
            assert!(response.is_valid());
            assert_eq!(serde_json::to_value(&response).unwrap(), raw);
        }

        #[test]
        fn rejects_function_response_with_both_or_neither_payloads() {
            let both: FunctionResponse = serde_json::from_value(json!({
                "functionCallId": "c",
                "value": 1,
                "error": {"code": "E", "message": "m"}
            }))
            .unwrap();
            assert!(!both.is_valid());

            let neither: FunctionResponse =
                serde_json::from_value(json!({"functionCallId": "c"})).unwrap();
            assert!(!neither.is_valid());
        }

        #[test]
        fn agent_envelope_requires_exactly_one_payload_and_stable_version() {
            let message = AgentToRendererMessage {
                version: "1.0".to_string(),
                create_surface: None,
                update_components: None,
                update_data_model: None,
                delete_surface: None,
                call_renderer_function: None,
                agent_function_response: None,
            };
            assert!(message.validate_shape().is_err());

            let message = AgentToRendererMessage {
                version: "v1.0".to_string(),
                create_surface: Some(CreateSurface {
                    surface_id: "s1".into(),
                    catalog_id: None,
                    send_data_model: None,
                    components: None,
                    data_model: None,
                    metadata: None,
                }),
                update_components: None,
                update_data_model: None,
                delete_surface: None,
                call_renderer_function: None,
                agent_function_response: None,
            };
            assert!(message.validate_shape().is_err());
        }

        #[test]
        fn call_renderer_function_requires_catalog_and_supports_surface() {
            let message = AgentToRendererMessage {
                version: "1.0".to_string(),
                create_surface: None,
                update_components: None,
                update_data_model: None,
                delete_surface: None,
                call_renderer_function: Some(CallRendererFunction {
                    surface_id: Some("s1".into()),
                    function_call_id: "c1".to_string(),
                    call_function: FunctionCall {
                        call: "openUrl".to_string(),
                        catalog_id: None,
                        args: None,
                    },
                }),
                agent_function_response: None,
            };
            assert!(message.validate_shape().is_err());

            let mut message = message;
            message
                .call_renderer_function
                .as_mut()
                .unwrap()
                .call_function
                .catalog_id = Some("cat".to_string());
            assert!(message.validate_shape().is_ok());
        }

        #[test]
        fn renderer_generic_error_requires_one_scope() {
            let message = RendererToAgentMessage {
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
            assert!(message.validate_shape().is_err());
        }

        #[test]
        fn renderer_data_model_round_trip() {
            let raw = json!({
                "version": "1.0",
                "surfaces": {
                    "main": {"name": "Alice"}
                }
            });
            let model: RendererDataModel = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(model.surfaces.len(), 1);
            assert_eq!(serde_json::to_value(&model).unwrap(), raw);
        }
    }
}
