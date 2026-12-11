#[cfg(test)]
mod tests {
    use serde_json::json;

    use a2ui_types::v09::capabilities::*;
    use a2ui_types::v09::catalog::*;
    use a2ui_types::v09::client_data_model::*;
    use a2ui_types::v09::client_to_server::*;
    use a2ui_types::v09::common_types::*;
    use a2ui_types::v09::server_to_client::*;

    #[test]
    fn v09_wire_messages_roundtrip_and_reject_unknown_fields() {
        let create_v09 = json!({
            "version": "v0.9",
            "createSurface": {
                "surfaceId": "user_profile_card",
                "catalogId": "https://a2ui.org/specification/v0_9/basic_catalog.json",
                "theme": { "primaryColor": "#00BFFF" },
                "sendDataModel": true
            }
        });
        let msg: ServerToClientMessage = serde_json::from_value(create_v09.clone()).unwrap();
        assert_eq!(msg.version, "v0.9");
        let cs = msg.create_surface.as_ref().unwrap();
        assert_eq!(cs.surface_id.as_str(), "user_profile_card");
        assert_eq!(
            cs.catalog_id,
            "https://a2ui.org/specification/v0_9/basic_catalog.json"
        );
        assert_eq!(cs.send_data_model, Some(true));
        assert_eq!(serde_json::to_value(&msg).unwrap(), create_v09);

        let create_v091 = json!({
            "version": "v0.9.1",
            "createSurface": {
                "surfaceId": "user_profile_card",
                "catalogId": "https://a2ui.org/specification/v0_9_1/catalogs/basic/catalog.json",
                "sendDataModel": true
            }
        });
        let msg: ServerToClientMessage = serde_json::from_value(create_v091.clone()).unwrap();
        assert_eq!(msg.version, "v0.9.1");
        assert_eq!(serde_json::to_value(&msg).unwrap(), create_v091);

        let update_components = json!({
            "version": "v0.9",
            "updateComponents": {
                "surfaceId": "user_profile_card",
                "components": [
                    {
                        "id": "root",
                        "component": "Column",
                        "children": ["user_name", "user_title"]
                    },
                    {
                        "id": "user_name",
                        "component": "Text",
                        "text": "John Doe"
                    }
                ]
            }
        });
        let msg: ServerToClientMessage = serde_json::from_value(update_components.clone()).unwrap();
        let uc = msg.update_components.as_ref().unwrap();
        assert_eq!(uc.surface_id.as_str(), "user_profile_card");
        assert_eq!(uc.components.len(), 2);
        assert_eq!(serde_json::to_value(&msg).unwrap(), update_components);

        let update_data_model = json!({
            "version": "v0.9",
            "updateDataModel": {
                "surfaceId": "user_profile_card",
                "path": "/user/name",
                "value": "Jane Doe"
            }
        });
        let msg: ServerToClientMessage = serde_json::from_value(update_data_model.clone()).unwrap();
        let udm = msg.update_data_model.as_ref().unwrap();
        assert_eq!(udm.surface_id.as_str(), "user_profile_card");
        assert_eq!(udm.path.as_deref(), Some("/user/name"));
        assert_eq!(udm.value, Some(json!("Jane Doe")));
        assert_eq!(serde_json::to_value(&msg).unwrap(), update_data_model);

        let delete_surface = json!({
            "version": "v0.9",
            "deleteSurface": {
                "surfaceId": "user_profile_card"
            }
        });
        let msg: ServerToClientMessage = serde_json::from_value(delete_surface.clone()).unwrap();
        assert_eq!(
            msg.delete_surface.as_ref().unwrap().surface_id.as_str(),
            "user_profile_card"
        );
        assert_eq!(serde_json::to_value(&msg).unwrap(), delete_surface);

        let action_v09 = json!({
            "version": "v0.9",
            "action": {
                "name": "submit_reservation",
                "surfaceId": "booking-surface",
                "sourceComponentId": "submit-btn",
                "timestamp": "2026-02-25T10:40:00Z",
                "context": {
                    "time": "7:00 PM",
                    "size": 4
                }
            }
        });
        let msg: ClientToServerMessage = serde_json::from_value(action_v09.clone()).unwrap();
        let action = msg.action.as_ref().unwrap();
        assert_eq!(action.name, "submit_reservation");
        assert_eq!(action.surface_id.as_str(), "booking-surface");
        assert_eq!(serde_json::to_value(&msg).unwrap(), action_v09);

        let action_v091 = json!({
            "version": "v0.9.1",
            "action": {
                "name": "submit_reservation",
                "surfaceId": "booking-surface",
                "sourceComponentId": "submit-btn",
                "timestamp": "2026-02-25T10:40:00Z",
                "context": {}
            }
        });
        let msg: ClientToServerMessage = serde_json::from_value(action_v091.clone()).unwrap();
        assert_eq!(msg.version, "v0.9.1");
        assert_eq!(serde_json::to_value(&msg).unwrap(), action_v091);

        let error_msg = json!({
            "version": "v0.9",
            "error": {
                "code": "VALIDATION_FAILED",
                "surfaceId": "flight-status-card-123",
                "path": "/components/FlightCard/flightNumber",
                "message": "Missing required property 'flightNumber' in component 'FlightCard'."
            }
        });
        let msg: ClientToServerMessage = serde_json::from_value(error_msg.clone()).unwrap();
        let err = msg.error.as_ref().unwrap();
        assert_eq!(err.code, "VALIDATION_FAILED");
        assert_eq!(err.surface_id.as_str(), "flight-status-card-123");
        assert_eq!(serde_json::to_value(&msg).unwrap(), error_msg);

        let unknown_field = serde_json::from_value::<ServerToClientMessage>(json!({
            "version": "v0.9",
            "deleteSurface": { "surfaceId": "s1" },
            "unexpected": true
        }));
        assert!(unknown_field.is_err());
    }

    #[test]
    fn v09_capabilities_catalog_data_model_and_common_types_roundtrip() {
        let client_caps_raw = json!({
            "v0.9": {
                "supportedCatalogIds": [
                    "https://a2ui.org/specification/v0_9/basic_catalog.json",
                    "https://my-company.com/catalogs/v1/custom.json"
                ]
            }
        });
        let client_caps: ClientCapabilities =
            serde_json::from_value(client_caps_raw.clone()).unwrap();
        assert_eq!(client_caps.v09.supported_catalog_ids.len(), 2);
        assert_eq!(serde_json::to_value(&client_caps).unwrap(), client_caps_raw);

        let server_caps_raw = json!({
            "v0.9": {
                "supportedCatalogIds": [
                    "https://a2ui.org/specification/v0_9/basic_catalog.json"
                ],
                "acceptsInlineCatalogs": true
            }
        });
        let server_caps: ServerCapabilities =
            serde_json::from_value(server_caps_raw.clone()).unwrap();
        assert_eq!(server_caps.v09.accepts_inline_catalogs, Some(true));
        assert_eq!(serde_json::to_value(&server_caps).unwrap(), server_caps_raw);

        let cdm_raw = json!({
            "version": "v0.9",
            "surfaces": {
                "booking-surface": {
                    "reservationTime": "7:00 PM",
                    "partySize": 4
                }
            }
        });
        let cdm: ClientDataModel = serde_json::from_value(cdm_raw.clone()).unwrap();
        assert_eq!(cdm.version, "v0.9");
        assert!(cdm.surfaces.contains_key("booking-surface"));
        assert_eq!(serde_json::to_value(&cdm).unwrap(), cdm_raw);

        let catalog_raw = json!({
            "catalogId": "https://example.com/catalog.json",
            "components": {
                "Text": { "type": "object", "properties": { "text": { "type": "string" } } }
            },
            "functions": [
                {
                    "name": "required",
                    "parameters": { "type": "object" },
                    "returnType": "boolean"
                }
            ]
        });
        let catalog: Catalog = serde_json::from_value(catalog_raw.clone()).unwrap();
        assert_eq!(catalog.catalog_id, "https://example.com/catalog.json");
        assert!(catalog.components.is_some());
        let functions = catalog.functions.as_ref().unwrap();
        assert_eq!(functions.len(), 1);
        assert_eq!(functions[0].name, "required");
        assert_eq!(serde_json::to_value(&catalog).unwrap(), catalog_raw);

        let ds_lit_raw = json!("Hello, world!");
        let ds_lit: DynamicString = serde_json::from_value(ds_lit_raw.clone()).unwrap();
        assert!(matches!(&ds_lit, DynamicString::Literal(s) if s == "Hello, world!"));
        assert_eq!(serde_json::to_value(&ds_lit).unwrap(), ds_lit_raw);

        let ds_bind_raw = json!({ "path": "/user/name" });
        let ds_bind: DynamicString = serde_json::from_value(ds_bind_raw.clone()).unwrap();
        assert!(matches!(&ds_bind, DynamicString::Binding(b) if b.path == "/user/name"));
        assert_eq!(serde_json::to_value(&ds_bind).unwrap(), ds_bind_raw);

        let cl_static_raw = json!(["child1", "child2", "child3"]);
        let cl_static: ChildList = serde_json::from_value(cl_static_raw.clone()).unwrap();
        assert!(matches!(&cl_static, ChildList::Static(v) if v.len() == 3));
        assert_eq!(serde_json::to_value(&cl_static).unwrap(), cl_static_raw);

        let cl_tpl_raw = json!({
            "componentId": "employee_card_template",
            "path": "/employees"
        });
        let cl_tpl: ChildList = serde_json::from_value(cl_tpl_raw.clone()).unwrap();
        assert!(matches!(&cl_tpl, ChildList::Template(t) if t.path == "/employees"));
        assert_eq!(serde_json::to_value(&cl_tpl).unwrap(), cl_tpl_raw);

        let action_event_raw = json!({
            "event": {
                "name": "submit_form",
                "context": { "itemId": "123" }
            }
        });
        let action_event: Action = serde_json::from_value(action_event_raw.clone()).unwrap();
        assert_eq!(action_event.event.as_ref().unwrap().name, "submit_form");
        assert_eq!(
            serde_json::to_value(&action_event).unwrap(),
            action_event_raw
        );

        let action_fn_raw = json!({
            "functionCall": {
                "call": "openUrl",
                "args": { "url": "https://example.com" }
            }
        });
        let action_fn: Action = serde_json::from_value(action_fn_raw.clone()).unwrap();
        assert_eq!(action_fn.function_call.as_ref().unwrap().call, "openUrl");
        assert_eq!(serde_json::to_value(&action_fn).unwrap(), action_fn_raw);

        let check_raw = json!({
            "condition": { "path": "/formData/email" },
            "message": "Email is required."
        });
        let rule: CheckRule = serde_json::from_value(check_raw.clone()).unwrap();
        assert_eq!(rule.message, "Email is required.");
        assert_eq!(serde_json::to_value(&rule).unwrap(), check_raw);

        let fc_raw = json!({
            "call": "formatString",
            "args": { "value": "Hello, ${/user/firstName}!" },
            "returnType": "string"
        });
        let fc: FunctionCall = serde_json::from_value(fc_raw.clone()).unwrap();
        assert_eq!(fc.call, "formatString");
        assert_eq!(fc.return_type, Some(FunctionReturnType::String));
        assert_eq!(serde_json::to_value(&fc).unwrap(), fc_raw);
    }
}
