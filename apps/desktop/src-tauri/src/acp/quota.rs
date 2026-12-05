//! Narrow projection of the sidecar quota contract. Account identifiers,
//! provider diagnostics and raw CLI output must not cross into the WebView.

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    label: String,
    group: Option<String>,
    percent_left: f64,
    window_duration_mins: Option<u64>,
    resets_at: Option<Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuota {
    windows: Vec<QuotaWindow>,
    status: QuotaStatus,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum QuotaStatus {
    Ok,
    Warning,
    Exhausted,
}

pub fn project_session_quota(payload: &Value) -> Option<SessionQuota> {
    let quota = payload.get("quota").filter(|quota| quota.is_object())?;
    let status = match quota.get("status").and_then(Value::as_str) {
        Some("unavailable" | "unauthorized" | "banned") => return None,
        Some("warning") => QuotaStatus::Warning,
        Some("exhausted") => QuotaStatus::Exhausted,
        _ => QuotaStatus::Ok,
    };
    let windows: Vec<_> = [quota.get("primaryWindow"), quota.get("secondaryWindow")]
        .into_iter()
        .flatten()
        .chain(
            quota
                .get("extraWindows")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        )
        .filter_map(project_window)
        .take(24)
        .collect();
    if windows.is_empty() && status == QuotaStatus::Ok {
        return None;
    }
    Some(SessionQuota { windows, status })
}

fn project_window(window: &Value) -> Option<QuotaWindow> {
    let percent_left = window.get("percentLeft")?.as_f64()?;
    if !(0.0..=100.0).contains(&percent_left) {
        return None;
    }
    Some(QuotaWindow {
        label: short_text(window.get("label")).unwrap_or_else(|| "使用额度".to_string()),
        group: short_text(window.get("group")),
        percent_left,
        window_duration_mins: window.get("windowDurationMins").and_then(Value::as_u64),
        resets_at: match window.get("resetsAt") {
            Some(value) if value.is_number() => Some(value.clone()),
            value => short_text(value).map(Value::String),
        },
    })
}

fn short_text(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().filter(|c| !c.is_control()).take(120).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn absent_and_unsupported_quota_are_quiet() {
        for payload in [
            json!({ "quota": null }),
            json!({ "quota": { "status": "unavailable" } }),
            json!({ "quota": { "status": "unauthorized", "message": "debug" } }),
            json!({ "quota": { "status": "unknown", "extraWindows": [{ "percentLeft": -1 }] } }),
        ] {
            assert!(project_session_quota(&payload).is_none());
        }
    }

    #[test]
    fn windows_are_exposed_without_private_or_unstructured_fields() {
        let quota = project_session_quota(&json!({
            "quota": {
                "status": "warning",
                "account": { "email": "user@example.com" },
                "rawText": "command output",
                "message": "provider detail",
                "primaryWindow": { "label": "5h", "percentLeft": 10, "windowDurationMins": 300 },
                "extraWindows": [{ "label": "周限额", "group": "Gemini Models", "percentLeft": 30, "resetsAt": "18:05" }]
            }
        }))
        .expect("quota");
        let result = serde_json::to_value(quota).expect("projection");
        assert_eq!(result["status"], "warning");
        assert_eq!(result["windows"][0]["percentLeft"], 10.0);
        assert_eq!(result["windows"][1]["group"], "Gemini Models");
        assert_eq!(result["windows"][1]["resetsAt"], "18:05");
        assert!(result.get("account").is_none());
        assert!(result.get("rawText").is_none());
        assert!(result.get("message").is_none());
    }
}
