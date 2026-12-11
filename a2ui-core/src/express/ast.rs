//! The Express abstract syntax tree.

use std::collections::HashSet;

/// A source span, in byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub statements: Vec<Stmt>,
}

impl Program {
    pub(crate) fn has_root(&self) -> bool {
        self.statements.iter().any(|statement| {
            matches!(
                statement,
                Stmt::Assign {
                    target: AssignTarget::Variable(name),
                    ..
                } if name == "root"
            )
        })
    }

    pub(crate) fn updates_surface(&self) -> bool {
        self.statements.iter().any(|statement| {
            let Stmt::Surface { args, .. } = statement else {
                return false;
            };
            args.iter().any(|arg| {
                matches!(
                    arg,
                    Arg::Named(name, Expr {
                        kind: ExprKind::Bool(true),
                        ..
                    }) if name == "update"
                )
            })
        })
    }

    pub(crate) fn has_component_assignment(&self, is_component: impl Fn(&str) -> bool) -> bool {
        self.statements.iter().any(|statement| {
            let Stmt::Assign {
                target: AssignTarget::Variable(_),
                value:
                    Expr {
                        kind: ExprKind::Call(call),
                        ..
                    },
                ..
            } = statement
            else {
                return false;
            };
            is_component(&call.name)
        })
    }

    pub(crate) fn template_ids(&self) -> HashSet<String> {
        let mut ids = HashSet::new();
        for statement in &self.statements {
            match statement {
                Stmt::Assign { value, .. } => {
                    if let ExprKind::Call(call) = &value.kind {
                        call.collect_template_ids(&mut ids);
                    }
                }
                Stmt::Call { call, .. } => {
                    call.collect_template_ids(&mut ids);
                }
                _ => {}
            }
        }
        ids
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Surface {
        surface_id: String,
        args: Vec<Arg>,
        span: Span,
    },
    DeleteSurface {
        surface_id: String,
        span: Span,
    },
    Assign {
        target: AssignTarget,
        value: Expr,
        span: Span,
    },
    Call {
        call: CallExpr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum AssignTarget {
    /// `$`-prefixed data-model path, stored without the leading `$`.
    Path(String),
    /// A variable that holds a component, map, event, or check.
    Variable(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    String(String),
    Number(serde_json::Number),
    Bool(bool),
    Null,
    Path(String),
    Variable(String),
    List(Vec<Expr>),
    Map(Vec<(String, Expr)>),
    Call(CallExpr),
    Check(CheckExpr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckExpr {
    pub name: String,
    pub args: Vec<Arg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallExpr {
    pub name: String,
    pub args: Vec<Arg>,
    pub check: Option<CheckSuffix>,
    pub span: Span,
}

impl CallExpr {
    fn collect_template_ids(&self, ids: &mut HashSet<String>) {
        if self.name == "_template" {
            if let Some(Arg::Positional(Expr {
                kind: ExprKind::Variable(name),
                ..
            })) = self.args.get(1)
            {
                ids.insert(name.clone());
            }
        }
        for arg in &self.args {
            if let Arg::Positional(Expr {
                kind: ExprKind::Call(inner),
                ..
            }) = arg
            {
                inner.collect_template_ids(ids);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Positional(Expr),
    Named(String, Expr),
    Skipped,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckSuffix {
    pub args: Vec<Arg>,
    pub span: Span,
}
