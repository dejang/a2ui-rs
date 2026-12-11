//! Catalog views used by Express prompt generation, compilation, and validation.

use std::collections::{BTreeSet, HashMap};

use serde_json::Value;

use super::error::ExpressError;

/// The kind of value a catalog property accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyKind {
    Child,
    ChildList,
    Action,
    DynamicString,
    DynamicNumber,
    DynamicBoolean,
    DynamicStringList,
    DataBinding,
    Value,
}

/// One catalog-declared property.
#[derive(Debug, Clone)]
pub struct PropertyDef {
    pub name: String,
    pub kind: PropertyKind,
    pub required: bool,
    pub schema: Value,
}

/// A component definition in a catalog.
#[derive(Debug, Clone)]
pub struct ComponentDef {
    pub name: String,
    pub catalog_id: String,
    pub description: Option<String>,
    pub properties: Vec<PropertyDef>,
    pub required: BTreeSet<String>,
    pub checkable: bool,
}

impl ComponentDef {
    pub fn signature(&self) -> String {
        format_signature(&self.name, &self.properties)
    }

    fn from_schema(catalog_id: &str, name: &str, schema: &Value) -> Self {
        let mut collector = ComponentPropertyCollector::default();
        collector.collect(schema);
        let (properties, required) = collector.into_parts();

        Self {
            name: name.to_string(),
            catalog_id: catalog_id.to_string(),
            description: schema
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            properties,
            required,
            checkable: has_checkable(schema),
        }
    }

    /// Catalog properties in document order (the positional argument order).
    pub fn positional_properties(&self) -> impl Iterator<Item = &PropertyDef> {
        self.properties.iter()
    }

    pub fn property(&self, name: &str) -> Option<&PropertyDef> {
        self.properties
            .iter()
            .find(|property| property.name == name)
    }
}

/// A function definition in a catalog.
#[derive(Debug, Clone)]
pub struct FunctionDef {
    pub name: String,
    pub catalog_id: String,
    pub description: Option<String>,
    pub args: Vec<PropertyDef>,
    arg_indices: HashMap<String, usize>,
    pub required: BTreeSet<String>,
    pub return_type: Option<String>,
    pub allowed_callers: Option<String>,
    pub requires_user_activation: bool,
}

impl FunctionDef {
    pub fn signature(&self) -> String {
        format_signature(&self.name, &self.args)
    }

    pub fn arg(&self, name: &str) -> Option<&PropertyDef> {
        self.arg_indices
            .get(name)
            .and_then(|&index| self.args.get(index))
    }
    fn from_schema(catalog_id: &str, name: &str, schema: &Value) -> Self {
        let args_schema = schema
            .get("properties")
            .and_then(|properties| properties.get("args"));
        let required: BTreeSet<String> = args_schema
            .and_then(|args| args.get("required"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let mut args = Vec::new();
        let mut arg_indices = HashMap::new();
        if let Some(map) = args_schema
            .and_then(|args| args.get("properties"))
            .and_then(Value::as_object)
        {
            for (arg_name, arg_schema) in map {
                arg_indices.insert(arg_name.clone(), args.len());
                args.push(PropertyDef {
                    name: arg_name.clone(),
                    kind: property_kind(arg_schema),
                    required: required.contains(arg_name),
                    schema: arg_schema.clone(),
                });
            }
        }

        Self {
            name: name.to_string(),
            catalog_id: catalog_id.to_string(),
            description: schema
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            args,
            arg_indices,
            required,
            return_type: schema
                .get("returnType")
                .and_then(Value::as_str)
                .map(str::to_string),
            allowed_callers: schema
                .get("allowedCallers")
                .and_then(Value::as_str)
                .map(str::to_string),
            requires_user_activation: schema
                .get("requiresUserActivation")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

/// A parsed catalog definition.
#[derive(Debug, Clone)]
pub struct CatalogView {
    pub catalog_id: String,
    pub protocol_version: String,
    pub instructions: Option<String>,
    pub components: Vec<ComponentDef>,
    pub functions: Vec<FunctionDef>,
    raw: Value,
}

impl CatalogView {
    /// Parse a catalog JSON document.
    pub fn from_json(raw: Value) -> Result<Self, ExpressError> {
        let catalog_id = raw
            .get("catalogId")
            .and_then(Value::as_str)
            .ok_or_else(|| ExpressError::validation("catalog has no \"catalogId\""))?
            .to_string();
        let protocol_version = raw
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("0.9")
            .to_string();
        if protocol_version != "1.0" {
            return Err(ExpressError::validation(format!(
                "catalog {catalog_id:?} targets A2UI {protocol_version}; Express requires a 1.0 catalog"
            )));
        }

        let mut components = Vec::new();
        if let Some(map) = raw.get("components").and_then(Value::as_object) {
            for (name, schema) in map {
                components.push(ComponentDef::from_schema(&catalog_id, name, schema));
            }
        }

        let mut functions = Vec::new();
        if let Some(map) = raw.get("functions").and_then(Value::as_object) {
            for (name, schema) in map {
                functions.push(FunctionDef::from_schema(&catalog_id, name, schema));
            }
        }

        Ok(Self {
            catalog_id,
            protocol_version,
            instructions: raw
                .get("instructions")
                .and_then(Value::as_str)
                .map(str::to_string),
            components,
            functions,
            raw,
        })
    }

    /// The raw catalog document, for schema validation.
    pub fn raw(&self) -> &Value {
        &self.raw
    }

    pub fn component(&self, name: &str) -> Option<&ComponentDef> {
        self.components
            .iter()
            .find(|component| component.name == name)
    }

    pub fn function(&self, name: &str) -> Option<&FunctionDef> {
        self.functions.iter().find(|function| function.name == name)
    }
}

/// A set of catalogs active for one surface or session.
#[derive(Debug, Clone, Default)]
pub struct CatalogSet {
    catalogs: Vec<CatalogView>,
}

impl CatalogSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_json(catalogs: impl IntoIterator<Item = Value>) -> Result<Self, ExpressError> {
        let mut set = Self::new();
        for catalog in catalogs {
            set.add(CatalogView::from_json(catalog)?);
        }
        Ok(set)
    }

    pub fn add(&mut self, catalog: CatalogView) {
        self.catalogs.push(catalog);
    }

    pub fn catalogs(&self) -> &[CatalogView] {
        &self.catalogs
    }

    pub fn is_empty(&self) -> bool {
        self.catalogs.is_empty()
    }

    pub fn catalog(&self, id: &str) -> Option<&CatalogView> {
        self.catalogs
            .iter()
            .find(|catalog| catalog.catalog_id == id)
    }

    /// Whether any active catalog declares a component with this name.
    pub fn has_component(&self, name: &str) -> bool {
        self.catalogs
            .iter()
            .any(|catalog| catalog.component(name).is_some())
    }

    /// Whether any active catalog declares a function with this name.
    pub fn has_function(&self, name: &str) -> bool {
        self.catalogs
            .iter()
            .any(|catalog| catalog.function(name).is_some())
    }

    pub fn component(
        &self,
        name: &str,
        catalog_id: Option<&str>,
    ) -> Result<&ComponentDef, ExpressError> {
        self.resolve_entry("component", name, catalog_id, |catalog| {
            catalog.component(name)
        })
    }

    pub fn function(
        &self,
        name: &str,
        catalog_id: Option<&str>,
    ) -> Result<&FunctionDef, ExpressError> {
        self.resolve_entry("function", name, catalog_id, |catalog| {
            catalog.function(name)
        })
    }

    pub fn component_names(&self) -> Vec<String> {
        self.collect_names(|catalog| catalog.components.iter().map(|c| c.name.as_str()))
    }

    pub fn function_names(&self) -> Vec<String> {
        self.collect_names(|catalog| catalog.functions.iter().map(|f| f.name.as_str()))
    }

    fn resolve_entry<'a, T>(
        &'a self,
        kind: &str,
        name: &str,
        catalog_id: Option<&str>,
        lookup: impl Fn(&'a CatalogView) -> Option<&'a T>,
    ) -> Result<&'a T, ExpressError> {
        if let Some(id) = catalog_id {
            let catalog = self
                .catalog(id)
                .ok_or_else(|| ExpressError::validation(format!("unknown catalogId {id:?}")))?;
            return lookup(catalog).ok_or_else(|| {
                ExpressError::validation(format!(
                    "{kind} {name:?} is not declared in catalog {id:?}"
                ))
            });
        }
        let mut matches = self.catalogs.iter().filter_map(lookup);
        match (matches.next(), matches.next()) {
            (Some(found), None) => Ok(found),
            (None, _) => Err(ExpressError::validation(format!("unknown {kind} {name:?}"))),
            (Some(_), Some(_)) => Err(ExpressError::validation(format!(
                "{kind} {name:?} is declared in multiple catalogs; add catalogId=..."
            ))),
        }
    }

    fn collect_names<'a, I>(&'a self, extract: impl Fn(&'a CatalogView) -> I) -> Vec<String>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut names = BTreeSet::new();
        for catalog in &self.catalogs {
            names.extend(extract(catalog));
        }
        names.into_iter().map(str::to_string).collect()
    }

    /// The catalog ID to use as the surface default: the only catalog, or the
    /// explicitly selected one. Multiple catalogs have no default.
    pub fn surface_default(&self, selected: Option<&str>) -> Option<String> {
        if let Some(id) = selected {
            return self.catalog(id).map(|catalog| catalog.catalog_id.clone());
        }
        if self.catalogs.len() == 1 {
            return Some(self.catalogs[0].catalog_id.clone());
        }
        None
    }

    /// A map of catalog ID to raw catalog, for validation callbacks.
    pub fn raw_by_id(&self) -> HashMap<String, Value> {
        self.catalogs
            .iter()
            .map(|catalog| (catalog.catalog_id.clone(), catalog.raw.clone()))
            .collect()
    }
}

pub(crate) trait SignatureParam {
    fn param_name(&self) -> &str;
    fn is_required(&self) -> bool;
}

impl SignatureParam for PropertyDef {
    fn param_name(&self) -> &str {
        &self.name
    }

    fn is_required(&self) -> bool {
        self.required
    }
}

pub(crate) fn format_signature(name: &str, params: &[impl SignatureParam]) -> String {
    let mut out = String::from(name);
    out.push('(');
    for (index, param) in params.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(param.param_name());
        if !param.is_required() {
            out.push('?');
        }
    }
    out.push(')');
    out
}

fn has_checkable(schema: &Value) -> bool {
    if schema
        .get("$ref")
        .and_then(Value::as_str)
        .is_some_and(|reference| reference.ends_with("/Checkable"))
    {
        return true;
    }
    if schema
        .get("properties")
        .and_then(|properties| properties.get("@checks"))
        .is_some()
    {
        return true;
    }
    schema
        .get("allOf")
        .and_then(Value::as_array)
        .is_some_and(|branches| branches.iter().any(has_checkable))
}

#[derive(Default)]
struct ComponentPropertyCollector {
    properties: Vec<PropertyDef>,
    required: BTreeSet<String>,
    seen: std::collections::HashSet<String>,
}

impl ComponentPropertyCollector {
    fn collect(&mut self, schema: &Value) {
        if let Some(branches) = schema.get("allOf").and_then(Value::as_array) {
            for branch in branches {
                self.collect(branch);
            }
        }
        if let Some(items) = schema.get("required").and_then(Value::as_array) {
            for item in items.iter().filter_map(Value::as_str) {
                self.required.insert(item.to_string());
            }
        }
        if let Some(map) = schema.get("properties").and_then(Value::as_object) {
            for (property_name, property_schema) in map {
                if property_name == "component"
                    || property_name == "id"
                    || property_name.starts_with('@')
                {
                    continue;
                }
                if !self.seen.insert(property_name.clone()) {
                    continue;
                }
                self.properties.push(PropertyDef {
                    name: property_name.clone(),
                    kind: property_kind(property_schema),
                    required: false,
                    schema: property_schema.clone(),
                });
            }
        }
    }

    fn into_parts(mut self) -> (Vec<PropertyDef>, BTreeSet<String>) {
        for property in &mut self.properties {
            property.required = self.required.contains(&property.name);
        }
        (self.properties, self.required)
    }
}

fn property_kind(schema: &Value) -> PropertyKind {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        if reference.ends_with("/Child") {
            return PropertyKind::Child;
        }
        if reference.ends_with("/ChildList") {
            return PropertyKind::ChildList;
        }
        if reference.ends_with("/Action") {
            return PropertyKind::Action;
        }
        if reference.ends_with("/DynamicString") {
            return PropertyKind::DynamicString;
        }
        if reference.ends_with("/DynamicNumber") {
            return PropertyKind::DynamicNumber;
        }
        if reference.ends_with("/DynamicBoolean") {
            return PropertyKind::DynamicBoolean;
        }
        if reference.ends_with("/DynamicStringList") {
            return PropertyKind::DynamicStringList;
        }
        if reference.ends_with("/DataBinding") {
            return PropertyKind::DataBinding;
        }
    }
    if schema.get("type").and_then(Value::as_str) == Some("array")
        && schema
            .get("items")
            .and_then(|items| items.get("$ref"))
            .and_then(Value::as_str)
            .is_some_and(|reference| reference.ends_with("/ComponentId"))
    {
        return PropertyKind::ChildList;
    }
    PropertyKind::Value
}
