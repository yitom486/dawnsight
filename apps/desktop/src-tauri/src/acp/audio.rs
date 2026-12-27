//! Short, user-submitted recordings. Never store audio in the chat registry or
//! silently transfer a recording to a replacement session or a different model.
use super::{AcpError, LiveSession};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatRecording {
    pub data: String,
    pub session_id: String,
    pub model_id: Option<String>,
}

pub(super) fn supported(response: &Value) -> bool {
    response
        .pointer("/capabilities/audioPromptSupport")
        .and_then(Value::as_str)
        == Some("supported")
        && response
            .pointer("/capabilities/audioPrompts")
            .and_then(Value::as_bool)
            == Some(true)
}

impl ChatRecording {
    pub(super) fn into_block(self, session: &LiveSession) -> Result<Value, AcpError> {
        let model = session
            .model_options
            .as_ref()
            .and_then(|s| s.current_model_id.as_deref());
        if !session.audio_prompts
            || self.session_id != session.session_id
            || self.model_id.as_deref() != model
        {
            return Err(AcpError::bad_request(
                "当前对话或模型无法接收这段录音，请重新录音或使用本地转写",
            ));
        }
        let invalid = || AcpError::bad_request("录音格式或时长无效，请重新录音");
        if self.data.len() > 4 * (44_usize + 16_000 * 2 * 60).div_ceil(3)
            || !STANDARD
                .decode(&self.data)
                .is_ok_and(|bytes| crate::commands::voice::validate_wav(&bytes))
        {
            return Err(invalid());
        }
        Ok(json!({"type":"audio","mimeType":"audio/wav","data":self.data}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_or_partial_support_never_enables_recordings() {
        for (flag, status, expected) in [
            (true, "supported", true),
            (true, "unknown", false),
            (false, "supported", false),
            (false, "unsupported", false),
        ] {
            assert_eq!(
                supported(
                    &json!({"capabilities":{"audioPrompts":flag,"audioPromptSupport":status}})
                ),
                expected
            );
        }
        assert!(!supported(&Value::Null));
    }
}
