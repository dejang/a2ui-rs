use std::collections::HashSet;
use std::fmt::Write as _;

use jsonschema::error::{TypeKind, ValidationErrorKind};
use jsonschema::primitive_type::PrimitiveType;
use serde_json::Value;

use crate::ValidationError;

use super::documents::CompiledValidator;
use super::{escape_json_pointer, StableSchemaRegistry};

pub(super) struct BodyPropertyFilter<'a> {
    pub(super) known_properties: &'a HashSet<String>,
    pub(super) allows_additional: bool,
}

pub(super) struct SchemaDiagnosticFormatter<'a> {
    registry: &'a StableSchemaRegistry,
    surface_id: &'a str,
    pub(super) component_type: &'a str,
    pub(super) id_label: &'a str,
}

impl<'a> SchemaDiagnosticFormatter<'a> {
    pub(super) fn new(
        registry: &'a StableSchemaRegistry,
        surface_id: &'a str,
        component_type: &'a str,
        id_label: &'a str,
    ) -> Self {
        Self {
            registry,
            surface_id,
            component_type,
            id_label,
        }
    }

    pub(super) fn run(
        &self,
        compiled: &CompiledValidator,
        root_schema: &Value,
        instance: &Value,
        body_filter: Option<BodyPropertyFilter<'_>>,
    ) -> Vec<ValidationError> {
        let validator = match compiled {
            Ok(validator) => validator,
            Err(compile_errors) => {
                let mut compile_errors = compile_errors.clone();
                for error in &mut compile_errors {
                    error.surface_id = self.surface_id.to_string();
                }
                return compile_errors;
            }
        };
        let raw_errors: Vec<_> = validator.iter_errors(instance).collect();
        let has_other_error = raw_errors.iter().any(|error| {
            !(error.instance_path.as_str().is_empty()
                && matches!(
                    error.kind,
                    ValidationErrorKind::UnevaluatedProperties { .. }
                ))
        });

        let mut formatted = Vec::with_capacity(raw_errors.len());
        let mut key_buf = String::new();
        for error in raw_errors {
            let base_path = error.instance_path.to_string();
            if let Some(filter) = &body_filter {
                if base_path.is_empty() && has_other_error {
                    if let ValidationErrorKind::UnevaluatedProperties { unexpected } = &error.kind {
                        if filter.allows_additional {
                            continue;
                        }
                        key_buf.clear();
                        for key in unexpected {
                            if !filter.known_properties.contains(key.as_str()) {
                                if !key_buf.is_empty() {
                                    key_buf.push_str(", ");
                                }
                                let _ = write!(key_buf, "'{key}'");
                            }
                        }
                        if key_buf.is_empty() {
                            continue;
                        }
                        formatted.push(self.make_error(
                            base_path,
                            format!(
                                "{}: Unrecognized key(s) in object: {key_buf}",
                                self.prefix()
                            ),
                        ));
                        continue;
                    }
                }
            }
            formatted.push(self.format_error(&error, root_schema, &mut key_buf));
        }
        formatted
    }

    fn format_error(
        &self,
        error: &jsonschema::ValidationError<'_>,
        root_schema: &Value,
        buf: &mut String,
    ) -> ValidationError {
        let base_path = error.instance_path.to_string();
        let prefix = self.prefix();
        if matches!(
            error.kind,
            ValidationErrorKind::OneOfNotValid
                | ValidationErrorKind::OneOfMultipleValid
                | ValidationErrorKind::AnyOf
        ) {
            let trimmed = base_path.trim_start_matches('/');
            let field_prefix = if trimmed.is_empty() {
                String::new()
            } else {
                let segment = trimmed
                    .rsplit('/')
                    .next()
                    .unwrap_or(trimmed)
                    .replace("~1", "/")
                    .replace("~0", "~");
                format!("'{segment}': ")
            };
            let actual = PrimitiveType::from(error.instance.as_ref());
            let multiple = matches!(error.kind, ValidationErrorKind::OneOfMultipleValid);
            let detail = self
                .describe_union(root_schema, &base_path, actual, multiple)
                .unwrap_or_else(|| error.to_string());
            return self.make_error(base_path, format!("{prefix}: {field_prefix}{detail}"));
        }
        format_schema_error(error, self.surface_id, Some(&prefix), buf)
    }

    fn describe_union(
        &self,
        root_schema: &Value,
        instance_path: &str,
        actual: PrimitiveType,
        multiple: bool,
    ) -> Option<String> {
        let common_types = self.registry.document("common_types.json").ok();
        let catalog = self.registry.catalog();
        let (mut current, mut type_name) = resolve_ref(root_schema, catalog, common_types);
        if !instance_path.is_empty() && instance_path != "/" {
            for raw_segment in instance_path.trim_start_matches('/').split('/') {
                let segment = raw_segment.replace("~1", "/").replace("~0", "~");
                let next = find_child_schema(current, &segment, catalog, common_types)?;
                let (resolved, resolved_name) = resolve_ref(next, catalog, common_types);
                current = resolved;
                type_name = resolved_name;
            }
        }
        let (union_branches, resolved_name) =
            find_union_branches(current, type_name, catalog, common_types)?;
        let label = resolved_name.as_deref().unwrap_or("union");
        if multiple {
            return Some(format!(
                "Value of type {actual} matched multiple {label} options"
            ));
        }

        let mut summary = String::new();
        for branch in union_branches {
            let (resolved, name) = resolve_ref(branch, catalog, common_types);
            let piece = if let Some(enum_vals) = resolved.get("enum").and_then(Value::as_array) {
                if enum_vals.len() <= 6 {
                    let mut opts = String::new();
                    for val in enum_vals {
                        if !opts.is_empty() {
                            opts.push_str(" | ");
                        }
                        let _ = write!(opts, "{val}");
                    }
                    Some(format!("enum ({opts})"))
                } else {
                    Some(format!("string enum ({} options)", enum_vals.len()))
                }
            } else if let Some(format) = resolved.get("format").and_then(Value::as_str) {
                Some(format!("format '{format}'"))
            } else {
                match resolved.get("type").and_then(Value::as_str) {
                    Some("array") => {
                        let item_type = resolved
                            .get("items")
                            .map(|items| resolve_ref(items, catalog, common_types).0)
                            .and_then(|items| items.get("type"))
                            .and_then(Value::as_str);
                        match item_type {
                            Some(ty) => Some(format!("array of {ty}")),
                            None => Some("array".to_string()),
                        }
                    }
                    Some("object") => {
                        let mut req_buf = String::new();
                        if let Some(required) = resolved.get("required").and_then(Value::as_array) {
                            for req in required.iter().filter_map(Value::as_str) {
                                if !req_buf.is_empty() {
                                    req_buf.push_str(", ");
                                }
                                let _ = write!(req_buf, "'{req}'");
                            }
                        }
                        if req_buf.is_empty() {
                            Some("object".to_string())
                        } else {
                            Some(format!("object requiring {req_buf}"))
                        }
                    }
                    Some(ty) => Some(ty.to_string()),
                    None => name,
                }
            };
            if let Some(piece) = piece {
                if !summary.is_empty() {
                    summary.push_str(", or ");
                }
                summary.push_str(&piece);
            }
        }
        if summary.is_empty() {
            return None;
        }
        Some(format!(
            "Value of type {actual} does not match any allowed {label} option: {summary}"
        ))
    }

    fn prefix(&self) -> String {
        format!(
            "Validation failed for component '{}' ({})",
            self.component_type, self.id_label
        )
    }

    fn make_error(&self, path: String, message: String) -> ValidationError {
        ValidationError {
            code: "VALIDATION_FAILED".to_string(),
            surface_id: self.surface_id.to_string(),
            path,
            message,
            function_call_id: None,
        }
    }
}

pub(super) fn run_formatted(
    compiled: &CompiledValidator,
    instance: &Value,
    surface_id: &str,
) -> Result<(), Vec<ValidationError>> {
    let validator = match compiled {
        Ok(validator) => validator,
        Err(compile_errors) => {
            let mut compile_errors = compile_errors.clone();
            for error in &mut compile_errors {
                error.surface_id = surface_id.to_string();
            }
            return Err(compile_errors);
        }
    };
    let mut buf = String::new();
    let errors: Vec<ValidationError> = validator
        .iter_errors(instance)
        .map(|error| format_schema_error(&error, surface_id, None, &mut buf))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

pub(super) fn format_schema_error(
    error: &jsonschema::ValidationError<'_>,
    surface_id: &str,
    prefix: Option<&str>,
    buf: &mut String,
) -> ValidationError {
    let base_path = error.instance_path.to_string();
    let trimmed = base_path.trim_start_matches('/');
    let field_prefix = if trimmed.is_empty() {
        String::new()
    } else {
        let segment = trimmed
            .rsplit('/')
            .next()
            .unwrap_or(trimmed)
            .replace("~1", "/")
            .replace("~0", "~");
        format!("'{segment}': ")
    };
    let make = |path: String, detail: String| ValidationError {
        code: "VALIDATION_FAILED".to_string(),
        surface_id: surface_id.to_string(),
        path,
        message: match prefix {
            Some(prefix) => format!("{prefix}: {detail}"),
            None => detail,
        },
        function_call_id: None,
    };

    match &error.kind {
        ValidationErrorKind::Required { property } => {
            let missing = property
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| property.to_string());
            let escaped = escape_json_pointer(&missing);
            let path = if base_path.is_empty() || base_path == "/" {
                format!("/{escaped}")
            } else {
                format!("{base_path}/{escaped}")
            };
            make(path, format!("Missing required property '{missing}'"))
        }
        ValidationErrorKind::UnevaluatedProperties { unexpected }
        | ValidationErrorKind::AdditionalProperties { unexpected } => {
            buf.clear();
            for key in unexpected {
                if !buf.is_empty() {
                    buf.push_str(", ");
                }
                let _ = write!(buf, "'{key}'");
            }
            let path = if unexpected.len() == 1 {
                let escaped = escape_json_pointer(&unexpected[0]);
                if base_path.is_empty() || base_path == "/" {
                    format!("/{escaped}")
                } else {
                    format!("{base_path}/{escaped}")
                }
            } else {
                base_path
            };
            make(path, format!("Unrecognized key(s) in object: {buf}"))
        }
        ValidationErrorKind::Enum { options } => {
            buf.clear();
            if let Some(items) = options.as_array() {
                for item in items {
                    if !buf.is_empty() {
                        buf.push_str(" | ");
                    }
                    let _ = write!(buf, "{item}");
                }
            } else {
                let _ = write!(buf, "{options}");
            }
            make(
                base_path,
                format!(
                    "{field_prefix}Invalid enum value {}. Expected {buf}",
                    error.instance
                ),
            )
        }
        ValidationErrorKind::Type { kind } => {
            buf.clear();
            match kind {
                TypeKind::Single(ty) => {
                    let _ = write!(buf, "{ty}");
                }
                TypeKind::Multiple(types) => {
                    for ty in *types {
                        if !buf.is_empty() {
                            buf.push_str(" | ");
                        }
                        let _ = write!(buf, "{ty}");
                    }
                }
            }
            let actual = PrimitiveType::from(error.instance.as_ref());
            make(
                base_path,
                format!("{field_prefix}Expected {buf}, received {actual}"),
            )
        }
        ValidationErrorKind::Constant { expected_value } => make(
            base_path,
            format!(
                "{field_prefix}Expected constant {expected_value}, received {}",
                error.instance
            ),
        ),
        _ => make(base_path, format!("{field_prefix}{error}")),
    }
}

fn resolve_ref<'a>(
    schema: &'a Value,
    catalog: &'a Value,
    common_types: Option<&'a Value>,
) -> (&'a Value, Option<String>) {
    let mut current = schema;
    let mut name = None;
    for _ in 0..8 {
        let Some(reference) = current.get("$ref").and_then(Value::as_str) else {
            break;
        };
        if let Some(def) = reference
            .strip_prefix("common_types.json#/$defs/")
            .or_else(|| {
                reference
                    .strip_prefix("https://a2ui.org/specification/v1_0/common_types.json#/$defs/")
            })
        {
            if let Some(target) = common_types.and_then(|doc| doc.pointer(&format!("/$defs/{def}")))
            {
                name = Some(def.to_string());
                current = target;
                continue;
            }
        }
        if let Some(def) = reference.strip_prefix("#/$defs/") {
            if let Some(target) = catalog.pointer(&format!("/$defs/{def}")) {
                name = Some(def.to_string());
                current = target;
                continue;
            }
            if let Some(target) = common_types.and_then(|doc| doc.pointer(&format!("/$defs/{def}")))
            {
                name = Some(def.to_string());
                current = target;
                continue;
            }
        }
        break;
    }
    (current, name)
}

fn find_child_schema<'a>(
    schema: &'a Value,
    segment: &str,
    catalog: &'a Value,
    common_types: Option<&'a Value>,
) -> Option<&'a Value> {
    let (resolved, _) = resolve_ref(schema, catalog, common_types);
    if !segment.is_empty() && segment.chars().all(|ch| ch.is_ascii_digit()) {
        if let Some(items) = resolved.get("items") {
            return Some(items);
        }
    }
    if let Some(prop) = resolved
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|props| props.get(segment))
    {
        return Some(prop);
    }
    if let Some(branches) = resolved.get("allOf").and_then(Value::as_array) {
        for branch in branches {
            if let Some(found) = find_child_schema(branch, segment, catalog, common_types) {
                return Some(found);
            }
        }
    }
    resolved
        .get("additionalProperties")
        .filter(|value| value.is_object())
}

fn find_union_branches<'a>(
    schema: &'a Value,
    name: Option<String>,
    catalog: &'a Value,
    common_types: Option<&'a Value>,
) -> Option<(&'a [Value], Option<String>)> {
    if let Some(branches) = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
    {
        return Some((branches.as_slice(), name));
    }
    if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
        for branch in all_of {
            let (resolved, branch_name) = resolve_ref(branch, catalog, common_types);
            if let Some(found) = find_union_branches(
                resolved,
                branch_name.or_else(|| name.clone()),
                catalog,
                common_types,
            ) {
                return Some(found);
            }
        }
    }
    None
}
