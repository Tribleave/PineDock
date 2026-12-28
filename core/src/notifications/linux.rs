// SPDX-License-Identifier: MIT
//! Optional Linux session helpers. Keep libdbus/GTK out of the headless binary.
//! No shell, file names, server messages or configurable executable arguments.
use super::Message;
use crate::Result;
use std::{
    env, io,
    os::unix::fs::FileTypeExt,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const UNAVAILABLE: &str =
    "无法联系桌面通知服务。请检查用户会话、通知守护进程以及 gdbus 或 notify-send。";

fn run(mut cmd: Command) -> io::Result<bool> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => return Ok(exit.success()),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(false);
            }
        }
    }
}

fn session() -> bool {
    if let Some(address) = env::var_os("DBUS_SESSION_BUS_ADDRESS") {
        return !address.is_empty();
    }
    // systemd --user can inherit the runtime directory without a DISPLAY.
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .is_some_and(|dir| {
            dir.is_absolute()
                && dir
                    .join("bus")
                    .metadata()
                    .is_ok_and(|m| m.file_type().is_socket())
        })
}

pub(super) fn send(msg: Message) -> Result<()> {
    if !session() {
        return Err("当前没有桌面 D-Bus 会话。仍可在任务和活动记录里查看同步状态。".into());
    }
    let hints = if msg.quiet {
        "{'desktop-entry': <'pinedock'>, 'urgency': <byte 0>, 'suppress-sound': <true>}"
    } else {
        "{'desktop-entry': <'pinedock'>, 'urgency': <byte 1>}"
    };
    let mut dbus = Command::new("gdbus");
    dbus.args([
        "call",
        "--session",
        "--timeout",
        "2",
        "--dest",
        "org.freedesktop.Notifications",
        "--object-path",
        "/org/freedesktop/Notifications",
        "--method",
        "org.freedesktop.Notifications.Notify",
        "--",
        "PineDock",
        "0",
        "pinedock",
        msg.title,
        &msg.body,
        "[]",
        hints,
        "-1",
    ]);
    match run(dbus) {
        Ok(true) => return Ok(()),
        // Don't retry an ambiguous delivery, or bypass a desktop decision.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(UNAVAILABLE.into()),
    }
    let mut notify = Command::new("notify-send");
    notify.args([
        "-a",
        "PineDock",
        "-i",
        "pinedock",
        "-h",
        "string:desktop-entry:pinedock",
    ]);
    if msg.quiet {
        notify.args(["-u", "low", "-h", "boolean:suppress-sound:true"]);
    }
    notify.args(["--", msg.title, &msg.body]);
    if run(notify).unwrap_or(false) {
        Ok(())
    } else {
        Err(UNAVAILABLE.into())
    }
}
