use std::collections::HashMap;

use serde_json::{json, Map, Value};

use super::super::ast::*;
use super::super::catalog::PropertyKind;
use super::super::error::ExpressError;
use super::super::macros::{TemplateComponent, TemplateValue, TransformOp};
use super::surface::SurfaceCompiler;

pub(super) struct MacroExpander<'a, 'b> {
    compiler: &'b mut SurfaceCompiler<'a>,
}

impl<'a, 'b> MacroExpander<'a, 'b> {
    pub(super) fn new(compiler: &'b mut SurfaceCompiler<'a>) -> Self {
        Self { compiler }
    }

    pub(super) fn passthrough(
        &mut self,
        call: &CallExpr,
        id: String,
    ) -> Result<String, ExpressError> {
        let index = self.compiler.begin_component(&id, &call.name, None)?;
        let mut field_count = 2usize;
        for arg in &call.args {
            match arg {
                Arg::Named(name, expr) if name != "catalogId" => {
                    let value = self.compiler.resolve_value(expr)?;
                    self.compiler
                        .insert_component_field(index, name.clone(), value);
                    field_count += 1;
                }
                Arg::Positional(expr) => {
                    let value = self.compiler.resolve_value(expr)?;
                    let key = format!("arg{field_count}");
                    self.compiler.insert_component_field(index, key, value);
                    field_count += 1;
                }
                _ => {}
            }
        }
        Ok(id)
    }

    pub(super) fn expand(&mut self, call: &CallExpr, id: String) -> Result<String, ExpressError> {
        let registry = self
            .compiler
            .macros()
            .ok_or_else(|| ExpressError::validation(format!("unknown macro {}", call.name)))?;
        let definition = registry
            .get(&call.name)
            .ok_or_else(|| ExpressError::validation(format!("unknown macro {}", call.name)))?;

        let mut values = HashMap::new();
        let mut positional = 0usize;
        for arg in &call.args {
            match arg {
                Arg::Named(name, expr) => {
                    values.insert(name.clone(), self.compiler.resolve_value(expr)?);
                }
                Arg::Positional(expr) => {
                    let param = definition.params.get(positional).ok_or_else(|| {
                        ExpressError::validation(format!(
                            "too many arguments for macro {}",
                            definition.name
                        ))
                        .with_signature(definition.signature())
                    })?;
                    positional += 1;
                    values.insert(param.name.clone(), self.compiler.resolve_value(expr)?);
                }
                Arg::Skipped => positional += 1,
            }
        }
        for param in &definition.params {
            if param.required && !values.contains_key(&param.name) {
                return Err(ExpressError::validation(format!(
                    "macro {} is missing required argument {:?}",
                    definition.name, param.name
                ))
                .with_signature(definition.signature()));
            }
            if !values.contains_key(&param.name) {
                if let Some(default) = &param.default {
                    values.insert(param.name.clone(), default.clone());
                }
            }
            if let Some(value) = values.get(&param.name) {
                param.validate_value(value).map_err(|message| {
                    ExpressError::validation(message).with_signature(definition.signature())
                })?;
            }
        }
        if let Some(catalog_id) = &definition.catalog_id {
            if self.compiler.catalogs().catalog(catalog_id).is_none() {
                return Err(ExpressError::validation(format!(
                    "macro {} is scoped to inactive catalog {catalog_id:?}",
                    definition.name
                )));
            }
        }

        self.expand_template_component(
            &definition.template,
            &id,
            &values,
            definition.catalog_id.as_deref(),
        )
    }

    fn expand_template_component(
        &mut self,
        template: &TemplateComponent,
        id: &str,
        values: &HashMap<String, Value>,
        catalog_id: Option<&str>,
    ) -> Result<String, ExpressError> {
        let definition = self
            .compiler
            .catalogs()
            .component(&template.component, catalog_id)
            .map_err(|error| {
                ExpressError::validation(format!(
                    "macro expands to unknown component {:?}",
                    template.component
                ))
                .with_signature(error.message)
            })?;

        let index =
            self.compiler
                .begin_component(id, &template.component, Some(&definition.catalog_id))?;

        for (name, value) in &template.args {
            let property = definition.property(name).ok_or_else(|| {
                ExpressError::validation(format!(
                    "macro template component {} has no property {name:?}",
                    template.component
                ))
            })?;
            let resolved = self.expand_template_value(
                value,
                TemplateValueContext {
                    parent_id: id,
                    property: name,
                    kind: property.kind,
                    params: values,
                    index: None,
                    catalog_id,
                },
            )?;
            self.compiler
                .insert_component_field(index, name.clone(), resolved);
        }

        Ok(id.to_string())
    }

    fn expand_template_value(
        &mut self,
        value: &TemplateValue,
        ctx: TemplateValueContext<'_>,
    ) -> Result<Value, ExpressError> {
        match value {
            TemplateValue::Param(name) => ctx.params.get(name).cloned().ok_or_else(|| {
                ExpressError::validation(format!("macro parameter {name:?} has no value"))
            }),
            TemplateValue::Literal(value) => match value {
                Value::String(text) => Ok(Value::String(ctx.interpolate(text)?)),
                other => Ok(other.clone()),
            },
            TemplateValue::Transform { source, op } => {
                let value = self.expand_template_value(
                    source,
                    TemplateValueContext {
                        kind: PropertyKind::Value,
                        index: None,
                        ..ctx
                    },
                )?;
                let text = match value {
                    Value::String(text) => text,
                    Value::Number(number) => number.to_string(),
                    Value::Bool(boolean) => boolean.to_string(),
                    _ => {
                        return Err(ExpressError::validation(
                            "macro transform requires a string, number, or boolean value",
                        ))
                    }
                };
                let transformed = match op {
                    TransformOp::Upper => text.to_uppercase(),
                    TransformOp::Lower => text.to_lowercase(),
                    TransformOp::Trim => text.trim().to_string(),
                    TransformOp::ToString => text,
                };
                Ok(Value::String(transformed))
            }
            TemplateValue::Path(path) => Ok(json!({"@path": path})),
            TemplateValue::List(items) => {
                let mut values = Vec::with_capacity(items.len());
                let item_kind = if ctx.kind == PropertyKind::ChildList {
                    PropertyKind::Child
                } else {
                    PropertyKind::Value
                };
                for (item_index, item) in items.iter().enumerate() {
                    values.push(self.expand_template_value(
                        item,
                        TemplateValueContext {
                            kind: item_kind,
                            index: Some(item_index),
                            ..ctx
                        },
                    )?);
                }
                Ok(Value::Array(values))
            }
            TemplateValue::Map(entries) => {
                let mut map = Map::new();
                for (key, item) in entries {
                    map.insert(
                        key.clone(),
                        self.expand_template_value(
                            item,
                            TemplateValueContext {
                                kind: PropertyKind::Value,
                                index: None,
                                ..ctx
                            },
                        )?,
                    );
                }
                Ok(Value::Object(map))
            }
            TemplateValue::Component(template) => {
                let child_id = match ctx.index {
                    Some(index) => format!("{}_{}_{}", ctx.parent_id, ctx.property, index),
                    None => format!("{}_{}", ctx.parent_id, ctx.property),
                };
                self.expand_template_component(template, &child_id, ctx.params, ctx.catalog_id)?;
                match ctx.kind {
                    PropertyKind::ChildList => Ok(Value::Array(vec![Value::String(child_id)])),
                    _ => Ok(Value::String(child_id)),
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct TemplateValueContext<'a> {
    parent_id: &'a str,
    property: &'a str,
    kind: PropertyKind,
    params: &'a HashMap<String, Value>,
    index: Option<usize>,
    catalog_id: Option<&'a str>,
}

impl TemplateValueContext<'_> {
    fn interpolate(&self, text: &str) -> Result<String, ExpressError> {
        let mut output = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            output.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find('}') else {
                return Err(ExpressError::validation(
                    "unterminated ${...} in macro template",
                ));
            };
            let name = &after[..end];
            let value = self.params.get(name).ok_or_else(|| {
                ExpressError::validation(format!(
                    "macro template refers to unknown parameter {name:?}"
                ))
            })?;
            match value {
                Value::String(text) => output.push_str(text),
                Value::Number(number) => output.push_str(&number.to_string()),
                Value::Bool(boolean) => output.push_str(&boolean.to_string()),
                Value::Null => output.push_str("null"),
                _ => {
                    return Err(ExpressError::validation(format!(
                        "macro parameter {name:?} is not a string, number, or boolean"
                    )))
                }
            }
            rest = &after[end + 1..];
        }
        output.push_str(rest);
        Ok(output)
    }
}
