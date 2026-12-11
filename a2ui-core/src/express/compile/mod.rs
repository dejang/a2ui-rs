mod calls;
mod checks;
mod macro_expander;
mod matching;
mod surface;

use serde_json::{json, Map, Value};

use a2ui_types::common::SurfaceId;
use a2ui_types::v10::agent_to_renderer as v10;

use super::ast::*;
use super::catalog::CatalogSet;
use super::error::ExpressError;
use super::macros::MacroRegistry;

use self::calls::CallCompiler;
use self::surface::SurfaceCompiler;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MacroErrorPolicy {
    #[default]
    Raise,
    Passthrough,
}

#[derive(Debug, Clone, Default)]
pub struct CompileOptions {
    pub surface_id: Option<String>,
    pub surface_catalog_id: Option<String>,
    pub update: Option<bool>,
    pub send_data_model: Option<bool>,
    pub macro_error_policy: MacroErrorPolicy,
}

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

impl CompileOptions {
    pub fn compile(
        &self,
        program: &Program,
        catalogs: &CatalogSet,
        macros: Option<&MacroRegistry>,
    ) -> Result<CompiledBlock, ExpressError> {
        if program.statements.is_empty() {
            return Err(ExpressError::parse("empty Express block"));
        }

        let surface_positions: Vec<usize> = program
            .statements
            .iter()
            .enumerate()
            .filter_map(|(index, statement)| {
                matches!(statement, Stmt::Surface { .. }).then_some(index)
            })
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
                    let block = self.compile_single(&prefix, catalogs, macros)?;
                    if first_surface.is_none() {
                        first_surface = Some(block.surface_id.clone());
                    }
                    messages.extend(block.messages);
                    components.extend(block.components);
                }
                let group_program = Program {
                    statements: program.statements[position..end].to_vec(),
                };
                let block = self.compile_single(&group_program, catalogs, macros)?;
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
        self.compile_single(program, catalogs, macros)
    }

    fn compile_single(
        &self,
        program: &Program,
        catalogs: &CatalogSet,
        macros: Option<&MacroRegistry>,
    ) -> Result<CompiledBlock, ExpressError> {
        let mut surface_stmt: Option<(String, Vec<Arg>)> = None;
        let mut surface_extensions: Option<Expr> = None;
        let mut update = self.update.unwrap_or(false);
        let mut send_data_model = self.send_data_model;
        let mut selected_catalog = self.surface_catalog_id.clone();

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
            .or_else(|| self.surface_id.clone())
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

        let mut scope = SurfaceCompiler::new(
            catalogs,
            macros,
            surface_catalog_id.clone(),
            program.template_ids(),
            self.macro_error_policy,
        );

        let mut component_vars: Vec<(String, CallExpr)> = Vec::new();
        let mut data_assignments: Vec<(String, Expr)> = Vec::new();
        let mut tails: Vec<Tail> = Vec::new();
        for statement in &program.statements {
            match statement {
                Stmt::Surface { .. } => {}
                Stmt::DeleteSurface { surface_id, .. } => {
                    tails.push(Tail::Delete(surface_id.clone()));
                }
                Stmt::Assign {
                    target: AssignTarget::Path(path),
                    value,
                    ..
                } => data_assignments.push((normalize_path(path), value.clone())),
                Stmt::Assign {
                    target: AssignTarget::Variable(name),
                    value,
                    span,
                } => {
                    if let ExprKind::Call(call) = &value.kind {
                        let is_component = catalogs.has_component(&call.name)
                            || macros.is_some_and(|macros| macros.has_macro(&call.name));
                        if is_component {
                            scope.register_component_var(name.clone(), *span)?;
                            component_vars.push((name.clone(), call.clone()));
                            continue;
                        }
                    }
                    validate_expression_names(value, catalogs)?;
                    scope.register_variable(name.clone(), value.clone())?;
                }
                Stmt::Call { call, .. } => tails.push(Tail::Call(call.clone())),
            }
        }
        for (name, call) in &component_vars {
            scope.compile_component(call, name.clone())?;
        }

        let mut data_model = Value::Object(Map::new());
        let mut segments: Vec<&str> = Vec::new();
        for (path, expr) in &data_assignments {
            let value = scope.resolve_value(expr)?;
            if path == "/" && !value.is_object() {
                return Err(ExpressError::validation(
                    "a root data-model assignment must be an object",
                ));
            }
            if path == "/" || path.is_empty() {
                data_model = value;
            } else {
                segments.clear();
                segments.extend(path.split('/').filter(|segment| !segment.is_empty()));
                if segments.is_empty() {
                    data_model = value;
                } else {
                    set_segments(&mut data_model, &segments, value);
                }
            }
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

        let has_root = scope.has_component_var("root");
        let create = has_root && !update;
        let mut messages = Vec::new();

        if create {
            messages.push(v10::AgentToRendererMessage {
                version: "1.0".to_string(),
                create_surface: Some(v10::CreateSurface {
                    surface_id: SurfaceId::new(surface_id.clone()),
                    catalog_id: surface_catalog_id.clone(),
                    send_data_model,
                    components: if scope.components().is_empty() {
                        None
                    } else {
                        Some(scope.components().to_vec())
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
            if !scope.components().is_empty() {
                messages.push(v10::AgentToRendererMessage {
                    version: "1.0".to_string(),
                    create_surface: None,
                    update_components: Some(v10::UpdateComponents {
                        surface_id: SurfaceId::new(surface_id.clone()),
                        components: scope.components().to_vec(),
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
        for tail in &tails {
            match tail {
                Tail::Call(call) => {
                    if call.name.starts_with('@') {
                        return Err(ExpressError::validation(
                            "system functions cannot be called as standalone statements",
                        ));
                    }
                    call_index += 1;
                    let mut calls = CallCompiler::new(&mut scope);
                    let function = calls.resolve_function(call)?;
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
                    let call_function = calls
                        .compile_function_call(call, function)?
                        .with_default_catalog_id(&function.catalog_id);
                    messages.push(v10::AgentToRendererMessage {
                        version: "1.0".to_string(),
                        create_surface: None,
                        update_components: None,
                        update_data_model: None,
                        delete_surface: None,
                        call_renderer_function: Some(v10::CallRendererFunction {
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
            components: scope.into_components(),
            data_model,
        })
    }
}

pub(super) fn validate_extension_value(value: &Value) -> Result<(), ExpressError> {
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

pub(super) fn normalize_path(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    }
}

pub(super) fn literal_string(expr: &Expr, context: &str) -> Result<String, ExpressError> {
    match &expr.kind {
        ExprKind::String(value) => Ok(value.clone()),
        _ => Err(ExpressError::validation(format!(
            "{context} must be a string literal"
        ))),
    }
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
