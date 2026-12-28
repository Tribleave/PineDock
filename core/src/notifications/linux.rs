// SPDX-License-Identifier: MIT
//! Optional Linux session helpers. Keep libdbus/GTK out of the headless binary.
//! No shell, file names, server messages or configurable executable arguments.
use super::Message;
use crate::Result;
use crate::i18n::tr;
use std::{
    env,
    fmt::Write,
    io,
    os::unix::fs::FileTypeExt,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const UNAVAILABLE: &str =
    "无法联系桌面通知服务。请检查用户会话、通知守护进程以及 gdbus 或 notify-send。";

const RGBA: &[u8; 64 * 64 * 4] = include_bytes!(concat!(env!("OUT_DIR"), "/notification.rgba"));

fn image_data() -> String {
    // At most four characters per byte, well below Linux's per-argument
    // limit. The desktop never has to open a file inside the user's home.
    let mut value = String::with_capacity(4 * RGBA.len() + 64);
    value.push_str("(64,64,256,true,8,4,@ay [");
    for (i, pixel_byte) in RGBA.iter().enumerate() {
        if i != 0 {
            value.push(',');
        }
        write!(&mut value, "{pixel_byte}").unwrap();
    }
    value.push_str("])");
    value
}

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
        return Err(tr("当前没有桌面 D-Bus 会话。仍可在任务和活动记录里查看同步状态。").into());
    }
    let image = image_data();
    let level = if msg.quiet {
        "'urgency': <byte 0>, 'suppress-sound': <true>"
    } else {
        "'urgency': <byte 1>"
    };
    let hints = format!("{{'desktop-entry': <'pinedock'>, {level}, 'image-data': <{image}>}}");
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
        "",
        msg.title,
        &msg.body,
        "[]",
        &hints,
        "-1",
    ]);
    match run(dbus) {
        Ok(true) => return Ok(()),
        // Don't retry an ambiguous delivery, or bypass a desktop decision.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(tr(UNAVAILABLE).into()),
    }
    let mut notify = Command::new("notify-send");
    notify.args([
        "-a",
        "PineDock",
        "-h",
        &format!("variant:image-data:{image}"),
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
        Err(tr(UNAVAILABLE).into())
    }
}
