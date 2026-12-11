//! Lower an Express AST into stable A2UI 1.0 messages.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use a2ui_types::common::SurfaceId;
use a2ui_types::v10::agent_to_renderer as v10;
use a2ui_types::v10::common_types::FunctionCall;

use super::ast::*;
use super::catalog::{CatalogSet, ComponentDef, FunctionDef, PropertyDef, PropertyKind};
use super::error::ExpressError;
use super::macros::{MacroRegistry, TemplateComponent, TemplateValue, TransformOp};

/// How macro expansion failures are handled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MacroErrorPolicy {
    /// Fail the block (default).
    #[default]
    Raise,
    /// Leave the failed macro call as an unexpanded component for later
    /// processing. The renderer cannot render it; wire validation will reject it.
    Passthrough,
}

/// Options that influence how one Express block is compiled.
#[derive(Debug, Clone, Default)]
pub struct CompileOptions {
    /// Surface to target when the block has no `surface(...)` statement.
    pub surface_id: Option<String>,
    /// Default catalog for the surface when one is needed.
    pub surface_catalog_id: Option<String>,
    /// Force update semantics even if the block defines `root`.
    pub update: Option<bool>,
    /// Value for `createSurface.sendDataModel`.
    pub send_data_model: Option<bool>,
    /// How macro expansion failures are handled.
    pub macro_error_policy: MacroErrorPolicy,
}

/// The result of compiling one block.
#[derive(Debug, Clone)]
pub struct CompiledBlock {
    pub surface_id: String,
    pub messages: Vec<v10::AgentToRendererMessage>,
    pub components: Vec<Value>,
    pub data_model: Value,
}

enum Tail {
    Call(CallExpr),
    Delete(String),
}

/// Compile one Express block.
pub fn compile(
    program: &Program,
    catalogs: &CatalogSet,
    macros: Option<&MacroRegistry>,
    options: &CompileOptions,
) -> Result<CompiledBlock, ExpressError> {
    if program.statements.is_empty() {
        return Err(ExpressError::parse("empty Express block"));
    }

    let surface_positions: Vec<usize> = program
        .statements
        .iter()
        .enumerate()
        .filter_map(|(index, statement)| matches!(statement, Stmt::Surface { .. }).then_some(index))
        .collect();
    if surface_positions.len() > 1 {
        let mut messages = Vec::new();
        let mut components = Vec::new();
        let mut first_surface = None;
        let mut start = 0usize;
        for (group, &position) in surface_positions.iter().enumerate() {
            let end = surface_positions
                .get(group + 1)
                .copied()
                .unwrap_or(program.statements.len());
            if position > start {
                let prefix = Program {
                    statements: program.statements[start..position].to_vec(),
                };
                let block = compile(&prefix, catalogs, macros, options)?;
                if first_surface.is_none() {
                    first_surface = Some(block.surface_id.clone());
                }
                messages.extend(block.messages);
                components.extend(block.components);
            }
            let group_program = Program {
                statements: program.statements[position..end].to_vec(),
            };
            let block = compile(&group_program, catalogs, macros, options)?;
            if first_surface.is_none() {
                first_surface = Some(block.surface_id.clone());
            }
            messages.extend(block.messages);
            components.extend(block.components);
            start = end;
        }
        return Ok(CompiledBlock {
            surface_id: first_surface.unwrap_or_else(|| "default_surface".to_string()),
            messages,
            components,
            data_model: Value::Object(Map::new()),
        });
    }

    let mut surface_stmt: Option<(String, Vec<Arg>)> = None;
    let mut surface_extensions: Option<Expr> = None;
    let mut update = options.update.unwrap_or(false);
    let mut send_data_model = options.send_data_model;
    let mut selected_catalog = options.surface_catalog_id.clone();

    for statement in &program.statements {
        if let Stmt::Surface {
            surface_id, args, ..
        } = statement
        {
            if surface_stmt.is_some() {
                return Err(ExpressError::validation(
                    "a block may declare at most one surface(...) statement",
                ));
            }
            for arg in args.iter().skip(1) {
                match arg {
                    Arg::Named(name, expr) if name == "update" => {
                        update = matches!(expr.kind, ExprKind::Bool(true));
                    }
                    Arg::Named(name, expr) if name == "sendDataModel" => {
                        send_data_model = Some(matches!(expr.kind, ExprKind::Bool(true)));
                    }
                    Arg::Named(name, expr) if name == "catalogId" => {
                        selected_catalog = Some(literal_string(expr, "catalogId")?);
                    }
                    Arg::Named(name, expr) if name == "extensions" => {
                        surface_extensions = Some(expr.clone());
                    }
                    Arg::Skipped => {}
                    _ => {
                        return Err(ExpressError::validation(format!(
                            "unsupported surface(...) argument: {arg:?}"
                        )))
                    }
                }
            }
            surface_stmt = Some((surface_id.clone(), args.clone()));
        }
    }

    let surface_id = surface_stmt
        .as_ref()
        .map(|(id, _)| id.clone())
        .or_else(|| options.surface_id.clone())
        .unwrap_or_else(|| "default_surface".to_string());

    if let Some(selected) = &selected_catalog {
        if catalogs.catalog(selected).is_none() {
            return Err(ExpressError::validation(format!(
                "unknown surface catalogId {selected:?}"
            )));
        }
    }
    let surface_catalog_id = selected_catalog
        .clone()
        .or_else(|| catalogs.surface_default(selected_catalog.as_deref()));

    let mut scope = Scope {
        catalogs,
        macros,
        components: Vec::new(),
        component_ids: HashMap::new(),
        variables: HashMap::new(),
        variable_cache: HashMap::new(),
        resolving: HashSet::new(),
        data_assignments: Vec::new(),
        tails: Vec::new(),
        surface_catalog_id: surface_catalog_id.clone(),
        template_ids: collect_template_ids(program, catalogs),
        in_template: false,
        seen_ids: HashSet::new(),
        macro_error_policy: options.macro_error_policy,
    };

    let mut component_vars: Vec<(String, CallExpr)> = Vec::new();
    for statement in &program.statements {
        match statement {
            Stmt::Surface { .. } => {}
            Stmt::DeleteSurface { surface_id, .. } => {
                scope.tails.push(Tail::Delete(surface_id.clone()));
            }
            Stmt::Assign {
                target: AssignTarget::Path(path),
                value,
                ..
            } => scope
                .data_assignments
                .push((normalize_path(path), value.clone())),
            Stmt::Assign {
                target: AssignTarget::Variable(name),
                value,
                span,
            } => {
                if let ExprKind::Call(call) = &value.kind {
                    let is_component = scope.catalogs.has_component(&call.name)
                        || scope
                            .macros
                            .is_some_and(|macros| macros.has_macro(&call.name));
                    if is_component {
                        if scope.component_ids.contains_key(name) {
                            return Err(ExpressError::validation(format!(
                                "component variable {name:?} is assigned twice"
                            ))
                            .at("", (span.start, span.end)));
                        }
                        // Register first so forward references resolve.
                        scope.component_ids.insert(name.clone(), name.clone());
                        component_vars.push((name.clone(), call.clone()));
                        continue;
                    }
                }
                if scope.variables.contains_key(name) {
                    return Err(ExpressError::validation(format!(
                        "variable {name:?} is assigned twice"
                    )));
                }
                validate_expression_names(value, scope.catalogs)?;
                scope.variables.insert(name.clone(), value.clone());
            }
            Stmt::Call { call, .. } => scope.tails.push(Tail::Call(call.clone())),
        }
    }
    for (name, call) in &component_vars {
        scope.compile_component(call, name.clone())?;
    }

    let mut data_model = Value::Object(Map::new());
    let data_assignments = scope.data_assignments.clone();
    for (path, expr) in &data_assignments {
        let value = scope.resolve_value(expr)?;
        if path == "/" && !value.is_object() {
            return Err(ExpressError::validation(
                "a root data-model assignment must be an object",
            ));
        }
        set_path(&mut data_model, path, value)?;
    }

    if update && surface_extensions.is_some() {
        return Err(ExpressError::validation(
            "surface extensions are only valid when creating a surface",
        ));
    }
    let surface_metadata = match &surface_extensions {
        Some(expr) => {
            let value = scope.resolve_value(expr)?;
            if !value.is_object() {
                return Err(ExpressError::validation("surface extensions must be a map"));
            }
            validate_extension_value(&value)?;
            Some(json!({ "extensions": value }))
        }
        None => None,
    };

    let has_root = scope.component_ids.contains_key("root");
    let create = has_root && !update;
    let mut messages = Vec::new();

    if create {
        messages.push(v10::AgentToRendererMessage {
            version: "1.0".to_string(),
            create_surface: Some(v10::CreateSurface {
                surface_id: SurfaceId::new(surface_id.clone()),
                catalog_id: surface_catalog_id.clone(),
                send_data_model,
                components: if scope.components.is_empty() {
                    None
                } else {
                    Some(scope.components.clone())
                },
                data_model: if data_model.as_object().is_some_and(Map::is_empty) {
                    None
                } else {
                    Some(data_model.clone())
                },
                metadata: surface_metadata.clone(),
            }),
            update_components: None,
            update_data_model: None,
            delete_surface: None,
            call_renderer_function: None,
            agent_function_response: None,
        });
    } else {
        if !scope.components.is_empty() {
            messages.push(v10::AgentToRendererMessage {
                version: "1.0".to_string(),
                create_surface: None,
                update_components: Some(v10::UpdateComponents {
                    surface_id: SurfaceId::new(surface_id.clone()),
                    components: scope.components.clone(),
                }),
                update_data_model: None,
                delete_surface: None,
                call_renderer_function: None,
                agent_function_response: None,
            });
        }
        for (path, expr) in &data_assignments {
            let value = scope.resolve_value(expr)?;
            messages.push(v10::AgentToRendererMessage {
                version: "1.0".to_string(),
                create_surface: None,
                update_components: None,
                update_data_model: Some(v10::UpdateDataModel {
                    surface_id: SurfaceId::new(surface_id.clone()),
                    path: Some(path.clone()),
                    value,
                }),
                delete_surface: None,
                call_renderer_function: None,
                agent_function_response: None,
            });
        }
    }

    let mut call_index = 0usize;
    let tails_owned: Vec<Tail> = scope
        .tails
        .iter()
        .map(|tail| match tail {
            Tail::Call(call) => Tail::Call(call.clone()),
            Tail::Delete(surface) => Tail::Delete(surface.clone()),
        })
        .collect();
    for tail in &tails_owned {
        match tail {
            Tail::Call(call) => {
                if call.name.starts_with('@') {
                    return Err(ExpressError::validation(
                        "system functions cannot be called as standalone statements",
                    ));
                }
                call_index += 1;
                let function = scope.resolve_function(call)?;
                if function.requires_user_activation {
                    return Err(ExpressError::validation(format!(
                        "function {} requires a user activation and cannot be called as a standalone statement",
                        function.name
                    )));
                }
                if !matches!(
                    function.allowed_callers.as_deref(),
                    Some("agentOnly" | "rendererOrAgent")
                ) {
                    return Err(ExpressError::validation(format!(
                        "function {} is rendererOnly and cannot be called by the agent",
                        function.name
                    )));
                }
                let mut call_function = scope.compile_function_call(call, &function)?;
                if call_function.catalog_id.is_none() {
                    call_function.catalog_id = Some(function.catalog_id.clone());
                }
                messages.push(v10::AgentToRendererMessage {
                    version: "1.0".to_string(),
                    create_surface: None,
                    update_components: None,
                    update_data_model: None,
                    delete_surface: None,
                    call_renderer_function: Some(v10::CallRendererFunction {
                        // Express standalone calls execute in the surface's
                        // context; the optional envelope field is omitted, as
                        // in the upstream compiler.
                        surface_id: None,
                        function_call_id: format!("call_{call_index}"),
                        call_function,
                    }),
                    agent_function_response: None,
                });
            }
            Tail::Delete(surface) => messages.push(v10::AgentToRendererMessage {
                version: "1.0".to_string(),
                create_surface: None,
                update_components: None,
                update_data_model: None,
                delete_surface: Some(v10::DeleteSurface {
                    surface_id: SurfaceId::new(surface.clone()),
                }),
                call_renderer_function: None,
                agent_function_response: None,
            }),
        }
    }

    Ok(CompiledBlock {
        surface_id,
        messages,
        components: scope.components,
        data_model,
    })
}

struct Scope<'a> {
    catalogs: &'a CatalogSet,
    macros: Option<&'a MacroRegistry>,
    components: Vec<Value>,
    component_ids: HashMap<String, String>,
    variables: HashMap<String, Expr>,
    variable_cache: HashMap<String, Value>,
    resolving: HashSet<String>,
    data_assignments: Vec<(String, Expr)>,
    tails: Vec<Tail>,
    surface_catalog_id: Option<String>,
    template_ids: HashSet<String>,
    in_template: bool,
    seen_ids: HashSet<String>,
    macro_error_policy: MacroErrorPolicy,
}

impl Scope<'_> {
    fn compile_component(&mut self, call: &CallExpr, id: String) -> Result<String, ExpressError> {
        if let Some(macros) = self.macros {
            if macros.has_macro(&call.name) {
                return match self.expand_macro(call, id.clone()) {
                    Ok(id) => Ok(id),
                    Err(_error) if self.macro_error_policy == MacroErrorPolicy::Passthrough => {
                        self.passthrough_macro(call, id)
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
            ) if name == "catalogId" => Some(value.clone()),
            _ => None,
        });
        let definition = self
            .catalogs
            .component(
                &call.name,
                explicit_catalog
                    .as_deref()
                    .or(self.surface_catalog_id.as_deref()),
            )?
            .clone();
        self.ensure_signature(&definition, call)?;
        let previous_template = self.in_template;
        if self.template_ids.contains(&id) {
            self.in_template = true;
        }

        let mut component = Map::new();
        component.insert("id".to_string(), Value::String(id.clone()));
        component.insert(
            "component".to_string(),
            Value::String(definition.name.clone()),
        );
        if self.catalogs.catalogs().len() > 1
            && Some(definition.catalog_id.as_str()) != self.surface_catalog_id.as_deref()
        {
            component.insert(
                "@catalogId".to_string(),
                Value::String(definition.catalog_id.clone()),
            );
        }

        // Insert the parent before compiling arguments so hoisted inline
        // children are emitted after it.
        if !self.seen_ids.insert(id.clone()) {
            return Err(ExpressError::validation(format!(
                "component id {id:?} is used more than once"
            )));
        }
        let index = self.components.len();
        self.components.push(Value::Object(component));

        let mut assigned = HashSet::new();
        let mut positional = 0usize;
        let mut positional_pinned = false;
        for arg in &call.args {
            match arg {
                Arg::Named(name, expr) => {
                    if name == "extensions" {
                        let value = self.resolve_value(expr)?;
                        validate_extension_value(&value)?;
                        if let Some(map) = self.components[index].as_object_mut() {
                            map.insert("@metadata".to_string(), json!({ "extensions": value }));
                        }
                        continue;
                    }
                    if name == "catalogId" {
                        if let ExprKind::String(catalog_id) = &expr.kind {
                            if let Some(map) = self.components[index].as_object_mut() {
                                map.insert(
                                    "@catalogId".to_string(),
                                    Value::String(catalog_id.clone()),
                                );
                            }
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
                    self.reject_static_binding(expr, property)?;
                    let value = self.compile_value(expr, property.kind, &id, name, None)?;
                    validate_enum_value(property, &value)?;
                    if let Some(map) = self.components[index].as_object_mut() {
                        map.insert(name.clone(), value);
                    }
                }
                Arg::Positional(expr) => {
                    if let ExprKind::List(items) = &expr.kind {
                        if !items.is_empty()
                            && items
                                .iter()
                                .all(|item| matches!(item.kind, ExprKind::Check(_)))
                        {
                            let mut checks = Vec::new();
                            for item in items {
                                if let ExprKind::Check(check) = &item.kind {
                                    checks.push(self.compile_check_expr(
                                        check,
                                        &self.components[index].clone(),
                                    )?);
                                }
                            }
                            if let Some(map) = self.components[index].as_object_mut() {
                                let entry = map
                                    .entry("@checks".to_string())
                                    .or_insert_with(|| Value::Array(Vec::new()));
                                if let Some(array) = entry.as_array_mut() {
                                    array.extend(checks);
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
                    let (property, next, skipped) =
                        self.assign_positional(&definition, positional, expr, &assigned)?;
                    positional = next;
                    positional_pinned = skipped;
                    assigned.insert(property.name.clone());
                    self.reject_static_binding(expr, &property)?;
                    let value =
                        self.compile_value(expr, property.kind, &id, &property.name, None)?;
                    validate_enum_value(&property, &value)?;
                    if let Some(map) = self.components[index].as_object_mut() {
                        map.insert(property.name.clone(), value);
                    }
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
            let checks = self.compile_check(check, self.components[index].clone())?;
            if let Some(map) = self.components[index].as_object_mut() {
                map.insert("@checks".to_string(), Value::Array(checks));
            }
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

    fn reject_static_binding(
        &self,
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

    fn assign_positional(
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

    fn ensure_signature(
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

    fn compile_value(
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
            PropertyKind::Action => self.compile_action(expr),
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

    fn compile_action(&mut self, expr: &Expr) -> Result<Value, ExpressError> {
        if let ExprKind::Call(call) = &expr.kind {
            if call.name == "Event" {
                return self.compile_event(call);
            }
            if !call.name.starts_with('@') {
                let function = self.resolve_function(call)?;
                let call = self.compile_function_call(call, &function)?;
                return Ok(
                    json!({ "functionCall": Value::Object(call.to_value().as_object().cloned().unwrap_or_default()) }),
                );
            }
        }
        self.resolve_value(expr)
    }

    fn compile_event(&mut self, call: &CallExpr) -> Result<Value, ExpressError> {
        let mut name = None;
        let mut context = None;
        let mut user_message = None;
        for (index, arg) in call.args.iter().enumerate() {
            match arg {
                Arg::Positional(Expr {
                    kind: ExprKind::String(value),
                    ..
                }) if index == 0 => name = Some(value.clone()),
                Arg::Positional(expr) => {
                    let value = self.resolve_value(expr)?;
                    if !value.is_object() {
                        return Err(ExpressError::validation("Event context must be a map"));
                    }
                    if context.replace(value).is_some() {
                        return Err(ExpressError::validation(
                            "Event context is supplied more than once",
                        ));
                    }
                }
                Arg::Named(key, expr) if key == "context" => {
                    let value = self.resolve_value(expr)?;
                    if context.replace(value).is_some() {
                        return Err(ExpressError::validation(
                            "Event context is supplied more than once",
                        ));
                    }
                }
                Arg::Named(key, expr) if key == "userMessage" => {
                    let value = self.resolve_value(expr)?;
                    let valid = value.is_string()
                        || value.get("@path").is_some()
                        || value.get("@call").is_some();
                    if !valid {
                        return Err(ExpressError::validation(
                            "Event userMessage must be a string, binding, or function call",
                        ));
                    }
                    user_message = Some(value);
                }
                Arg::Named(key, _) => {
                    return Err(ExpressError::validation(format!(
                        "unknown Event argument {key:?}"
                    )));
                }
                Arg::Skipped => {}
            }
        }
        let name =
            name.ok_or_else(|| ExpressError::validation("Event(...) requires a name string"))?;
        let mut event = Map::new();
        event.insert("name".to_string(), Value::String(name));
        if let Some(user_message) = user_message {
            event.insert("userMessage".to_string(), user_message);
        }
        if let Some(context) = context {
            event.insert("context".to_string(), context);
        }
        Ok(json!({ "event": Value::Object(event) }))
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

    fn resolve_value(&mut self, expr: &Expr) -> Result<Value, ExpressError> {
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
                        self.compile_action(value)?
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
                "Event" => self.compile_event(call),
                "_template" => self.compile_template(call),
                name if name.starts_with('@') => {
                    if name != "@index" {
                        return Err(ExpressError::validation(format!(
                            "Unknown system function {name:?}"
                        )));
                    }
                    if !self.in_template {
                        return Err(ExpressError::validation(
                            "@index is only valid inside a _template child",
                        ));
                    }
                    let args = self.compile_system_args(call)?;
                    if args.as_object().is_some_and(Map::is_empty) {
                        Ok(json!({ "@call": name }))
                    } else {
                        Ok(json!({ "@call": name, "args": args }))
                    }
                }
                _ => {
                    let function = self.resolve_function(call)?;
                    Ok(Value::Object(
                        self.compile_function_call(call, &function)?
                            .to_value()
                            .as_object()
                            .cloned()
                            .unwrap_or_default(),
                    ))
                }
            },
        }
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

    fn compile_system_args(&mut self, call: &CallExpr) -> Result<Value, ExpressError> {
        let mut args = Map::new();
        for (index, arg) in call.args.iter().enumerate() {
            match arg {
                Arg::Named(name, expr) => {
                    if name == "catalogId" {
                        return Err(ExpressError::validation(
                            "system functions do not take a catalogId",
                        ));
                    }
                    if call.name == "@index" && name != "offset" {
                        return Err(ExpressError::validation(format!(
                            "unknown @index argument {name:?}"
                        )));
                    }
                    args.insert(name.clone(), self.resolve_value(expr)?);
                }
                Arg::Positional(expr) if call.name == "@index" && index == 0 => {
                    args.insert("offset".to_string(), self.resolve_value(expr)?);
                }
                _ => {}
            }
        }
        Ok(Value::Object(args))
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

    fn resolve_function(&self, call: &CallExpr) -> Result<FunctionDef, ExpressError> {
        if call.name.starts_with('@') {
            return Err(ExpressError::validation(format!(
                "system function {} cannot be resolved through a catalog",
                call.name
            )));
        }
        let explicit = call.args.iter().find_map(|arg| match arg {
            Arg::Named(
                name,
                Expr {
                    kind: ExprKind::String(value),
                    ..
                },
            ) if name == "catalogId" => Some(value.clone()),
            _ => None,
        });
        self.catalogs
            .function(
                &call.name,
                explicit.as_deref().or(self.surface_catalog_id.as_deref()),
            )
            .cloned()
            .map_err(|error| error.with_signature(format!("{}(...)", call.name)))
    }

    fn compile_function_call(
        &mut self,
        call: &CallExpr,
        function: &FunctionDef,
    ) -> Result<FunctionCall, ExpressError> {
        let mut args = Map::new();
        let mut explicit_catalog = None;
        let mut positional = 0usize;
        let mut supplied = HashSet::new();
        for arg in &call.args {
            match arg {
                Arg::Named(name, expr) if name == "catalogId" => {
                    explicit_catalog = Some(literal_string(expr, "catalogId")?);
                }
                Arg::Named(name, expr) => {
                    let definition = function.args.iter().find(|arg| &arg.name == name);
                    let Some(definition) = definition else {
                        return Err(ExpressError::validation(format!(
                            "function {} has no argument {name:?}",
                            function.name
                        ))
                        .with_signature(function.signature()));
                    };
                    if !supplied.insert(name.clone()) {
                        return Err(ExpressError::validation(format!(
                            "function argument {name:?} is passed more than once"
                        )));
                    }
                    args.insert(
                        name.clone(),
                        self.compile_value(expr, definition.kind, "", name, None)?,
                    );
                }
                Arg::Positional(expr) => {
                    let definition = function.args.get(positional).ok_or_else(|| {
                        ExpressError::validation(format!(
                            "too many arguments for function {}",
                            function.name
                        ))
                        .with_signature(function.signature())
                    })?;
                    positional += 1;
                    if !supplied.insert(definition.name.clone()) {
                        return Err(ExpressError::validation(format!(
                            "function argument {:?} is passed more than once",
                            definition.name
                        )));
                    }
                    args.insert(
                        definition.name.clone(),
                        self.compile_value(expr, definition.kind, "", &definition.name, None)?,
                    );
                }
                Arg::Skipped => positional += 1,
            }
        }
        for required in &function.required {
            if !args.contains_key(required) {
                return Err(ExpressError::validation(format!(
                    "function {} is missing required argument {required:?}",
                    function.name
                ))
                .with_signature(function.signature()));
            }
        }

        let catalog_id = explicit_catalog.or_else(|| {
            if self.catalogs.catalogs().len() > 1 {
                Some(function.catalog_id.clone())
            } else {
                None
            }
        });

        Ok(FunctionCall {
            call: function.name.clone(),
            catalog_id,
            args: Some(Value::Object(args)),
        })
    }

    fn compile_check_expr(
        &mut self,
        check: &CheckExpr,
        component: &Value,
    ) -> Result<Value, ExpressError> {
        let explicit_catalog = check.args.iter().find_map(|arg| match arg {
            Arg::Named(
                name,
                Expr {
                    kind: ExprKind::String(value),
                    ..
                },
            ) if name == "catalogId" => Some(value.clone()),
            _ => None,
        });
        let function = self
            .catalogs
            .function(&check.name, explicit_catalog.as_deref())?
            .clone();

        let mut catalog_id = explicit_catalog;
        let mut message = None;
        let mut args = Map::new();
        if let Some(value) = component.get("value").cloned() {
            args.insert("value".to_string(), value);
        }
        let mut next_arg = 0usize;
        let remaining: Vec<&PropertyDef> = function
            .args
            .iter()
            .filter(|arg| arg.name != "value")
            .collect();

        for (index, arg) in check.args.iter().enumerate() {
            match arg {
                Arg::Named(name, expr) if name == "catalogId" => {
                    catalog_id = Some(literal_string(expr, "catalogId")?);
                }
                Arg::Named(name, expr) if name == "message" => {
                    message = Some(literal_string(expr, "message")?);
                }
                Arg::Named(name, expr) => {
                    let definition = remaining
                        .iter()
                        .find(|definition| &definition.name == name)
                        .ok_or_else(|| {
                            ExpressError::validation(format!(
                                "function {} has no argument {name:?}",
                                function.name
                            ))
                        })?;
                    args.insert(
                        name.clone(),
                        self.compile_value(expr, definition.kind, "", name, None)?,
                    );
                }
                Arg::Positional(Expr {
                    kind: ExprKind::Map(entries),
                    ..
                }) => {
                    for (key, value) in entries {
                        if key != "catalogId" {
                            return Err(ExpressError::validation(format!(
                                "unknown check option {key:?}"
                            )));
                        }
                        match &value.kind {
                            ExprKind::String(value) => catalog_id = Some(value.clone()),
                            ExprKind::Null => {
                                return Err(ExpressError::validation(
                                    "check catalogId must not be null",
                                ))
                            }
                            _ => {
                                return Err(ExpressError::validation(
                                    "check catalogId must be a string",
                                ))
                            }
                        }
                    }
                }
                Arg::Positional(expr) => {
                    if let Some(definition) = remaining.get(next_arg) {
                        next_arg += 1;
                        args.insert(
                            definition.name.clone(),
                            self.compile_value(expr, definition.kind, "", &definition.name, None)?,
                        );
                    } else if let ExprKind::String(value) = &expr.kind {
                        let _ = index;
                        message = Some(value.clone());
                    } else {
                        return Err(ExpressError::validation(
                            "too many arguments for validation check",
                        ));
                    }
                }
                Arg::Skipped => next_arg += 1,
            }
        }

        let mut condition = Map::new();
        condition.insert("@call".to_string(), Value::String(check.name.clone()));
        if let Some(catalog_id) = &catalog_id {
            condition.insert("catalogId".to_string(), Value::String(catalog_id.clone()));
        }
        if !args.is_empty() {
            condition.insert("args".to_string(), Value::Object(args));
        }
        let mut rule = Map::new();
        rule.insert("condition".to_string(), Value::Object(condition));
        if let Some(message) = message {
            rule.insert("message".to_string(), Value::String(message));
        }
        Ok(Value::Object(rule))
    }

    fn compile_check(
        &mut self,
        check: &CheckSuffix,
        component: Value,
    ) -> Result<Vec<Value>, ExpressError> {
        let mut rules = Vec::new();
        let mut function_name = "required".to_string();
        let mut message = None;
        let mut custom_condition = None;

        for (index, arg) in check.args.iter().enumerate() {
            match arg {
                Arg::Positional(Expr {
                    kind: ExprKind::Variable(name),
                    ..
                }) if index == 0 => function_name = name.clone(),
                Arg::Positional(Expr {
                    kind: ExprKind::String(value),
                    ..
                }) => message = Some(value.clone()),
                Arg::Positional(Expr {
                    kind: ExprKind::Call(call),
                    ..
                }) if index == 0 => custom_condition = Some(call.clone()),
                Arg::Named(name, expr) if name == "message" => {
                    message = Some(literal_string(expr, "message")?)
                }
                _ => {}
            }
        }

        let condition = if let Some(call) = custom_condition {
            Value::Object(
                self.compile_function_call(&call.clone(), &self.resolve_function(&call)?)?
                    .to_value()
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            )
        } else {
            let mut args = Map::new();
            if let Some(value) = component.get("value").cloned() {
                args.insert("value".to_string(), value);
            }
            json!({
                "condition": {
                    "@call": function_name,
                    "args": Value::Object(args)
                },
                "message": message
            })
        };

        let mut rule = condition;
        if let Some(map) = rule.as_object_mut() {
            if map.get("message").is_some_and(Value::is_null) {
                map.remove("message");
            }
        }
        rules.push(rule);
        Ok(rules)
    }

    fn passthrough_macro(&mut self, call: &CallExpr, id: String) -> Result<String, ExpressError> {
        if !self.seen_ids.insert(id.clone()) {
            return Err(ExpressError::validation(format!(
                "component id {id:?} is used more than once"
            )));
        }
        let mut component = Map::new();
        component.insert("id".to_string(), Value::String(id.clone()));
        component.insert("component".to_string(), Value::String(call.name.clone()));
        for arg in &call.args {
            match arg {
                Arg::Named(name, expr) if name != "catalogId" => {
                    component.insert(name.clone(), self.resolve_value(expr)?);
                }
                Arg::Positional(expr) => {
                    let value = self.resolve_value(expr)?;
                    let key = format!("arg{}", component.len());
                    component.insert(key, value);
                }
                _ => {}
            }
        }
        self.components.push(Value::Object(component));
        Ok(id)
    }

    fn expand_macro(&mut self, call: &CallExpr, id: String) -> Result<String, ExpressError> {
        let registry = self
            .macros
            .ok_or_else(|| ExpressError::validation(format!("unknown macro {}", call.name)))?;
        let definition = registry
            .get(&call.name)
            .ok_or_else(|| ExpressError::validation(format!("unknown macro {}", call.name)))?
            .clone();

        let mut values = HashMap::new();
        let mut positional = 0usize;
        for arg in &call.args {
            match arg {
                Arg::Named(name, expr) => {
                    values.insert(name.clone(), self.resolve_value(expr)?);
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
                    values.insert(param.name.clone(), self.resolve_value(expr)?);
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
                coerce_macro_value(param, value).map_err(|message| {
                    ExpressError::validation(message).with_signature(definition.signature())
                })?;
            }
        }
        if let Some(catalog_id) = &definition.catalog_id {
            if self.catalogs.catalog(catalog_id).is_none() {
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
            .catalogs
            .component(&template.component, catalog_id)
            .cloned()
            .map_err(|error| {
                ExpressError::validation(format!(
                    "macro expands to unknown component {:?}",
                    template.component
                ))
                .with_signature(error.message)
            })?;

        if !self.seen_ids.insert(id.to_string()) {
            return Err(ExpressError::validation(format!(
                "component id {id:?} is used more than once"
            )));
        }
        let mut component = Map::new();
        component.insert("id".to_string(), Value::String(id.to_string()));
        component.insert(
            "component".to_string(),
            Value::String(template.component.clone()),
        );
        if self.catalogs.catalogs().len() > 1
            && Some(definition.catalog_id.as_str()) != self.surface_catalog_id.as_deref()
        {
            component.insert(
                "@catalogId".to_string(),
                Value::String(definition.catalog_id.clone()),
            );
        }
        let index = self.components.len();
        self.components.push(Value::Object(component));

        for (name, value) in &template.args {
            let property = definition.property(name).ok_or_else(|| {
                ExpressError::validation(format!(
                    "macro template component {} has no property {name:?}",
                    template.component
                ))
            })?;
            let kind = property.kind;
            let resolved = self.expand_template_value(
                value,
                TemplateValueContext {
                    parent_id: id,
                    property: name,
                    kind,
                    params: values,
                    index: None,
                    catalog_id,
                },
            )?;
            if let Some(map) = self.components[index].as_object_mut() {
                map.insert(name.clone(), resolved);
            }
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
                Value::String(text) => Ok(Value::String(interpolate(text, ctx.params)?)),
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

fn validate_expression_names(expr: &Expr, catalogs: &CatalogSet) -> Result<(), ExpressError> {
    match &expr.kind {
        ExprKind::Call(call) => {
            if call.name.starts_with('@') {
                if call.name != "@index" {
                    return Err(ExpressError::validation(format!(
                        "Unknown system function {:?}",
                        call.name
                    )));
                }
                for arg in &call.args {
                    if matches!(arg, Arg::Named(name, _) if name == "catalogId") {
                        return Err(ExpressError::validation(
                            "system functions do not take a catalogId",
                        ));
                    }
                }
            } else if call.name != "Event"
                && call.name != "_template"
                && !catalogs.has_component(&call.name)
                && !catalogs.has_function(&call.name)
            {
                return Err(ExpressError::validation(format!(
                    "unknown component or function {:?}",
                    call.name
                )));
            }
            for arg in &call.args {
                match arg {
                    Arg::Positional(value) | Arg::Named(_, value) => {
                        validate_expression_names(value, catalogs)?;
                    }
                    Arg::Skipped => {}
                }
            }
        }
        ExprKind::List(items) => {
            for item in items {
                validate_expression_names(item, catalogs)?;
            }
        }
        ExprKind::Map(entries) => {
            for (_, value) in entries {
                validate_expression_names(value, catalogs)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_extension_value(value: &Value) -> Result<(), ExpressError> {
    match value {
        Value::Object(map) => {
            if map.contains_key("@call")
                || map.contains_key("@path")
                || map.contains_key("event")
                || map.contains_key("functionCall")
            {
                return Err(ExpressError::validation(
                    "extensions must contain plain metadata, not actions or bindings",
                ));
            }
            for nested in map.values() {
                validate_extension_value(nested)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                validate_extension_value(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn validate_enum_value(property: &PropertyDef, value: &Value) -> Result<(), ExpressError> {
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

fn collect_template_ids(program: &Program, catalogs: &CatalogSet) -> HashSet<String> {
    let mut ids = HashSet::new();
    for statement in &program.statements {
        match statement {
            Stmt::Assign { value, .. } => {
                if let ExprKind::Call(call) = &value.kind {
                    collect_template_ids_in_call(call, catalogs, &mut ids);
                }
            }
            Stmt::Call { call, .. } => {
                collect_template_ids_in_call(call, catalogs, &mut ids);
            }
            _ => {}
        }
    }
    ids
}

fn collect_template_ids_in_call(call: &CallExpr, catalogs: &CatalogSet, ids: &mut HashSet<String>) {
    if call.name == "_template" {
        if let Some(Arg::Positional(Expr {
            kind: ExprKind::Variable(name),
            ..
        })) = call.args.get(1)
        {
            ids.insert(name.clone());
        }
    }
    for arg in &call.args {
        if let Arg::Positional(Expr {
            kind: ExprKind::Call(inner),
            ..
        }) = arg
        {
            collect_template_ids_in_call(inner, catalogs, ids);
        }
    }
    let _ = catalogs;
}

fn interpolate(text: &str, params: &HashMap<String, Value>) -> Result<String, ExpressError> {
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
        let value = params.get(name).ok_or_else(|| {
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

fn coerce_macro_value(param: &super::macros::MacroParam, value: &Value) -> Result<(), String> {
    if value.is_object() && (value.get("@path").is_some() || value.get("@call").is_some()) {
        return Ok(());
    }
    let ok = match param.ty {
        super::macros::MacroParamType::String => value.is_string(),
        super::macros::MacroParamType::Number => value.is_number(),
        super::macros::MacroParamType::Boolean => value.is_boolean(),
        super::macros::MacroParamType::Any => true,
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "macro argument {:?} expects {:?}",
            param.name, param.ty
        ))
    }
}

fn normalize_path(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    }
}

fn literal_string(expr: &Expr, context: &str) -> Result<String, ExpressError> {
    match &expr.kind {
        ExprKind::String(value) => Ok(value.clone()),
        _ => Err(ExpressError::validation(format!(
            "{context} must be a string literal"
        ))),
    }
}

fn set_path(root: &mut Value, path: &str, value: Value) -> Result<(), ExpressError> {
    if path == "/" || path.is_empty() {
        *root = value;
        return Ok(());
    }
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        *root = value;
        return Ok(());
    }
    set_segments(root, &segments, value);
    Ok(())
}

fn set_segments(current: &mut Value, segments: &[&str], value: Value) {
    if segments.is_empty() {
        *current = value;
        return;
    }
    let segment = segments[0];
    if let Ok(index) = segment.parse::<usize>() {
        if !matches!(current, Value::Array(_)) {
            *current = Value::Array(Vec::new());
        }
        if let Value::Array(array) = current {
            while array.len() <= index {
                array.push(Value::Null);
            }
            if segments.len() == 1 {
                array[index] = value;
            } else {
                if !array[index].is_object() && !array[index].is_array() {
                    array[index] = Value::Object(Map::new());
                }
                set_segments(&mut array[index], &segments[1..], value);
            }
        }
    } else {
        if !matches!(current, Value::Object(_)) {
            *current = Value::Object(Map::new());
        }
        if let Value::Object(object) = current {
            if segments.len() == 1 {
                object.insert(segment.to_string(), value);
            } else {
                let entry = object
                    .entry(segment.to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                set_segments(entry, &segments[1..], value);
            }
        }
    }
}

trait FunctionCallExt {
    fn to_value(&self) -> Value;
}

impl FunctionCallExt for FunctionCall {
    fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("@call".to_string(), Value::String(self.call.clone()));
        if let Some(catalog_id) = &self.catalog_id {
            map.insert("catalogId".to_string(), Value::String(catalog_id.clone()));
        }
        if let Some(args) = &self.args {
            map.insert("args".to_string(), args.clone());
        }
        Value::Object(map)
    }
}
