//! Preserve advertised configuration identities, including model-dependent effort options.
use super::model::{AcpSessionModelOptions, SessionConfigKind, SessionConfigOption};
use super::{AcpError, AcpEvent, AcpSessionOption};
use serde_json::Value;

fn values(raw: &Value) -> Vec<AcpSessionOption> {
    raw.as_array()
        .into_iter()
        .flatten()
        .flat_map(|item| {
            if let Some(group) = item.get("options") {
                return values(group);
            }
            let Some(value) = item.get("value").and_then(Value::as_str) else {
                return vec![];
            };
            vec![AcpSessionOption {
                value: value.to_string(),
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(value)
                    .to_string(),
                description: item
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            }]
        })
        .collect()
}

pub(crate) fn is_effort(option: &SessionConfigOption) -> bool {
    option.category.as_deref() == Some("thought_level")
        || [
            "reasoning_effort",
            "effort",
            "thinking",
            "thinking_level",
            "thought_level",
        ]
        .contains(&option.id.as_str())
}

pub(crate) fn model_config_id(options: &AcpSessionModelOptions) -> &str {
    options
        .extra_options
        .iter()
        .find(|option| option.category.as_deref() == Some("model") || option.id == "model")
        .map(|option| option.id.as_str())
        .unwrap_or("model")
}

pub(crate) fn effort_config_id<'a>(
    options: &'a AcpSessionModelOptions,
    value: &str,
) -> Option<&'a str> {
    options.extra_options.iter().find(|option| is_effort(option) && matches!(&option.kind,
        SessionConfigKind::Select { options, .. } if options.iter().any(|entry| entry.value == value)))
        .map(|option| option.id.as_str())
}

fn raw_options(response: &Value) -> Option<&[Value]> {
    response
        .get("configOptions")
        .or_else(|| {
            response.get("result").and_then(|result| {
                result
                    .get("configOptions")
                    .or_else(|| result.as_array().map(|_| result))
            })
        })
        .and_then(Value::as_array)
        .map(Vec::as_slice)
}

/// Only the agent's reported value on this exact control can save an RPC.
/// Some native adapters fill in display defaults when the selection is unknown.
pub(super) fn confirmed(response: &Value, id: &str, value: &str) -> bool {
    let mut matches = raw_options(response)
        .unwrap_or_default()
        .iter()
        .filter(|item| {
            item.get("id")
                .or_else(|| item.get("configId"))
                .and_then(Value::as_str)
                == Some(id)
        });
    let Some(item) = matches.next() else {
        return false;
    };
    matches.next().is_none()
        && matches!(
            item.get("_dawnsightInferred"),
            None | Some(Value::Bool(false))
        )
        && (item["type"] == "select" || (item.get("type").is_none() && item["options"].is_array()))
        && item
            .get("currentValue")
            .or_else(|| item.get("current"))
            .and_then(Value::as_str)
            == Some(value)
}

/// Apply overrides once, using only the newly selected model's effort controls.
pub(super) fn apply_initial_options(
    engine: &super::SidecarEngine,
    session_id: &str,
    opened: &Value,
    model_id: Option<&str>,
    effort: Option<&str>,
    on_event: &mut dyn FnMut(AcpEvent),
) -> Result<AcpSessionModelOptions, AcpError> {
    initial_options(opened, model_id, effort, on_event, |id, value| {
        engine.call(
            "session/set_config",
            serde_json::json!({ "sessionId": session_id, "configId": id, "value": value }),
        )
    })
}

fn initial_options(
    opened: &Value,
    model_id: Option<&str>,
    reasoning_effort: Option<&str>,
    on_event: &mut dyn FnMut(AcpEvent),
    mut set: impl FnMut(&str, &str) -> Result<Value, AcpError>,
) -> Result<AcpSessionModelOptions, AcpError> {
    let mut options = response_options(opened)?;
    let mut source = opened;
    let refreshed;
    let model_control = model_config_id(&options);
    if let Some(model) = model_id
        .map(str::trim)
        .filter(|m| !m.is_empty() && !confirmed(opened, model_control, m))
    {
        on_event(AcpEvent::Progress {
            message: format!("正在切换模型到 {model}…"),
        });
        refreshed = match set(model_control, model) {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(details = ?error.details, "model pre-selection failed; continuing");
                return Ok(options);
            }
        };
        source = &refreshed;
        options = response_options(source)?;
    }
    if let Some(effort) = reasoning_effort.map(str::trim).filter(|e| !e.is_empty()) {
        if let Some(id) =
            effort_config_id(&options, effort).filter(|id| !confirmed(source, id, effort))
        {
            match set(id, effort) {
                Ok(response) => options = response_options(&response)?,
                Err(error) => {
                    tracing::warn!(details = ?error.details, "effort pre-selection failed; continuing")
                }
            }
        }
    }
    Ok(options)
}

/// The engine also returns raw configOptions: its compatibility projection loses category.
pub(crate) fn response_options(response: &Value) -> Result<AcpSessionModelOptions, AcpError> {
    let Some(raw) = raw_options(response) else {
        return super::service::convert_engine_model_options(
            response.get("modelOptions").unwrap_or(&Value::Null),
        );
    };
    let mut result = AcpSessionModelOptions::default();
    for item in raw {
        let Some(id) = item
            .get("id")
            .or_else(|| item.get("configId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let category = item
            .get("category")
            .and_then(Value::as_str)
            .map(str::to_string);
        let current = item.get("currentValue").or_else(|| item.get("current"));
        let entries = values(item.get("options").unwrap_or(&Value::Null));
        let kind = if item.get("type").and_then(Value::as_str) == Some("boolean") {
            SessionConfigKind::Boolean {
                current: current.and_then(Value::as_bool).unwrap_or(false),
            }
        } else if item.get("type").and_then(Value::as_str) == Some("select")
            || item.get("options").is_some()
        {
            SessionConfigKind::Select {
                options: entries
                    .iter()
                    .map(|entry| super::model::SessionConfigValue {
                        value: entry.value.clone(),
                        name: entry.name.clone(),
                        description: entry.description.clone(),
                    })
                    .collect(),
                current: current.and_then(Value::as_str).map(str::to_string),
            }
        } else {
            SessionConfigKind::Unsupported
        };
        let option = SessionConfigOption {
            id: id.to_string(),
            name: item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string(),
            description: item
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            category,
            kind,
        };
        if option.category.as_deref() == Some("model") || id == "model" {
            result.models = entries.clone();
            result.current_model_id = current.and_then(Value::as_str).map(str::to_string);
        } else if is_effort(&option) {
            result.reasoning_efforts = entries;
            result.current_reasoning_effort = current.and_then(Value::as_str).map(str::to_string);
        }
        result.extra_options.push(option);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn choices(model: &str, key: &str, effort: &str) -> Value {
        json!({ "configOptions": [
            { "id": "model-choice", "category": "model", "type": "select",
              "currentValue": model, "options": [{"value":"m"}, {"value":"n"}] },
            { "configId": key, "category": "thought_level", "type": "select",
              "current": effort, "options": [{"value":"low"}, {"value":"high"}] }
        ] })
    }

    #[test]
    fn initial_selection_only_sets_changed_controls() {
        let opened = choices("m", "depth", "low");
        for model in [None, Some("m")] {
            let options = initial_options(
                &opened,
                model,
                Some("low"),
                &mut |_| panic!("unnecessary progress"),
                |_, _| panic!("already active"),
            )
            .unwrap();
            assert_eq!(options, response_options(&opened).unwrap());
        }
        let updated = initial_options(
            &opened,
            Some("m"),
            Some("high"),
            &mut |_| panic!("model should not switch"),
            |key, value| {
                assert_eq!((key, value), ("depth", "high"));
                Ok(choices("m", "depth", "high"))
            },
        )
        .unwrap();
        assert_eq!(updated.current_reasoning_effort.as_deref(), Some("high"));
    }

    #[test]
    fn initial_selection_rechecks_effort_on_the_new_model() {
        let opened = choices("m", "old", "high");
        for after_switch in ["low", "high"] {
            let mut calls = 0;
            let options = initial_options(
                &opened,
                Some("n"),
                Some("high"),
                &mut |_| {},
                |key, value| {
                    calls += 1;
                    match (key, value) {
                        ("model-choice", "n") => Ok(choices("n", "new", after_switch)),
                        ("new", "high") => Ok(choices("n", "new", "high")),
                        _ => panic!("stale control"),
                    }
                },
            )
            .unwrap();
            assert_eq!(calls, if after_switch == "high" { 1 } else { 2 });
            assert_eq!(options.current_reasoning_effort.as_deref(), Some("high"));
        }
    }

    #[test]
    fn failed_or_empty_switch_never_sends_effort_to_the_old_control() {
        let opened = choices("m", "old", "low");
        for failed in [false, true] {
            let mut calls = 0;
            initial_options(
                &opened,
                Some("n"),
                Some("high"),
                &mut |_| {},
                |key, value| {
                    calls += 1;
                    assert_eq!((key, value), ("model-choice", "n"));
                    if failed {
                        Err(AcpError::protocol(None))
                    } else {
                        Ok(json!({"configOptions": []}))
                    }
                },
            )
            .unwrap();
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn missing_inferred_or_ambiguous_current_values_cannot_skip_selection() {
        let mut opened = choices("m", "depth", "low");
        opened["configOptions"][0]["_dawnsightInferred"] = json!(true);
        opened["configOptions"][1]["_dawnsightInferred"] = json!(true);
        assert!(!confirmed(&opened, "model-choice", "m"));
        assert!(!confirmed(&opened, "depth", "low"));
        assert_eq!(
            response_options(&opened).unwrap(),
            response_options(&choices("m", "depth", "low")).unwrap()
        );
        let missing =
            json!({"configOptions": [{"id":"model"}], "modelOptions":{"current_model_id":"m"}});
        assert!(!confirmed(&missing, "model", "m"));
        let duplicate = json!({"configOptions": [
            {"id":"model", "type":"select", "currentValue":"m"},
            {"id":"model", "type":"select", "currentValue":"n"}
        ]});
        assert!(!confirmed(&duplicate, "model", "m"));
    }

    #[test]
    fn raw_config_category_identity_groups_and_empty_effort_are_preserved() {
        let options = response_options(&json!({ "configOptions": [
            { "id": "model-choice", "category": "model", "type": "select", "currentValue": "m", "options": [{ "group": "provider", "options": [{ "value": "m", "name": "Model" }] }] },
            { "id": "budget-choice", "category": "thought_level", "type": "select", "currentValue": "medium", "options": [{ "value": "medium", "name": "Medium" }] },
            { "id": "fast", "type": "boolean", "currentValue": true },
            { "name": "missing identity" }
        ], "modelOptions": { "models": [], "current_reasoning_effort": "stale" } })).expect("raw options");
        assert_eq!(model_config_id(&options), "model-choice");
        assert_eq!(options.models[0].value, "m");
        assert_eq!(options.current_reasoning_effort.as_deref(), Some("medium"));
        assert_eq!(effort_config_id(&options, "medium"), Some("budget-choice"));
        assert_eq!(effort_config_id(&options, "high"), None);
        let empty = response_options(&json!({ "result": { "configOptions": [] }, "modelOptions": { "current_reasoning_effort": "stale" } })).expect("empty config");
        assert!(empty.reasoning_efforts.is_empty());
        assert!(empty.current_reasoning_effort.is_none());
    }
}
