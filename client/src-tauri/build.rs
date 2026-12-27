fn main() {
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-env-changed=MERCURY_DISTRIBUTION");
    println!("cargo:rustc-check-cfg=cfg(mercury_dev)");
    let config: serde_json::Value = serde_json::from_str(include_str!("tauri.conf.json")).unwrap();
    assert_eq!(
        config["version"],
        env!("CARGO_PKG_VERSION"),
        "Mercury version mismatch"
    );
    let android = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android");
    let distribution = std::env::var("MERCURY_DISTRIBUTION").as_deref() == Ok("1");
    if distribution {
        println!("cargo:rustc-env=MERCURY_PRODUCT_NAME=Mercury");
        println!(
            "cargo:rustc-env=MERCURY_VERSION={}",
            env!("CARGO_PKG_VERSION")
        );
    } else {
        // Build profile is independent of app identity. Even optimized local
        // builds must keep their own single-instance ID, storage and version.
        println!("cargo:rustc-cfg=mercury_dev");
        println!("cargo:rustc-env=MERCURY_PRODUCT_NAME=Mercury Dev");
        println!("cargo:rustc-env=MERCURY_VERSION=0.0.1-dev");
        let mut patch: serde_json::Value = std::env::var("TAURI_CONFIG")
            .map(|raw| serde_json::from_str(&raw).expect("Invalid Tauri override"))
            .unwrap_or_else(|_| serde_json::json!({}));
        patch["identifier"] = "io.peerconnection.mercury.dev".into();
        patch["version"] = "0.0.1-dev".into();
        patch["productName"] = "Mercury Dev".into();
        if !android {
            if patch["app"]["windows"].is_null() {
                patch["app"]["windows"] = config["app"]["windows"].clone();
            }
            patch["app"]["windows"][0]["title"] = "Mercury Dev".into();
            // SAFETY: this build script is single threaded and has not started
            // Tauri or any other library workers. Align the Windows PE resource.
            unsafe { std::env::set_var("TAURI_CONFIG", patch.to_string()) };
        }
        // Keep Android's build-time namespace and JNI names fixed. Gradle sets
        // applicationId separately. The Rust app context uses the dev ID.
        println!("cargo:rustc-env=TAURI_CONFIG={patch}");
    }
    if android {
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
