use std::fmt;

/// Top-level error type for the a2ui-core library.
#[derive(Debug)]
pub enum A2uiError {
    /// Serialization or deserialization failed.
    Serialization(serde_json::Error),

    /// Message validation failed against the catalog schema.
    Validation(Vec<a2ui_validation::ValidationError>),

    /// Catalog negotiation failed — no compatible catalog found.
    NegotiationFailed(String),

    /// The requested catalog was not found.
    CatalogNotFound(String),

    /// Transport error when sending a message to the client.
    Transport(String),

    /// A generic error for unexpected conditions.
    Other(String),
}

impl fmt::Display for A2uiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Serialization(err) => write!(f, "serialization error: {err}"),
            Self::Validation(errors) => {
                write!(f, "validation failed with {} error(s)", errors.len())?;
                for error in errors {
                    write!(f, "\n  - {error}")?;
                }
                Ok(())
            }
            Self::NegotiationFailed(msg) => write!(f, "catalog negotiation failed: {msg}"),
            Self::CatalogNotFound(msg) => write!(f, "catalog not found: {msg}"),
            Self::Transport(msg) => write!(f, "transport error: {msg}"),
            Self::Other(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for A2uiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Serialization(err) => Some(err),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for A2uiError {
    fn from(err: serde_json::Error) -> Self {
        Self::Serialization(err)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use a2ui_validation::ValidationError;

    use super::A2uiError;

    #[test]
    fn test_validation_error_display_lists_count_and_all_errors() {
        let err = A2uiError::Validation(vec![
            ValidationError {
                code: "VALIDATION_FAILED".to_string(),
                surface_id: "s1".to_string(),
                path: "/components/6/trigger".to_string(),
                message: "\"submit\" is not valid".to_string(),
                function_call_id: None,
            },
            ValidationError {
                code: "SCHEMA_ERROR".to_string(),
                surface_id: "s1".to_string(),
                path: String::new(),
                message: "root object missing required property".to_string(),
                function_call_id: None,
            },
        ]);
        let rendered = err.to_string();
        assert!(rendered.starts_with("validation failed with 2 error(s)"));
        assert!(
            rendered.contains("[VALIDATION_FAILED] /components/6/trigger: \"submit\" is not valid")
        );
        assert!(rendered.contains("[SCHEMA_ERROR] /: root object missing required property"));
    }

    #[test]
    fn test_validation_error_display_empty_list_has_no_bullets() {
        let err = A2uiError::Validation(vec![]);
        assert_eq!(err.to_string(), "validation failed with 0 error(s)");
    }

    #[test]
    fn test_serialization_error_exposes_source() {
        let serde_err = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let err = A2uiError::Serialization(serde_err);
        assert!(err.source().is_some());
    }
}
