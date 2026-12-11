mod v10;

use a2ui_types::common::SpecVersion;
pub use a2ui_validation::StableSchemaRegistry;

use crate::error::A2uiError;

pub use self::v10::{
    validate_agent_message_v10, validate_agent_message_v10_with_catalog_registries,
    validate_agent_message_v10_with_catalogs, validate_agent_message_v10_with_registry,
    validate_renderer_message_v10, validate_renderer_message_v10_with_catalog,
};

pub fn validate_message(
    message: &serde_json::Value,
    catalog_schema: &serde_json::Value,
    surface_id: &str,
) -> Result<(), A2uiError> {
    a2ui_validation::validate(catalog_schema, message, surface_id).map_err(A2uiError::Validation)
}

pub fn parse_client_message_v09(
    raw_json: &[u8],
) -> Result<a2ui_types::v09::client_to_server::ClientToServerMessage, A2uiError> {
    serde_json::from_slice(raw_json).map_err(A2uiError::Serialization)
}

pub fn parse_client_message_v10(
    raw_json: &[u8],
) -> Result<a2ui_types::v10::renderer_to_agent::RendererToAgentMessage, A2uiError> {
    let msg: a2ui_types::v10::renderer_to_agent::RendererToAgentMessage =
        serde_json::from_slice(raw_json).map_err(A2uiError::Serialization)?;
    msg.validate_shape().map_err(A2uiError::Other)?;
    Ok(msg)
}

pub fn validate_agent_message_shape(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)
}

pub fn parse_client_message_auto(raw_json: &[u8]) -> Result<ParsedClientMessage, A2uiError> {
    let value: serde_json::Value =
        serde_json::from_slice(raw_json).map_err(A2uiError::Serialization)?;

    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| A2uiError::Other("message has no \"version\" field".to_string()))?;

    match version {
        "v0.9" | "v0.9.1" => {
            let msg: a2ui_types::v09::client_to_server::ClientToServerMessage =
                serde_json::from_value(value).map_err(A2uiError::Serialization)?;
            Ok(ParsedClientMessage::V09(Box::new(msg)))
        }
        "1.0" => {
            let msg: a2ui_types::v10::renderer_to_agent::RendererToAgentMessage =
                serde_json::from_value(value).map_err(A2uiError::Serialization)?;
            msg.validate_shape().map_err(A2uiError::Other)?;
            Ok(ParsedClientMessage::V10(Box::new(msg)))
        }
        "v1.0" => Err(A2uiError::Other(
            "draft A2UI version \"v1.0\" is not supported; stable A2UI 1.0 uses \"1.0\""
                .to_string(),
        )),
        other => Err(A2uiError::Other(format!(
            "unsupported A2UI protocol version: {other}"
        ))),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedClientMessage {
    V09(Box<a2ui_types::v09::client_to_server::ClientToServerMessage>),
    V10(Box<a2ui_types::v10::renderer_to_agent::RendererToAgentMessage>),
}

impl ParsedClientMessage {
    pub fn spec_version(&self) -> SpecVersion {
        match self {
            ParsedClientMessage::V09(msg) => {
                SpecVersion::parse(&msg.version).unwrap_or(SpecVersion::V0_9_1)
            }
            ParsedClientMessage::V10(_) => SpecVersion::V1_0,
        }
    }
}

pub fn serialize_message_v09(
    msg: &a2ui_types::v09::server_to_client::ServerToClientMessage,
) -> Result<Vec<u8>, A2uiError> {
    serde_json::to_vec(msg).map_err(A2uiError::Serialization)
}

pub fn serialize_message_v10(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
) -> Result<Vec<u8>, A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)?;
    serde_json::to_vec(msg).map_err(A2uiError::Serialization)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_parse_v09_action() {
        let raw = serde_json::to_vec(&json!({
            "version": "v0.9",
            "action": {
                "name": "submit",
                "surfaceId": "s1",
                "sourceComponentId": "btn1",
                "timestamp": "2025-01-01T00:00:00Z",
                "context": {}
            }
        }))
        .unwrap();

        let msg = parse_client_message_v09(&raw).unwrap();
        assert!(msg.action.is_some());
        assert_eq!(msg.action.unwrap().name, "submit");
    }

    #[test]
    fn test_parse_client_message_auto_detects_versions() {
        let accepted = [
            ("v0.9", SpecVersion::V0_9),
            ("v0.9.1", SpecVersion::V0_9_1),
            ("1.0", SpecVersion::V1_0),
        ];
        for (wire_version, expected_spec) in accepted {
            let raw = serde_json::to_vec(&json!({
                "version": wire_version,
                "action": {
                    "name": "click",
                    "surfaceId": "s1",
                    "sourceComponentId": "c1",
                    "timestamp": "2025-01-01T00:00:00Z",
                    "context": {}
                }
            }))
            .unwrap();

            let parsed = parse_client_message_auto(&raw).unwrap();
            assert_eq!(parsed.spec_version(), expected_spec);
            match (&parsed, expected_spec) {
                (ParsedClientMessage::V09(msg), SpecVersion::V0_9 | SpecVersion::V0_9_1) => {
                    assert_eq!(msg.action.as_ref().unwrap().name, "click");
                }
                (ParsedClientMessage::V10(msg), SpecVersion::V1_0) => {
                    assert_eq!(msg.action.as_ref().unwrap().name, "click");
                }
                _ => panic!("unexpected parsed variant for version {wire_version}"),
            }
        }

        for rejected_payload in [
            json!({
                "version": "v1.0",
                "action": {
                    "name": "click",
                    "surfaceId": "s1",
                    "sourceComponentId": "c1",
                    "timestamp": "2025-01-01T00:00:00Z",
                    "context": {}
                }
            }),
            json!({
                "version": "v9.99",
                "action": {
                    "name": "click",
                    "surfaceId": "s1",
                    "sourceComponentId": "c1",
                    "timestamp": "2025-01-01T00:00:00Z",
                    "context": {}
                }
            }),
            json!({
                "action": {
                    "name": "click",
                    "surfaceId": "s1",
                    "sourceComponentId": "c1",
                    "timestamp": "2025-01-01T00:00:00Z",
                    "context": {}
                }
            }),
        ] {
            let raw = serde_json::to_vec(&rejected_payload).unwrap();
            assert!(parse_client_message_auto(&raw).is_err());
        }
    }

    #[test]
    fn test_serialize_v09() {
        let msg = a2ui_types::v09::server_to_client::ServerToClientMessage {
            version: "v0.9".to_string(),
            create_surface: Some(a2ui_types::v09::server_to_client::CreateSurface {
                surface_id: "s1".into(),
                catalog_id: "https://example.com/basic.json".to_string(),
                theme: None,
                send_data_model: None,
            }),
            update_components: None,
            update_data_model: None,
            delete_surface: None,
        };

        let bytes = serialize_message_v09(&msg).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["version"], "v0.9");
        assert!(value.get("createSurface").is_some());
    }

    #[test]
    fn test_validate_message_valid() {
        let schema = json!({
            "type": "object",
            "properties": {
                "version": { "const": "v0.9" },
                "createSurface": { "type": "object" }
            },
            "required": ["version"]
        });
        let message = json!({
            "version": "v0.9",
            "createSurface": { "surfaceId": "s1", "catalogId": "c1" }
        });

        assert!(validate_message(&message, &schema, "s1").is_ok());
    }

    #[test]
    fn test_validate_message_invalid() {
        let schema = json!({
            "type": "object",
            "properties": {
                "version": { "const": "v0.9" }
            },
            "required": ["version"]
        });
        let message = json!({ "noversion": true });

        let result = validate_message(&message, &schema, "s1");
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_v10_call_agent_function() {
        let raw = serde_json::to_vec(&json!({
            "version": "1.0",
            "callAgentFunction": {
                "surfaceId": "s1",
                "functionCallId": "fc_1",
                "callFunction": {
                    "@call": "verifyProvider",
                    "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
                    "args": { "providerId": "PRV-102" }
                }
            }
        }))
        .unwrap();

        let msg = parse_client_message_v10(&raw).unwrap();
        let caf = msg.call_agent_function.unwrap();
        assert_eq!(caf.function_call_id, "fc_1");
        assert_eq!(caf.call_function.call, "verifyProvider");
    }

    #[test]
    fn test_serialize_v10() {
        let mut msg = a2ui_types::v10::agent_to_renderer::AgentToRendererMessage {
            version: "1.0".to_string(),
            create_surface: Some(a2ui_types::v10::agent_to_renderer::CreateSurface {
                surface_id: "s1".into(),
                catalog_id: Some("https://example.com/catalog.json".to_string()),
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

        let bytes = serialize_message_v10(&msg).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["version"], "1.0");
        assert!(value.get("createSurface").is_some());

        msg.version = "v1.0".to_string();
        assert!(matches!(
            serialize_message_v10(&msg),
            Err(A2uiError::Other(_))
        ));
    }
}
