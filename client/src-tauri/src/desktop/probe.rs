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
                let active = m.operations().find_map(|o| o.active.as_ref()).unwrap();
                assert!(matches!(
                    active["phase"].as_str(),
                    Some("sending" | "receiving")
                ));
                assert!(active["bytes"].as_u64().unwrap() > 1024 * 1024);
                assert_eq!(active["name"], format!("MC115-{arg}-data.bin"));
                if let Some(peer) = m.probe_lan.take() {
                    peer.request_close();
                    Ok(())
                } else {
                    Err("no_test_lan_link".into())
                }
            }
            "tree" => {
                assert!(arg.chars().all(|c| c.is_ascii_alphanumeric()));
                let folder = root.join(format!("MC115-{arg}"));
                fs::create_dir_all(folder.join("photos")).unwrap();
                fs::create_dir_all(folder.join("empty")).unwrap();
                fs::write(folder.join("photos/test.txt"), b"folder test").unwrap();
                fs::write(folder.join("travel.txt"), b"Mercury").unwrap();
                m.add(vec![folder])
            }
            "text" => m.act(
                "addContent",
                json!({"text":format!("Mercury-{arg}
line 2")}),
                &runtime,
            ),
            "url" => m.act(
                "addContent",
                json!({"text":format!("https://example.org/{arg}?a=2&b=3")}),
                &runtime,
            ),
            "image" => {
                assert!(arg.chars().all(|c| c.is_ascii_alphanumeric()));
                let file = root.join(format!("MC115-{arg}.png"));
                image::RgbaImage::from_pixel(32, 32, image::Rgba([172, 73, 53, 255]))
                    .save(&file)
                    .unwrap();
                m.add(vec![file])
            }
            "dropdraft" => {
                let ids = m
                    .draft
                    .files
                    .iter()
                    .map(|f| f.id.clone())
                    .collect::<Vec<_>>();
                ids.into_iter()
                    .try_for_each(|id| m.act("remove", json!({"id":id}), &runtime))
            }
            "pause" | "resume" | "retry" => {
                let id = m
                    .operations()
                    .find(|o| o.active.as_ref().is_some_and(|a| a["incoming"] == false))
                    .map(|op| op.operation_id.clone());
                m.act(action, json!({"id":id}), &runtime)
            }
            "pair" | "send" | "forget" | "invite" | "endSession" => {
                let names: Vec<_> = m
                    .peers
                    .iter()
                    .filter(|p| {
                        if arg == "@temporary" {
                            p["temporary"] == true
                        } else {
                            p["name"].as_str().unwrap_or_default().contains(arg)
                                && p["temporary"] != true
                        }
                    })
                    .collect();
                if names.len() != 1 {
                    Err("Specify exactly one test device".into())
                } else {
                    let d = json!({"id":names[0]["id"]});
                    m.act(action, d, &runtime)
                }
            }
            "answer" => {
                let id = m.pending_prompt().cloned().unwrap_or_default()["id"].clone();
                m.act("respond", json!({"id":id,"value":arg}), &runtime)
            }
            "rename" => m.act("rename", json!({"name":arg}), &runtime),
            "cancel" => {
                let id = m
                    .operations()
                    .find(|op| op.busy)
                    .unwrap()
                    .operation_id
                    .clone();
                m.act(action, json!({"id":id}), &runtime)
            }
            "refresh" | "dismiss" => m.act(action, json!({}), &runtime),
            "done" => {
                let id = m.completions.last().map(|v| v["id"].clone());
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
        s["lan"] = m.lan_peers.len().into();
        s["live"] = m.live.len().into();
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
