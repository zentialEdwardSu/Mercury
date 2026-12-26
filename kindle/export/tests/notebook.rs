use std::process::Command;

#[test]
fn notebook_and_kfx() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let status = Command::new(python)
        .arg("tests/notebook.py")
        .arg(env!("CARGO_BIN_EXE_mercury-kfx"))
        .status()
        .expect("Python 3 is required for the notebook fixtures");
    assert!(status.success(), "notebook fixture tests failed");
}
