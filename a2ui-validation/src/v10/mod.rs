mod cache;
mod catalog;
mod component;
mod composition;
mod diagnostics;
mod documents;
mod functions;
mod messages;

use std::sync::Arc;

use serde_json::Value;

use crate::ValidationError;

use self::cache::{
    AgentActionSchema, CatalogEntryKind, CatalogState, CommonDefSchema, RegistryBase,
    SharedDocumentSchema,
};
use self::catalog::CatalogValidator;
use self::composition::CompositionValidator;
use self::documents::CompiledValidator;
use self::messages::AgentMessageValidator;

#[derive(Clone)]
pub struct StableSchemaRegistry {
    base: Arc<RegistryBase>,
    catalog_state: Arc<CatalogState>,
    envelope_function_call: bool,
}

impl StableSchemaRegistry {
    pub fn new() -> Self {
        let base = Arc::new(RegistryBase::new());
        let catalog_state = Arc::new(CatalogState::from_parts(
            base.default_catalog(),
            None,
            base.common_type_names(),
        ));
        Self {
            base,
            catalog_state,
            envelope_function_call: false,
        }
    }

    pub fn with_catalog(self, catalog: Value) -> Result<Self, Vec<ValidationError>> {
        let state = CatalogState::from_catalog(catalog, self.base.common_type_names());
        self.validate_catalog(state.catalog(), "")?;
        Ok(Self {
            base: self.base,
            catalog_state: Arc::new(state),
            envelope_function_call: self.envelope_function_call,
        })
    }

    pub fn catalog(&self) -> &Value {
        self.catalog_state.catalog()
    }

    pub(super) fn base_uri(&self) -> &str {
        self.base.base_uri()
    }

    pub(super) fn matches_catalog(&self, candidate: &Value) -> bool {
        self.catalog_state.matches(candidate)
    }

    pub(super) fn with_catalog_override(&self, catalog: Value) -> Self {
        if self.matches_catalog(&catalog) {
            return self.clone();
        }
        Self {
            base: Arc::clone(&self.base),
            catalog_state: Arc::new(CatalogState::from_catalog(
                catalog,
                self.base.common_type_names(),
            )),
            envelope_function_call: self.envelope_function_call,
        }
    }

    pub(super) fn with_envelope_function_call(&self) -> Self {
        Self {
            base: Arc::clone(&self.base),
            catalog_state: Arc::clone(&self.catalog_state),
            envelope_function_call: true,
        }
    }

    pub(super) fn document(&self, name: &str) -> Result<&Value, Vec<ValidationError>> {
        self.base.document(name, self.envelope_function_call)
    }

    pub(super) fn checks_root_schema(&self) -> &Value {
        self.base.checks_root_schema()
    }

    pub(super) fn agent_to_renderer_envelope_validator(&self) -> &CompiledValidator {
        self.base.agent_to_renderer_envelope_validator()
    }

    pub(in crate::v10) fn agent_action_validator(
        &self,
        action: AgentActionSchema,
    ) -> &CompiledValidator {
        self.base.agent_action_validator(action)
    }

    pub(super) fn catalog_definition_validator(&self) -> &CompiledValidator {
        self.base
            .shared_document_validator(SharedDocumentSchema::CatalogDefinition)
    }

    pub(super) fn function_common_validator(&self) -> &CompiledValidator {
        self.base.function_common_validator()
    }

    pub(super) fn accessibility_validator(&self) -> &CompiledValidator {
        self.base.common_def_validator(
            &self.catalog_state,
            CommonDefSchema::Accessibility,
            self.envelope_function_call,
        )
    }

    pub(super) fn checks_validator(&self) -> &CompiledValidator {
        self.base
            .checks_validator(&self.catalog_state, self.envelope_function_call)
    }

    pub(super) fn index_system_function_validator(&self) -> &CompiledValidator {
        self.base.common_def_validator(
            &self.catalog_state,
            CommonDefSchema::IndexSystemFunction,
            self.envelope_function_call,
        )
    }

    pub(super) fn component_validator(&self, component_type: &str) -> CompiledValidator {
        self.catalog_state.entry_validator(
            &self.base,
            CatalogEntryKind::Component,
            component_type,
            self.envelope_function_call,
        )
    }

    pub(super) fn any_component_validator(&self) -> &CompiledValidator {
        self.catalog_state.any_entry_validator(
            &self.base,
            CatalogEntryKind::Component,
            self.envelope_function_call,
        )
    }

    pub(super) fn function_validator(&self, call_name: &str) -> CompiledValidator {
        self.catalog_state.entry_validator(
            &self.base,
            CatalogEntryKind::Function,
            call_name,
            self.envelope_function_call,
        )
    }

    pub(super) fn any_function_validator(&self) -> &CompiledValidator {
        self.catalog_state.any_entry_validator(
            &self.base,
            CatalogEntryKind::Function,
            self.envelope_function_call,
        )
    }

    pub(super) fn run_cached(
        &self,
        compiled: &CompiledValidator,
        instance: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let validator = match compiled {
            Ok(validator) => validator,
            Err(errors) => return Err(errors.clone()),
        };
        let errors: Vec<ValidationError> = validator
            .iter_errors(instance)
            .map(|error| ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: surface_id.to_string(),
                path: error.instance_path.to_string(),
                message: error.to_string(),
                function_call_id: None,
            })
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn validate_common_type(
        &self,
        definition: &str,
        value: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let Some(compiled) = self.catalog_state.common_type_validator(
            &self.base,
            definition,
            self.envelope_function_call,
        ) else {
            return Err(vec![ValidationError {
                code: "SCHEMA_NOT_FOUND".to_string(),
                surface_id: surface_id.to_string(),
                path: String::new(),
                message: format!("Unknown common type definition '{definition}'"),
                function_call_id: None,
            }]);
        };
        self.run_cached(compiled, value, surface_id)
    }

    pub fn validate_catalog(
        &self,
        catalog: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        CatalogValidator::new(self).validate(catalog, surface_id)
    }

    pub fn validate_agent_to_renderer(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolve_catalog: &dyn Fn(Option<&str>) -> Option<Value>,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        AgentMessageValidator::new(self, surface_id).validate_message(
            message,
            surface_default,
            resolve_catalog,
        )
    }

    pub fn validate_agent_to_renderer_with_registries(
        &self,
        message: &Value,
        surface_default: Option<&str>,
        resolve_registry: &dyn Fn(Option<&str>) -> Option<StableSchemaRegistry>,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        AgentMessageValidator::new(self, surface_id).validate_message_with_registries(
            message,
            surface_default,
            resolve_registry,
        )
    }

    pub fn validate_component(
        &self,
        component: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        AgentMessageValidator::new(self, surface_id).validate_component(component)
    }

    pub fn validate_function_call(
        &self,
        call: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        AgentMessageValidator::new(self, surface_id).validate_function_call(call)
    }

    pub fn validate_composition(
        &self,
        components: &[Value],
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let catalog = self.catalog();
        self.validate_composition_with(components, &|_| Some(catalog.clone()), surface_id)
    }

    pub fn validate_composition_with(
        &self,
        components: &[Value],
        resolve: &dyn Fn(&str) -> Option<Value>,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        CompositionValidator::new(resolve, surface_id).validate(components)
    }

    pub fn validate_renderer_to_agent(
        &self,
        message: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let compiled = self
            .catalog_state
            .renderer_to_agent_validator(&self.base, self.envelope_function_call);
        self.run_cached(compiled, message, surface_id)
    }

    pub fn validate_renderer_to_agent_with_catalog(
        &self,
        message: &Value,
        catalog: Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let registry = self.with_catalog_override(catalog);
        registry.validate_renderer_to_agent(message, surface_id)
    }

    pub fn validate_renderer_data_model(
        &self,
        message: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let compiled = self
            .base
            .shared_document_validator(SharedDocumentSchema::RendererDataModel);
        self.run_cached(compiled, message, surface_id)
    }

    pub fn validate_renderer_capabilities(
        &self,
        capabilities: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let compiled = self
            .base
            .shared_document_validator(SharedDocumentSchema::RendererCapabilities);
        self.run_cached(compiled, capabilities, surface_id)
    }

    pub fn validate_agent_capabilities(
        &self,
        capabilities: &Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let compiled = self
            .base
            .shared_document_validator(SharedDocumentSchema::AgentCapabilities);
        self.run_cached(compiled, capabilities, surface_id)
    }
}

impl Default for StableSchemaRegistry {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) fn escape_json_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

pub(super) fn rebase_errors(errors: &mut [ValidationError], base: &str) {
    for error in errors {
        error.path = if error.path.is_empty() || error.path == "/" {
            base.to_string()
        } else if error.path.starts_with('/') {
            format!("{base}{}", error.path)
        } else {
            format!("{base}/{}", error.path)
        };
    }
}

pub(super) fn is_uax31_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '_' && !unicode_ident::is_xid_start(first) {
        return false;
    }
    chars.all(|character| character == '_' || unicode_ident::is_xid_continue(character))
}
