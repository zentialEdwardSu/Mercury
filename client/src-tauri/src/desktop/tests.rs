use super::*;

#[test]
fn receipts_follow_the_original_folder_and_refuse_modified_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut m = Model::load(root).unwrap();
    let old = root.join("book.txt");
    fs::write(&old, b"first").unwrap();
    m.saved(&old, "Scribe", false);
    let id = m.history[0]["id"].as_str().unwrap().to_string();
    assert!(!m.snapshot().to_string().contains("storedPath"));
    let mut m = Model::load(root).unwrap();
    fs::write(&old, b"replacement").unwrap();
    for action in [
        "deleteReceived",
        "openFolder",
        "openReceived",
        "copyReceived",
    ] {
        assert!(m.received_action(&id, action).is_err());
    }
    assert_eq!(fs::read(&old).unwrap(), b"replacement");
    let folder = root.join("next");
    fs::create_dir(&folder).unwrap();
    let new = folder.join("book.txt");
    fs::write(&new, b"other").unwrap();
    m.saved(&new, "Phone", false);
    let new_id = m.history[0]["id"].as_str().unwrap().to_string();
    m.received_action(&new_id, "deleteReceived").unwrap();
    assert!(m.received_action(&new_id, "deleteReceived").is_err());
    assert!(old.exists() && !new.exists());
    let restored = Model::load(root).unwrap();
    assert_eq!(restored.history[0]["status"], "deleted");
    assert_eq!(restored.history[1]["status"], "received");
}

#[test]
fn receipt_for_a_directory_never_grants_deletion_or_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::load(dir.path()).unwrap();
    let folder = dir.path().join("folder.txt");
    fs::create_dir(&folder).unwrap();
    m.saved(&folder, "Phone", false);
    let row = &m.history[0];
    let id = row["id"].as_str().unwrap().to_owned();
    assert_eq!(row["directory"], true);
    assert_eq!(row["deletable"], false);
    fs::write(folder.join("local.txt"), "user file").unwrap();
    assert!(m.received_action(&id, "deleteReceived").is_err());
    assert!(m.received_action(&id, "copyReceived").is_err());
    assert!(folder.join("local.txt").exists());
}

#[test]
fn interrupted_delete_reconciles_only_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut m = Model::load(root).unwrap();
    for name in ["gone.txt", "replaced.txt"] {
        let path = root.join(name);
        fs::write(&path, b"original").unwrap();
        m.saved(&path, "Phone", false);
        persistence::prepare_delete(&m.db, m.history[0]["id"].as_str().unwrap()).unwrap();
        fs::remove_file(&path).unwrap();
    }
    drop(m);
    fs::write(root.join("replaced.txt"), b"new").unwrap();
    let m = Model::load(root).unwrap();
    assert_eq!(m.history[1]["status"], "deleted");
    assert_eq!(m.history[0]["status"], "received");
    assert_eq!(fs::read(root.join("replaced.txt")).unwrap(), b"new");
}

#[test]
fn tray_hides_discovery_but_preserves_transfer_and_consent() {
    let temp = tempfile::tempdir().unwrap();
    let mut model = Model::load(temp.path()).unwrap();
    model.request = Some(("paired".into(), true));
    model.busy = true;
    model.set_tray(true);
    model.set_foreground(true); // stale webview event
    assert!(model.in_tray && !model.foreground && model.restart);
    assert!(model.busy && !model.cancel && !model.stopping);
    assert_eq!(model.request.take(), Some(("paired".into(), true)));
    model.ask(json!({"kind": "receive", "count": 2}));
    assert!(model.response.is_none());
    model.restart = false;
    model.set_tray(false);
    assert!(model.foreground && !model.in_tray && model.restart);
    assert_eq!(model.prompt.as_ref().unwrap()["kind"], "receive");
}

#[test]
#[ignore = "needs an interactive Windows desktop with WebView2"]
fn incoming_offer_restores_minimized_and_tray_windows() {
    use std::time::{Duration, Instant};
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    fn wait_until(check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !check() {
            assert!(Instant::now() < deadline, "window state did not change");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let state = Arc::new(state::State::open(Some(temp.path().join("state"))).unwrap());
    let mut context = crate::app_context();
    let mut main = context.config_mut().app.windows.remove(0);
    assert_eq!(main.label, "main");
    main.url = WebviewUrl::External("about:blank".parse().unwrap());
    main.center = false;
    let app = tauri::Builder::default()
        .any_thread()
        .build(context)
        .unwrap();
    let window = WebviewWindowBuilder::from_config(&app, &main)
        .unwrap()
        .data_directory(temp.path().join("webview"))
        .focused(false)
        .skip_taskbar(true)
        .position(-8000.0, -8000.0)
        .build()
        .unwrap();
    let mut model = Model::load(state.root()).unwrap();
    model.attention = Some(app.handle().clone());
    let shared = Arc::new(Mutex::new(model));
    app.manage(Host {
        runtime: PeerRuntime::open(state.runtime()).unwrap(),
        state,
        shared: shared.clone(),
    });
    let handle = app.handle().clone();
    let worker = std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(!window.is_decorated().unwrap());
            assert_eq!(window.title().unwrap(), env!("MERCURY_PRODUCT_NAME"));
            for tray in [false, true] {
                if tray {
                    window.hide().unwrap();
                    wait_until(|| !window.is_visible().unwrap());
                    shared.lock().unwrap().set_tray(true);
                } else {
                    window.minimize().unwrap();
                    wait_until(|| window.is_minimized().unwrap());
                }
                shared
                    .lock()
                    .unwrap()
                    .ask(json!({"kind":"receive","protocol":"lyra"}));
                wait_until(|| window.is_visible().unwrap() && !window.is_minimized().unwrap());
                assert!(!window.is_decorated().unwrap());
                let mut model = shared.lock().unwrap();
                assert!(!model.in_tray && model.response.is_none());
                assert_eq!(model.prompt.take().unwrap()["protocol"], "lyra");
            }
        }));
        handle.exit(0);
        result
    });
    app.run_return(|_, _| {});
    worker.join().unwrap().unwrap();
}

#[test]
fn draft_is_durable_and_missing_sources_never_disappear() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let first = root.join("one.txt");
    let second = root.join("二.txt");
    fs::write(&first, "first").unwrap();
    fs::write(&second, "second").unwrap();
    let mut m = Model::load(root).unwrap();
    m.add(vec![first.clone(), second.clone()]).unwrap();
    m.draft(|d| d.name = "客厅".into()).unwrap();
    drop(m);
    let mut m = Model::load(root).unwrap();
    assert_eq!(m.draft.name, "客厅");
    assert_eq!(m.draft.files.len(), 2);
    assert!(m.request.is_none());
    fs::write(&first, "modified").unwrap();
    assert!(m.snapshot()["files"][0]["missing"] == true);
    m.add(vec![first.clone()]).unwrap();
    assert_eq!(m.draft.files.len(), 2);
    assert!(!m.draft.files[0].missing());
    m.draft(|d| {
        d.files.remove(1);
    })
    .unwrap();
    assert!(second.exists());
    assert_eq!(Model::load(root).unwrap().draft.files.len(), 1);
}
#[test]
fn legacy_preferences_cannot_grant_auto_receive() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("mercury-devices.json"),
        r#"{"a":{"alias":"old","platform":"kindle","automatic":true}}"#,
    )
    .unwrap();
    let m = Model::load(root).unwrap();
    assert!(m.preferences.is_empty());
    assert!(!valid("    "));
    assert!(valid(&"汉".repeat(16)));
    assert!(!valid(&"汉".repeat(17)));
    assert!(!valid("bad\u{202e}name"));
}
#[test]
fn legacy_history_is_ignored_and_sqlite_history_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("mercury-history.jsonl"),r#"{"direction":"Received","time":100,"size":33,"remote":"before","name":"a","result":"Saved"}"#).unwrap();
    let mut m = Model::load(root).unwrap();
    assert!(m.history.is_empty());
    m.history("one.txt", 4, "手机", true, "received");
    let m = Model::load(root).unwrap();
    assert_eq!(m.history[0]["peer"], "手机");
    assert_eq!(m.history[0]["status"], "received");
}
