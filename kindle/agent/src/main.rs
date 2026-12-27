#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod documents;
#[cfg(target_os = "linux")]
mod ipc;
#[cfg(any(target_os = "linux", test))]
mod preferences;
#[cfg(any(target_os = "linux", test))]
mod release;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match app::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Kindle transfer agent exited: {}", error.kind());
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("mercury-agent requires Linux");
    std::process::ExitCode::FAILURE
}
