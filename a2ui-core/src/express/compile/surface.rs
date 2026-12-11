use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use super::super::ast::*;
use super::super::catalog::{CatalogSet, PropertyKind};
use super::super::error::ExpressError;
use super::super::macros::MacroRegistry;
use super::calls::CallCompiler;
use super::checks::CheckCompiler;
use super::macro_expander::MacroExpander;
use super::matching::{reject_static_binding, validate_enum_value, PropertyMatcher};
use super::{normalize_path, validate_extension_value, MacroErrorPolicy};

pub(super) struct SurfaceCompiler<'a> {
    catalogs: &'a CatalogSet,
    macros: Option<&'a MacroRegistry>,
    components: Vec<Value>,
    component_ids: HashMap<String, String>,
    variables: HashMap<String, Expr>,
    variable_cache: HashMap<String, Value>,
    resolving: HashSet<String>,
    surface_catalog_id: Option<String>,
    template_ids: HashSet<String>,
    in_template: bool,
    seen_ids: HashSet<String>,
    macro_error_policy: MacroErrorPolicy,
}

impl<'a> SurfaceCompiler<'a> {
    pub(super) fn new(
        catalogs: &'a CatalogSet,
        macros: Option<&'a MacroRegistry>,
        surface_catalog_id: Option<String>,
        template_ids: HashSet<String>,
        macro_error_policy: MacroErrorPolicy,
    ) -> Self {
        Self {
            catalogs,
            macros,
            components: Vec::new(),
            component_ids: HashMap::new(),
            variables: HashMap::new(),
            variable_cache: HashMap::new(),
            resolving: HashSet::new(),
            surface_catalog_id,
            template_ids,
            in_template: false,
            seen_ids: HashSet::new(),
            macro_error_policy,
        }
    }

    pub(super) fn catalogs(&self) -> &'a CatalogSet {
        self.catalogs
    }

    pub(super) fn macros(&self) -> Option<&'a MacroRegistry> {
        self.macros
    }

    pub(super) fn surface_catalog_id(&self) -> Option<&str> {
        self.surface_catalog_id.as_deref()
    }

    pub(super) fn in_template(&self) -> bool {
        self.in_template
    }

    pub(super) fn components(&self) -> &[Value] {
        &self.components
    }

    pub(super) fn into_components(self) -> Vec<Value> {
        self.components
    }

    pub(super) fn has_component_var(&self, name: &str) -> bool {
        self.component_ids.contains_key(name)
    }

    pub(super) fn register_component_var(
        &mut self,
        name: String,
        span: Span,
    ) -> Result<(), ExpressError> {
        if self.component_ids.contains_key(&name) {
            return Err(ExpressError::validation(format!(
                "component variable {name:?} is assigned twice"
            ))
            .at("", (span.start, span.end)));
        }
        self.component_ids.insert(name.clone(), name);
        Ok(())
    }

    pub(super) fn register_variable(
        &mut self,
        name: String,
        value: Expr,
    ) -> Result<(), ExpressError> {
        if self.variables.contains_key(&name) {
            return Err(ExpressError::validation(format!(
                "variable {name:?} is assigned twice"
            )));
        }
        self.variables.insert(name, value);
        Ok(())
    }

    pub(super) fn begin_component(
        &mut self,
        id: &str,
        component_name: &str,
        catalog_id: Option<&str>,
    ) -> Result<usize, ExpressError> {
        if !self.seen_ids.insert(id.to_string()) {
            return Err(ExpressError::validation(format!(
                "component id {id:?} is used more than once"
            )));
        }
        let mut component = Map::new();
        component.insert("id".to_string(), Value::String(id.to_string()));
        component.insert(
            "component".to_string(),
            Value::String(component_name.to_string()),
        );
        if let Some(catalog_id) = catalog_id {
            if self.catalogs.catalogs().len() > 1
                && Some(catalog_id) != self.surface_catalog_id.as_deref()
            {
                component.insert(
                    "@catalogId".to_string(),
                    Value::String(catalog_id.to_string()),
                );
            }
        }
        let index = self.components.len();
        self.components.push(Value::Object(component));
        Ok(index)
    }

    pub(super) fn insert_component_field(&mut self, index: usize, key: String, value: Value) {
        if let Some(map) = self.components[index].as_object_mut() {
            map.insert(key, value);
        }
    }

    pub(super) fn compile_component(
        &mut self,
        call: &CallExpr,
        id: String,
    ) -> Result<String, ExpressError> {
        if let Some(macros) = self.macros {
            if macros.has_macro(&call.name) {
                let policy = self.macro_error_policy;
                return match MacroExpander::new(self).expand(call, id.clone()) {
                    Ok(id) => Ok(id),
                    Err(_error) if policy == MacroErrorPolicy::Passthrough => {
                        MacroExpander::new(self).passthrough(call, id)
                    }
                    Err(error) => Err(error),
                };
            }
        }

        let explicit_catalog = call.args.iter().find_map(|arg| match arg {
            Arg::Named(
                name,
                Expr {
                    kind: ExprKind::String(value),
                    ..
                },
            ) if name == "catalogId" => Some(value.as_str()),
            _ => None,
        });
        let definition = self
            .catalogs
            .component(
                &call.name,
                explicit_catalog.or(self.surface_catalog_id.as_deref()),
            )?
            .clone();
        self.matcher().ensure_signature(&definition, call)?;
        let previous_template = self.in_template;
        if self.template_ids.contains(&id) {
            self.in_template = true;
        }

        let index = self.begin_component(&id, &definition.name, Some(&definition.catalog_id))?;

        let mut assigned = HashSet::new();
        let mut positional = 0usize;
        let mut positional_pinned = false;
        let mut checks = Vec::new();
        for arg in &call.args {
            match arg {
                Arg::Named(name, expr) => {
                    if name == "extensions" {
                        let value = self.resolve_value(expr)?;
                        validate_extension_value(&value)?;
                        self.insert_component_field(
                            index,
                            "@metadata".to_string(),
                            json!({ "extensions": value }),
                        );
                        continue;
                    }
                    if name == "catalogId" {
                        if let ExprKind::String(catalog_id) = &expr.kind {
                            self.insert_component_field(
                                index,
                                "@catalogId".to_string(),
                                Value::String(catalog_id.clone()),
                            );
                            continue;
                        }
                        return Err(ExpressError::validation(
                            "catalogId must be a string literal",
                        ));
                    }
                    let property = definition.property(name).ok_or_else(|| {
                        ExpressError::validation(format!(
                            "component {} has no property {name:?}",
                            definition.name
                        ))
                        .with_signature(definition.signature())
                    })?;
                    if !assigned.insert(name.clone()) {
                        return Err(ExpressError::validation(format!(
                            "property {name:?} is passed more than once"
                        )));
                    }
                    reject_static_binding(expr, property)?;
                    let value = self.compile_value(expr, property.kind, &id, name, None)?;
                    validate_enum_value(property, &value)?;
                    self.insert_component_field(index, name.clone(), value);
                }
                Arg::Positional(expr) => {
                    if let ExprKind::List(items) = &expr.kind {
                        let mut all_checks = !items.is_empty();
                        for item in items {
                            if !matches!(item.kind, ExprKind::Check(_)) {
                                all_checks = false;
                                break;
                            }
                        }
                        if all_checks {
                            checks.clear();
                            let component_snapshot = self.components[index].clone();
                            for item in items {
                                if let ExprKind::Check(check) = &item.kind {
                                    checks.push(
                                        CheckCompiler::new(self)
                                            .compile_check_expr(check, &component_snapshot)?,
                                    );
                                }
                            }
                            if let Some(map) = self.components[index].as_object_mut() {
                                let entry = map
                                    .entry("@checks".to_string())
                                    .or_insert_with(|| Value::Array(Vec::new()));
                                if let Some(array) = entry.as_array_mut() {
                                    array.append(&mut checks);
                                }
                            }
                            continue;
                        }
                    }
                    if positional_pinned {
                        return Err(ExpressError::validation(format!(
                            "a positional argument may not follow one that skipped optional properties in {}",
                            definition.name
                        ))
                        .with_signature(definition.signature()));
                    }
                    let (property, next, skipped) = self.matcher().assign_positional(
                        &definition,
                        positional,
                        expr,
                        &assigned,
                    )?;
                    positional = next;
                    positional_pinned = skipped;
                    assigned.insert(property.name.clone());
                    reject_static_binding(expr, &property)?;
                    let value =
                        self.compile_value(expr, property.kind, &id, &property.name, None)?;
                    validate_enum_value(&property, &value)?;
                    self.insert_component_field(index, property.name.clone(), value);
                }
                Arg::Skipped => positional += 1,
            }
        }

        for required in &definition.required {
            if required == "component" {
                continue;
            }
            if !assigned.contains(required) {
                return Err(ExpressError::validation(format!(
                    "component {} is missing required property {required:?}",
                    definition.name
                ))
                .with_signature(definition.signature()));
            }
        }

        if let Some(check) = &call.check {
            if !definition.checkable {
                return Err(ExpressError::validation(format!(
                    "component {} does not support @checks",
                    definition.name
                )));
            }
            let snapshot = self.components[index].clone();
            let checks = CheckCompiler::new(self).compile_check_suffix(check, &snapshot)?;
            self.insert_component_field(index, "@checks".to_string(), Value::Array(checks));
        }
        let has_checks = self.components[index].get("@checks").is_some();
        if has_checks && !definition.checkable {
            return Err(ExpressError::validation(format!(
                "component {} does not support @checks",
                definition.name
            )));
        }

        self.in_template = previous_template;
        Ok(id)
    }

    pub(super) fn compile_value(
        &mut self,
        expr: &Expr,
        kind: PropertyKind,
        parent_id: &str,
        property: &str,
        index: Option<usize>,
    ) -> Result<Value, ExpressError> {
        match kind {
            PropertyKind::Child => match &expr.kind {
                ExprKind::Variable(name) => {
                    if let Some(id) = self.component_ids.get(name) {
                        Ok(Value::String(id.clone()))
                    } else {
                        Err(ExpressError::validation(format!(
                            "property {property:?} expects a component, found variable {name:?}"
                        )))
                    }
                }
                ExprKind::Call(call) => {
                    Ok(Value::String(self.hoist(call, parent_id, property, index)?))
                }
                _ => Err(ExpressError::validation(format!(
                    "property {property:?} expects a component"
                ))),
            },
            PropertyKind::ChildList => match &expr.kind {
                ExprKind::List(items) => {
                    let mut children = Vec::with_capacity(items.len());
                    for (item_index, item) in items.iter().enumerate() {
                        match &item.kind {
                            ExprKind::Variable(name) => {
                                let id = self.component_ids.get(name).ok_or_else(|| {
                                    ExpressError::validation(format!(
                                        "unknown child component {name:?}"
                                    ))
                                })?;
                                children.push(Value::String(id.clone()));
                            }
                            ExprKind::Call(call) => {
                                children.push(Value::String(self.hoist(
                                    call,
                                    parent_id,
                                    property,
                                    Some(item_index),
                                )?));
                            }
                            _ => {
                                return Err(ExpressError::validation(
                                    "child list entries must be components",
                                ))
                            }
                        }
                    }
                    Ok(Value::Array(children))
                }
                ExprKind::Variable(name) => self
                    .component_ids
                    .get(name)
                    .map(|id| Value::Array(vec![Value::String(id.clone())]))
                    .ok_or_else(|| {
                        ExpressError::validation(format!("unknown child component {name:?}"))
                    }),
                ExprKind::Call(call) if call.name == "_template" => self.compile_template(call),
                ExprKind::Call(call) => Ok(Value::Array(vec![Value::String(
                    self.hoist(call, parent_id, property, index)?,
                )])),
                _ => Err(ExpressError::validation(format!(
                    "property {property:?} expects a child list"
                ))),
            },
            PropertyKind::Action => CallCompiler::new(self).compile_action(expr),
            PropertyKind::DataBinding => match &expr.kind {
                ExprKind::Path(path) => Ok(json!({ "@path": path })),
                ExprKind::Variable(name) => self.resolve_variable(name),
                _ => Err(ExpressError::validation(
                    "a DataBinding property requires a $path",
                )),
            },
            PropertyKind::DynamicString
            | PropertyKind::DynamicNumber
            | PropertyKind::DynamicBoolean
            | PropertyKind::DynamicStringList
            | PropertyKind::Value => self.resolve_value(expr),
        }
    }

    pub(super) fn resolve_value(&mut self, expr: &Expr) -> Result<Value, ExpressError> {
        match &expr.kind {
            ExprKind::String(value) => Ok(Value::String(value.clone())),
            ExprKind::Number(value) => Ok(Value::Number(value.clone())),
            ExprKind::Bool(value) => Ok(Value::Bool(*value)),
            ExprKind::Null => Ok(Value::Null),
            ExprKind::Path(path) => Ok(json!({ "@path": path })),
            ExprKind::Variable(name) => {
                if let Some(id) = self.component_ids.get(name) {
                    return Ok(Value::String(id.clone()));
                }
                self.resolve_variable(name)
            }
            ExprKind::List(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.resolve_value(item)?);
                }
                Ok(Value::Array(values))
            }
            ExprKind::Map(entries) => {
                let mut map = Map::new();
                for (key, value) in entries {
                    let compiled = if key == "action" && matches!(&value.kind, ExprKind::Call(_)) {
                        CallCompiler::new(self).compile_action(value)?
                    } else {
                        self.resolve_value(value)?
                    };
                    map.insert(key.clone(), compiled);
                }
                Ok(Value::Object(map))
            }
            ExprKind::Check(_) => Err(ExpressError::validation(
                "a check expression is only valid inside a component's check list",
            )),
            ExprKind::Call(call) => match call.name.as_str() {
                "Event" => CallCompiler::new(self).compile_event(call),
                "_template" => self.compile_template(call),
                name if name.starts_with('@') => CallCompiler::new(self).compile_system_call(call),
                _ => {
                    let mut calls = CallCompiler::new(self);
                    let function = calls.resolve_function(call)?;
                    Ok(calls
                        .compile_function_call(call, function)?
                        .into_json_value())
                }
            },
        }
    }

    fn matcher(&self) -> PropertyMatcher<'_> {
        PropertyMatcher::new(self.catalogs, self.macros, &self.component_ids)
    }

    fn hoist(
        &mut self,
        call: &CallExpr,
        parent_id: &str,
        property: &str,
        index: Option<usize>,
    ) -> Result<String, ExpressError> {
        if call.name == "_template" {
            return Err(ExpressError::validation(
                "_template(...) is only valid as a child-list value",
            ));
        }
        let id = match index {
            Some(index) => format!("{parent_id}_{property}_{index}"),
            None => format!("{parent_id}_{property}"),
        };
        self.compile_component(call, id.clone())?;
        Ok(id)
    }

    fn compile_template(&mut self, call: &CallExpr) -> Result<Value, ExpressError> {
        let path = call
            .args
            .iter()
            .find_map(|arg| match arg {
                Arg::Positional(Expr {
                    kind: ExprKind::String(value),
                    ..
                }) => Some(normalize_path(value)),
                Arg::Positional(Expr {
                    kind: ExprKind::Path(value),
                    ..
                }) => Some(normalize_path(value)),
                _ => None,
            })
            .ok_or_else(|| ExpressError::validation("_template(...) requires a path"))?;
        let component = match call.args.get(1) {
            Some(Arg::Positional(Expr {
                kind: ExprKind::Variable(name),
                ..
            })) => self.component_ids.get(name).cloned().ok_or_else(|| {
                ExpressError::validation(format!("unknown template component {name:?}"))
            })?,
            Some(Arg::Positional(Expr {
                kind: ExprKind::Call(inner),
                ..
            })) => self.hoist(inner, "template", "child", None)?,
            _ => {
                return Err(ExpressError::parse(
                    "_template(...) requires a template component",
                ))
            }
        };
        Ok(json!({"componentId": component, "path": path}))
    }

    fn resolve_variable(&mut self, name: &str) -> Result<Value, ExpressError> {
        if let Some(value) = self.variable_cache.get(name) {
            return Ok(value.clone());
        }
        let expr = self
            .variables
            .get(name)
            .cloned()
            .ok_or_else(|| ExpressError::validation(format!("undefined variable {name:?}")))?;
        if !self.resolving.insert(name.to_string()) {
            return Err(ExpressError::validation(format!(
                "variable {name:?} refers to itself"
            )));
        }
        let value = self.resolve_value(&expr)?;
        self.resolving.remove(name);
        self.variable_cache.insert(name.to_string(), value.clone());
        Ok(value)
    }
}
