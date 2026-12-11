use serde_json::{json, Map, Value};

use super::super::ast::*;
use super::super::catalog::PropertyDef;
use super::super::error::ExpressError;
use super::calls::CallCompiler;
use super::literal_string;
use super::surface::SurfaceCompiler;

pub(super) struct CheckCompiler<'a, 'b> {
    compiler: &'b mut SurfaceCompiler<'a>,
}

impl<'a, 'b> CheckCompiler<'a, 'b> {
    pub(super) fn new(compiler: &'b mut SurfaceCompiler<'a>) -> Self {
        Self { compiler }
    }

    pub(super) fn compile_check_expr(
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
            .compiler
            .catalogs()
            .function(&check.name, explicit_catalog.as_deref())?;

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
        for arg in &check.args {
            match arg {
                Arg::Named(name, expr) if name == "catalogId" => {
                    catalog_id = Some(literal_string(expr, "catalogId")?);
                }
                Arg::Named(name, expr) if name == "message" => {
                    message = Some(literal_string(expr, "message")?);
                }
                Arg::Named(name, expr) => {
                    let definition = function
                        .arg(name)
                        .filter(|definition| definition.name != "value")
                        .ok_or_else(|| {
                            ExpressError::validation(format!(
                                "function {} has no argument {name:?}",
                                function.name
                            ))
                        })?;
                    args.insert(
                        name.clone(),
                        self.compiler
                            .compile_value(expr, definition.kind, "", name, None)?,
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
                            self.compiler.compile_value(
                                expr,
                                definition.kind,
                                "",
                                &definition.name,
                                None,
                            )?,
                        );
                    } else if let ExprKind::String(value) = &expr.kind {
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

    pub(super) fn compile_check_suffix(
        &mut self,
        check: &CheckSuffix,
        component: &Value,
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

        let mut rule = if let Some(call) = custom_condition {
            let mut calls = CallCompiler::new(self.compiler);
            let function = calls.resolve_function(&call)?;
            calls
                .compile_function_call(&call, function)?
                .into_json_value()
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

        if let Some(map) = rule.as_object_mut() {
            if map.get("message").is_some_and(Value::is_null) {
                map.remove("message");
            }
        }
        rules.push(rule);
        Ok(rules)
    }
}
