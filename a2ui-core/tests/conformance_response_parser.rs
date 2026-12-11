//! Runs the upstream Express `unwrap` and `wrap` conformance cases.

#[cfg(test)]
mod tests {
    use a2ui_core::express::{unwrap_response, wrap_response, Part};
    use serde_yaml::Value as Yaml;

    #[test]
    fn upstream_express_response_parser_cases() {
        let text = include_str!("data/conformance/express_response_parser.yaml");
        let cases: Vec<Yaml> = serde_yaml::from_str(text).unwrap();
        let mut ran = 0usize;
        let mut skipped = 0usize;
        let mut failures = Vec::new();

        for case in &cases {
            let name = case
                .get("name")
                .and_then(Yaml::as_str)
                .unwrap_or("<unnamed>");
            match case.get("action").and_then(Yaml::as_str) {
                Some("unwrap") => {
                    let Some(input) = case.get("input").and_then(Yaml::as_str) else {
                        skipped += 1;
                        continue;
                    };
                    let expected_value = case.get("expect").unwrap();
                    if serde_yaml::to_string(expected_value)
                        .unwrap()
                        .contains("is_final")
                    {
                        skipped += 1;
                        continue;
                    }
                    ran += 1;
                    let parts_json: Vec<serde_json::Value> = unwrap_response(input)
                        .into_iter()
                        .map(|part| match part {
                            Part::Text(text) => serde_json::json!({ "text": text }),
                            Part::Payload(payload) => serde_json::json!({ "a2ui_raw": payload }),
                        })
                        .collect();
                    let actual = serde_json::to_value(parts_json).unwrap();
                    let expected = serde_json::to_value(expected_value).unwrap();
                    if actual != expected {
                        failures.push(format!("{name}\nexpected: {expected}\nactual:   {actual}"));
                    }
                }
                Some("wrap") => {
                    let Some(parts) = case.get("parts") else {
                        skipped += 1;
                        continue;
                    };
                    let parts: Vec<Part> = parts
                        .as_sequence()
                        .unwrap()
                        .iter()
                        .map(|part| {
                            if let Some(text) = part.get("text").and_then(Yaml::as_str) {
                                Part::Text(text.to_string())
                            } else {
                                Part::Payload(
                                    part.get("a2ui_raw")
                                        .and_then(Yaml::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                )
                            }
                        })
                        .collect();
                    let actual = wrap_response(&parts);
                    ran += 1;
                    if let Some(expected) = case.get("expect_output").and_then(Yaml::as_str) {
                        if actual != expected {
                            failures.push(format!(
                                "{name}\nexpected: {expected:?}\nactual:   {actual:?}"
                            ));
                        }
                    } else if let Some(contains) =
                        case.get("expect_contains").and_then(Yaml::as_sequence)
                    {
                        for fragment in contains.iter().filter_map(Yaml::as_str) {
                            if !actual.contains(fragment) {
                                failures
                                    .push(format!("{name}\nmissing {fragment:?} in {actual:?}"));
                            }
                        }
                    }
                }
                _ => skipped += 1,
            }
        }

        eprintln!("ran {ran} response-parser cases, skipped {skipped}");
        if !failures.is_empty() {
            panic!(
                "{} of {ran} response-parser cases failed:\n\n{}",
                failures.len(),
                failures.join("\n\n")
            );
        }
    }
}
