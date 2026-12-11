//! Runs the upstream Express compiler conformance cases that target a local
//! v1.0 catalog. This is a subset runner: cases needing the legacy v0.9
//! envelope, inline command-line arguments, or an upstream-only fixture are
//! skipped and counted, not silently passed.

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use a2ui_core::express::{compile_str, CatalogSet, CompileOptions, ExpressErrorKind};
    use serde_yaml::Value as Yaml;

    fn get<'a>(value: &'a Yaml, key: &str) -> Option<&'a Yaml> {
        value.get(key)
    }

    fn as_str(value: &Yaml) -> Option<&str> {
        value.as_str()
    }

    #[test]
    fn upstream_express_compiler_cases() {
        let text = include_str!("data/conformance/express_compiler.yaml");
        let cases: Vec<Yaml> = serde_yaml::from_str(text).expect("conformance YAML parses");
        let mut ran = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();
        let mut catalog_args: Vec<&Yaml> = Vec::new();
        let mut catalog_values = Vec::new();

        for case in &cases {
            let name = get(case, "name").and_then(as_str).unwrap_or("<unnamed>");
            if get(case, "action").and_then(as_str) != Some("compile") {
                skipped += 1;
                continue;
            }
            let args = get(case, "args").unwrap_or(&Yaml::Null);
            if get(args, "format").and_then(as_str) != Some("express") {
                skipped += 1;
                continue;
            }
            catalog_args.clear();
            if let Some(list) = get(args, "catalogs") {
                if let Some(items) = list.as_sequence() {
                    catalog_args.extend(items.iter());
                }
            } else if let Some(catalog) = get(args, "catalog") {
                catalog_args.push(catalog);
            } else {
                skipped += 1;
                continue;
            }
            let Some(input) = get(case, "input").and_then(as_str) else {
                skipped += 1;
                continue;
            };

            catalog_values.clear();
            let mut missing = false;
            for catalog_arg in &catalog_args {
                match catalog_arg {
                    Yaml::String(path) => {
                        if path.contains("v0_9") || path.contains("v09") {
                            missing = true;
                            break;
                        }
                        let file = path.rsplit('/').next().unwrap_or(path);
                        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                            .join("tests/data/conformance/catalogs")
                            .join(file);
                        if !path.exists() {
                            missing = true;
                            break;
                        }
                        catalog_values.push(
                            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap(),
                        );
                    }
                    other => catalog_values.push(serde_json::to_value(other).unwrap()),
                }
            }
            if missing {
                skipped += 1;
                continue;
            }
            let catalogs = match CatalogSet::from_json(std::mem::take(&mut catalog_values)) {
                Ok(catalogs) => catalogs,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };

            let has_expect = get(case, "expect").is_some();
            let has_error = get(case, "expect_error").is_some();
            if !has_expect && !has_error {
                skipped += 1;
                continue;
            }

            ran += 1;
            let result = compile_str(input, &catalogs, None, &CompileOptions::default());
            if let Some(expected) = get(case, "expect") {
                let expected_json = serde_json::to_value(expected).unwrap();
                match result {
                    Ok(block) => {
                        let actual = serde_json::to_value(&block.messages).unwrap();
                        if actual != expected_json {
                            failures.push(format!(
                                "{name}\nexpected: {expected_json}\nactual:   {actual}"
                            ));
                        }
                    }
                    Err(error) => failures.push(format!("{name}\nerror: {error}")),
                }
            } else if let Some(expected_error) = get(case, "expect_error") {
                let expected_category = get(expected_error, "category")
                    .and_then(as_str)
                    .unwrap_or("ValidationError");
                let expected_message = get(expected_error, "message").and_then(as_str);
                match result {
                    Ok(block) => failures.push(format!(
                        "{name}\nexpected {expected_category}, but compiled: {:?}",
                        block.messages
                    )),
                    Err(error) => {
                        let category = match error.kind {
                            ExpressErrorKind::Parse => "ParseError",
                            ExpressErrorKind::Validation => "ValidationError",
                        };
                        if category != expected_category {
                            failures.push(format!(
                                "{name}\nexpected {expected_category}, got {category}: {error}"
                            ));
                        } else if let Some(message) = expected_message {
                            if !error.message.contains(message) {
                                failures.push(format!(
                                    "{name}\nexpected error containing {message:?}, got {error}"
                                ));
                            }
                        }
                    }
                }
            }
        }

        eprintln!("ran {ran} upstream cases, skipped {skipped}");
        if !failures.is_empty() {
            panic!(
                "{} of {ran} conformance cases failed:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }
}
