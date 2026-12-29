// SPDX-License-Identifier: MIT
//! The service owns a StatusNotifierItem. No hidden WebKit view, no UI slot,
//! no connection to the NAS and no dependency on a running tray host.
use ksni::{
    MenuItem, Status, ToolTip, Tray,
    blocking::TrayMethods,
    menu::{StandardItem, Submenu},
};
use pinedock_core::{
    ICON_RGBA,
    i18n::tr,
    service::{self, Indicator, MountedFolder},
};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

pub(super) fn run(root: PathBuf, point: PathBuf) -> Result<(), String> {
    let desktop = env::current_exe()
        .ok()
        .map(|p| p.with_file_name("pinedock-desktop"));
    let display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|key| env::var_os(key).is_some_and(|s| !s.is_empty()));
    let Some(desktop) = desktop.filter(|p| {
        display
            && p.is_file()
            && env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|s| !s.is_empty())
    }) else {
        return service::run(root, point);
    };
    // A broken bus must not block a file operation, startup or shutdown.
    let (tx, rx) = mpsc::sync_channel::<Indicator>(1);
    let storage = root.clone();
    let worker = thread::Builder::new()
        .name("pinedock-tray".into())
        .spawn(move || {
            let Ok(mut last) = rx.recv() else { return };
            let tray = Panel {
                desktop,
                root: storage,
                state: last.clone(),
            };
            let Ok(handle) = tray.assume_sni_available(true).spawn() else {
                return;
            };
            for state in rx {
                if state != last {
                    if handle.update(|tray| tray.state = state.clone()).is_none() {
                        break;
                    }
                    last = state;
                }
            }
        });
    if worker.is_err() {
        return service::run(root, point);
    }
    service::run_with_indicator(root, point, tx)
}

struct Panel {
    desktop: PathBuf,
    root: PathBuf,
    state: Indicator,
}

fn launch(mut cmd: Command, token: Option<String>) -> bool {
    cmd.env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID");
    if let Some(token) = token {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
    if let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        thread::spawn(move || {
            let _ = child.wait();
        });
        return true;
    }
    false
}

fn label(mount: &Path, others: &[MountedFolder]) -> String {
    // Menu labels use '_' for mnemonics. Never include a server, username,
    // remote pathname or terminal control character.
    let leaf = mount.file_name().unwrap_or_default();
    let duplicate = others
        .iter()
        .filter(|p| p.path.file_name() == Some(leaf))
        .count()
        > 1;
    let short = if duplicate && let Some(group) = mount.parent().and_then(Path::file_name) {
        format!("{} / {}", group.to_string_lossy(), leaf.to_string_lossy())
    } else {
        leaf.to_string_lossy().into_owned()
    };
    short
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace('_', "__")
}

fn open_folder(root: &Path, path: &Path, token: Option<String>) {
    // The menu can be stale after an unmount. Never open the empty directory
    // underneath or accept a path from the bus.
    let Ok(state) = service::status(root) else {
        return;
    };
    let Some(local) = path.to_str() else { return };
    let mounted = if state["perFolder"] == true {
        state["locations"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|v| v["mounted"] == true && v["local"] == local)
        })
    } else {
        state["mounted"] == true && state["mountpoint"] == local
    };
    if !mounted
        || !path.is_absolute()
        || path.parent().is_none()
        || path.canonicalize().ok().as_deref() != Some(path)
        || !path.is_dir()
    {
        return;
    }
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path);
    if !launch(cmd, token.clone()) {
        let mut cmd = Command::new("gio");
        cmd.arg("open").arg(path);
        launch(cmd, token);
    }
}

fn icon(online: bool, alert: bool) -> ksni::Icon {
    // Start with the app's icon. Cut a transparent ring around a large status
    // mark so the silhouette remains readable on a recoloured panel.
    let mut data = ICON_RGBA.to_vec();
    for (i, pixel) in data.chunks_exact_mut(4).enumerate() {
        pixel.rotate_right(1);
        let x = (i % 64) as i32 - 51;
        let y = (i / 64) as i32 - 51;
        let d = x * x + y * y;
        if d <= 15 * 15 {
            let color = if d > 11 * 11 {
                [0, 0, 0, 0]
            } else if alert {
                if x.abs() < 2 && ((-7..=1).contains(&y) || (4..=7).contains(&y)) {
                    [255; 4]
                } else {
                    [255, 228, 105, 27]
                }
            } else if online {
                [255, 13, 189, 139]
            } else if x.abs() < 7 && y.abs() < 2 {
                [255; 4]
            } else {
                [255, 96, 107, 133]
            };
            pixel.copy_from_slice(&color);
        }
    }
    ksni::Icon {
        width: 64,
        height: 64,
        data,
    }
}

impl Panel {
    fn show(&self, arg: &str, token: Option<String>) {
        let mut cmd = Command::new(&self.desktop);
        if !arg.is_empty() {
            cmd.arg(arg);
        }
        launch(cmd, token);
    }
    fn alert(&self) -> bool {
        self.state.recoveries || self.state.review
    }
    fn summary(&self) -> &'static str {
        if self.state.recoveries {
            tr("有待恢复的修改")
        } else if self.state.review {
            tr("同步需要处理")
        } else if !self.state.online {
            tr("未连接")
        } else if !self.state.mounts.is_empty() {
            tr("按需挂载中")
        } else if self.state.jobs {
            tr("后台同步中")
        } else {
            tr("已连接")
        }
    }
    fn command(label: &str, icon: &[u8], arg: &'static str) -> MenuItem<Self> {
        StandardItem {
            label: label.into(),
            icon_data: icon.into(),
            activate: Box::new(move |tray: &mut Self, token| tray.show(arg, token)),
            ..Default::default()
        }
        .into()
    }
    fn folder(&self, folder: &MountedFolder) -> MenuItem<Self> {
        let target = folder.path.clone();
        let name = label(&target, &self.state.mounts);
        let mode = if folder.writable {
            tr("按需双向")
        } else {
            tr("按需只读")
        };
        StandardItem {
            accessible_desc: format!("{name} · {mode}"),
            label: name,
            icon_data: if folder.writable {
                include_bytes!("../icons/lazy.png").to_vec()
            } else {
                include_bytes!("../icons/readonly.png").to_vec()
            },
            activate: Box::new(move |tray: &mut Self, token| {
                let (root, folder) = (tray.root.clone(), target.clone());
                thread::spawn(move || open_folder(&root, &folder, token));
            }),
            ..Default::default()
        }
        .into()
    }
}
impl Tray for Panel {
    fn id(&self) -> String {
        "pinedock".into()
    }
    fn title(&self) -> String {
        "PineDock".into()
    }
    fn status(&self) -> Status {
        if self.alert() {
            Status::NeedsAttention
        } else {
            Status::Active
        }
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![icon(self.state.online, self.alert())]
    }
    fn attention_icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon_pixmap()
    }
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "PineDock".into(),
            description: self.summary().into(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32, token: Option<String>) {
        self.show("", token);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut rows = vec![Self::command(
            tr("打开 PineDock"),
            include_bytes!("../icons/open.png"),
            "",
        )];
        if self.state.recoveries {
            rows.push(Self::command(
                tr("待恢复的修改"),
                include_bytes!("../icons/review.png"),
                "--folders",
            ));
        }
        if self.state.review || self.state.jobs {
            let title = if self.state.review {
                tr("处理同步问题")
            } else {
                tr("同步任务")
            };
            rows.push(Self::command(
                title,
                if self.state.review {
                    include_bytes!("../icons/review.png")
                } else {
                    include_bytes!("../icons/tasks.png")
                },
                "--tasks",
            ));
        }
        if !self.state.online {
            rows.push(Self::command(
                tr("连接 NAS"),
                include_bytes!("../icons/connect.png"),
                "--login",
            ));
        } else if self.state.mounts.is_empty() {
            rows.push(Self::command(
                tr("文件夹设置"),
                include_bytes!("../icons/folder.png"),
                "--folders",
            ));
        } else {
            rows.push(MenuItem::Separator);
            let folders = self
                .state
                .mounts
                .iter()
                .map(|p| self.folder(p))
                .collect::<Vec<_>>();
            if folders.len() > 5 {
                rows.push(
                    Submenu {
                        label: tr("已挂载的文件夹").into(),
                        icon_data: include_bytes!("../icons/folder.png").to_vec(),
                        submenu: folders,
                        ..Default::default()
                    }
                    .into(),
                );
            } else {
                rows.extend(folders);
            }
        }
        rows.push(MenuItem::Separator);
        rows.push(Self::command(
            tr("退出 PineDock"),
            include_bytes!("../icons/quit.png"),
            "--quit",
        ));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn folder(path: &str, writable: bool) -> MountedFolder {
        MountedFolder {
            path: path.into(),
            writable,
        }
    }
    fn labels(panel: &Panel) -> Vec<String> {
        panel
            .menu()
            .into_iter()
            .filter_map(|row| match row {
                MenuItem::Standard(item) => Some(item.label),
                _ => None,
            })
            .collect()
    }
    #[test]
    fn tray_only_offers_real_actions() {
        let mut p = Panel {
            root: PathBuf::new(),
            desktop: PathBuf::new(),
            state: Indicator::default(),
        };
        assert_eq!(
            labels(&p),
            [tr("打开 PineDock"), tr("连接 NAS"), tr("退出 PineDock")]
        );
        let offline = p.icon_pixmap()[0].data.clone();
        p.state.online = true;
        p.state.mounts = vec![
            folder("/private/Personal", true),
            folder("/private/课程", false),
        ];
        assert_eq!(
            labels(&p),
            [tr("打开 PineDock"), "Personal", "课程", tr("退出 PineDock")]
        );
        let online = p.icon_pixmap()[0].data.clone();
        assert_eq!(online.len(), 64 * 64 * 4);
        assert_ne!(offline, online);
        p.state.recoveries = true;
        p.state.review = true;
        assert!(labels(&p).contains(&tr("处理同步问题").to_string()));
        assert_eq!(p.status(), Status::NeedsAttention);
        assert_ne!(p.icon_pixmap()[0].data, online);
    }
    #[test]
    fn menu_names_are_local_and_distinguishable() {
        let paths = vec![
            folder("/private/personal/tmp_a", true),
            folder("/private/team/tmp_a", false),
        ];
        assert_eq!(label(&paths[0].path, &paths), "personal / tmp__a");
        assert_eq!(label(Path::new("/private/one\ntwo"), &[]), "one two");
    }
}
