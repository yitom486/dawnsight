//! File length and mtime can both survive an in-place edit. Use the OS
//! change time as an additional revision check without scanning the video.
//! Without it, callers must avoid reusing decoded data across requests.
use std::path::Path;

#[cfg(unix)]
pub(super) fn stamp(path: &Path) -> Option<(i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.metadata().ok()?;
    (meta.ctime() != 0).then_some((meta.ctime(), meta.ctime_nsec()))
}

#[cfg(windows)]
pub(super) fn stamp(path: &Path) -> Option<(i64, i64)> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO},
    };

    let file = std::fs::File::open(path).ok()?;
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: file owns the handle until the call returns. FileBasicInfo
    // takes a writable FILE_BASIC_INFO buffer of the supplied byte size.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileBasicInfo,
            std::ptr::from_mut(&mut info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .ok()?;
    (info.ChangeTime != 0).then_some((info.CreationTime, info.ChangeTime))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn stamp(_: &Path) -> Option<(i64, i64)> {
    None
}
