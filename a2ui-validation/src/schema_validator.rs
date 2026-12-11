use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// A structured validation error matching the A2UI `VALIDATION_FAILED` format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationError {
    /// Error code — typically `"VALIDATION_FAILED"`.
    pub code: String,

    /// The ID of the surface where the error occurred.
    #[serde(rename = "surfaceId")]
    pub surface_id: String,

    /// The JSON pointer to the field that failed validation.
    pub path: String,

    /// A short description of why validation failed.
    pub message: String,

    #[serde(rename = "functionCallId", skip_serializing_if = "Option::is_none")]
    pub function_call_id: Option<String>,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = if self.path.is_empty() {
            "/"
        } else {
            self.path.as_str()
        };
        write!(f, "[{}] {}: {}", self.code, path, self.message)
    }
}

impl std::error::Error for ValidationError {}

/// A reusable JSON Schema validator that holds a compiled schema.
#[derive(Clone)]
pub struct SchemaValidator {
    compiled: Result<Arc<jsonschema::Validator>, String>,
}

impl SchemaValidator {
    /// Create a new validator from a JSON Schema value.
    pub fn new(schema: serde_json::Value) -> Self {
        let compiled = jsonschema::validator_for(&schema)
            .map(Arc::new)
            .map_err(|e| format!("Failed to compile JSON schema: {e}"));
        Self { compiled }
    }

    pub fn compile(schema: &serde_json::Value) -> Result<Self, ValidationError> {
        let validator = jsonschema::validator_for(schema).map_err(|e| ValidationError {
            code: "SCHEMA_COMPILATION_ERROR".to_string(),
            surface_id: String::new(),
            path: "/".to_string(),
            message: format!("Failed to compile JSON schema: {e}"),
            function_call_id: None,
        })?;
        Ok(Self {
            compiled: Ok(Arc::new(validator)),
        })
    }

    /// Validate a JSON value against the compiled schema.
    ///
    /// Returns `Ok(())` if the value is valid, or a list of `ValidationError`s.
    pub fn validate(
        &self,
        instance: &serde_json::Value,
        surface_id: &str,
    ) -> Result<(), Vec<ValidationError>> {
        let validator = match &self.compiled {
            Ok(validator) => validator,
            Err(message) => {
                return Err(vec![ValidationError {
                    code: "SCHEMA_COMPILATION_ERROR".to_string(),
                    surface_id: surface_id.to_string(),
                    path: "/".to_string(),
                    message: message.clone(),
                    function_call_id: None,
                }]);
            }
        };
        validate_compiled(validator, instance, surface_id)
    }
}

/// Validate a JSON value against a JSON Schema.
///
/// This is a standalone function for one-off validation without holding a compiled schema.
///
/// # Arguments
/// * `schema` - The JSON Schema to validate against.
/// * `instance` - The JSON value to validate.
/// * `surface_id` - The surface ID to include in any validation errors.
///
/// # Returns
/// `Ok(())` if valid, or `Err(Vec<ValidationError>)` with all validation failures.
pub fn validate(
    schema: &serde_json::Value,
    instance: &serde_json::Value,
    surface_id: &str,
) -> Result<(), Vec<ValidationError>> {
    let validator = match jsonschema::validator_for(schema) {
        Ok(v) => v,
        Err(e) => {
            return Err(vec![ValidationError {
                code: "SCHEMA_COMPILATION_ERROR".to_string(),
                surface_id: surface_id.to_string(),
                path: "/".to_string(),
                message: format!("Failed to compile JSON schema: {e}"),
                function_call_id: None,
            }]);
        }
    };
    validate_compiled(&validator, instance, surface_id)
}

fn validate_compiled(
    validator: &jsonschema::Validator,
    instance: &serde_json::Value,
    surface_id: &str,
) -> Result<(), Vec<ValidationError>> {
    let validation_errors: Vec<ValidationError> = validator
        .iter_errors(instance)
        .map(|e| {
            let path = format!("{}", e.instance_path);
            ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: surface_id.to_string(),
                path,
                message: e.to_string(),
                function_call_id: None,
            }
        })
        .collect();

    if validation_errors.is_empty() {
        Ok(())
    } else {
        Err(validation_errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_valid_instance() {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" }
            },
            "required": ["name"]
        });
        let instance = json!({ "name": "hello" });
        assert!(validate(&schema, &instance, "test-surface").is_ok());
    }

    #[test]
    fn test_invalid_instance_missing_required() {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" }
            },
            "required": ["name"]
        });
        let instance = json!({});
        let result = validate(&schema, &instance, "test-surface");
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(!errors.is_empty());
        assert_eq!(errors[0].code, "VALIDATION_FAILED");
        assert_eq!(errors[0].surface_id, "test-surface");
    }

    #[test]
    fn test_invalid_instance_wrong_type() {
        let schema = json!({
            "type": "object",
            "properties": {
                "age": { "type": "number" }
            }
        });
        let instance = json!({ "age": "not a number" });
        let result = validate(&schema, &instance, "s1");
        assert!(result.is_err());
    }

    #[test]
    fn test_schema_validator_reuse() {
        let schema = json!({
            "type": "object",
            "properties": {
                "x": { "type": "integer" }
            },
            "required": ["x"]
        });
        let validator = SchemaValidator::new(schema);
        assert!(validator.validate(&json!({"x": 1}), "s1").is_ok());
        assert!(validator.validate(&json!({}), "s1").is_err());
    }

    #[test]
    fn test_draft_2020_12_unevaluated_properties() {
        // v1.0 schemas use JSON Schema draft 2020-12 and `unevaluatedProperties`.
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "version": { "const": "1.0" }
            },
            "required": ["version"],
            "unevaluatedProperties": false
        });

        let valid = json!({"version": "1.0"});
        assert!(validate(&schema, &valid, "s1").is_ok());

        let invalid = json!({"version": "1.0", "unexpected": true});
        assert!(validate(&schema, &invalid, "s1").is_err());
    }

    #[test]
    fn test_validation_error_display_with_path() {
        let err = ValidationError {
            code: "VALIDATION_FAILED".to_string(),
            surface_id: "s1".to_string(),
            path: "/components/6/trigger".to_string(),
            message: "\"submit\" is not valid".to_string(),
            function_call_id: None,
        };
        assert_eq!(
            err.to_string(),
            "[VALIDATION_FAILED] /components/6/trigger: \"submit\" is not valid"
        );
    }

    #[test]
    fn test_validation_error_display_empty_path_defaults_to_root() {
        let err = ValidationError {
            code: "VALIDATION_FAILED".to_string(),
            surface_id: "s1".to_string(),
            path: String::new(),
            message: "\"name\" is a required property".to_string(),
            function_call_id: None,
        };
        assert_eq!(
            err.to_string(),
            "[VALIDATION_FAILED] /: \"name\" is a required property"
        );
    }
}
