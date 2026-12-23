// Opt-in integration test. Only fresh private state, test files and in-app actions.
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
    model.draft(|d| d.name = "Mercury-Test-PC".into()).unwrap();
    let ui = Arc::new(Mutex::new(model));
    let u = ui.clone();
    let rt = runtime.clone();
    let worker = std::thread::spawn(move || worker::run(u, rt, state));
    for line in io::stdin().lines() {
        let line = line.unwrap();
        let mut parts = line.trim().split_whitespace();
        let action = parts.next().unwrap_or("get");
        let arg = parts.next().unwrap_or_default();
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
            "pair" | "send" | "forget" => {
                let names: Vec<_> = m
                    .peers
                    .iter()
                    .filter(|p| p["name"].as_str().unwrap_or_default().contains(arg))
                    .collect();
                if names.len() != 1 {
                    Err("请指定唯一测试目标".into())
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
            "cancel" | "refresh" | "dismiss" => m.act(action, json!({}), &runtime),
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
}
use super::*;
