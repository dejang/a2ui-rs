use a2ui_types::common::SpecVersion;
pub use a2ui_validation::StableSchemaRegistry;

use crate::error::A2uiError;

/// Validate an outgoing server-to-client message against a catalog schema.
///
/// This performs pre-send validation as recommended by the A2UI spec
/// (agent-side, before transmitting to the client).
///
/// # Arguments
/// * `message` — The serialized message as a `serde_json::Value`.
/// * `catalog_schema` — The JSON Schema of the catalog the surface uses.
/// * `surface_id` — The surface ID for error reporting.
///
/// # Returns
/// `Ok(())` if the message is valid, or `Err(A2uiError::Validation(...))` with structured errors.
pub fn validate_message(
    message: &serde_json::Value,
    catalog_schema: &serde_json::Value,
    surface_id: &str,
) -> Result<(), A2uiError> {
    a2ui_validation::validate(catalog_schema, message, surface_id).map_err(A2uiError::Validation)
}

/// Parse and validate an incoming client-to-server message (v0.9).
///
/// Deserializes raw JSON into the typed `ClientToServerMessage` and optionally
/// validates it.
///
/// # Arguments
/// * `raw_json` — The raw JSON bytes from the client.
///
/// # Returns
/// The parsed message, or a serialization error.
pub fn parse_client_message_v09(
    raw_json: &[u8],
) -> Result<a2ui_types::v09::client_to_server::ClientToServerMessage, A2uiError> {
    serde_json::from_slice(raw_json).map_err(A2uiError::Serialization)
}

/// Parse and validate an incoming renderer-to-agent message (v1.0).
///
/// # Arguments
/// * `raw_json` — The raw JSON bytes from the renderer.
///
/// # Returns
/// The parsed message, or a serialization error.
pub fn parse_client_message_v10(
    raw_json: &[u8],
) -> Result<a2ui_types::v10::renderer_to_agent::RendererToAgentMessage, A2uiError> {
    let msg: a2ui_types::v10::renderer_to_agent::RendererToAgentMessage =
        serde_json::from_slice(raw_json).map_err(A2uiError::Serialization)?;
    msg.validate_shape().map_err(A2uiError::Other)?;
    Ok(msg)
}

/// Check the structural invariants of a v1.0 agent-to-renderer message before
/// it is serialized or validated against a schema.
pub fn validate_agent_message_shape(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)
}

/// Parse an incoming client-to-server message, auto-detecting the version
/// from the JSON content.
///
/// v0.9-family messages carry `"version": "v0.9"` or `"v0.9.1"`; stable v1.0
/// messages carry `"version": "1.0"`. The draft `"v1.0"` token is rejected.
///
/// # Returns
/// An enum indicating which version was parsed.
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

/// A parsed client-to-server message tagged with its version.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedClientMessage {
    V09(Box<a2ui_types::v09::client_to_server::ClientToServerMessage>),
    V10(Box<a2ui_types::v10::renderer_to_agent::RendererToAgentMessage>),
}

impl ParsedClientMessage {
    /// Returns the spec version of the parsed message.
    pub fn spec_version(&self) -> SpecVersion {
        match self {
            ParsedClientMessage::V09(msg) => {
                SpecVersion::parse(&msg.version).unwrap_or(SpecVersion::V0_9_1)
            }
            ParsedClientMessage::V10(_) => SpecVersion::V1_0,
        }
    }
}

pub fn validate_agent_message_v10_with_registry(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
    registry: &StableSchemaRegistry,
    surface_id: &str,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)?;
    let value = serde_json::to_value(msg).map_err(A2uiError::Serialization)?;
    let registry_catalog_id = registry
        .catalog()
        .get("catalogId")
        .and_then(serde_json::Value::as_str);
    let default = msg
        .create_surface
        .as_ref()
        .and_then(|surface| surface.catalog_id.as_deref());
    registry
        .validate_agent_to_renderer_with_registries(
            &value,
            default,
            &|catalog_id| {
                if catalog_id.is_none() || catalog_id == registry_catalog_id {
                    Some(registry.clone())
                } else {
                    None
                }
            },
            surface_id,
        )
        .map_err(A2uiError::Validation)?;

    let components = msg
        .create_surface
        .as_ref()
        .and_then(|surface| surface.components.as_ref())
        .or_else(|| {
            msg.update_components
                .as_ref()
                .map(|update| &update.components)
        });
    if let Some(components) = components {
        registry
            .validate_composition(components, surface_id)
            .map_err(A2uiError::Validation)?;
    }
    Ok(())
}

/// Validate a v1.0 agent-to-renderer message against the vendored stable
/// envelope schema and the supplied catalog.
pub fn validate_agent_message_v10(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
    catalog: &serde_json::Value,
    surface_id: &str,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)?;
    let registry = StableSchemaRegistry::new()
        .with_catalog(catalog.clone())
        .map_err(A2uiError::Validation)?;
    validate_agent_message_v10_with_registry(msg, &registry, surface_id)
}

pub fn validate_agent_message_v10_with_catalog_registries(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
    registries: &std::collections::HashMap<String, StableSchemaRegistry>,
    surface_id: &str,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)?;
    if registries.is_empty() {
        return Err(A2uiError::CatalogNotFound(
            "no catalogs supplied for validation".to_string(),
        ));
    }

    let mut unique_catalogs = std::collections::HashMap::new();
    for registry in registries.values() {
        let catalog = registry.catalog();
        if let Some(id) = catalog.get("catalogId").and_then(|value| value.as_str()) {
            unique_catalogs
                .entry(id.to_string())
                .or_insert_with(|| catalog.clone());
        }
    }
    let sole_id = (unique_catalogs.len() == 1)
        .then(|| unique_catalogs.keys().next().map(String::as_str))
        .flatten();
    let sole_registry = sole_id.and_then(|id| {
        registries
            .values()
            .find(|reg| reg.catalog().get("catalogId").and_then(|v| v.as_str()) == Some(id))
            .cloned()
    });
    let default_catalog = msg
        .create_surface
        .as_ref()
        .and_then(|surface| surface.catalog_id.as_deref());
    let registry = default_catalog
        .and_then(|id| registries.get(id))
        .or(sole_registry.as_ref())
        .or_else(|| registries.values().next())
        .ok_or_else(|| {
            A2uiError::CatalogNotFound("no catalogs supplied for validation".to_string())
        })?;
    let resolve = |catalog_id: Option<&str>| -> Option<StableSchemaRegistry> {
        match catalog_id {
            Some(id) => registries.get(id).cloned(),
            None => default_catalog
                .and_then(|id| registries.get(id).cloned())
                .or_else(|| sole_registry.clone()),
        }
    };

    let value = serde_json::to_value(msg).map_err(A2uiError::Serialization)?;
    registry
        .validate_agent_to_renderer_with_registries(
            &value,
            default_catalog,
            &|catalog_id| resolve(catalog_id),
            surface_id,
        )
        .map_err(A2uiError::Validation)?;

    let components = msg
        .create_surface
        .as_ref()
        .and_then(|surface| surface.components.as_ref())
        .or_else(|| {
            msg.update_components
                .as_ref()
                .map(|update| &update.components)
        });
    if let Some(components) = components {
        let mut type_catalogs: std::collections::HashMap<&str, std::collections::HashSet<&str>> =
            std::collections::HashMap::new();
        for catalog in unique_catalogs.values() {
            let catalog_id = catalog
                .get("catalogId")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            if let Some(component_map) = catalog
                .get("components")
                .and_then(|value| value.as_object())
            {
                for component_type in component_map.keys() {
                    type_catalogs
                        .entry(component_type)
                        .or_default()
                        .insert(catalog_id);
                }
            }
        }
        let ambiguous = type_catalogs
            .values()
            .any(|catalog_ids| catalog_ids.len() > 1);
        if !ambiguous {
            let resolve_type = |component_type: &str| -> Option<serde_json::Value> {
                unique_catalogs.values().find_map(|catalog| {
                    catalog
                        .get("components")
                        .and_then(|components| components.get(component_type))
                        .map(|_| catalog.clone())
                })
            };
            registry
                .validate_composition_with(components, &resolve_type, surface_id)
                .map_err(A2uiError::Validation)?;
        }
    }
    Ok(())
}

/// Validate a v1.0 agent-to-renderer message against multiple catalogs.
///
/// Components and function calls resolve their explicit `@catalogId` /
/// `catalogId` first, then the surface default, then the only catalog when the
/// set has exactly one entry.
pub fn validate_agent_message_v10_with_catalogs(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
    catalogs: &std::collections::HashMap<String, serde_json::Value>,
    surface_id: &str,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)?;
    if catalogs.is_empty() {
        return Err(A2uiError::CatalogNotFound(
            "no catalogs supplied for validation".to_string(),
        ));
    }

    let base_registry = StableSchemaRegistry::new();
    let mut validated_by_id: std::collections::HashMap<
        String,
        (serde_json::Value, StableSchemaRegistry),
    > = std::collections::HashMap::new();
    let mut registries = std::collections::HashMap::with_capacity(catalogs.len());
    for (key, catalog) in catalogs {
        let id = catalog.get("catalogId").and_then(|value| value.as_str());
        if let Some(id) = id {
            if let Some((existing, registry)) = validated_by_id.get(id) {
                if existing == catalog {
                    registries.insert(key.clone(), registry.clone());
                    continue;
                }
            }
        }
        let validated = base_registry
            .clone()
            .with_catalog(catalog.clone())
            .map_err(A2uiError::Validation)?;
        if let Some(id) = id {
            validated_by_id
                .entry(id.to_string())
                .or_insert_with(|| (catalog.clone(), validated.clone()));
        }
        registries.insert(key.clone(), validated);
    }

    validate_agent_message_v10_with_catalog_registries(msg, &registries, surface_id)
}

/// Validate a v1.0 renderer-to-agent message against the vendored stable schema.
pub fn validate_renderer_message_v10(
    msg: &a2ui_types::v10::renderer_to_agent::RendererToAgentMessage,
    surface_id: &str,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)?;
    let value = serde_json::to_value(msg).map_err(A2uiError::Serialization)?;
    StableSchemaRegistry::new()
        .validate_renderer_to_agent(&value, surface_id)
        .map_err(A2uiError::Validation)
}

/// Validate a v1.0 renderer-to-agent message and a `callAgentFunction` against
/// the supplied catalog.
pub fn validate_renderer_message_v10_with_catalog(
    msg: &a2ui_types::v10::renderer_to_agent::RendererToAgentMessage,
    catalog: &serde_json::Value,
    surface_id: &str,
) -> Result<(), A2uiError> {
    msg.validate_shape().map_err(A2uiError::Other)?;
    let value = serde_json::to_value(msg).map_err(A2uiError::Serialization)?;
    StableSchemaRegistry::new()
        .with_catalog(catalog.clone())
        .map_err(A2uiError::Validation)?
        .validate_renderer_to_agent(&value, surface_id)
        .map_err(A2uiError::Validation)
}

/// Serialize a v0.9 server-to-client message to JSON bytes.
pub fn serialize_message_v09(
    msg: &a2ui_types::v09::server_to_client::ServerToClientMessage,
) -> Result<Vec<u8>, A2uiError> {
    serde_json::to_vec(msg).map_err(A2uiError::Serialization)
}

/// Serialize a v1.0 agent-to-renderer message to JSON bytes.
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
