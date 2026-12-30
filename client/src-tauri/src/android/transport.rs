//! Android lifetime and consent policy. The SDK owns all radio and route callbacks.
use super::{HOST, media};
use crate::host::{
    Result, Shared, err,
    worker::{Inbox, Round},
};
use jni::{JNIEnv, objects::JObject, sys::jboolean};
use peer_platform::{WifiRole, bluetooth::RfcommProvider};
use peer_platform_android::{AndroidContext, AndroidRfcomm, AndroidSdk};
use peer_runtime::BluetoothPairingMode;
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

pub(super) fn open(
    app: &AppHandle,
    ui: Shared,
) -> Result<(AndroidSdk, Option<Arc<dyn RfcommProvider>>)> {
    // Only capture the application context on the WebView thread. Keystore
    // access, identity I/O and adapter setup stay on the calling worker.
    let (tx, rx) = mpsc::sync_channel(1);
    app.get_webview_window("main")
        .ok_or("window_missing")?
        .with_webview(move |view| {
            view.jni_handle().exec(move |env, activity, _| {
                let rfcomm = AndroidRfcomm::from_context(env, activity).ok().map(|bt| {
                    Arc::new(bt.with_pairing_mode(BluetoothPairingMode::Application))
                        as Arc<dyn RfcommProvider>
                });
                let _ = tx.send((AndroidContext::from_activity(env, activity), rfcomm));
            });
        })
        .map_err(err)?;
    let (context, rfcomm) = rx.recv_timeout(Duration::from_secs(10)).map_err(err)?;
    let context = context.map_err(err)?;
    let app = app.clone();
    let sdk = AndroidSdk::open(
        &context,
        "mercury_lib",
        "mercury",
        &[WifiRole::P2pGo, WifiRole::P2pClient],
        move |attempt, role| super::wifi::authorize(&app, &ui, attempt, role),
    )
    .map_err(err)?;
    Ok((sdk, rfcomm))
}

pub(in crate::host) struct Transport {
    pub(super) sdk: AndroidSdk,
    pub(super) rfcomm: Option<Arc<dyn RfcommProvider>>,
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
        let rfcomm = routes
            .classic()
            .is_some()
            .then(|| self.rfcomm.clone())
            .flatten();
        if lan.is_none() && (ble.is_none() || direct.is_none()) && rfcomm.is_none() {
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
        // If Wi-Fi came up while a Bluetooth fallback transfer is active, publish
        // this Android LAN lease immediately so the live session can auto-upgrade.
        let bluetooth_targets: Vec<_> = {
            let m = round.ui.lock().unwrap();
            m.live
                .values()
                .filter(|live| !live.end && live.lan_tx.is_some())
                .filter_map(|live| live.lan_tx.clone())
                .collect()
        };
        let shared_monitor: Option<Arc<std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>>> =
            if let Some((lease, prefix)) = &lan
                && !bluetooth_targets.is_empty()
            {
                let shared: Arc<std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>> =
                    Arc::default();
                for tx in &bluetooth_targets {
                    let guard: Box<dyn std::any::Any + Send> = Box::new(shared.clone());
                    let _ = tx.try_send((lease.clone(), *prefix, Some(guard)));
                }
                Some(shared)
            } else {
                None
            };
        let (stop_wifi_watch, mut wifi_watch_stopped) = tokio::sync::oneshot::channel::<()>();
        let wifi_watch = (lan.is_none() && !bluetooth_targets.is_empty()).then(|| {
            let app = self.app.clone();
            let ui = round.ui.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut wifi_watch_stopped => break,
                        _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    }
                    let app_handle = app.clone();
                    let on = tokio::task::spawn_blocking(move || {
                        super::call(
                            &app_handle,
                            "wifiStatus",
                            serde_json::json!({"checkDirect": false}),
                        )
                        .ok()
                        .is_some_and(|v| v["wifi"] == "on")
                    })
                    .await
                    .unwrap_or(false);
                    if on {
                        let mut m = ui.lock().unwrap();
                        if !m.busy && !m.stopping && m.request.is_none() {
                            m.restart = true;
                            m.wake();
                        }
                        break;
                    }
                }
            })
        });
        let (sdk, sources) = round.sdk(
            lan,
            direct,
            ble.map(|driver| move || Ok(driver.clone())),
            rfcomm,
        )?;
        let db = round.ui.lock().unwrap().db.clone();
        let result = round
            .serve(sdk.prefer_wifi_direct_owner(), sources, || {
                Ok(Inbox {
                    staging: self.staging.clone(),
                    disrupted: false,
                    destination: Some(Arc::new(media::MediaStore::new(&self.app, db))),
                })
            })
            .await;
        drop(stop_wifi_watch);
        if let Some(task) = wifi_watch {
            let _ = task.await;
        }
        let monitor = routes.into_lan_monitor();
        if let Some(shared) = shared_monitor {
            *shared.lock().unwrap() = Some(Box::new(monitor));
            round.hand_off(move |_| {
                drop(shared);
                Ok(())
            });
        } else {
            round.hand_off(move |_| {
                drop(monitor);
                Ok(())
            });
        }
        result
    }
}
