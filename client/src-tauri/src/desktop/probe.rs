// Opt-in integration test. Only fresh private state, test files and in-app actions.
use std::io::Write;
#[test]
#[ignore]
fn local_radio() {
    let temp = std::env::var_os("MERCURY_PROBE_DIR").unwrap();
    let root = PathBuf::from(temp);
    let inbox = root.join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    let state = Arc::new(state::State::open(Some(root.join("state"))).unwrap());
    state.set_inbox(&inbox).unwrap();
    let runtime = PeerRuntime::open_protected(state.runtime(), &WindowsKeyProtection).unwrap();
    let mut model = Model::load(state.root()).unwrap();
    let name = std::env::var("MERCURY_PROBE_NAME").unwrap_or_else(|_| "Mercury-Test-PC".into());
    model.draft(|d| d.name = name).unwrap();
    let ui = Arc::new(Mutex::new(model));
    if std::env::var_os("MERCURY_PROBE_LOG").is_some() {
        diagnostics::settings(&ui, "enable").unwrap();
    }
    let u = ui.clone();
    let rt = runtime.clone();
    let worker = std::thread::spawn(move || transport::run(u, rt, state));
    for line in io::stdin().lines() {
        let line = line.unwrap();
        let mut parts = line.split_whitespace();
        let action = parts.next().unwrap_or("get");
        let arg = parts.next().unwrap_or_default();
        // Prepare the synthetic data outside the shared model lock.
        let large = (action == "large").then(|| large_files(&root, arg));
        let mut m = ui.lock().unwrap();
        let outcome = match action {
            "delete" => {
                let id = m
                    .history
                    .iter()
                    .find(|r| {
                        r["incoming"] == true && r["name"] == arg && arg.starts_with("MC115-")
                    })
                    .unwrap()["id"]
                    .clone();
                m.act("deleteReceived", json!({"id":id}), &runtime)
            }
            "samples" => {
                assert!(arg.chars().all(|c| c.is_ascii_alphanumeric()));
                let paths: Vec<_> = (0..2)
                    .map(|i| root.join(format!("MC115-{arg}-{i}.txt")))
                    .collect();
                for (i, p) in paths.iter().enumerate() {
                    fs::write(
                        p,
                        vec![65 + i as u8; if i == 0 { 192 } else { 5 * 1024 * 1024 }],
                    )
                    .unwrap();
                }
                m.add(paths)
            }
            "large" => m.add(large.unwrap()),
            "cut" => {
                let active = m.active.as_ref().unwrap();
                assert!(matches!(
                    active["phase"].as_str(),
                    Some("sending" | "receiving")
                ));
                assert!(active["bytes"].as_u64().unwrap() > 1024 * 1024);
                assert_eq!(active["name"], format!("MC115-{arg}-data.bin"));
                m.probe_lan.take().unwrap().close();
                Ok(())
            }
            "pair" | "send" | "forget" => {
                let names: Vec<_> = m
                    .peers
                    .iter()
                    .filter(|p| p["name"].as_str().unwrap_or_default().contains(arg))
                    .collect();
                if names.len() != 1 {
                    Err("Specify exactly one test device".into())
                } else {
                    let d = json!({"id":names[0]["id"]});
                    m.act(action, d, &runtime)
                }
            }
            "answer" => {
                let id = m.prompt.clone().unwrap_or_default()["id"].clone();
                m.act("respond", json!({"id":id,"value":arg}), &runtime)
            }
            "rename" => m.act("rename", json!({"name":arg}), &runtime),
            "cancel" => {
                let id = m.operation_id.clone();
                m.act(action, json!({"id":id}), &runtime)
            }
            "refresh" | "dismiss" => m.act(action, json!({}), &runtime),
            "done" => {
                let id = m.completion.as_ref().map(|v| v["id"].clone());
                m.act("dismissCompletion", json!({"id":id}), &runtime)
            }
            "quit" => {
                assert!(runtime.paired_peers().is_empty());
                break;
            }
            _ => Ok(()),
        };
        let mut s = m.snapshot();
        s["pins"] = runtime.paired_peers().len().into();
        s["result"] = json!(outcome);
        // The integration log must not contain stable peer IDs or local file paths.
        for p in s["peers"].as_array_mut().unwrap() {
            p.as_object_mut().unwrap().remove("id");
        }
        if action != "history" {
            s["history"] = s["history"].as_array().unwrap().len().into();
        }
        println!("@@{s}");
        io::stdout().flush().unwrap();
    }
    shutdown(&ui, worker);
    if std::env::var_os("MERCURY_PROBE_LOG").is_some() {
        let (bytes, _) = tauri::async_runtime::block_on(diagnostics::export(&ui)).unwrap();
        let file = fs::File::create_new(root.join(format!("probe-{}.zip", millis()))).unwrap();
        diagnostics::write_archive(file, &bytes).unwrap();
    }
}
// Long enough to interrupt while streaming. A successful resume must
// obtain fresh approval for the second file.
fn large_files(root: &Path, tag: &str) -> Vec<PathBuf> {
    assert!(!tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphanumeric()));
    let large = root.join(format!("MC115-{tag}-data.bin"));
    let tail = root.join(format!("MC115-{tag}-tail.txt"));
    let mut file = fs::File::create_new(&large).unwrap();
    let mut data = vec![0; 1024 * 1024];
    for block in 0..160u8 {
        data.fill(block);
        file.write_all(&data).unwrap();
    }
    fs::File::create_new(&tail)
        .unwrap()
        .write_all(b"tail")
        .unwrap();
    vec![large, tail]
}

use super::*;
