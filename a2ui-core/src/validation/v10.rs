use a2ui_validation::StableSchemaRegistry;

use crate::error::A2uiError;

fn validate_agent_envelope_shape(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
) -> Result<(), A2uiError> {
    if msg.version != "1.0"
        || msg.payload_count() != 1
        || msg
            .agent_function_response
            .as_ref()
            .is_some_and(|response| !response.is_valid())
    {
        msg.validate_shape().map_err(A2uiError::Other)?;
    }
    Ok(())
}

pub fn validate_agent_message_v10_with_registry(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
    registry: &StableSchemaRegistry,
    surface_id: &str,
) -> Result<(), A2uiError> {
    validate_agent_envelope_shape(msg)?;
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

pub fn validate_agent_message_v10(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
    catalog: &serde_json::Value,
    surface_id: &str,
) -> Result<(), A2uiError> {
    validate_agent_envelope_shape(msg)?;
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
    validate_agent_envelope_shape(msg)?;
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

pub fn validate_agent_message_v10_with_catalogs(
    msg: &a2ui_types::v10::agent_to_renderer::AgentToRendererMessage,
    catalogs: &std::collections::HashMap<String, serde_json::Value>,
    surface_id: &str,
) -> Result<(), A2uiError> {
    validate_agent_envelope_shape(msg)?;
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
        let incompatible_version = match catalog.get("protocolVersion") {
            Some(serde_json::Value::String(version)) => version != "1.0",
            Some(_) => false,
            None => {
                catalog
                    .get("catalogId")
                    .is_some_and(serde_json::Value::is_string)
                    && catalog
                        .get("components")
                        .is_some_and(serde_json::Value::is_object)
                    && catalog
                        .get("functions")
                        .map_or(true, serde_json::Value::is_object)
            }
        };
        if incompatible_version {
            continue;
        }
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

    if registries.is_empty() {
        let default_catalog = msg
            .create_surface
            .as_ref()
            .and_then(|surface| surface.catalog_id.as_deref());
        let value = serde_json::to_value(msg).map_err(A2uiError::Serialization)?;
        return base_registry
            .validate_agent_to_renderer_with_registries(
                &value,
                default_catalog,
                &|_| None,
                surface_id,
            )
            .map_err(A2uiError::Validation);
    }

    validate_agent_message_v10_with_catalog_registries(msg, &registries, surface_id)
}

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
