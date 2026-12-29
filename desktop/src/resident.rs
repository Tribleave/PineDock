// SPDX-License-Identifier: MIT
//! A desktop window is a detachable client. Its lifetime and the UI slot are
//! independent of the daemon. Reopening the launcher raises the same window.
use pinedock_core::{i18n::tr, service};
use std::{
    env,
    hash::{DefaultHasher, Hash, Hasher},
    io::{ErrorKind, Read, Write},
    os::{
        linux::net::SocketAddrExt,
        unix::{
            net::{SocketAddr, UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tauri::Manager;

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
#[repr(u8)]
pub enum Intent {
    #[default]
    Show,
    Login,
    Folders,
    Tasks,
    Quit,
    Upgrade,
}
impl Intent {
    pub fn view(self) -> Option<&'static str> {
        match self {
            Self::Login => Some("login"),
            Self::Folders => Some("mount"),
            Self::Tasks => Some("tasks"),
            _ => None,
        }
    }
    pub fn parse(arg: &str) -> Option<Self> {
        match arg {
            "--login" => Some(Self::Login),
            "--folders" => Some(Self::Folders),
            "--tasks" => Some(Self::Tasks),
            "--quit" => Some(Self::Quit),
            "--quit-for-upgrade" => Some(Self::Upgrade),
            _ => None,
        }
    }
}

/// Use an abstract address so a crash cannot leave behind a stale lock file.
/// Only same-user peers can send one of the argument-free actions.
pub struct Window(UnixListener);

impl Window {
    pub fn claim(root: &Path, intent: Intent) -> Result<Option<Self>, String> {
        let mut hash = DefaultHasher::new();
        root.hash(&mut hash);
        // SAFETY: geteuid is infallible and takes no pointers.
        let uid = unsafe { libc::geteuid() };
        let id = format!("io.github.tribleave.pinedock.{uid}.{:016x}", hash.finish());
        let error = tr("无法连接已打开的 PineDock 窗口。");
        let addr = SocketAddr::from_abstract_name(id).map_err(|_| error)?;
        match UnixListener::bind_addr(&addr) {
            Ok(socket) => Ok(Some(Self(socket))),
            Err(e) if e.kind() == ErrorKind::AddrInUse => {
                let mut stream = UnixStream::connect_addr(&addr).map_err(|_| error)?;
                service::check_peer(&stream)?;
                stream.write_all(&[intent as u8]).map_err(|_| error)?;
                Ok(None)
            }
            Err(_) => Err(error.into()),
        }
    }
    pub fn listen(self, app: tauri::AppHandle, root: PathBuf) {
        thread::spawn(move || {
            for mut stream in self.0.incoming().flatten() {
                let mut msg = [0];
                if service::check_peer(&stream).is_err() || stream.read_exact(&mut msg).is_err() {
                    continue;
                }
                let Some(action) = [
                    Intent::Show,
                    Intent::Login,
                    Intent::Folders,
                    Intent::Tasks,
                    Intent::Quit,
                    Intent::Upgrade,
                ]
                .into_iter()
                .find(|a| *a as u8 == msg[0]) else {
                    continue;
                };
                if matches!(action, Intent::Quit | Intent::Upgrade) {
                    let stop = if action == Intent::Upgrade {
                        service::stop_for_upgrade
                    } else {
                        service::stop
                    };
                    match stop(&root) {
                        Ok(()) => {
                            app.exit(0);
                            break;
                        }
                        Err(message) => {
                            let _ = app.run_on_main_thread(move || super::show_error(&message));
                        }
                    }
                    continue;
                }
                let Some(w) = app.get_webview_window("main") else {
                    continue;
                };
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
                // No script text or paths cross the socket. An already-open
                // dialog, especially an authentication challenge, wins.
                if let Some(view) = action.view() {
                    let _ = w.eval(format!(
                        "window.dispatchEvent(new CustomEvent('pinedock-view',{{detail:'{view}'}}))"
                    ));
                }
            }
        });
    }
}

pub fn connect(
    root: PathBuf,
    point: PathBuf,
    custom: bool,
    demo: bool,
) -> Result<service::Client, String> {
    if demo {
        return service::Client::new(root, point, true, custom);
    }
    let mount = custom.then_some(point.as_path());
    if let Some(client) = service::Client::attach(&root, mount)? {
        return Ok(client);
    }
    let error = tr("无法启动后台服务，请检查 PineDock 是否安装完整。");
    let binary = env::current_exe()
        .map_err(|_| error)?
        .with_file_name("pinedock-tui");
    let mut cmd = Command::new(binary);
    cmd.arg("--daemon")
        .current_dir("/")
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if custom {
        cmd.arg("--mountpoint").arg(&point);
    }
    // SAFETY: setsid is async-signal-safe. In particular, closing a terminal
    // that launched the desktop must not send SIGHUP to its file service.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = cmd.spawn().map_err(|_| error)?;
    let limit = Instant::now() + Duration::from_secs(15);
    let result = loop {
        match service::Client::attach(&root, mount) {
            Ok(Some(client)) => break Ok(client),
            Err(e) => break Err(e),
            Ok(None) => {}
        }
        if child.try_wait().map_err(|_| error)?.is_some() || Instant::now() >= limit {
            break Err(error.into());
        }
        thread::sleep(Duration::from_millis(40));
    };
    thread::spawn(move || {
        let _ = child.wait();
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launcher_targets_only_its_own_profile() {
        let root = PathBuf::from(format!("/test/pinedock-{}", std::process::id()));
        let a = Window::claim(&root, Intent::Show).unwrap().unwrap();
        let _b = Window::claim(&root.join("other"), Intent::Show)
            .unwrap()
            .unwrap();
        assert!(Window::claim(&root, Intent::Tasks).unwrap().is_none());
        let (mut conn, _) = a.0.accept().unwrap();
        service::check_peer(&conn).unwrap();
        let mut msg = [0];
        conn.read_exact(&mut msg).unwrap();
        assert_eq!(msg[0], Intent::Tasks as u8);
    }
}
