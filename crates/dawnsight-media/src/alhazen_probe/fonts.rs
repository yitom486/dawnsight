//! The core owns Matroska discovery, bounds checks and font reads. The desktop
//! controls aggregate work per render engine and never installs attachment files.
use alhazen_core::{
    demux::{Demuxer, MatroskaDemuxer},
    source::FileSource,
};
use std::{path::Path, sync::Mutex};

const MAX_FONTS: usize = 16;
const MAX_TOTAL: usize = 48 << 20;

/// An extraction cursor with an existing font directory. Never holds font bodies.
/// Shared only between render workers, never locked on a presentation tick.
pub struct AttachmentFonts(Mutex<Option<Box<dyn Demuxer>>>);

impl AttachmentFonts {
    pub(super) fn from_scan(mut reader: Box<dyn Demuxer>) -> Option<Self> {
        if reader.font_attachments().ok()?.is_empty() {
            return None;
        }
        Some(Self(Mutex::new(Some(reader))))
    }

    /// Sidecars have no extraction cursor. Do not scan media packets to find fonts.
    pub fn for_sidecar(media: &Path) -> Option<Self> {
        let source = FileSource::open(media).ok()?;
        let reader = MatroskaDemuxer::open(Box::new(source)).ok()?;
        Self::from_scan(Box::new(reader))
    }

    /// Transfer one font at a time. Bad candidates count against the I/O
    /// budget too. The renderer may reject individual fonts or use system fonts.
    pub fn visit(&self, mut cancelled: impl FnMut() -> bool, mut add: impl FnMut(Vec<u8>)) {
        if cancelled() {
            return;
        }
        let Ok(mut guard) = self.0.lock() else { return };
        let Some(reader) = guard.as_mut() else { return };
        let Ok(entries) = reader.font_attachments() else {
            return;
        };
        let sizes: Vec<_> = entries.iter().map(|f| f.size).collect();
        let mut remaining = MAX_TOTAL;
        let mut loaded = 0;
        for (index, size) in sizes.into_iter().enumerate() {
            if cancelled() || loaded >= MAX_FONTS || remaining == 0 {
                break;
            }
            let Ok(size) = usize::try_from(size) else {
                continue;
            };
            if size > remaining {
                continue;
            }
            remaining -= size;
            match reader.read_font_attachment(index, size, &mut cancelled) {
                Ok(Some(data)) if !cancelled() => {
                    add(data);
                    loaded += 1;
                }
                Ok(_) => {}
                Err(alhazen_core::Error::Io(e))
                    if e.kind() == std::io::ErrorKind::Interrupted && cancelled() =>
                {
                    break
                }
                Err(_) => {
                    // A failed seek can leave a reader unusable. Do not cache it.
                    *guard = None;
                    break;
                }
            }
        }
    }
}
