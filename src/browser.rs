use crate::variants::{Deck, Row};
use serde_json::Value;
use std::{
    error::Error,
    io::Write,
    path::Path,
    process::{Command, ExitCode, Stdio},
    sync::{Arc, OnceLock},
};

pub const SCHEMA: &str = include_str!("../schemas/browser-v1.schema.json");

const TEMPLATE_FIELDS: &[&str] = &["url", "selector", "frame", "dismiss_with", "value"];

fn validate_field(field: &str, value: &str) -> Result<(), &'static str> {
    if field == "url"
        && !reqwest::Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
    {
        return Err("expected an absolute HTTP(S) URL");
    }
    if field != "value" && value.trim().is_empty() {
        return Err("expected a non-empty field");
    }
    Ok(())
}

/// Validate the same document for MCP and the CLI. Resolve fill values only
/// through the supplied lookup so MCP never reads credentials from the host.
pub fn prepare(
    input: &[u8],
    mut lookup: impl FnMut(&str) -> Option<String>,
) -> Result<Value, String> {
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    let validator = VALIDATOR.get_or_init(|| {
        jsonschema::validator_for(&serde_json::from_str(SCHEMA).expect("embedded browser schema"))
            .expect("valid browser schema")
    });
    let mut document: Value = serde_json::from_slice(input).map_err(|e| {
        format!(
            "Invalid browser scenario JSON at line {}, column {}.",
            e.line(),
            e.column()
        )
    })?;
    validator.validate(&document).map_err(|e| {
        // Report the location, never the contents of a rejected fill step.
        format!(
            "Invalid browser scenario at JSON path '{}'. Check the browser v1 schema.",
            e.instance_path()
        )
    })?;
    let rows: Vec<Row> = document
        .get("variants")
        .map(|v| serde_json::from_value(v.clone()).expect("validated variant rows"))
        .unwrap_or_default();
    crate::variants::validate(&rows)?;
    for (i, step) in document["steps"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        for &field in TEMPLATE_FIELDS {
            let Some(text) = step[field].as_str() else {
                continue;
            };
            if !rows.is_empty() && text.contains("{{") {
                for (n, row) in rows.iter().enumerate() {
                    let rendered = crate::scenario::expand(text, row)
                        .map_err(|error| format!("step {} {field}: {error}", i + 1))?;
                    validate_field(field, &rendered).map_err(|reason| {
                        format!("step {} {field}, variants[{n}]: {reason}", i + 1)
                    })?;
                }
            } else {
                validate_field(field, text)
                    .map_err(|reason| format!("step {}: {reason}", i + 1))?;
            }
        }
        if let Some(name) = step["env"].as_str() {
            let value = lookup(name)
                .ok_or_else(|| format!("step {}: missing environment variable {name}", i + 1))?;
            step["value"] = Value::String(value);
            // With variants, keep the marker so literal secrets are never interpolated.
            if rows.is_empty() {
                step.as_object_mut().unwrap().remove("env");
            }
        }
    }
    Ok(document)
}

/// Serialize a single selected row per iteration. Static journeys reuse the same bytes.
pub(crate) enum BrowserInputs {
    Static(Arc<str>),
    Rotating {
        document: Value,
        rows: Vec<Row>,
        deck: Deck,
    },
}

impl BrowserInputs {
    pub(crate) fn new(mut document: Value) -> Self {
        match document.as_object_mut().unwrap().remove("variants") {
            None => Self::Static(document.to_string().into()),
            Some(variants) => {
                let rows: Vec<Row> =
                    serde_json::from_value(variants).expect("validated variant rows");
                let deck = Deck::new(rows.len());
                Self::Rotating {
                    document,
                    rows,
                    deck,
                }
            }
        }
    }

    pub(crate) fn next_input(&mut self) -> Arc<str> {
        match self {
            Self::Static(input) => Arc::clone(input),
            Self::Rotating {
                document,
                rows,
                deck,
            } => {
                let row = &rows[deck.draw()];
                let mut selected = document.clone();
                for step in selected["steps"].as_array_mut().unwrap() {
                    let literal_fill = step.as_object_mut().unwrap().remove("env").is_some();
                    for &field in TEMPLATE_FIELDS {
                        if field == "value" && literal_fill {
                            continue;
                        }
                        if let Some(text) = step[field].as_str().filter(|v| v.contains("{{")) {
                            step[field] = crate::scenario::expand(text, row)
                                .expect("validated variant template")
                                .into();
                        }
                    }
                }
                selected.to_string().into()
            }
        }
    }
}

pub(crate) fn set_user_agent(
    document: &mut Value,
    value: Option<&str>,
) -> Result<(), &'static str> {
    let value = value.unwrap_or(crate::DEFAULT_USER_AGENT);
    reqwest::header::HeaderValue::from_str(value)
        .map_err(|_| "invalid browser User-Agent header")?;
    document["userAgent"] = value.into();
    Ok(())
}

pub fn run(
    file: &Path,
    validate: bool,
    user_agent: Option<&str>,
) -> Result<ExitCode, Box<dyn Error + Send + Sync>> {
    run_with_locale(file, validate, user_agent, None)
}

/// Run a local journey with an optional Playwright locale override.
pub fn run_with_locale(
    file: &Path,
    validate: bool,
    user_agent: Option<&str>,
    locale: Option<&icu_locale_core::Locale>,
) -> Result<ExitCode, Box<dyn Error + Send + Sync>> {
    let mut scenario = prepare(&std::fs::read(file)?, |name| std::env::var(name).ok())?;
    if let Some(locale) = locale {
        scenario["locale"] = locale.to_string().into();
    }
    set_user_agent(&mut scenario, user_agent)?;
    if validate {
        println!("Browser scenario is valid.");
        return Ok(ExitCode::SUCCESS);
    }
    let mut child = Command::new("node")
        .args(["-e", include_str!("browser.cjs")])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot start Node.js for browser mode: {error}"))?;
    let input = BrowserInputs::new(scenario).next_input();
    let written = child.stdin.take().unwrap().write_all(input.as_bytes());
    let status = child.wait()?;
    written?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod variant_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selects_consistent_rows_and_preserves_literal_credentials() {
        let doc = json!({"version":1,"variants":[{"item":"a","size":"S"},{"item":"b","size":"M"}],
            "steps":[{"action":"goto","url":"https://example.test/{{item}}"},
                     {"action":"fill","selector":"#{{item}}","value":"{{size}}"},
                     {"action":"fill","selector":"#secret","env":"PASSWORD"}]});
        let mut inputs = BrowserInputs::new(
            prepare(doc.to_string().as_bytes(), |_| Some("{{item}}".into())).unwrap(),
        );
        for _ in 0..3 {
            let mut selected = Vec::new();
            for _ in 0..2 {
                let input: Value = serde_json::from_str(&inputs.next_input()).unwrap();
                let steps = &input["steps"];
                let item = steps[1]["selector"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches('#');
                assert_eq!(steps[0]["url"], format!("https://example.test/{item}"));
                assert_eq!(steps[1]["value"], if item == "a" { "S" } else { "M" });
                assert_eq!(steps[2]["value"], "{{item}}");
                selected.push(item.to_owned());
            }
            selected.sort();
            assert_eq!(selected, ["a", "b"]);
        }
    }

    #[test]
    fn validates_even_unselected_rows_offline() {
        let mut doc = json!({"version":1,"variants":[{"url":"https://example.test"},{"url":"file:///invalid"}],
            "steps":[{"action":"goto","url":"{{url}}"}]});
        assert!(
            prepare(doc.to_string().as_bytes(), |_| None)
                .unwrap_err()
                .contains("variants[1]")
        );
        doc["variants"][1] = json!({"different":"x"});
        assert!(
            prepare(doc.to_string().as_bytes(), |_| None)
                .unwrap_err()
                .contains("same columns")
        );
    }
}
