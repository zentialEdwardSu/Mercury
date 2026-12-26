fn main() {
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let config: serde_json::Value = serde_json::from_str(include_str!("tauri.conf.json")).unwrap();
    assert_eq!(
        config["version"],
        env!("CARGO_PKG_VERSION"),
        "Mercury version mismatch"
    );
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        let id = config["identifier"]
            .as_str()
            .expect("Missing application ID");
        // These package names map directly to JNI symbols without escape sequences.
        assert!(
            id.split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric()))
        );
        println!("cargo:rustc-env=MERCURY_APPLICATION_ID={id}");
        println!(
            "cargo:rustc-env=MERCURY_JNI_PREFIX=Java_{}_",
            id.replace('.', "_")
        );
    }
    tauri_build::build()
}
