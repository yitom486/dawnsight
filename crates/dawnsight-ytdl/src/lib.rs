//! Optional on-demand yt-dlp (library crate). Never loaded at startup.

pub mod cookies;
pub mod download;
pub mod error;
mod headers;
pub mod model;
pub mod paths;
pub mod playback;
pub mod provider;
pub mod resolve;
pub mod runtime;
pub mod service;
pub mod subtitle;

pub use cookies::{
    BrowserProfileOption, CookieBrowser, CookieMode, YtdlCookieConfigInput, YtdlCookieStatus,
    YtdlCookieTestResult,
};
pub use error::{YtdlError, YtdlErrorCode};
pub use headers::PlaybackHeaders;
pub use model::{YtdlFormat, YtdlInstallEvent, YtdlResolveResult, YtdlStatus, YtdlSubtitleTrack};
pub use playback::{PlaybackFormatOption, PlaybackFormatsResponse, YtdlPlayTarget};
pub use provider::{
    normalize_lang, order_candidates, ProviderService, ProviderStatus, SubtitleCandidate,
    SubtitleProvider, SubtitleQuery,
};
pub use runtime::{available_js_runtimes, primary_js_runtime_name};
pub use service::YtdlService;
