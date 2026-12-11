use serde::{Deserialize, Serialize};

use crate::common::SurfaceId;

use super::common_types::{FunctionCall, FunctionResponse};

/// A single agent-to-renderer message in the v1.0 A2UI stream.
///
/// Each message must contain exactly one of the six message types, plus a
/// mandatory `version` field set to `"1.0"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToRendererMessage {
    /// Protocol version — always `"1.0"`.
    pub version: String,

    /// Creates a new surface and begins rendering it.
    #[serde(rename = "createSurface", skip_serializing_if = "Option::is_none")]
    pub create_surface: Option<CreateSurface>,

    /// Updates a surface with new or modified components.
    #[serde(rename = "updateComponents", skip_serializing_if = "Option::is_none")]
    pub update_components: Option<UpdateComponents>,

    /// Updates the data model for a surface.
    #[serde(rename = "updateDataModel", skip_serializing_if = "Option::is_none")]
    pub update_data_model: Option<UpdateDataModel>,

    /// Deletes a surface.
    #[serde(rename = "deleteSurface", skip_serializing_if = "Option::is_none")]
    pub delete_surface: Option<DeleteSurface>,

    /// Executes a function locally on the renderer on behalf of the agent.
    #[serde(
        rename = "callRendererFunction",
        skip_serializing_if = "Option::is_none"
    )]
    pub call_renderer_function: Option<CallRendererFunction>,

    /// Returns the result of a renderer-initiated `callAgentFunction` request.
    #[serde(
        rename = "agentFunctionResponse",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_function_response: Option<FunctionResponse>,
}

/// Signals the renderer to create a new surface and begin rendering it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSurface {
    /// The unique identifier for the UI surface to be rendered.
    #[serde(rename = "surfaceId")]
    pub surface_id: SurfaceId,

    /// Default catalog for this surface (optional in v1.0; components and function
    /// calls may specify their own `catalogId`).
    #[serde(rename = "catalogId", skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,

    /// If true, the renderer sends the full data model in every message metadata.
    #[serde(rename = "sendDataModel", skip_serializing_if = "Option::is_none")]
    pub send_data_model: Option<bool>,

    /// Initial component tree, embedded directly in the surface creation payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<serde_json::Value>>,

    /// Initial root data model object for the surface.
    #[serde(rename = "dataModel", skip_serializing_if = "Option::is_none")]
    pub data_model: Option<serde_json::Value>,

    /// Optional surface-level metadata (vendor extensions).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
}

/// Updates a surface with a new set of components.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateComponents {
    /// The unique identifier for the UI surface to be updated.
    #[serde(rename = "surfaceId")]
    pub surface_id: SurfaceId,

    /// A list of component objects (flat adjacency list).
    /// Component properties are catalog-defined, so they are represented as generic JSON.
    pub components: Vec<serde_json::Value>,
}

/// Updates the data model for a surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDataModel {
    /// The unique identifier for the UI surface.
    #[serde(rename = "surfaceId")]
    pub surface_id: SurfaceId,

    /// A JSON Pointer to the location in the data model to update.
    /// Defaults to `/` (entire data model) if omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// The new value for the specified path. Set to `null` to delete the key.
    pub value: serde_json::Value,
}

/// Signals the renderer to delete a surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteSurface {
    /// The unique identifier for the UI surface to be deleted.
    #[serde(rename = "surfaceId")]
    pub surface_id: SurfaceId,
}

/// Executes a function registered on the renderer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallRendererFunction {
    /// The surface whose data model provides the evaluation context. If omitted,
    /// the call executes in a surface-independent root context with an empty
    /// data model.
    #[serde(rename = "surfaceId", skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<SurfaceId>,

    /// A unique identifier for this invocation instance.
    #[serde(rename = "functionCallId")]
    pub function_call_id: String,

    /// The description of the function call. v1.0 requires `catalogId` on this
    /// call; validate it before sending.
    #[serde(rename = "callFunction")]
    pub call_function: FunctionCall,
}

impl AgentToRendererMessage {
    /// Number of message payloads carried by this envelope.
    pub fn payload_count(&self) -> usize {
        [
            self.create_surface.is_some(),
            self.update_components.is_some(),
            self.update_data_model.is_some(),
            self.delete_surface.is_some(),
            self.call_renderer_function.is_some(),
            self.agent_function_response.is_some(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count()
    }

    /// Check the structural invariants the JSON Schema enforces: the stable
    /// wire token, exactly one payload, and a valid RPC response union.
    pub fn validate_shape(&self) -> Result<(), String> {
        if self.version != "1.0" {
            return Err(format!(
                "expected A2UI version \"1.0\", found {:?} (draft \"v1.0\" is not valid)",
                self.version
            ));
        }
        if self.payload_count() != 1 {
            return Err(format!(
                "expected exactly one message payload, found {}",
                self.payload_count()
            ));
        }
        if let Some(call) = &self.call_renderer_function {
            if call.call_function.catalog_id.is_none() {
                return Err("callRendererFunction.callFunction.catalogId is required".to_string());
            }
        }
        if let Some(response) = &self.agent_function_response {
            if !response.is_valid() {
                return Err(
                    "agentFunctionResponse must carry exactly one of \"value\" or \"error\""
                        .to_string(),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::v10::common_types::FunctionError;
    #[test]
    fn validate_shape_enforces_envelope_and_payload_invariants() {
        let empty = AgentToRendererMessage {
            version: "1.0".to_string(),
            create_surface: None,
            update_components: None,
            update_data_model: None,
            delete_surface: None,
            call_renderer_function: None,
            agent_function_response: None,
        };
        assert_eq!(empty.payload_count(), 0);
        assert!(empty.validate_shape().is_err());

        let mut valid_create = empty.clone();
        valid_create.create_surface = Some(CreateSurface {
            surface_id: "s1".into(),
            catalog_id: Some("https://example.com/catalog.json".to_string()),
            send_data_model: None,
            components: None,
            data_model: None,
            metadata: None,
        });
        assert_eq!(valid_create.payload_count(), 1);
        assert!(valid_create.validate_shape().is_ok());

        let mut draft_version = valid_create.clone();
        draft_version.version = "v1.0".to_string();
        let version_err = draft_version.validate_shape().unwrap_err();
        assert!(version_err.contains("1.0"));

        let mut multiple_payloads = valid_create;
        multiple_payloads.delete_surface = Some(DeleteSurface {
            surface_id: "s1".into(),
        });
        assert_eq!(multiple_payloads.payload_count(), 2);
        assert!(multiple_payloads.validate_shape().is_err());

        let mut call_msg = empty.clone();
        call_msg.call_renderer_function = Some(CallRendererFunction {
            surface_id: Some("s1".into()),
            function_call_id: "call_1".to_string(),
            call_function: FunctionCall {
                call: "openUrl".to_string(),
                catalog_id: None,
                args: None,
            },
        });
        assert!(call_msg.validate_shape().is_err());
        call_msg
            .call_renderer_function
            .as_mut()
            .unwrap()
            .call_function
            .catalog_id = Some("https://example.com/catalog.json".to_string());
        assert!(call_msg.validate_shape().is_ok());

        let mut response_msg = empty;
        response_msg.agent_function_response = Some(FunctionResponse {
            function_call_id: "fc_1".to_string(),
            value: Some(Value::Null),
            error: None,
        });
        assert!(response_msg.validate_shape().is_ok());

        response_msg.agent_function_response = Some(FunctionResponse {
            function_call_id: "fc_1".to_string(),
            value: Some(json!(1)),
            error: Some(FunctionError {
                code: "ERR".to_string(),
                message: "conflict".to_string(),
            }),
        });
        assert!(response_msg.validate_shape().is_err());

        response_msg.agent_function_response = Some(FunctionResponse {
            function_call_id: "fc_1".to_string(),
            value: None,
            error: None,
        });
        assert!(response_msg.validate_shape().is_err());
    }

    #[test]
    fn wire_json_uses_camel_case_and_rejects_unknown_fields() {
        let msg = AgentToRendererMessage {
            version: "1.0".to_string(),
            create_surface: None,
            update_components: None,
            update_data_model: None,
            delete_surface: Some(DeleteSurface {
                surface_id: "s1".into(),
            }),
            call_renderer_function: None,
            agent_function_response: None,
        };

        let wire = serde_json::to_string(&msg).unwrap();
        assert!(wire.contains("\"deleteSurface\""));
        assert!(!wire.contains("createSurface"));
        let parsed: AgentToRendererMessage = serde_json::from_str(&wire).unwrap();
        assert_eq!(parsed, msg);

        let unknown = serde_json::from_str::<AgentToRendererMessage>(
            r#"{"version":"1.0","deleteSurface":{"surfaceId":"s1"},"extra":true}"#,
        );
        assert!(unknown.is_err());
    }
}
