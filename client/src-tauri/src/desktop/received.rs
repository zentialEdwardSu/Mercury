//! Operations on a checked, saved receipt. The webview never supplies paths.
use super::Result;
use arboard::{Clipboard, ImageData};
use std::{borrow::Cow, fs, os::windows::ffi::OsStrExt, path::Path, ptr};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn open(path: &Path) -> Result<()> {
    // A received file can be executable, a link or a script. For extensions that
    // can run code, the user must inspect the folder and open it in Explorer.
    if !matches!(
        extension(path).as_str(),
        "txt"
            | "pdf"
            | "md"
            | "csv"
            | "rtf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "epub"
            | "azw3"
            | "mobi"
            | "png"
            | "jpg"
            | "jpeg"
            | "bmp"
            | "gif"
            | "webp"
            | "tiff"
            | "heic"
            | "avif"
            | "mp3"
            | "mp4"
            | "avi"
            | "flac"
            | "mpg"
            | "mkv"
            | "aac"
            | "wav"
            | "mov"
            | "webm"
            | "m4a"
            | "ogg"
            | "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
    ) {
        return Err("unsupported_file".into());
    }

    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the NUL-terminated path lives through the call. No command-line
    // interpolation, shell interpreter or user-provided parameters are used.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            windows_sys::w!("open"),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err("open_failed".into());
    }
    Ok(())
}

enum Contents {
    Text(String),
    Image(ImageData<'static>),
}

fn read(path: &Path) -> Result<Contents> {
    let suffix = extension(path);
    let length = fs::metadata(path)
        .map_err(|_| "read_received_failed")?
        .len();
    if suffix == "txt" {
        if length > 4 * 1024 * 1024 {
            return Err("too_large".into());
        }
        let text = fs::read_to_string(path).map_err(|_| "read_received_failed")?;
        if text.contains('\0') {
            return Err("unsupported_file".into());
        }
        return Ok(Contents::Text(text));
    }
    if !matches!(
        suffix.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"
    ) {
        return Err("unsupported_file".into());
    }
    let mut reader = image::ImageReader::open(path).map_err(|_| "read_received_failed")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "unreadable_received")?
        .into_rgba8();
    Ok(Contents::Image(ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: Cow::Owned(image.into_raw()),
    }))
}

pub(super) fn copy(path: &Path) -> Result<()> {
    let value = read(path)?;
    let mut clipboard = Clipboard::new().map_err(|_| "clipboard_failed")?;
    match value {
        Contents::Text(text) => clipboard.set_text(text),
        Contents::Image(data) => clipboard.set_image(data),
    }
    .map_err(|_| "clipboard_failed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_reads_utf8_or_pixels_and_never_a_path() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("link.txt");
        fs::write(&text, "https://example.com/?id=二").unwrap();
        assert!(matches!(read(&text), Ok(Contents::Text(s)) if s=="https://example.com/?id=二"));
        fs::write(&text, b"data\0suffix").unwrap();
        assert!(read(&text).is_err());
        let photo = dir.path().join("photo.PNG");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([1, 2, 3, 4]))
            .save(&photo)
            .unwrap();
        assert!(matches!(read(&photo), Ok(Contents::Image(pixels))
            if pixels.width==2 && pixels.height==1 && pixels.bytes[..4] == [1,2,3,4]));
        let program = dir.path().join("note.exe");
        fs::write(&program, "nothing").unwrap();
        assert!(read(&program).is_err());
        assert!(open(&program).is_err());
    }
}
