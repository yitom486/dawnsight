use super::{AcpError, AppHandle, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::Write;
use tauri_plugin_dialog::DialogExt;

fn failed() -> AcpError {
    AcpError::bad_request("报告未保存，请检查文件名和目标文件夹")
}
#[tauri::command]
pub(crate) async fn research_export(
    app: AppHandle,
    format: String,
    content: String,
) -> Result<bool> {
    tauri::async_runtime::spawn_blocking(move || {
        let data = decode(&format, content)?;
        let Some(dest) = app
            .dialog()
            .file()
            .set_title("导出字幕研究报告")
            .add_filter("研究报告", &[&format])
            .set_file_name(format!("视频报告.{format}"))
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = dest.into_path().map_err(|_| failed())?;
        save_new(&path, &format, &data)?;
        Ok(true)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

fn decode(format: &str, content: String) -> Result<Vec<u8>> {
    if !matches!(format, "md" | "txt" | "html" | "pptx")
        || content.trim().is_empty()
        || content.len() > 48 * 1024 * 1024
    {
        return Err(failed());
    }
    let data = if format == "pptx" {
        let bytes = STANDARD.decode(content).map_err(|_| failed())?;
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(&bytes)).map_err(|_| failed())?;
        for name in [
            "[Content_Types].xml",
            "ppt/presentation.xml",
            "ppt/slides/slide1.xml",
        ] {
            if archive.by_name(name).map_err(|_| failed())?.size() == 0 {
                return Err(failed());
            }
        }
        bytes
    } else {
        content.into_bytes()
    };

    Ok(data)
}

fn save_new(path: &std::path::Path, format: &str, data: &[u8]) -> Result<()> {
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(format))
    {
        return Err(failed());
    }
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().ok_or_else(failed)?).map_err(|_| failed())?;
    file.write_all(data).map_err(|_| failed())?;
    file.as_file().sync_all().map_err(|_| failed())?;
    file.persist_noclobber(path)
        .map_err(|_| AcpError::bad_request("文件已存在或无法写入，请另选新文件名"))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_publish_blank_fake_or_misnamed_files_or_replace_existing_assets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("报告.md");
        assert!(decode("md", "   ".into()).is_err());
        assert!(decode("pptx", STANDARD.encode("not a deck")).is_err());
        assert!(decode("exe", "bad".into()).is_err());
        assert!(save_new(&path, "html", b"error").is_err());
        assert!(!path.exists());
        let bytes = decode("md", "关键点".into()).unwrap();
        save_new(&path, "md", &bytes).unwrap();
        assert!(save_new(&path, "md", b"replacement").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }
}
