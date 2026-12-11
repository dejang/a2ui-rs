use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};

use crate::ValidationError;

use super::catalog::{encode_ref_segment, needs_normalization, normalize_catalog};
use super::documents::{CompiledValidator, RegistryDocuments};

#[derive(Clone, Copy)]
pub(super) enum AgentActionSchema {
    CreateSurface,
    UpdateComponents,
    UpdateDataModel,
    DeleteSurface,
    CallRendererFunction,
    AgentFunctionResponse,
}

#[derive(Clone, Copy)]
pub(super) enum SharedDocumentSchema {
    CatalogDefinition,
    RendererDataModel,
    RendererCapabilities,
    AgentCapabilities,
}

#[derive(Clone, Copy)]
pub(super) enum CommonDefSchema {
    Accessibility,
    IndexSystemFunction,
}

#[derive(Clone, Copy)]
pub(super) enum CatalogEntryKind {
    Component,
    Function,
}

struct SharedValidatorCache {
    agent_to_renderer_envelope: OnceLock<CompiledValidator>,
    action_create_surface: OnceLock<CompiledValidator>,
    action_update_components: OnceLock<CompiledValidator>,
    action_update_data_model: OnceLock<CompiledValidator>,
    action_delete_surface: OnceLock<CompiledValidator>,
    action_call_renderer_function: OnceLock<CompiledValidator>,
    action_agent_function_response: OnceLock<CompiledValidator>,
    catalog_definition: OnceLock<CompiledValidator>,
    renderer_data_model: OnceLock<CompiledValidator>,
    renderer_capabilities: OnceLock<CompiledValidator>,
    agent_capabilities: OnceLock<CompiledValidator>,
    function_common: OnceLock<CompiledValidator>,
    envelope_accessibility: OnceLock<CompiledValidator>,
    envelope_checks: OnceLock<CompiledValidator>,
    envelope_index_system_function: OnceLock<CompiledValidator>,
}

impl SharedValidatorCache {
    fn new() -> Self {
        Self {
            agent_to_renderer_envelope: OnceLock::new(),
            action_create_surface: OnceLock::new(),
            action_update_components: OnceLock::new(),
            action_update_data_model: OnceLock::new(),
            action_delete_surface: OnceLock::new(),
            action_call_renderer_function: OnceLock::new(),
            action_agent_function_response: OnceLock::new(),
            catalog_definition: OnceLock::new(),
            renderer_data_model: OnceLock::new(),
            renderer_capabilities: OnceLock::new(),
            agent_capabilities: OnceLock::new(),
            function_common: OnceLock::new(),
            envelope_accessibility: OnceLock::new(),
            envelope_checks: OnceLock::new(),
            envelope_index_system_function: OnceLock::new(),
        }
    }
}

struct CatalogValidatorCache {
    components: HashMap<String, OnceLock<CompiledValidator>>,
    functions: HashMap<String, OnceLock<CompiledValidator>>,
    common_defs: HashMap<String, OnceLock<CompiledValidator>>,
    any_component: OnceLock<CompiledValidator>,
    any_function: OnceLock<CompiledValidator>,
    renderer_to_agent: OnceLock<CompiledValidator>,
    accessibility: OnceLock<CompiledValidator>,
    checks: OnceLock<CompiledValidator>,
    index_system_function: OnceLock<CompiledValidator>,
}

impl CatalogValidatorCache {
    fn new(catalog: &Value, common_type_names: &HashSet<String>) -> Self {
        let components = catalog
            .get("components")
            .and_then(Value::as_object)
            .map(|map| {
                map.keys()
                    .map(|name| (name.clone(), OnceLock::new()))
                    .collect()
            })
            .unwrap_or_default();
        let functions = catalog
            .get("functions")
            .and_then(Value::as_object)
            .map(|map| {
                map.keys()
                    .map(|name| (name.clone(), OnceLock::new()))
                    .collect()
            })
            .unwrap_or_default();
        let common_defs = common_type_names
            .iter()
            .map(|name| (name.clone(), OnceLock::new()))
            .collect();
        Self {
            components,
            functions,
            common_defs,
            any_component: OnceLock::new(),
            any_function: OnceLock::new(),
            renderer_to_agent: OnceLock::new(),
            accessibility: OnceLock::new(),
            checks: OnceLock::new(),
            index_system_function: OnceLock::new(),
        }
    }
}

pub(super) struct RegistryBase {
    docs: Arc<RegistryDocuments>,
    shared_cache: SharedValidatorCache,
}

impl RegistryBase {
    pub(super) fn new() -> Self {
        Self {
            docs: Arc::new(RegistryDocuments::new()),
            shared_cache: SharedValidatorCache::new(),
        }
    }

    pub(super) fn base_uri(&self) -> &str {
        self.docs.base_uri()
    }

    pub(super) fn common_type_names(&self) -> &HashSet<String> {
        self.docs.common_type_names()
    }

    pub(super) fn default_catalog(&self) -> Value {
        self.docs.default_catalog()
    }

    pub(super) fn checks_root_schema(&self) -> &Value {
        self.docs.checks_root_schema()
    }

    pub(super) fn document(
        &self,
        name: &str,
        envelope_function_call: bool,
    ) -> Result<&Value, Vec<ValidationError>> {
        self.docs.document(name, envelope_function_call)
    }

    pub(super) fn agent_to_renderer_envelope_validator(&self) -> &CompiledValidator {
        self.shared_cache
            .agent_to_renderer_envelope
            .get_or_init(|| {
                let mut envelope = self.docs.document("agent_to_renderer.json", true)?.clone();
                if let Some(component_def) = envelope.pointer_mut("/$defs/Component") {
                    *component_def = json!({});
                }
                self.docs.compile(&envelope, None, true)
            })
    }

    pub(super) fn agent_action_validator(&self, action: AgentActionSchema) -> &CompiledValidator {
        let (slot, def_name) = match action {
            AgentActionSchema::CreateSurface => (
                &self.shared_cache.action_create_surface,
                "CreateSurfaceMessage",
            ),
            AgentActionSchema::UpdateComponents => (
                &self.shared_cache.action_update_components,
                "UpdateComponentsMessage",
            ),
            AgentActionSchema::UpdateDataModel => (
                &self.shared_cache.action_update_data_model,
                "UpdateDataModelMessage",
            ),
            AgentActionSchema::DeleteSurface => (
                &self.shared_cache.action_delete_surface,
                "DeleteSurfaceMessage",
            ),
            AgentActionSchema::CallRendererFunction => (
                &self.shared_cache.action_call_renderer_function,
                "CallRendererFunctionMessage",
            ),
            AgentActionSchema::AgentFunctionResponse => (
                &self.shared_cache.action_agent_function_response,
                "AgentFunctionResponseMessage",
            ),
        };
        slot.get_or_init(|| {
            let mut envelope = self.docs.document("agent_to_renderer.json", true)?.clone();
            if let Some(component_def) = envelope.pointer_mut("/$defs/Component") {
                *component_def = json!({});
            }
            if let Some(root) = envelope.as_object_mut() {
                root.remove("oneOf");
                root.insert(
                    "$id".to_string(),
                    Value::String(format!("{}__action_{def_name}.json", self.docs.base_uri())),
                );
                root.insert(
                    "$ref".to_string(),
                    Value::String(format!("#/$defs/{def_name}")),
                );
            }
            self.docs.compile(&envelope, None, true)
        })
    }

    pub(super) fn shared_document_validator(
        &self,
        kind: SharedDocumentSchema,
    ) -> &CompiledValidator {
        let (slot, name) = match kind {
            SharedDocumentSchema::CatalogDefinition => (
                &self.shared_cache.catalog_definition,
                "catalog_definition.json",
            ),
            SharedDocumentSchema::RendererDataModel => (
                &self.shared_cache.renderer_data_model,
                "renderer_data_model.json",
            ),
            SharedDocumentSchema::RendererCapabilities => (
                &self.shared_cache.renderer_capabilities,
                "renderer_capabilities.json",
            ),
            SharedDocumentSchema::AgentCapabilities => (
                &self.shared_cache.agent_capabilities,
                "agent_capabilities.json",
            ),
        };
        slot.get_or_init(|| {
            let schema = self.docs.document(name, false)?;
            self.docs.compile(schema, None, false)
        })
    }

    pub(super) fn function_common_validator(&self) -> &CompiledValidator {
        self.shared_cache.function_common.get_or_init(|| {
            let schema = json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": format!("{}__function_call.json", self.docs.base_uri()),
                "$ref": "common_types.json#/$defs/FunctionCommon"
            });
            self.docs.compile(&schema, None, false)
        })
    }

    pub(super) fn common_def_validator<'a>(
        &'a self,
        catalog_state: &'a CatalogState,
        kind: CommonDefSchema,
        envelope_function_call: bool,
    ) -> &'a CompiledValidator {
        let (id_suffix, def_name) = match kind {
            CommonDefSchema::Accessibility => ("__accessibility.json", "AccessibilityAttributes"),
            CommonDefSchema::IndexSystemFunction => ("__function_call.json", "IndexSystemFunction"),
        };
        let build = || {
            json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": format!("{}{id_suffix}", self.docs.base_uri()),
                "$ref": format!("common_types.json#/$defs/{def_name}")
            })
        };
        if envelope_function_call {
            let slot = match kind {
                CommonDefSchema::Accessibility => &self.shared_cache.envelope_accessibility,
                CommonDefSchema::IndexSystemFunction => {
                    &self.shared_cache.envelope_index_system_function
                }
            };
            slot.get_or_init(|| self.docs.compile(&build(), None, true))
        } else {
            let slot = match kind {
                CommonDefSchema::Accessibility => &catalog_state.normal_cache.accessibility,
                CommonDefSchema::IndexSystemFunction => {
                    &catalog_state.normal_cache.index_system_function
                }
            };
            slot.get_or_init(|| {
                self.docs
                    .compile(&build(), Some(Arc::clone(&catalog_state.catalog)), false)
            })
        }
    }

    pub(super) fn checks_validator<'a>(
        &'a self,
        catalog_state: &'a CatalogState,
        envelope_function_call: bool,
    ) -> &'a CompiledValidator {
        if envelope_function_call {
            self.shared_cache.envelope_checks.get_or_init(|| {
                self.docs
                    .compile(self.docs.checks_root_schema(), None, true)
            })
        } else {
            catalog_state.normal_cache.checks.get_or_init(|| {
                self.docs.compile(
                    self.docs.checks_root_schema(),
                    Some(Arc::clone(&catalog_state.catalog)),
                    false,
                )
            })
        }
    }
}

pub(super) struct CatalogState {
    raw_catalog: Option<Value>,
    catalog: Arc<Value>,
    normal_cache: CatalogValidatorCache,
    envelope_cache: CatalogValidatorCache,
}

impl CatalogState {
    pub(super) fn from_catalog(catalog: Value, common_type_names: &HashSet<String>) -> Self {
        if !needs_normalization(&catalog, common_type_names) {
            return Self::from_parts(catalog, None, common_type_names);
        }
        let mut normalized = catalog.clone();
        normalize_catalog(&mut normalized, common_type_names);
        let raw_catalog = (normalized != catalog).then_some(catalog);
        Self::from_parts(normalized, raw_catalog, common_type_names)
    }

    pub(super) fn from_parts(
        catalog: Value,
        raw_catalog: Option<Value>,
        common_type_names: &HashSet<String>,
    ) -> Self {
        let normal_cache = CatalogValidatorCache::new(&catalog, common_type_names);
        let envelope_cache = CatalogValidatorCache::new(&catalog, common_type_names);
        Self {
            raw_catalog,
            catalog: Arc::new(catalog),
            normal_cache,
            envelope_cache,
        }
    }

    pub(super) fn common_type_validator(
        &self,
        base: &RegistryBase,
        definition: &str,
        envelope_function_call: bool,
    ) -> Option<&CompiledValidator> {
        let slot = self
            .active_cache(envelope_function_call)
            .common_defs
            .get(definition)?;
        Some(slot.get_or_init(|| {
            let encoded = encode_ref_segment(definition);
            let schema = json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": format!("{}__common_def_{encoded}.json", base.docs.base_uri()),
                "$ref": format!("common_types.json#/$defs/{encoded}")
            });
            base.docs.compile(
                &schema,
                Some(Arc::clone(&self.catalog)),
                envelope_function_call,
            )
        }))
    }

    pub(super) fn catalog(&self) -> &Value {
        &self.catalog
    }

    pub(super) fn matches(&self, candidate: &Value) -> bool {
        if self.catalog.get("catalogId") != candidate.get("catalogId") {
            return false;
        }
        if let Some(raw) = &self.raw_catalog {
            if raw == candidate {
                return true;
            }
        }
        self.catalog.as_ref() == candidate
    }

    fn active_cache(&self, envelope_function_call: bool) -> &CatalogValidatorCache {
        if envelope_function_call {
            &self.envelope_cache
        } else {
            &self.normal_cache
        }
    }

    pub(super) fn renderer_to_agent_validator(
        &self,
        base: &RegistryBase,
        envelope_function_call: bool,
    ) -> &CompiledValidator {
        self.active_cache(envelope_function_call)
            .renderer_to_agent
            .get_or_init(|| {
                let schema = base
                    .docs
                    .document("renderer_to_agent.json", envelope_function_call)?;
                base.docs.compile(
                    schema,
                    Some(Arc::clone(&self.catalog)),
                    envelope_function_call,
                )
            })
    }

    pub(super) fn entry_validator(
        &self,
        base: &RegistryBase,
        kind: CatalogEntryKind,
        name: &str,
        envelope_function_call: bool,
    ) -> CompiledValidator {
        let build = || {
            let encoded = encode_ref_segment(name);
            let schema = match kind {
                CatalogEntryKind::Component => json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "$id": format!("{}__component_{encoded}.json", base.docs.base_uri()),
                    "allOf": [
                        { "$ref": format!("catalog.json#/components/{encoded}") }
                    ],
                    "unevaluatedProperties": false
                }),
                CatalogEntryKind::Function => json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "$id": format!("{}__function_call.json", base.docs.base_uri()),
                    "allOf": [
                        { "$ref": "common_types.json#/$defs/FunctionCommon" },
                        { "$ref": format!("catalog.json#/functions/{encoded}") }
                    ],
                    "unevaluatedProperties": false
                }),
            };
            base.docs.compile(
                &schema,
                Some(Arc::clone(&self.catalog)),
                envelope_function_call,
            )
        };
        let cache = self.active_cache(envelope_function_call);
        let map = match kind {
            CatalogEntryKind::Component => &cache.components,
            CatalogEntryKind::Function => &cache.functions,
        };
        match map.get(name) {
            Some(slot) => slot.get_or_init(build).clone(),
            None => build(),
        }
    }

    pub(super) fn any_entry_validator(
        &self,
        base: &RegistryBase,
        kind: CatalogEntryKind,
        envelope_function_call: bool,
    ) -> &CompiledValidator {
        let cache = self.active_cache(envelope_function_call);
        let slot = match kind {
            CatalogEntryKind::Component => &cache.any_component,
            CatalogEntryKind::Function => &cache.any_function,
        };
        slot.get_or_init(|| {
            let schema = match kind {
                CatalogEntryKind::Component => json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "$id": format!("{}__component_any.json", base.docs.base_uri()),
                    "$ref": "catalog.json#/$defs/anyComponent"
                }),
                CatalogEntryKind::Function => json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "$id": format!("{}__function_call_any.json", base.docs.base_uri()),
                    "allOf": [
                        { "$ref": "common_types.json#/$defs/FunctionCommon" },
                        { "$ref": "catalog.json#/$defs/anyFunction" }
                    ],
                    "unevaluatedProperties": false
                }),
            };
            base.docs.compile(
                &schema,
                Some(Arc::clone(&self.catalog)),
                envelope_function_call,
            )
        })
    }
}
