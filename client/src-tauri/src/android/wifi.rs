//! Runs on the SDK's wireless worker. Never hold the model lock during a
//! plugin call or while the user operates the system Wi-Fi panel.
use super::{AppHandle, Code, Shared, Value, call, json, transport::visible, worker};
use crate::host::diagnostics::Failure;
use peer_platform::{WifiRole, WirelessAttempt};
use std::time::{Duration, Instant};

fn status(app: &AppHandle, ui: &Shared, check_direct: bool) -> Value {
    match call(app, "wifiStatus", json!({"checkDirect":check_direct})) {
        Ok(data) => data,
        Err(error) => {
            ui.lock()
                .unwrap()
                .journal
                .failure(Code::WifiStatusFailed, Failure::text("wifiStatus", error));
            Value::Null
        }
    }
}

fn prerequisites(state: &Value) -> Result<(), &'static str> {
    for (key, reason) in [
        ("supported", "direct_unsupported"),
        ("nearby", "nearby_missing"),
        ("fine", "precise_missing"),
        ("location", "location_off"),
    ] {
        if state[key] == false {
            return Err(reason);
        }
    }
    Ok(())
}

pub(super) fn authorize(
    app: &AppHandle,
    ui: &Shared,
    attempt: &WirelessAttempt,
    role: WifiRole,
) -> bool {
    let operation = {
        let mut m = ui.lock().unwrap();
        if !m.allow_direct() || attempt.check().is_err() {
            return false;
        }
        m.journal.detail(
            Code::Handoff,
            format!(
                "role={role:?} foreground={} remainingMs={}",
                visible(),
                attempt
                    .deadline()
                    .saturating_duration_since(Instant::now())
                    .as_millis()
            ),
        );
        m.operation_id.clone()
    };
    let result = check(app, ui, attempt);
    let mut m = ui.lock().unwrap();
    if operation != m.operation_id || !m.allow_direct() {
        return false;
    }
    if let Err(reason) = result {
        m.journal.detail(Code::DirectCheckFailed, reason.into());
        m.wifi_issue = Some(reason.into());
        return false;
    }
    m.set_stage("connecting");
    attempt.check().is_ok()
}

fn check(app: &AppHandle, ui: &Shared, attempt: &WirelessAttempt) -> Result<(), &'static str> {
    if !visible() {
        return Err("direct_background");
    }
    let initial = status(app, ui, true);
    let wifi = initial["wifi"].as_str();
    ui.lock().unwrap().journal.detail(
        match wifi {
            Some("on") => Code::WifiOn,
            Some("off") => Code::WifiOff,
            Some("starting") => Code::WifiStarting,
            _ => Code::WifiUnknown,
        },
        initial.to_string(),
    );
    prerequisites(&initial)?;
    let until = attempt
        .deadline()
        .min(Instant::now() + Duration::from_secs(60));
    let needs_panel = wifi == Some("off") && initial["direct"] == false;
    let message = if needs_panel {
        "open_wifi_panel"
    } else {
        "direct_consent"
    };
    ui.lock().unwrap().journal.note(Code::DirectConsent);
    let answer = worker::question(
        ui,
        json!({"kind":"confirm","message":message}),
        until,
        Some(&|| !visible() || attempt.check().is_err()),
        true,
    );
    match answer {
        Ok(answer) if answer == "yes" => ui.lock().unwrap().journal.note(Code::DirectAllowed),
        Ok(_) => return Err("direct_declined"),
        Err(error) => {
            ui.lock()
                .unwrap()
                .journal
                .capture(Code::DirectCheckFailed, "worker::question", &error);
            return Err(if Instant::now() >= until {
                "direct_timeout"
            } else {
                "direct_interrupted"
            });
        }
    }
    if !visible() || !ui.lock().unwrap().can_cancel() || attempt.check().is_err() {
        return Err("direct_interrupted");
    }
    if needs_panel {
        match call(app, "openWifiPanel", json!({})) {
            Ok(data) if data["opened"] == true => {
                let mut m = ui.lock().unwrap();
                m.journal.note(Code::WifiPanel);
                m.set_stage("waiting_wifi");
            }
            Ok(_) => {}
            Err(error) => {
                ui.lock().unwrap().journal.failure(
                    Code::DirectCheckFailed,
                    Failure::text("openWifiPanel", error),
                );
                return Err("wifi_panel_failed");
            }
        }
    }

    // Returning from Settings is not proof the switch changed. Wi-Fi can
    // become enabled before Android enables its P2P service.
    let deadline = attempt
        .deadline()
        .min(Instant::now() + Duration::from_secs(30));
    let mut previous = initial;
    let mut p2p_until = None;
    loop {
        if attempt.check().is_err() || !ui.lock().unwrap().can_cancel() {
            return Err("direct_expired");
        }
        let state = status(app, ui, !needs_panel);
        if state != previous {
            let event = if state["wifi"] == "on" && previous["wifi"] != "on" {
                Code::WifiOn
            } else {
                Code::WifiStatus
            };
            ui.lock().unwrap().journal.detail(event, state.to_string());
            previous = state.clone();
        }
        prerequisites(&state)?;
        let now = Instant::now();
        let panel = state["panel"] == true;
        if visible() && (state["direct"] == true || (!needs_panel && state["direct"].is_null())) {
            return Ok(());
        }
        match state["wifi"].as_str() {
            Some("off") if !panel || now >= deadline => return Err("phone_wifi_off"),
            Some("off" | "starting") => {
                if now >= deadline {
                    return Err("wifi_timeout");
                }
            }
            Some("on") if state["direct"] == false => {
                let end = *p2p_until.get_or_insert_with(|| {
                    ui.lock().unwrap().journal.note(Code::DirectWaiting);
                    deadline.min(now + Duration::from_secs(6))
                });
                if now >= end {
                    return Err("direct_unavailable");
                }
            }
            // If the vendor cannot report P2P state, let the SDK try as before.
            _ if visible() => return Ok(()),
            _ if now >= deadline => return Err("foreground_timeout"),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
