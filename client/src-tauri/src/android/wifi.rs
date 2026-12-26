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
        ("supported", "手机不支持 Wi-Fi Direct"),
        ("nearby", "缺少附近设备权限"),
        ("fine", "缺少精确位置权限"),
        ("location", "系统定位服务已关闭"),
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
        if !m.can_cancel() || attempt.check().is_err() {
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
    if operation != m.operation_id || !m.can_cancel() {
        return false;
    }
    if let Err(reason) = result {
        m.journal.detail(Code::DirectCheckFailed, reason.into());
        m.wifi_issue = Some(reason.into());
        return false;
    }
    m.set_stage("正在连接");
    attempt.check().is_ok()
}

fn check(app: &AppHandle, ui: &Shared, attempt: &WirelessAttempt) -> Result<(), &'static str> {
    if !visible() {
        return Err("应用在后台，无法确认直连");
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
        "Wi-Fi Direct 已停用，是否打开系统 Wi-Fi 面板并继续传输？"
    } else {
        "需要允许系统调整无线连接以传输文件"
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
        Ok(_) => return Err("本机拒绝了无线连接请求"),
        Err(error) => {
            ui.lock()
                .unwrap()
                .journal
                .capture(Code::DirectCheckFailed, "worker::question", &error);
            return Err(if Instant::now() >= until {
                "等待确认无线连接超时"
            } else {
                "无线连接确认已中断"
            });
        }
    }
    if !visible() || !ui.lock().unwrap().can_cancel() || attempt.check().is_err() {
        return Err("无线连接确认已中断");
    }
    if needs_panel {
        match call(app, "openWifiPanel", json!({})) {
            Ok(data) if data["opened"] == true => {
                let mut m = ui.lock().unwrap();
                m.journal.note(Code::WifiPanel);
                m.set_stage("等待开启 Wi-Fi");
            }
            Ok(_) => {}
            Err(error) => {
                ui.lock().unwrap().journal.failure(
                    Code::DirectCheckFailed,
                    Failure::text("openWifiPanel", error),
                );
                return Err("无法打开系统 Wi-Fi 面板");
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
            return Err("等待无线网络时连接请求已失效");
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
            Some("off") if !panel || now >= deadline => return Err("手机 Wi-Fi 仍未开启"),
            Some("off" | "starting") => {
                if now >= deadline {
                    return Err("等待 Wi-Fi 开启超时");
                }
            }
            Some("on") if state["direct"] == false => {
                let end = *p2p_until.get_or_insert_with(|| {
                    ui.lock().unwrap().journal.note(Code::DirectWaiting);
                    deadline.min(now + Duration::from_secs(6))
                });
                if now >= end {
                    return Err("Wi-Fi 已开启，但 Wi-Fi Direct 服务未就绪");
                }
            }
            // If the vendor cannot report P2P state, let the SDK try as before.
            _ if visible() => return Ok(()),
            _ if now >= deadline => return Err("等待返回 Mercury 超时"),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
