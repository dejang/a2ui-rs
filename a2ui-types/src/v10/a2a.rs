//! A2A transport helpers for A2UI 1.0 message lists.
//!
//! A2UI does not prescribe a transport. This module models the batch list and
//! wrapper schemas and the A2A `DataPart` envelope without pulling in the A2A
//! SDK.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::agent_to_renderer::AgentToRendererMessage;
use super::renderer_to_agent::RendererToAgentMessage;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A2aMediaConfig {
    pub kind: Cow<'static, str>,
    pub mime_type: Cow<'static, str>,
}

impl Default for A2aMediaConfig {
    fn default() -> Self {
        Self {
            kind: Cow::Borrowed("data"),
            mime_type: Cow::Borrowed("application/a2ui+json"),
        }
    }
}

impl A2aMediaConfig {
    pub fn build_part<T>(&self, data: Vec<T>) -> A2aDataPart<T> {
        let mut metadata = BTreeMap::new();
        metadata.insert(
            "mimeType".to_string(),
            Value::String(self.mime_type.as_ref().to_string()),
        );
        A2aDataPart {
            data,
            kind: self.kind.as_ref().to_string(),
            metadata,
        }
    }

    pub fn matches<T>(&self, part: &A2aDataPart<T>) -> bool {
        part.mime_type() == Some(self.mime_type.as_ref())
    }
}

/// A list of agent-to-renderer messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentToRendererList(pub Vec<AgentToRendererMessage>);

/// An object wrapping an agent-to-renderer message list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToRendererListWrapper {
    pub messages: Vec<AgentToRendererMessage>,
}

/// A list of renderer-to-agent messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RendererToAgentList(pub Vec<RendererToAgentMessage>);

/// An object wrapping a renderer-to-agent message list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RendererToAgentListWrapper {
    pub messages: Vec<RendererToAgentMessage>,
}

/// An A2A `DataPart` carrying A2UI messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct A2aDataPart<T> {
    /// The A2UI messages, in processing order.
    pub data: Vec<T>,

    /// A2A part kind — `"data"`.
    pub kind: String,

    /// Part metadata. A2UI parts carry `mimeType: application/a2ui+json`.
    pub metadata: BTreeMap<String, Value>,
}

impl<T> A2aDataPart<T> {
    pub fn new(data: Vec<T>) -> Self {
        A2aMediaConfig::default().build_part(data)
    }

    pub fn mime_type(&self) -> Option<&str> {
        self.metadata.get("mimeType").and_then(Value::as_str)
    }

    pub fn is_a2ui(&self) -> bool {
        A2aMediaConfig::default().matches(self)
    }
}

impl AgentToRendererList {
    pub fn new(messages: Vec<AgentToRendererMessage>) -> Self {
        Self(messages)
    }

    /// Wrap the list for transports that require a top-level object.
    pub fn into_wrapper(self) -> AgentToRendererListWrapper {
        AgentToRendererListWrapper { messages: self.0 }
    }
}

impl RendererToAgentList {
    pub fn new(messages: Vec<RendererToAgentMessage>) -> Self {
        Self(messages)
    }

    /// Wrap the list for transports that require a top-level object.
    pub fn into_wrapper(self) -> RendererToAgentListWrapper {
        RendererToAgentListWrapper { messages: self.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agent_message() -> AgentToRendererMessage {
        serde_json::from_value(json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "s1",
                "catalogId": "cat"
            }
        }))
        .unwrap()
    }

    #[test]
    fn list_and_wrapper_round_trip() {
        let list = AgentToRendererList::new(vec![agent_message()]);
        assert_eq!(
            serde_json::to_value(&list).unwrap(),
            json!([{
                "version": "1.0",
                "createSurface": {"surfaceId": "s1", "catalogId": "cat"}
            }])
        );
        let wrapped = list.clone().into_wrapper();
        assert!(serde_json::to_value(&wrapped)
            .unwrap()
            .get("messages")
            .is_some());
    }

    #[test]
    fn data_part_marks_the_stable_mime_type() {
        let part = A2aDataPart::new(vec![agent_message()]);
        assert!(part.is_a2ui());
        let value = serde_json::to_value(&part).unwrap();
        assert_eq!(value["kind"], "data");
        assert_eq!(value["metadata"]["mimeType"], "application/a2ui+json");
    }
}
