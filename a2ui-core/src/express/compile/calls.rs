use std::collections::HashSet;

use serde_json::{json, Map, Value};

use a2ui_types::v10::common_types::FunctionCall;

use super::super::ast::*;
use super::super::catalog::FunctionDef;
use super::super::error::ExpressError;
use super::literal_string;
use super::surface::SurfaceCompiler;

pub(super) struct CallCompiler<'a, 'b> {
    compiler: &'b mut SurfaceCompiler<'a>,
}

impl<'a, 'b> CallCompiler<'a, 'b> {
    pub(super) fn new(compiler: &'b mut SurfaceCompiler<'a>) -> Self {
        Self { compiler }
    }

    pub(super) fn compile_action(&mut self, expr: &Expr) -> Result<Value, ExpressError> {
        if let ExprKind::Call(call) = &expr.kind {
            if call.name == "Event" {
                return self.compile_event(call);
            }
            if !call.name.starts_with('@') {
                let function = self.resolve_function(call)?;
                let compiled = self
                    .compile_function_call(call, function)?
                    .into_json_value();
                return Ok(json!({ "functionCall": compiled }));
            }
        }
        self.compiler.resolve_value(expr)
    }

    pub(super) fn compile_event(&mut self, call: &CallExpr) -> Result<Value, ExpressError> {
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
                    let value = self.compiler.resolve_value(expr)?;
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
                    let value = self.compiler.resolve_value(expr)?;
                    if context.replace(value).is_some() {
                        return Err(ExpressError::validation(
                            "Event context is supplied more than once",
                        ));
                    }
                }
                Arg::Named(key, expr) if key == "userMessage" => {
                    let value = self.compiler.resolve_value(expr)?;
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

    pub(super) fn compile_system_call(&mut self, call: &CallExpr) -> Result<Value, ExpressError> {
        if call.name != "@index" {
            return Err(ExpressError::validation(format!(
                "Unknown system function {:?}",
                call.name
            )));
        }
        if !self.compiler.in_template() {
            return Err(ExpressError::validation(
                "@index is only valid inside a _template child",
            ));
        }
        let mut args = Map::new();
        for (index, arg) in call.args.iter().enumerate() {
            match arg {
                Arg::Named(name, expr) => {
                    if name == "catalogId" {
                        return Err(ExpressError::validation(
                            "system functions do not take a catalogId",
                        ));
                    }
                    if name != "offset" {
                        return Err(ExpressError::validation(format!(
                            "unknown @index argument {name:?}"
                        )));
                    }
                    args.insert(name.clone(), self.compiler.resolve_value(expr)?);
                }
                Arg::Positional(expr) if index == 0 => {
                    args.insert("offset".to_string(), self.compiler.resolve_value(expr)?);
                }
                _ => {}
            }
        }
        if args.is_empty() {
            Ok(json!({ "@call": call.name }))
        } else {
            Ok(json!({ "@call": call.name, "args": Value::Object(args) }))
        }
    }

    pub(super) fn resolve_function(
        &self,
        call: &CallExpr,
    ) -> Result<&'a FunctionDef, ExpressError> {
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
            ) if name == "catalogId" => Some(value.as_str()),
            _ => None,
        });
        self.compiler
            .catalogs()
            .function(&call.name, explicit.or(self.compiler.surface_catalog_id()))
            .map_err(|error| error.with_signature(format!("{}(...)", call.name)))
    }

    pub(super) fn compile_function_call(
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
                    let Some(definition) = function.arg(name) else {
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
                        self.compiler
                            .compile_value(expr, definition.kind, "", name, None)?,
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
                        self.compiler.compile_value(
                            expr,
                            definition.kind,
                            "",
                            &definition.name,
                            None,
                        )?,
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
            if self.compiler.catalogs().catalogs().len() > 1 {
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
}
