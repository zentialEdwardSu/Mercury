//! Run the existing executable from a complete rollback copy while replacing
//! the three Windows binaries. Portable and installed copies use the same path.
use super::{Result, Shared, idle};
use async_zip::base::read::mem::ZipFileReader;
use futures_lite::io::AsyncReadExt;
use std::{
    env, fs,
    io::{self, Write},
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    path::Path,
    process::{self, Command},
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

const EXE: &str = "Mercury.exe";
// Replace the launcher last. Never extract arbitrary entries or execute scripts.
const BINARIES: [&str; 3] = ["peer_connection_windows.dll", "vcruntime140.dll", EXE];
const APPLY: &str = "--mercury-apply-update";
const STAGE: &str = "incoming";

fn plain(path: &Path, directory: bool) -> bool {
    path.symlink_metadata().is_ok_and(|m| {
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory { m.is_dir() } else { m.is_file() }
    })
}

async fn unpack(payload: Vec<u8>, stage: &Path) -> Result<()> {
    let zip = ZipFileReader::new(payload).await.map_err(|_| "integrity")?;
    let mut seen = std::collections::BTreeSet::new();
    let mut buffer = [0; 64 * 1024];
    let mut remaining = 384 * 1024 * 1024u64;
    for (index, entry) in zip.file().entries().iter().enumerate() {
        let name = entry.filename().as_str().map_err(|_| "integrity")?;
        if !seen.insert(name) {
            return Err("integrity");
        }
        if matches!(name, "Install.ps1" | "README.md") {
            continue;
        }
        let allowed = BINARIES.iter().find(|&&s| s == name).ok_or("integrity")?;
        let size = entry.uncompressed_size();
        if !(2..=remaining).contains(&size) {
            return Err("integrity");
        }
        remaining -= size;
        let mut file = fs::File::create_new(stage.join(allowed)).map_err(|_| "storage")?;
        let mut reader = zip
            .reader_with_entry(index)
            .await
            .map_err(|_| "integrity")?;
        let mut header = [0; 2];
        reader
            .read_exact(&mut header)
            .await
            .map_err(|_| "integrity")?;
        if &header != b"MZ" {
            return Err("integrity");
        }
        file.write_all(&header).map_err(|_| "storage")?;
        let mut written = 2;
        loop {
            let n = reader.read(&mut buffer).await.map_err(|_| "integrity")?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > size {
                return Err("integrity");
            }
            file.write_all(&buffer[..n]).map_err(|_| "storage")?;
        }
        if written != size || reader.compute_hash() != entry.crc32() {
            return Err("integrity");
        }
        file.sync_all().map_err(|_| "storage")?;
    }
    if !BINARIES.iter().all(|name| seen.contains(name)) {
        return Err("integrity");
    }
    Ok(())
}

pub(super) fn install(app: &AppHandle, ui: &Shared, payload: Vec<u8>) -> Result<()> {
    let exe = env::current_exe().map_err(|_| "installer")?;
    let dir = exe.parent().ok_or("installer")?;
    if !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(EXE))
        || !plain(dir, true)
        || !BINARIES.iter().all(|file| plain(&dir.join(file), false))
    {
        return Err("installer");
    }
    let now = time::OffsetDateTime::now_utc();
    let prefix = format!(
        "backup-{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}-",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    );
    let backup = tempfile::Builder::new()
        .prefix(&prefix)
        .tempdir_in(dir)
        .map_err(|_| "storage")?;
    let stage = backup.path().join(STAGE);
    fs::create_dir(&stage).map_err(|_| "storage")?;
    futures_lite::future::block_on(unpack(payload, &stage))?;
    for name in BINARIES {
        fs::copy(dir.join(name), backup.path().join(name)).map_err(|_| "storage")?;
    }
    let window = app.get_webview_window("main").ok_or("installer")?;
    {
        let mut model = ui.lock().unwrap();
        idle(&model)?;
        Command::new(backup.path().join(EXE))
            .current_dir(backup.path())
            .arg(APPLY)
            .arg(process::id().to_string())
            .arg(crate::language::text("en", "zh-CN"))
            .spawn()
            .map_err(|_| "installer")?;
        let _ = backup.keep();
        model.stopping = true;
        model.wake();
    }
    // Destroy bypasses close-to-tray and runs the normal worker shutdown hook.
    if window.destroy().is_err() {
        app.exit(0);
    }
    Ok(())
}

fn wait_for_exit(pid: u32) -> io::Result<()> {
    if pid == 0 || pid == process::id() {
        return Err(io::Error::other("Invalid parent"));
    }
    // SAFETY: request only wait access. Close exactly the handle we opened.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                Ok(()) // The parent has already exited.
            } else {
                Err(error)
            };
        }
        let result = WaitForSingleObject(handle, 60_000);
        CloseHandle(handle);
        if result != WAIT_OBJECT_0 {
            return Err(io::Error::other("Mercury did not exit"));
        }
    }
    Ok(())
}

fn replace(dir: &Path, backup: &Path, restart: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let stage = backup.join(STAGE);
    if !plain(&stage, true) || !plain(dir, true) || !plain(backup, true) {
        return Err(io::Error::other("Invalid update directories"));
    }
    for name in BINARIES {
        let old = dir.join(name);
        let copy = backup.join(name);
        if !plain(&old, false)
            || !plain(&copy, false)
            || !plain(&stage.join(name), false)
            || fs::read(&old)? != fs::read(&copy)?
        {
            return Err(io::Error::other("Installation changed during update"));
        }
    }
    let mut replaced = Vec::new();
    let result = (|| {
        for name in BINARIES {
            fs::rename(stage.join(name), dir.join(name))?;
            replaced.push(name);
        }
        restart()
    })();
    if let Err(error) = result {
        // Keep the entire manual backup intact even if recovery itself fails.
        let mut restored = true;
        for name in replaced.into_iter().rev() {
            let temp = stage.join(name);
            let restore =
                fs::copy(backup.join(name), &temp).and_then(|_| fs::rename(&temp, dir.join(name)));
            restored &= restore.is_ok();
        }
        if restored {
            let _ = restart();
        }
        return Err(error);
    }
    let _ = fs::remove_dir(stage);
    Ok(())
}

fn apply(pid: u32) -> io::Result<()> {
    let exe = env::current_exe()?;
    let backup = exe
        .parent()
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("backup-"))
        })
        .ok_or_else(|| io::Error::other("Not a backup"))?;
    let dir = backup
        .parent()
        .ok_or_else(|| io::Error::other("No destination"))?;
    wait_for_exit(pid)?;
    replace(dir, backup, || {
        let mut child = Command::new(dir.join(EXE)).current_dir(dir).spawn()?;
        // The loader can reject a DLL after CreateProcess succeeds. Only roll
        // back on a confirmed failure, never while the new app is running.
        // SAFETY: child owns the live process handle for this entire wait.
        let exited = unsafe { WaitForSingleObject(child.as_raw_handle(), 5_000) };
        if exited == WAIT_OBJECT_0 && !child.wait()?.success() {
            return Err(io::Error::other("Mercury failed during startup"));
        }
        Ok(())
    })
}

pub(crate) fn run_helper() -> bool {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(APPLY)) {
        return false;
    }
    let Some(pid) = args.next().and_then(|v| v.to_str()?.parse().ok()) else {
        return true;
    };
    let chinese = args.next().is_some_and(|s| s == "zh-CN");
    if let Err(error) = apply(pid) {
        eprintln!("Mercury update failed: {error}");
        let msg = if chinese {
            "更新失败。请检查应用目录中的 backup- 文件夹，可从中恢复原版本。"
        } else {
            "Update failed. The backup- folder in the application directory contains the previous version."
        };
        let text: Vec<u16> = msg.encode_utf16().chain([0]).collect();
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        // SAFETY: both zero-terminated strings remain live throughout the dialog.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::w!("Mercury"),
                MB_ICONERROR,
            );
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_zip::{Compression, ZipEntryBuilder, base::write::ZipFileWriter};
    async fn package(names: &[&str]) -> Vec<u8> {
        let mut zip = ZipFileWriter::new(Vec::new());
        for &name in names {
            zip.write_entry_whole(
                ZipEntryBuilder::new(name.into(), Compression::Deflate),
                b"MZnew",
            )
            .await
            .unwrap();
        }
        zip.close().await.unwrap()
    }
    #[tokio::test]
    async fn rejects_unexpected_or_incomplete_archive() {
        for names in [&["../Mercury.exe"][..], &[EXE], &[EXE, EXE], &["/foo.dll"]] {
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(
                unpack(package(names).await, dir.path()).await,
                Err("integrity")
            );
        }
    }
    #[tokio::test]
    async fn preserves_user_files_and_rollback_on_restart_failure() {
        for fail in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let backup = root.join("backup-test");
            let stage = backup.join(STAGE);
            fs::create_dir_all(&stage).unwrap();
            for name in BINARIES {
                fs::write(root.join(name), b"old").unwrap();
                fs::write(backup.join(name), b"old").unwrap();
            }
            fs::write(root.join("user.txt"), b"user").unwrap();
            unpack(package(&BINARIES).await, &stage).await.unwrap();
            let r = replace(root, &backup, || {
                if fail {
                    Err(io::Error::other("mock"))
                } else {
                    Ok(())
                }
            });
            assert_eq!(r.is_err(), fail);
            for name in BINARIES {
                assert_eq!(fs::read(backup.join(name)).unwrap(), b"old");
                assert_eq!(
                    fs::read(root.join(name)).unwrap(),
                    if fail { b"old".as_slice() } else { b"MZnew" }
                );
            }
            assert_eq!(fs::read(root.join("user.txt")).unwrap(), b"user");
        }
    }
}
