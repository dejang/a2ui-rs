use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::super::ast::*;
use super::super::catalog::{CatalogSet, ComponentDef, PropertyDef, PropertyKind};
use super::super::error::ExpressError;
use super::super::macros::MacroRegistry;

pub(super) struct PropertyMatcher<'a> {
    catalogs: &'a CatalogSet,
    macros: Option<&'a MacroRegistry>,
    component_ids: &'a HashMap<String, String>,
}

impl<'a> PropertyMatcher<'a> {
    pub(super) fn new(
        catalogs: &'a CatalogSet,
        macros: Option<&'a MacroRegistry>,
        component_ids: &'a HashMap<String, String>,
    ) -> Self {
        Self {
            catalogs,
            macros,
            component_ids,
        }
    }

    pub(super) fn ensure_signature(
        &self,
        definition: &ComponentDef,
        call: &CallExpr,
    ) -> Result<(), ExpressError> {
        for arg in &call.args {
            if let Arg::Named(name, _) = arg {
                if name == "catalogId" || name == "extensions" {
                    continue;
                }
                if definition.property(name).is_none() {
                    return Err(ExpressError::validation(format!(
                        "component {} has no property {name:?}",
                        definition.name
                    ))
                    .with_signature(definition.signature())
                    .at("", (call.span.start, call.span.end)));
                }
            }
        }
        Ok(())
    }

    pub(super) fn assign_positional(
        &self,
        definition: &ComponentDef,
        start: usize,
        expr: &Expr,
        assigned: &HashSet<String>,
    ) -> Result<(PropertyDef, usize, bool), ExpressError> {
        let mut candidates: Vec<(usize, u8)> = Vec::new();
        let mut index = start;
        while index < definition.properties.len() {
            let property = &definition.properties[index];
            if assigned.contains(&property.name) {
                if self.expr_rank(expr, property).is_some() {
                    return Err(ExpressError::validation(format!(
                        "property {:?} is already supplied",
                        property.name
                    ))
                    .with_signature(definition.signature()));
                }
                index += 1;
                continue;
            }
            if let Some(rank) = self.expr_rank(expr, property) {
                if property.required {
                    return Ok((property.clone(), index + 1, index > start));
                }
                candidates.push((index, rank));
                index += 1;
                continue;
            }
            if property.required {
                return Err(ExpressError::validation(format!(
                    "argument does not match required property {:?}",
                    property.name
                ))
                .with_signature(definition.signature()));
            }
            if property.schema.get("enum").is_some() {
                index += 1;
                continue;
            }
            if candidates.is_empty() {
                return Err(ExpressError::validation(format!(
                    "argument does not match property {:?}",
                    property.name
                ))
                .with_signature(definition.signature()));
            }
            break;
        }

        let best_rank = candidates.iter().map(|(_, rank)| *rank).min();
        let Some(best_rank) = best_rank else {
            return Err(ExpressError::validation(format!(
                "no property in {} accepts this positional argument",
                definition.name
            ))
            .with_signature(definition.signature()));
        };
        let best: Vec<usize> = candidates
            .iter()
            .filter(|(_, rank)| *rank == best_rank)
            .map(|(index, _)| *index)
            .collect();
        match best.as_slice() {
            [chosen] => Ok((
                definition.properties[*chosen].clone(),
                chosen + 1,
                *chosen > start,
            )),
            _ => Err(ExpressError::validation(format!(
                "positional argument is ambiguous for {}; name the property",
                definition.name
            ))
            .with_signature(definition.signature())),
        }
    }

    fn expr_rank(&self, expr: &Expr, property: &PropertyDef) -> Option<u8> {
        let schema_type = property.schema.get("type").and_then(Value::as_str);
        match &expr.kind {
            ExprKind::String(_) => match property.kind {
                PropertyKind::DynamicString => Some(0),
                PropertyKind::Value if schema_type == Some("string") => {
                    Some(if property.schema.get("enum").is_some() {
                        2
                    } else {
                        1
                    })
                }
                _ => None,
            },
            ExprKind::Number(_) => match property.kind {
                PropertyKind::DynamicNumber => Some(0),
                PropertyKind::Value if matches!(schema_type, Some("number" | "integer")) => Some(1),
                _ => None,
            },
            ExprKind::Bool(_) => match property.kind {
                PropertyKind::DynamicBoolean => Some(0),
                PropertyKind::Value if schema_type == Some("boolean") => Some(1),
                _ => None,
            },
            ExprKind::Path(_) => match property.kind {
                PropertyKind::DataBinding => Some(0),
                PropertyKind::DynamicString
                | PropertyKind::DynamicNumber
                | PropertyKind::DynamicBoolean
                | PropertyKind::DynamicStringList => Some(1),
                PropertyKind::Value => Some(2),
                _ => None,
            },
            ExprKind::List(_) => match property.kind {
                PropertyKind::ChildList => Some(0),
                PropertyKind::DynamicStringList => Some(1),
                PropertyKind::Value if schema_type == Some("array") => Some(2),
                _ => None,
            },
            ExprKind::Map(_) => {
                (property.kind == PropertyKind::Value || schema_type == Some("object")).then_some(0)
            }
            ExprKind::Variable(name) => {
                if self.component_ids.contains_key(name) {
                    match property.kind {
                        PropertyKind::Child => Some(0),
                        PropertyKind::ChildList => Some(1),
                        _ => None,
                    }
                } else {
                    match property.kind {
                        PropertyKind::DynamicString
                        | PropertyKind::DynamicNumber
                        | PropertyKind::DynamicBoolean
                        | PropertyKind::DynamicStringList
                        | PropertyKind::Action => Some(1),
                        PropertyKind::Value => Some(2),
                        _ => None,
                    }
                }
            }
            ExprKind::Call(call) => {
                let is_component = self.catalogs.has_component(&call.name)
                    || self
                        .macros
                        .is_some_and(|macros| macros.has_macro(&call.name));
                if is_component {
                    match property.kind {
                        PropertyKind::Child => Some(0),
                        PropertyKind::ChildList => Some(1),
                        _ => None,
                    }
                } else if call.name == "_template" {
                    (property.kind == PropertyKind::ChildList).then_some(0)
                } else if call.name == "Event" {
                    (property.kind == PropertyKind::Action).then_some(0)
                } else {
                    match property.kind {
                        PropertyKind::Action => Some(0),
                        PropertyKind::DynamicString
                        | PropertyKind::DynamicNumber
                        | PropertyKind::DynamicBoolean
                        | PropertyKind::DynamicStringList => Some(1),
                        PropertyKind::Value => Some(2),
                        _ => None,
                    }
                }
            }
            ExprKind::Null => Some(9),
            ExprKind::Check(_) => None,
        }
    }
}

pub(super) fn reject_static_binding(
    expr: &Expr,
    property: &PropertyDef,
) -> Result<(), ExpressError> {
    if matches!(expr.kind, ExprKind::Path(_))
        && property.kind == PropertyKind::Value
        && matches!(
            property.schema.get("type").and_then(Value::as_str),
            Some("string" | "number" | "integer" | "boolean" | "array")
        )
    {
        return Err(ExpressError::validation(format!(
            "property {:?} is static and cannot take a data binding",
            property.name
        )));
    }
    Ok(())
}

pub(super) fn validate_enum_value(
    property: &PropertyDef,
    value: &Value,
) -> Result<(), ExpressError> {
    if let Some(allowed) = property.schema.get("enum").and_then(Value::as_array) {
        if matches!(value, Value::String(_) | Value::Number(_)) && !allowed.contains(value) {
            return Err(ExpressError::validation(format!(
                "value {value} is not allowed for property {:?}",
                property.name
            )));
        }
    }
    Ok(())
}
