//! The native preference is the source of truth, including before the WebView opens.
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::AppHandle;

static CHINESE: AtomicBool = AtomicBool::new(false);

pub fn text(english: &'static str, chinese: &'static str) -> &'static str {
    if CHINESE.load(Ordering::Relaxed) {
        chinese
    } else {
        english
    }
}

pub async fn resolve(app: AppHandle, preference: Option<String>) -> Result<Value, String> {
    if !matches!(
        preference.as_deref(),
        None | Some("system" | "en" | "zh-CN")
    ) {
        return Err("unknown_setting".into());
    }
    #[cfg(windows)]
    let result = tauri::async_runtime::spawn_blocking(move || {
        let result = crate::host::desktop::language(&app, preference.as_deref())?;
        crate::host::desktop::tray::refresh_labels(&app);
        Ok::<_, String>(result)
    })
    .await
    .map_err(|e| e.to_string())??;
    #[cfg(target_os = "android")]
    let result = crate::host::android::language(&app, preference).await?;
    #[cfg(target_os = "android")]
    CHINESE.store(result["language"] == "zh-CN", Ordering::Relaxed);
    Ok(result)
}

#[cfg(windows)]
pub(crate) fn windows_preference(pref: &str) -> Value {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: this API accepts no arguments and returns the user UI LANGID.
    let ui_language = unsafe { GetUserDefaultUILanguage() };
    let zh = is_chinese(pref, ui_language);
    CHINESE.store(zh, Ordering::Relaxed);
    serde_json::json!({"preference":pref, "language": if zh { "zh-CN" } else { "en" }})
}

#[cfg(windows)]
fn is_chinese(preference: &str, ui_language: u16) -> bool {
    // PRIMARYLANGID is shared by Simplified and Traditional Chinese locales.
    preference == "zh-CN" || (preference == "system" && ui_language & 0x3ff == 4)
}

#[cfg(all(test, windows))]
mod tests {
    use super::is_chinese;

    #[test]
    fn follows_chinese_locales_and_respects_explicit_overrides() {
        for id in [0x0404, 0x0804, 0x0c04, 0x1004] {
            assert!(is_chinese("system", id));
            assert!(!is_chinese("en", id));
        }
        for id in [0x0409, 0x040c, 0x0411] {
            assert!(!is_chinese("system", id));
            assert!(is_chinese("zh-CN", id));
        }
    }
}
