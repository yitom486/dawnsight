//! Updater domain errors with strict UI isolation (see `.cursor/rules/errors.mdc`).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UpdaterErrorCode {
    CheckFailed,
    NoUpdateAvailable,
    DownloadFailed,
    VerificationFailed,
    InstallFailed,
    Busy,
    NotSupported,
    InternalError,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterError {
    pub code: UpdaterErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

impl UpdaterError {
    fn new(code: UpdaterErrorCode, message: &'static str, details: Option<&str>) -> Self {
        Self {
            code,
            message: message.to_string(),
            details: details
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
        }
    }

    pub fn check_failed(details: Option<&str>) -> Self {
        Self::new(
            UpdaterErrorCode::CheckFailed,
            "无法检查应用更新，请检查网络后重试",
            details,
        )
    }

    pub fn no_update_available() -> Self {
        Self::new(
            UpdaterErrorCode::NoUpdateAvailable,
            "当前已是最新版本，或请先重新检查更新",
            None,
        )
    }

    pub fn download_failed(details: Option<&str>) -> Self {
        Self::new(
            UpdaterErrorCode::DownloadFailed,
            "更新包下载失败，请检查网络后重试",
            details,
        )
    }

    pub fn verification_failed(details: Option<&str>) -> Self {
        Self::new(
            UpdaterErrorCode::VerificationFailed,
            "更新包安全校验未通过，请重试或前往发布页下载",
            details,
        )
    }

    pub fn install_failed(details: Option<&str>) -> Self {
        Self::new(
            UpdaterErrorCode::InstallFailed,
            "安装更新失败，请关闭占用后重试或前往发布页下载",
            details,
        )
    }

    pub fn busy() -> Self {
        Self::new(UpdaterErrorCode::Busy, "已有更新任务正在进行，请稍候", None)
    }

    pub fn not_supported(details: Option<&str>) -> Self {
        Self::new(
            UpdaterErrorCode::NotSupported,
            "当前运行环境不支持应用内自动更新，请前往发布页下载",
            details,
        )
    }

    pub fn internal(details: Option<&str>) -> Self {
        Self::new(
            UpdaterErrorCode::InternalError,
            "更新服务内部异常，请重试",
            details,
        )
    }
}

impl std::fmt::Display for UpdaterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for UpdaterError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_cjk(text: &str) -> bool {
        text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    }

    #[test]
    fn error_messages_are_chinese_and_hide_implementation_terms() {
        let forbidden = [
            "tauri", "minisign", "blockmap", "fastcdc", "reqwest", "nsis", "appimage", "stderr",
            "http",
        ];
        let errors = [
            UpdaterError::check_failed(Some("reqwest: connection refused")),
            UpdaterError::no_update_available(),
            UpdaterError::download_failed(Some("http 503")),
            UpdaterError::verification_failed(Some("minisign mismatch")),
            UpdaterError::install_failed(Some("nsis exit code 2")),
            UpdaterError::busy(),
            UpdaterError::not_supported(Some("appimage path missing")),
            UpdaterError::internal(Some("serde parse failed")),
        ];

        for err in errors {
            assert!(
                has_cjk(&err.message),
                "message must contain CJK: {}",
                err.message
            );
            let lower = err.message.to_ascii_lowercase();
            for term in forbidden {
                assert!(
                    !lower.contains(term),
                    "forbidden term '{term}' leaked into message: {}",
                    err.message
                );
            }
        }
    }
}
