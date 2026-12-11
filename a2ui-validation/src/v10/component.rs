use serde_json::{json, Map, Value};

use crate::ValidationError;

use super::catalog::{
    check_any_component, encode_ref_segment, AnyComponentCheck, ComponentSchemaInfo,
};
use super::diagnostics::{BodyPropertyFilter, SchemaDiagnosticFormatter};
use super::{escape_json_pointer, is_uax31_identifier, rebase_errors, StableSchemaRegistry};

struct ExtractedMixin<'a> {
    kind: &'static str,
    wire_key: &'static str,
    value: &'a Value,
}

pub(super) struct ComponentValidator<'a> {
    registry: &'a StableSchemaRegistry,
    surface_id: &'a str,
    routed_legacy_catalog_id: bool,
}

impl<'a> ComponentValidator<'a> {
    pub(super) fn new(registry: &'a StableSchemaRegistry, surface_id: &'a str) -> Self {
        Self {
            registry,
            surface_id,
            routed_legacy_catalog_id: false,
        }
    }

    pub(super) fn with_routed_legacy_catalog_id(mut self, routed: bool) -> Self {
        self.routed_legacy_catalog_id = routed;
        self
    }

    pub(super) fn validate(&self, component: &Value) -> Result<(), Vec<ValidationError>> {
        let Some(map) = component.as_object() else {
            return Err(vec![self.err("", "Component must be an object.")]);
        };

        let mut errors = Vec::new();
        let id_label = self.validate_id(map, &mut errors);
        let Some(component_type) = self.validate_component_type(map, id_label, &mut errors) else {
            return Err(errors);
        };

        let catalog = self.registry.catalog();
        let catalog_id = catalog
            .get("catalogId")
            .and_then(Value::as_str)
            .unwrap_or("unknown");

        let Some(comp_schema) = catalog
            .get("components")
            .and_then(Value::as_object)
            .and_then(|components| components.get(component_type))
        else {
            errors.push(self.err(
                "/component",
                format!(
                    "Unknown component type '{component_type}' not found in catalog '{catalog_id}'."
                ),
            ));
            return Err(errors);
        };

        let any_component_check = check_any_component(catalog, component_type);
        if any_component_check == AnyComponentCheck::Disallowed {
            errors.push(self.err(
                "/component",
                format!(
                    "Component type '{component_type}' is not allowed in catalog '{catalog_id}'."
                ),
            ));
            return Err(errors);
        }

        let mut schema_info = ComponentSchemaInfo::inspect(comp_schema, catalog);
        if self.routed_legacy_catalog_id {
            schema_info.custom_keys.remove("catalogId");
        }

        let (body, mixins) =
            self.split_envelope(map, &schema_info, component_type, id_label, &mut errors);
        let formatter = SchemaDiagnosticFormatter::new(
            self.registry,
            self.surface_id,
            component_type,
            id_label,
        );
        self.validate_mixins(&mixins, schema_info.checkable, &formatter, &mut errors);

        let encoded = encode_ref_segment(component_type);
        let body_schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("{}__component_{encoded}.json", self.registry.base_uri()),
            "allOf": [
                { "$ref": format!("catalog.json#/components/{encoded}") }
            ],
            "unevaluatedProperties": false
        });
        let filter = BodyPropertyFilter {
            known_properties: &schema_info.known_properties,
            allows_additional: schema_info.allows_additional,
        };
        let body_value = Value::Object(body);
        errors.extend(formatter.run(&body_schema, comp_schema, &body_value, Some(filter)));

        if errors.is_empty() && any_component_check == AnyComponentCheck::NeedsSchemaCheck {
            let mut candidate = body_value;
            if let Some(any_comp) = catalog.pointer("/$defs/anyComponent") {
                if ComponentSchemaInfo::inspect(any_comp, catalog).declares_id {
                    if let (Some(obj), Some(id_val)) = (candidate.as_object_mut(), map.get("id")) {
                        obj.entry("id".to_string())
                            .or_insert_with(|| id_val.clone());
                    }
                }
            }
            let any_schema = json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": format!("{}__component_any.json", self.registry.base_uri()),
                "$ref": "catalog.json#/$defs/anyComponent"
            });
            if self
                .registry
                .run(&any_schema, &candidate, self.surface_id)
                .is_err()
            {
                errors.push(self.err(
                    "/component",
                    format!(
                        "Component type '{component_type}' is not allowed in catalog '{catalog_id}'."
                    ),
                ));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub(super) fn validate_header_without_catalog(
        &self,
        map: &Map<String, Value>,
        errors: &mut Vec<ValidationError>,
    ) {
        let id_label = self.validate_id(map, errors);
        let _ = self.validate_component_type(map, id_label, errors);
        if let Some(value) = map.get("@catalogId") {
            if !value.is_string() {
                errors.push(self.err(
                    "/@catalogId",
                    format!("Component '{id_label}' has a non-string '@catalogId'."),
                ));
            }
        } else if self.routed_legacy_catalog_id {
            if let Some(value) = map.get("catalogId") {
                if !value.is_string() {
                    errors.push(self.err(
                        "/catalogId",
                        format!("Component '{id_label}' has a non-string 'catalogId'."),
                    ));
                }
            }
        }
    }

    fn validate_id<'b>(
        &self,
        map: &'b Map<String, Value>,
        errors: &mut Vec<ValidationError>,
    ) -> &'b str {
        let type_label = map
            .get("component")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        match map.get("id").and_then(Value::as_str) {
            Some(id) if !id.is_empty() => {
                if !is_uax31_identifier(id) {
                    errors.push(self.err(
                        "/id",
                        format!("Component id '{id}' must be a valid UAX #31 identifier"),
                    ));
                }
                id
            }
            _ => {
                errors.push(self.err(
                    "/id",
                    format!(
                        "Component '{type_label}' is missing an 'id'; entries require a valid string 'id'."
                    ),
                ));
                "unknown"
            }
        }
    }

    fn validate_component_type<'b>(
        &self,
        map: &'b Map<String, Value>,
        id_label: &str,
        errors: &mut Vec<ValidationError>,
    ) -> Option<&'b str> {
        let Some(component_type) = map
            .get("component")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            errors.push(self.err(
                "/component",
                format!("Cannot create component {id_label} without a type."),
            ));
            return None;
        };
        if !is_uax31_identifier(component_type) {
            errors.push(self.err(
                "/component",
                format!("Component type '{component_type}' must be a valid UAX #31 identifier"),
            ));
            return None;
        }
        if component_type == "Surface" {
            errors.push(self.err(
                "/component",
                format!("Component '{id_label}' cannot use reserved component type 'Surface'."),
            ));
            return None;
        }
        Some(component_type)
    }

    fn split_envelope<'b>(
        &self,
        map: &'b Map<String, Value>,
        schema_info: &ComponentSchemaInfo,
        component_type: &str,
        id_label: &str,
        errors: &mut Vec<ValidationError>,
    ) -> (Map<String, Value>, Vec<ExtractedMixin<'b>>) {
        let mut body = Map::new();
        for (key, value) in map {
            if key == "id" && !schema_info.declares_id {
                continue;
            }
            if matches!(
                key.as_str(),
                "@metadata" | "@catalogId" | "@accessibility" | "@checks"
            ) {
                continue;
            }
            if key.starts_with('@') && !key.starts_with("@@") {
                let escaped = escape_json_pointer(key);
                errors.push(self.err(
                    format!("/{escaped}"),
                    format!(
                        "Validation failed for component '{component_type}' ({id_label}): Unrecognized directive key '{key}'."
                    ),
                ));
                continue;
            }
            body.insert(key.clone(), value.clone());
        }

        let mixin_pairs = [
            ("metadata", "@metadata"),
            ("catalogId", "@catalogId"),
            ("accessibility", "@accessibility"),
            ("checks", "@checks"),
        ];
        let mut mixins = Vec::new();
        for (bare, at) in mixin_pairs {
            let has_at = map.get(at);
            let has_bare = map.get(bare);
            let custom = schema_info.custom_keys.contains(bare);
            if has_at.is_some() && has_bare.is_some() && !custom {
                errors.push(self.err(
                    format!("/{at}"),
                    format!(
                        "Component '{id_label}' cannot specify both '{at}' and legacy '{bare}'."
                    ),
                ));
                body.remove(bare);
            }
            if let Some(value) = has_at {
                mixins.push(ExtractedMixin {
                    kind: bare,
                    wire_key: at,
                    value,
                });
            } else if let Some(value) = has_bare {
                if !custom && (bare != "checks" || schema_info.checkable) {
                    body.remove(bare);
                    mixins.push(ExtractedMixin {
                        kind: bare,
                        wire_key: bare,
                        value,
                    });
                }
            }
        }
        (body, mixins)
    }

    fn validate_mixins(
        &self,
        mixins: &[ExtractedMixin<'_>],
        checkable: bool,
        formatter: &SchemaDiagnosticFormatter<'_>,
        errors: &mut Vec<ValidationError>,
    ) {
        let component_type = formatter.component_type;
        let id_label = formatter.id_label;
        for mixin in mixins {
            let wire_key = mixin.wire_key;
            let value = mixin.value;
            match mixin.kind {
                "metadata" => {
                    self.validate_metadata(wire_key, value, formatter, errors);
                }
                "catalogId" => {
                    if !value.is_string() {
                        errors.push(self.err(
                            format!("/{wire_key}"),
                            format!("Component '{id_label}' has a non-string '{wire_key}'."),
                        ));
                    }
                }
                "accessibility" => {
                    let schema = json!({
                        "$schema": "https://json-schema.org/draft/2020-12/schema",
                        "$id": format!("{}__accessibility.json", self.registry.base_uri()),
                        "$ref": "common_types.json#/$defs/AccessibilityAttributes"
                    });
                    let root_schema = self
                        .registry
                        .document("common_types.json")
                        .ok()
                        .and_then(|doc| doc.pointer("/$defs/AccessibilityAttributes"))
                        .unwrap_or(&schema);
                    let mut sub_errors = formatter.run(&schema, root_schema, value, None);
                    rebase_errors(&mut sub_errors, &format!("/{wire_key}"));
                    errors.extend(sub_errors);
                }
                "checks" => {
                    if !checkable {
                        errors.push(self.err(
                            format!("/{wire_key}"),
                            format!(
                                "Component '{component_type}' ({id_label}) is not checkable and does not accept '{wire_key}'."
                            ),
                        ));
                    } else {
                        let schema = json!({
                            "$schema": "https://json-schema.org/draft/2020-12/schema",
                            "$id": format!("{}__checks.json", self.registry.base_uri()),
                            "type": "array",
                            "items": { "$ref": "common_types.json#/$defs/CheckRule" }
                        });
                        let mut sub_errors = formatter.run(&schema, &schema, value, None);
                        rebase_errors(&mut sub_errors, &format!("/{wire_key}"));
                        errors.extend(sub_errors);
                    }
                }
                _ => {}
            }
        }
    }

    fn validate_metadata(
        &self,
        wire_key: &str,
        value: &Value,
        formatter: &SchemaDiagnosticFormatter<'_>,
        errors: &mut Vec<ValidationError>,
    ) {
        let prefix = format!(
            "Validation failed for component '{}' ({})",
            formatter.component_type, formatter.id_label
        );
        let Some(meta_map) = value.as_object() else {
            errors.push(self.err(
                format!("/{wire_key}"),
                format!("{prefix}: Invalid {wire_key}: expected an object."),
            ));
            return;
        };
        for key in meta_map.keys() {
            if key != "extensions" {
                let escaped = escape_json_pointer(key);
                errors.push(self.err(
                    format!("/{wire_key}/{escaped}"),
                    format!(
                        "{prefix}: Unexpected property '{key}' in {wire_key}; only 'extensions' is allowed."
                    ),
                ));
            }
        }
        let Some(extensions) = meta_map.get("extensions") else {
            return;
        };
        let Some(ext_map) = extensions.as_object() else {
            errors.push(self.err(
                format!("/{wire_key}/extensions"),
                format!("{prefix}: Invalid {wire_key}.extensions: expected an object."),
            ));
            return;
        };
        for ext_key in ext_map.keys() {
            if !is_uax31_identifier(ext_key) {
                let escaped = escape_json_pointer(ext_key);
                errors.push(self.err(
                    format!("/{wire_key}/extensions/{escaped}"),
                    format!(
                        "{prefix}: Invalid UAX #31 extension identifier: '{ext_key}'. Keys MUST be Unicode identifiers (UAX #31)."
                    ),
                ));
            }
        }
    }

    fn err(&self, path: impl Into<String>, message: impl Into<String>) -> ValidationError {
        ValidationError {
            code: "VALIDATION_FAILED".to_string(),
            surface_id: self.surface_id.to_string(),
            path: path.into(),
            message: message.into(),
        }
    }
}
