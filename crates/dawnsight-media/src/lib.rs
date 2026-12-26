//! Native in-process media inspection and bounded capture.

pub mod alhazen_audio;
pub mod alhazen_probe;
pub mod alhazen_video;
pub mod audio_marks;
pub mod error;
#[cfg(test)]
mod ffprobe;
pub mod frame_capture;
pub mod model;
pub mod process;
pub mod service;
pub mod siblings;
pub mod tools;

pub use error::{MediaError, MediaErrorCode};
pub use model::{MediaChapter, MediaInfo, MediaStream, MediaToolStatus, StreamKind};
pub use service::MediaInspector;
pub use siblings::list_sibling_videos;
