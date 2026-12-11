//! A2UI Express: prompt generation, compilation, decompilation, and streaming.
//!
//! Express is an inference-side notation. This module turns an Express block
//! into stable A2UI 1.0 wire messages; it never sends anything and holds no
//! session state.

pub mod ast;
pub mod catalog;
pub mod compile;
pub mod decompile;
pub mod error;
pub mod macros;
pub mod parser;
pub mod prompt;
pub mod response;

pub use ast::{Arg, CallExpr, Expr, ExprKind, Program, Stmt};
pub use catalog::{CatalogSet, CatalogView, ComponentDef, FunctionDef, PropertyKind};
pub use compile::{CompileOptions, CompiledBlock, MacroErrorPolicy};
pub use decompile::decompile;
pub use error::{ExpressError, ExpressErrorKind, RefinementHint};
pub use macros::{
    MacroDef, MacroParam, MacroParamType, MacroRegistry, TemplateComponent, TemplateValue,
    TransformOp,
};
pub use parser::parse;
pub use prompt::{build_express_prompt, build_express_prompt_from_json};
pub use response::{
    parse_response, unwrap_response, wrap_response, ExpressStream, ParsedResponse, Part,
    SentinelTags, StreamEvent,
};

/// Parse and compile one Express block in a single call.
pub fn compile_str(
    source: &str,
    catalogs: &CatalogSet,
    macros: Option<&MacroRegistry>,
    options: &CompileOptions,
) -> Result<CompiledBlock, ExpressError> {
    let program = parse(source)?;
    options.compile(&program, catalogs, macros)
}
