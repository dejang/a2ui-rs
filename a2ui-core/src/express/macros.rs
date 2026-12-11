//! Server-side macro registry.
//!
//! Macros are an inference-side convention, not wire protocol: they are shown
//! to the model in the prompt, expanded on the server, and replaced by ordinary
//! catalog components before anything is sent to the renderer.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::catalog::{format_signature, SignatureParam};
use super::error::ExpressError;

/// A scalar parameter type a macro accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MacroParamType {
    String,
    Number,
    Boolean,
    Any,
}

impl MacroParamType {
    fn json_schema(self) -> Value {
        match self {
            MacroParamType::String => json!({"type": "string"}),
            MacroParamType::Number => json!({"type": "number"}),
            MacroParamType::Boolean => json!({"type": "boolean"}),
            MacroParamType::Any => json!({}),
        }
    }
}

/// One macro parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct MacroParam {
    pub name: String,
    pub ty: MacroParamType,
    pub required: bool,
    pub description: Option<String>,
    pub default: Option<Value>,
}

impl MacroParam {
    pub fn required(name: impl Into<String>, ty: MacroParamType) -> Self {
        Self {
            name: name.into(),
            ty,
            required: true,
            description: None,
            default: None,
        }
    }

    pub fn optional(name: impl Into<String>, ty: MacroParamType) -> Self {
        Self {
            name: name.into(),
            ty,
            required: false,
            description: None,
            default: None,
        }
    }

    pub fn described(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn with_default(mut self, value: Value) -> Self {
        self.default = Some(value);
        self
    }

    pub(crate) fn validate_value(&self, value: &Value) -> Result<(), String> {
        if value.is_object() && (value.get("@path").is_some() || value.get("@call").is_some()) {
            return Ok(());
        }
        let ok = match self.ty {
            MacroParamType::String => value.is_string(),
            MacroParamType::Number => value.is_number(),
            MacroParamType::Boolean => value.is_boolean(),
            MacroParamType::Any => true,
        };
        if ok {
            Ok(())
        } else {
            Err(format!(
                "macro argument {:?} expects {:?}",
                self.name, self.ty
            ))
        }
    }
}

impl SignatureParam for MacroParam {
    fn param_name(&self) -> &str {
        &self.name
    }

    fn is_required(&self) -> bool {
        self.required
    }
}

/// A component in a macro template.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateComponent {
    pub component: String,
    pub args: Vec<(String, TemplateValue)>,
}

impl TemplateComponent {
    pub fn new(component: impl Into<String>) -> Self {
        Self {
            component: component.into(),
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, name: impl Into<String>, value: TemplateValue) -> Self {
        self.args.push((name.into(), value));
        self
    }
}

/// A value inside a macro template.
#[derive(Debug, Clone, PartialEq)]
pub enum TemplateValue {
    Param(String),
    Literal(Value),
    Path(String),
    List(Vec<TemplateValue>),
    Map(Vec<(String, TemplateValue)>),
    Component(Box<TemplateComponent>),
    /// An imperative string transform applied to a template value.
    Transform {
        source: Box<TemplateValue>,
        op: TransformOp,
    },
}

/// Imperative string transforms available in macro templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformOp {
    Upper,
    Lower,
    Trim,
    ToString,
}

impl TemplateValue {
    pub fn param(name: impl Into<String>) -> Self {
        Self::Param(name.into())
    }

    pub fn path(path: impl Into<String>) -> Self {
        Self::Path(path.into())
    }

    pub fn component(component: TemplateComponent) -> Self {
        Self::Component(Box::new(component))
    }

    pub fn transform(source: TemplateValue, op: TransformOp) -> Self {
        Self::Transform {
            source: Box::new(source),
            op,
        }
    }
}

/// A macro definition.
#[derive(Debug, Clone, PartialEq)]
pub struct MacroDef {
    pub name: String,
    pub description: Option<String>,
    pub params: Vec<MacroParam>,
    pub template: TemplateComponent,
    /// Optional catalog scope for multi-catalog sessions.
    pub catalog_id: Option<String>,
}

impl MacroDef {
    pub fn new(name: impl Into<String>, template: TemplateComponent) -> Self {
        Self {
            name: name.into(),
            description: None,
            params: Vec::new(),
            template,
            catalog_id: None,
        }
    }

    pub fn described(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn param(mut self, param: MacroParam) -> Self {
        self.params.push(param);
        self
    }

    pub fn catalog_id(mut self, catalog_id: impl Into<String>) -> Self {
        self.catalog_id = Some(catalog_id.into());
        self
    }

    pub fn signature(&self) -> String {
        format_signature(&self.name, &self.params)
    }
}

/// A caller-owned registry of macros.
#[derive(Debug, Clone, Default)]
pub struct MacroRegistry {
    macros: HashMap<String, MacroDef>,
}

/// One component produced by expanding a macro.
#[derive(Debug, Clone)]
pub struct ExpandedComponent {
    pub value: Value,
}

impl MacroRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, definition: MacroDef) -> Result<(), ExpressError> {
        if self.macros.contains_key(&definition.name) {
            return Err(ExpressError::validation(format!(
                "duplicate macro name {:?}",
                definition.name
            )));
        }
        self.macros.insert(definition.name.clone(), definition);
        Ok(())
    }

    pub fn with(mut self, definition: MacroDef) -> Result<Self, ExpressError> {
        self.register(definition)?;
        Ok(self)
    }

    pub fn get(&self, name: &str) -> Option<&MacroDef> {
        self.macros.get(name)
    }

    pub fn has_macro(&self, name: &str) -> bool {
        self.macros.contains_key(name)
    }

    pub fn definitions(&self) -> Vec<&MacroDef> {
        let mut definitions: Vec<&MacroDef> = self.macros.values().collect();
        definitions.sort_by(|a, b| a.name.cmp(&b.name));
        definitions
    }

    /// Add macro signatures to a catalog document so the prompt can describe
    /// them. The renderer never receives this catalog.
    pub fn inference_catalog(&self, base: &Value) -> Result<Value, ExpressError> {
        let mut catalog = base.clone();
        let object = catalog
            .as_object_mut()
            .ok_or_else(|| ExpressError::validation("catalog must be a JSON object"))?;
        let components = object
            .entry("components")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| ExpressError::validation("catalog components must be an object"))?;

        for definition in self.definitions() {
            if components.contains_key(&definition.name) {
                return Err(ExpressError::validation(format!(
                    "macro {:?} collides with a catalog component",
                    definition.name
                )));
            }
            let mut properties = serde_json::Map::new();
            properties.insert("component".to_string(), json!({"const": definition.name}));
            let mut required = vec!["component".to_string()];
            for param in &definition.params {
                properties.insert(param.name.clone(), param.ty.json_schema());
                if param.required {
                    required.push(param.name.clone());
                }
            }
            components.insert(
                definition.name.clone(),
                json!({
                    "type": "object",
                    "description": definition.description.clone().unwrap_or_default(),
                    "properties": Value::Object(properties),
                    "required": required
                }),
            );
        }
        if let Some(defs) = object.get_mut("$defs").and_then(Value::as_object_mut) {
            if let Some(any_component) = defs.get_mut("anyComponent") {
                if let Some(one_of) = any_component.get_mut("oneOf").and_then(Value::as_array_mut) {
                    for definition in self.definitions() {
                        one_of.push(json!({"$ref": format!("#/components/{}", definition.name)}));
                    }
                }
            }
        }
        Ok(catalog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inference_catalog_adds_macro_signatures() {
        let macro_def = MacroDef::new(
            "FlightCard",
            TemplateComponent::new("Card").arg(
                "child",
                TemplateValue::component(TemplateComponent::new("Column").arg(
                    "children",
                    TemplateValue::List(vec![
                            TemplateValue::component(
                                TemplateComponent::new("Text").arg(
                                    "text",
                                    TemplateValue::Literal(json!("# OS 87")),
                                ),
                            ),
                            TemplateValue::component(
                                TemplateComponent::new("Text").arg(
                                    "text",
                                    TemplateValue::param("status"),
                                ),
                            ),
                        ]),
                )),
            ),
        )
        .param(MacroParam::required("status", MacroParamType::String));
        let registry = MacroRegistry::new().with(macro_def).unwrap();
        let catalog = registry
            .inference_catalog(&json!({"catalogId": "c", "protocolVersion": "1.0"}))
            .unwrap();
        assert!(catalog.pointer("/components/FlightCard").is_some());
        assert_eq!(registry.definitions()[0].signature(), "FlightCard(status)");
    }
}
