//! Android lifetime and consent policy. The SDK owns all radio and route callbacks.
use super::{HOST, media};
use crate::host::{
    Result, Shared, err,
    worker::{Inbox, Round},
};
use jni::{JNIEnv, objects::JObject, sys::jboolean};
use peer_platform::WifiRole;
use peer_platform_android::{AndroidContext, AndroidSdk};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager};

static VISIBLE: AtomicBool = AtomicBool::new(true);
static SERVICE: AtomicBool = AtomicBool::new(false);

pub(super) fn visible() -> bool {
    VISIBLE.load(Ordering::Acquire)
}

#[unsafe(export_name = concat!(env!("MERCURY_JNI_PREFIX"), "MercuryPlugin_visibility"))]
extern "system" fn plugin_visibility(_: JNIEnv, _: JObject, flag: jboolean) {
    VISIBLE.store(flag != 0, Ordering::Release);
    if let Some(host) = HOST.get()
        && let Ok(mut m) = host.shared.lock()
    {
        m.set_foreground(visible());
    }
}
#[unsafe(export_name = concat!(env!("MERCURY_JNI_PREFIX"), "MercuryService_running"))]
extern "system" fn service_running(_: JNIEnv, _: JObject, flag: jboolean) {
    SERVICE.store(flag != 0, Ordering::Release);
    if let Some(host) = HOST.get()
        && let Ok(mut m) = host.shared.lock()
    {
        // The activity also starts the service after a permission grant.
        if !m.busy && m.prompt.is_none() {
            m.restart = true;
        }
        if !SERVICE.load(Ordering::Acquire) && !m.foreground {
            m.cancel = true;
        }
        m.wake();
    }
}

pub(super) fn open(app: &AppHandle, ui: Shared) -> Result<AndroidSdk> {
    // Only capture the application context on the WebView thread. Keystore
    // access, identity I/O and adapter setup stay on the calling worker.
    let (tx, rx) = mpsc::sync_channel(1);
    app.get_webview_window("main")
        .ok_or("window_missing")?
        .with_webview(move |view| {
            view.jni_handle().exec(move |env, activity, _| {
                let _ = tx.send(AndroidContext::from_activity(env, activity));
            });
        })
        .map_err(err)?;
    let context = rx
        .recv_timeout(Duration::from_secs(10))
        .map_err(err)?
        .map_err(err)?;
    let app = app.clone();
    AndroidSdk::open(
        &context,
        "mercury_lib",
        "mercury",
        &[WifiRole::P2pGo, WifiRole::P2pClient],
        move |attempt, role| super::wifi::authorize(&app, &ui, attempt, role),
    )
    .map_err(err)
}

pub(in crate::host) struct Transport {
    pub(super) sdk: AndroidSdk,
    pub(in crate::host) app: AppHandle,
    pub(super) staging: PathBuf,
}
impl Transport {
    pub(in crate::host) async fn round(&self, round: &mut Round<'_>) -> Result<()> {
        let mut changed = {
            let m = round.ui.lock().unwrap();
            if m.stopping || m.cancel || (m.restart && m.request.is_none()) {
                return Ok(());
            }
            m.changed.subscribe()
        };
        if !round.foreground
            && (!SERVICE.load(Ordering::Acquire) || round.runtime.paired_peers().is_empty())
        {
            if round.ui.lock().unwrap().request.is_some() {
                return Err("send_foreground".into());
            }
            // Visibility and service callbacks wake discovery.
            let _ = changed.changed().await;
            return Ok(());
        }
        let routes = self.sdk.routes().map_err(err)?;
        let (lan, direct, ble) = (routes.lan(), routes.wifi_direct(), routes.ble());
        if lan.is_none() && (ble.is_none() || direct.is_none()) {
            drop(routes);
            // No route change stream while there is no SDK picker.
            if tokio::time::timeout(Duration::from_secs(2), changed.changed())
                .await
                .is_err()
                && round.ui.lock().unwrap().request.is_some()
            {
                return Err("no_network".into());
            }
            return Ok(());
        }
        let (sdk, options) =
            round.sdk(lan, direct, ble.map(|driver| move || Ok(driver.clone())))?;
        let db = round.ui.lock().unwrap().db.clone();
        let result = round
            .serve(sdk.prefer_wifi_direct_owner(), options, || {
                Ok(Inbox {
                    staging: self.staging.clone(),
                    disrupted: false,
                    destination: Some(Arc::new(media::MediaStore::new(&self.app, db))),
                })
            })
            .await;
        let monitor = routes.into_lan_monitor();
        round.hand_off(move |_| {
            drop(monitor);
            Ok(())
        });
        result
    }
}
