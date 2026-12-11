//! Minimal stateful reference core used by the upstream conformance tests.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Default)]
pub struct SurfaceState {
    pub components: Vec<Value>,
    pub data_model: Value,
    pub send_data_model: Option<bool>,
}

impl SurfaceState {
    pub fn components_contain(&self, expected: &Value) -> bool {
        let Some(expected) = expected.as_array() else {
            return false;
        };
        expected.iter().all(|expected_component| {
            let id = expected_component.get("id").and_then(Value::as_str);
            self.components.iter().any(|actual_component| {
                id.is_none() || actual_component.get("id").and_then(Value::as_str) == id
            }) && self.components.iter().any(|actual_component| {
                (id.is_none() || actual_component.get("id").and_then(Value::as_str) == id)
                    && expected_component.as_object().is_some_and(|expected_map| {
                        actual_component.as_object().is_some_and(|actual_map| {
                            expected_map.iter().all(|(key, value)| {
                                actual_map.get(key).is_some_and(|actual| {
                                    if let Some(expected_obj) = value.as_object() {
                                        actual
                                            .as_object()
                                            .is_some_and(|actual_obj| actual_obj == expected_obj)
                                    } else {
                                        actual == value
                                    }
                                })
                            })
                        })
                    })
            })
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct CoreState {
    pub surfaces: BTreeMap<String, SurfaceState>,
}

impl CoreState {
    pub fn process(&mut self, messages: &[Value]) -> Result<(), String> {
        for message in messages {
            if let Some(create) = message.get("createSurface") {
                let surface_id = create
                    .get("surfaceId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "createSurface.surfaceId missing".to_string())?
                    .to_string();
                if self.surfaces.contains_key(&surface_id) {
                    return Err(format!("surface {surface_id:?} already exists"));
                }
                let components = create
                    .get("components")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let data_model = create
                    .get("dataModel")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let mut surface = SurfaceState {
                    components,
                    data_model,
                    send_data_model: create.get("sendDataModel").and_then(Value::as_bool),
                };
                for component in &mut surface.components {
                    normalize_component(component);
                }
                self.surfaces.insert(surface_id, surface);
            } else if let Some(update) = message.get("updateComponents") {
                let surface_id = surface_id(update)?;
                let surface = self
                    .surfaces
                    .get_mut(&surface_id)
                    .ok_or_else(|| format!("surface {surface_id:?} does not exist"))?;
                for mut component in update
                    .get("components")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                {
                    normalize_component(&mut component);
                    let id = component
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if let Some(existing) = surface
                        .components
                        .iter_mut()
                        .find(|existing| existing.get("id").and_then(Value::as_str) == Some(&id))
                    {
                        *existing = component;
                    } else {
                        surface.components.push(component);
                    }
                }
            } else if let Some(update) = message.get("updateDataModel") {
                let surface_id = surface_id(update)?;
                let surface = self
                    .surfaces
                    .get_mut(&surface_id)
                    .ok_or_else(|| format!("surface {surface_id:?} does not exist"))?;
                let path = update.get("path").and_then(Value::as_str).unwrap_or("/");
                if update.get("value") == Some(&Value::Null) {
                    pointer_delete(&mut surface.data_model, path);
                } else {
                    pointer_set(
                        &mut surface.data_model,
                        path,
                        update.get("value").cloned().unwrap_or(Value::Null),
                    )?;
                }
            } else if let Some(delete) = message.get("deleteSurface") {
                let surface_id = surface_id(delete)?;
                self.surfaces.remove(&surface_id);
            }
        }
        Ok(())
    }
}

fn surface_id(value: &Value) -> Result<String, String> {
    value
        .get("surfaceId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "surfaceId missing".to_string())
}

fn normalize_component(component: &mut Value) {
    if let Some(map) = component.as_object_mut() {
        map.remove("catalogId");
        map.remove("@catalogId");
    }
}

pub fn pointer_get<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() || path == "/" {
        return Some(root);
    }
    let mut current = root;
    for raw in path.split('/').skip(1) {
        let segment = raw.replace("~1", "/").replace("~0", "~");
        match current {
            Value::Object(map) => current = map.get(&segment)?,
            Value::Array(items) => {
                let index = segment.parse::<usize>().ok()?;
                current = items.get(index)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

pub fn pointer_set(root: &mut Value, path: &str, value: Value) -> Result<(), String> {
    if path.is_empty() || path == "/" {
        *root = value;
        return Ok(());
    }
    let segments = pointer_segments(path);
    set_segments(root, &segments, value)
}

fn set_segments(current: &mut Value, segments: &[String], value: Value) -> Result<(), String> {
    if segments.is_empty() {
        *current = value;
        return Ok(());
    }
    let segment = &segments[0];
    if let Ok(index) = segment.parse::<usize>() {
        if !matches!(current, Value::Array(_)) {
            *current = Value::Array(Vec::new());
        }
        if let Value::Array(array) = current {
            if index > 10_000 {
                return Err("array index is too large".to_string());
            }
            while array.len() <= index {
                array.push(Value::Null);
            }
            return set_segments(&mut array[index], &segments[1..], value);
        }
        Ok(())
    } else {
        if !matches!(current, Value::Object(_)) {
            *current = Value::Object(Map::new());
        }
        if let Value::Object(map) = current {
            if segments.len() == 1 {
                map.insert(segment.clone(), value);
                return Ok(());
            }
            let entry = map
                .entry(segment.clone())
                .or_insert_with(|| Value::Object(Map::new()));
            return set_segments(entry, &segments[1..], value);
        }
        Ok(())
    }
}

pub fn pointer_delete(root: &mut Value, path: &str) {
    if path.is_empty() || path == "/" {
        *root = json!({});
        return;
    }
    let segments = pointer_segments(path);
    if segments.is_empty() {
        return;
    }
    let mut current = root;
    for segment in &segments[..segments.len() - 1] {
        current = match current {
            Value::Object(map) => match map.get_mut(segment) {
                Some(next) => next,
                None => return,
            },
            Value::Array(items) => match segment
                .parse::<usize>()
                .ok()
                .and_then(|index| items.get_mut(index))
            {
                Some(next) => next,
                None => return,
            },
            _ => return,
        };
    }
    let last = &segments[segments.len() - 1];
    match current {
        Value::Object(map) => {
            map.remove(last);
        }
        Value::Array(items) => {
            if let Ok(index) = last.parse::<usize>() {
                if index < items.len() {
                    items[index] = Value::Null;
                }
            }
        }
        _ => {}
    }
}

fn pointer_segments(path: &str) -> Vec<String> {
    path.split('/')
        .skip(1)
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
        .collect()
}

pub fn resolve_path(path: &str, context: Option<&str>) -> String {
    let mut segments: Vec<&str> = if path.starts_with('/') {
        Vec::new()
    } else {
        context
            .unwrap_or("")
            .split('/')
            .filter(|s| !s.is_empty())
            .collect()
    };
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("/{}", segments.join("/"))
}
