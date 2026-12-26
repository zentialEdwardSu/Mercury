//! Process-scoped Android SDK, one active handoff. Never send an Android
//! callback to a later handoff, even when the OS reuses the interface.
use super::{AppHandle, call, json};
use crate::host::worker::route::Direct;
use jni::{JNIEnv, objects::JObject, sys::jlong};
use std::sync::{
    Mutex,
    atomic::{AtomicI64, Ordering},
};
use tokio::sync::oneshot;

static NEXT: AtomicI64 = AtomicI64::new(1);
static ACTIVE: Mutex<Option<(i64, oneshot::Sender<()>)>> = Mutex::new(None);

#[unsafe(export_name = concat!(env!("MERCURY_JNI_PREFIX"), "DirectWatch_lost"))]
extern "system" fn watch_lost(_: JNIEnv, _: JObject, token: jlong) {
    let mut current = ACTIVE.lock().unwrap();
    if current.as_ref().is_some_and(|(id, _)| *id == token)
        && let Some((_, lost)) = current.take()
    {
        let _ = lost.send(());
    }
}

struct Registration(AppHandle, i64);

impl Drop for Registration {
    fn drop(&mut self) {
        let token = self.1;
        let mut current = ACTIVE.lock().unwrap();
        if current.as_ref().is_some_and(|(id, _)| *id == token) {
            current.take();
        }
        drop(current);
        let app = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let _ = call(&app, "unwatchDirect", json!({"token":token}));
        });
    }
}

pub(in crate::host) async fn direct_lost(app: AppHandle, direct: Direct) {
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    *ACTIVE.lock().unwrap() = Some((token, tx));
    let _registration = Registration(app.clone(), token);
    tokio::task::spawn_blocking(move || {
        let _ = call(
            &app,
            "watchDirect",
            json!({
                "token":token, "index":direct.index, "address":direct.address.to_string()
            }),
        );
    });
    if rx.await.is_err() {
        std::future::pending::<()>().await;
    }
}
