// SPDX-License-Identifier: MIT
//! The desktop owns all local path selectors and sends commands to one worker.
//! The renderer can request a plan but cannot supply a local source or destination.
mod locations;
mod resident;
use resident::{Intent, Window};
mod selection;
use pinedock_core::i18n::tr;
use pinedock_core::service;
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Sender},
};
use tauri::State;
use tokio::sync::oneshot;

type Response = Result<Value, String>;
struct Job(String, Value, oneshot::Sender<Response>);
struct Client(Sender<Job>);

fn autostart(args: &Value, demo: bool) -> Response {
    let change = if args == &json!({}) {
        None
    } else {
        let enabled = args["enabled"].as_bool().ok_or(tr("请求格式无效"))?;
        if args != &json!({"enabled": enabled}) {
            return Err(tr("请求格式无效").into());
        }
        Some(enabled)
    };
    if demo {
        return Ok(json!({"backend":"demo"}));
    }
    pinedock_core::autostart::configure(change)
}

fn local_path(path: &Path) -> Result<&str, String> {
    path.to_str()
        .filter(|_| path.is_absolute())
        .ok_or_else(|| tr("请选择名称为 UTF-8 的本地绝对路径。").into())
}

// Whitelist the arguments again at the IPC boundary, including when the
// renderer tries to supply a local path with a valid plan identifier.
fn transfer_args(action: &str, kw: &Value, picked: Option<&Path>) -> Response {
    match action {
        "recovery_export" | "recovery_keep" => {
            let id = kw["id"]
                .as_str()
                .filter(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
                .ok_or(tr("操作参数不完整。"))?;
            let dest = local_path(picked.ok_or(tr("没有选择本地文件或目录。"))?)?;
            Ok(json!({"id":id,"dest":dest}))
        }
        "upload_plan" | "sync_plan" => {
            let remote = kw["path"].as_str().ok_or(tr("缺少远端目录。"))?;
            let local = local_path(picked.ok_or(tr("没有选择本地文件或目录。"))?)?;
            Ok(json!({"path":remote,"local":local}))
        }
        "sync_apply" => {
            let id = kw["id"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or(tr("缺少传输计划。"))?;
            let auto = kw["auto"].as_bool().ok_or(tr("缺少自动同步选项。"))?;
            let mut args = json!({"id":id,"auto":auto});
            if let Some(reviews) = kw.get("reviews") {
                let indices = reviews.as_array().ok_or(tr("核对项目无效。"))?;
                if indices.len() > 100
                    || indices.iter().any(|v| v.as_u64().is_none_or(|n| n >= 100))
                {
                    return Err(tr("核对项目无效。").into());
                }
                args["reviews"] = reviews.clone();
            }
            Ok(args)
        }
        "sync_prepare_review" | "sync_review" | "sync_stop" => match kw.get("id") {
            None if action == "sync_stop" => Ok(json!({})),
            Some(Value::String(id)) if !id.is_empty() => Ok(json!({"id":id})),
            _ => Err(tr("同步任务编号无效。").into()),
        },
        "sync_progress" | "sync_cancel" => match kw["scan"].as_str() {
            Some(scan) if !scan.is_empty() => Ok(json!({"scan":scan})),
            _ => Err(tr("同步任务编号无效。").into()),
        },
        "sync_status" | "sync_tick" => Ok(json!({})),
        _ => Err(tr("不支持此操作").into()),
    }
}

#[tauri::command]
async fn perform(
    app: tauri::AppHandle,
    client: State<'_, Client>,
    action: String,
    mut kw: Value,
) -> Response {
    if !kw.is_object() {
        return Err(tr("请求格式无效").into());
    }
    let op = match action.as_str() {
        "preview"
            if kw["path"]
                .as_str()
                .is_some_and(|p| p.to_ascii_lowercase().ends_with(".pdf")) =>
        {
            "pdf_open"
        }
        "pdf_read" | "pdf_close" => &action,
        "copy_text" => {
            let text = kw["text"]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 65536 && !v.contains('\0'))
                .ok_or_else(|| tr("请求格式无效"))?
                .to_owned();
            let (tx, rx) = oneshot::channel();
            glib::MainContext::default().invoke(move || {
                gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text(&text);
                let _ = tx.send(());
            });
            rx.await.map_err(|_| tr("无法复制路径。"))?;
            return Ok(json!({}));
        }
        "open_releases" => {
            // The renderer cannot choose the destination, a local file or
            // command arguments. Only an explicit button opens a browser.
            if kw != json!({}) {
                return Err(tr("发布页参数无效。").into());
            }
            let mut child = Command::new("xdg-open")
                .arg("https://github.com/Tribleave/PineDock/releases")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| tr("未能打开发布页，请检查 xdg-open。"))?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(json!({}));
        }
        "quit_background" | "folder_changes" | "notification_test" | "check_update"
        | "update_status"
            if kw == json!({}) =>
        {
            &action
        }
        "notification_settings" | "autostart" => &action,
        "recovery_compare" | "recovery_resolve" => {
            kw = json!({"id":kw["id"]});
            &action
        }
        "recovery_list" if kw == json!({}) => &action,
        "recovery_keep" | "recovery_export" => {
            let name = kw["path"]
                .as_str()
                .and_then(|p| Path::new(p).file_name())
                .and_then(|s| s.to_str())
                .filter(|s| !s.chars().any(char::is_control))
                .unwrap_or("draft");
            let Some(dest) = rfd::AsyncFileDialog::new()
                .set_title(tr("另存草稿"))
                .set_file_name(name)
                .save_file()
                .await
            else {
                return Ok(json!({"cancelled":true}));
            };
            kw = transfer_args(&action, &kw, Some(dest.path()))?;
            &action
        }
        "save" => {
            let file = kw["path"]
                .as_str()
                .and_then(|s| Path::new(s).file_name())
                .and_then(|s| s.to_str())
                .ok_or(tr("文件名无效"))?;
            let Some(dest) = rfd::AsyncFileDialog::new()
                .set_title(tr("另存副本 · 请使用新文件名"))
                .set_file_name(file)
                .save_file()
                .await
            else {
                return Ok(json!({"cancelled":true}));
            };
            kw = json!({"path":kw["path"],"rev":kw["rev"],"dest":local_path(dest.path())?});
            "export"
        }
        "choose_folder" => {
            let Some(dir) = rfd::AsyncFileDialog::new()
                .set_title(tr("选择本地文件夹"))
                .pick_folder()
                .await
            else {
                return Ok(json!({"cancelled":true}));
            };
            kw = json!({"local":local_path(dir.path())?});
            "remember_folder"
        }
        "sync_plan" | "sync_prepare" if kw.get("folder").is_some() => {
            let index = kw["folder"]
                .as_u64()
                .ok_or(tr("请选择已配置的双向同步文件夹。"))?;
            kw = json!({"folder":index});
            &action
        }
        "upload_plan" | "sync_plan" => {
            let dialog = rfd::AsyncFileDialog::new();
            let picked = if action == "upload_plan" {
                dialog
                    .set_title(tr("选择要上传的文件 · 下一步预览"))
                    .pick_file()
                    .await
            } else {
                dialog
                    .set_title(tr("选择双向同步的本地文件夹 · 下一步预览"))
                    .pick_folder()
                    .await
            };
            let Some(picked) = picked else {
                return Ok(json!({"cancelled":true}));
            };
            kw = transfer_args(&action, &kw, Some(picked.path()))?;
            &action
        }
        "sync_apply"
        | "sync_review"
        | "sync_stop"
        | "sync_tick"
        | "sync_status"
        | "sync_progress"
        | "sync_cancel"
        | "sync_prepare_review" => {
            kw = transfer_args(&action, &kw, None)?;
            &action
        }
        "setup_folders" | "folders" | "open_location" | "item_change" | "language" | "channels"
        | "general_settings" | "links_save" | "drive_profiles" | "connection_check"
        | "authorize" | "choose_spaces" | "retry_restore" | "cancel_restore"
        | "remember_session" | "cancel_login" | "state" | "space" | "demo" | "offline" | "list"
        | "cached" | "pin" | "unpin" | "evict" | "preview" | "limit" | "release" | "mount"
        | "unmount" => &action,
        _ => return Err(tr("不支持的操作").into()),
    };
    let (tx, rx) = oneshot::channel();
    client
        .0
        .send(Job(op.into(), kw, tx))
        .map_err(|_| tr("文件服务已关闭"))?;
    let response = rx.await.map_err(|_| tr("文件服务未响应"))?;
    if op == "quit_background" && response.is_ok() {
        app.exit(0);
    }
    response
}

fn run() -> Result<(), String> {
    let home = PathBuf::from(env::var_os("HOME").ok_or(tr("未设置 HOME"))?);
    let root = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|d| d.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"))
        .join("pinedock-v2");
    let mut point = home.join("PineDock");
    let mut custom_point = false;
    let mut demo = false;
    let mut import_drive = false;
    let mut intent = Intent::Show;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some(arg) if Intent::parse(arg).is_some() => {
                let action = Intent::parse(arg).unwrap();
                if intent != Intent::Show {
                    return Err(tr("一次只能选择一个服务命令。").into());
                }
                intent = action;
            }
            Some("--demo") => demo = true,
            Some("--import-drive") => import_drive = true,
            Some("--mountpoint") => {
                custom_point = true;
                point = PathBuf::from(args.next().ok_or(tr("--mountpoint 需要目录"))?);
                if !point.is_absolute() {
                    return Err(tr("请使用绝对路径").into());
                }
            }
            Some("--version" | "-V") => {
                println!("PineDock {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "pinedock-desktop [--demo | --import-drive | --login | --folders | --tasks | --quit] [--mountpoint /path]"
                );
                return Ok(());
            }
            _ => return Err(tr("无法识别的参数，请运行 --help").into()),
        }
    }
    if demo && intent != Intent::Show {
        return Err(tr("演示选项不能与服务命令一起使用。").into());
    }
    let window = if demo {
        None
    } else {
        let Some(window) = Window::claim(&root, intent)? else {
            return Ok(());
        };
        if matches!(intent, Intent::Quit | Intent::Upgrade) {
            if service::status(&root)?["attached"] == true {
                return Err(tr("已有客户端连接后台服务，请先关闭另一个界面。").into());
            }
            return if intent == Intent::Upgrade {
                service::stop_for_upgrade(&root)
            } else {
                service::stop(&root)
            };
        }
        Some(window)
    };
    let control = root.clone();
    let mut first_view = intent.view();
    let (tx, rx) = mpsc::channel::<Job>();
    let (ready, wait) = mpsc::sync_channel(1);
    let handle = std::thread::spawn(move || {
        let mut app = match resident::connect(root.clone(), point, custom_point, demo) {
            Ok(app) => app,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        let mut selection = selection::Selection::default();
        while let Some(Job(action, kw, reply)) = app.receive(&rx) {
            if action == "quit" {
                break;
            }
            let mut result = if action == "quit_background" && !demo {
                service::stop(&root).map(|()| json!({}))
            } else if action == "autostart" {
                autostart(&kw, demo)
            } else if action == "remember_folder" {
                selection.remember(kw)
            } else if matches!(action.as_str(), "choose_spaces" | "links_save") {
                app.call("state", json!({}))
                    .and_then(|state| selection.validate(&action, &kw, &state))
                    .and_then(|_| app.call(&action, kw))
            } else if action == "open_location" {
                app.call("state", json!({}))
                    .and_then(|state| locations::open(&state, &kw))
            } else {
                app.call(&action, kw)
            };
            selection.observe(&action, &result);
            if action == "state"
                && let Some(view) = first_view.take()
                && let Ok(ref mut state) = result
            {
                state["openView"] = json!(view);
            }
            // Only a fresh setup launched with the explicit desktop flag may
            // request discovery. Keep this one-shot UI hint out of the daemon.
            if action == "state"
                && std::mem::take(&mut import_drive)
                && let Ok(ref mut state) = result
                && state["demo"] == false
                && state["online"] == false
                && state["hasSaved"] == false
                && state["canImport"] == true
            {
                state["importDrive"] = json!(true);
            }
            let _ = reply.send(result);
        }
    });
    wait.recv().map_err(|_| tr("无法创建文件服务"))??;
    let app = tauri::Builder::default()
        .manage(Client(tx.clone()))
        .setup(move |app| {
            if let Some(window) = window {
                window.listen(app.handle().clone(), control);
            }
            // Use the normal Exit path to join the worker and release local
            // mounts. A window attached to a daemon only drops its connection.
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                let handle = app.handle().clone();
                glib::unix_signal_add_local_once(signal, move || handle.exit(0));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![perform])
        .build(tauri::generate_context!())
        .map_err(|e| e.to_string())?;
    let mut worker = Some(handle);
    app.run(move |_, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            let _ = tx.send(Job("quit".into(), Value::Null, oneshot::channel().0));
            if let Some(handle) = worker.take() {
                let _ = handle.join();
            }
        }
    });
    Ok(())
}

fn show_error(message: &str) {
    eprintln!("PineDock · {message}");
    if env::var_os("DISPLAY").is_some() || env::var_os("WAYLAND_DISPLAY").is_some() {
        rfd::MessageDialog::new()
            .set_title("PineDock")
            .set_description(message)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}
fn main() {
    pinedock_core::i18n::apply(pinedock_core::i18n::system());
    if let Err(message) = run() {
        show_error(&message);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_startup_accepts_only_a_boolean_or_query_and_leaves_demo_unchanged() {
        for invalid in [
            json!({"enabled":"on"}),
            json!({"enabled":1}),
            json!({"enabled":null}),
            json!({"enabled":true,"path":"/tmp/other"}),
            json!({"exec":"other"}),
            json!([]),
        ] {
            assert!(autostart(&invalid, true).is_err());
        }
        for valid in [json!({}), json!({"enabled":false}), json!({"enabled":true})] {
            assert_eq!(autostart(&valid, true).unwrap(), json!({"backend":"demo"}));
        }
    }

    #[test]
    fn recovery_paths_are_selected_natively() {
        let id = "a".repeat(64);
        let kw = json!({"id":id,"dest":"/wrong","path":"/injected"});
        for action in ["recovery_export", "recovery_keep"] {
            assert!(transfer_args(action, &kw, None).is_err());
            assert!(transfer_args(action, &kw, Some(Path::new("wrong"))).is_err());
            assert!(
                transfer_args(action, &json!({"id":"../bad"}), Some(Path::new("/chosen"))).is_err()
            );
            assert_eq!(
                transfer_args(action, &kw, Some(Path::new("/chosen"))).unwrap(),
                json!({"id":id,"dest":"/chosen"})
            );
        }
    }

    #[test]
    fn local_transfer_paths_only_come_from_the_native_picker() {
        let kw = json!({"path":"/docs","local":"/wrong","dest":"/wrong","id":"test","auto":false});
        for action in ["upload_plan", "sync_plan"] {
            assert!(transfer_args(action, &kw, None).is_err());
            assert!(transfer_args(action, &kw, Some(Path::new("relative"))).is_err());
            assert_eq!(
                transfer_args(action, &kw, Some(Path::new("/chosen"))).unwrap(),
                json!({"path":"/docs","local":"/chosen"})
            );
        }
        assert_eq!(
            transfer_args("sync_apply", &kw, None).unwrap(),
            json!({"id":"test","auto":false})
        );
        assert!(transfer_args("sync_apply", &json!({"id":"test","auto":"yes"}), None).is_err());
        let review = json!({"id":"approved","auto":true,"reviews":[2,0],"to":"/injected","local":"/tmp/other"});
        assert_eq!(
            transfer_args("sync_review", &review, None).unwrap(),
            json!({"id":"approved"})
        );
        assert_eq!(
            transfer_args("sync_apply", &review, None).unwrap(),
            json!({"id":"approved","auto":true,"reviews":[2,0]})
        );
        for invalid in [
            json!([100]),
            json!([-1]),
            json!([{"path":"/abs"}]),
            json!(true),
        ] {
            assert!(
                transfer_args(
                    "sync_apply",
                    &json!({"id":"plan","auto":false,"reviews":invalid}),
                    None
                )
                .is_err()
            );
        }
        assert!(transfer_args("sync_review", &json!({}), None).is_err());
        for action in ["sync_tick", "sync_status"] {
            assert_eq!(transfer_args(action, &kw, None).unwrap(), json!({}));
        }
        assert_eq!(
            transfer_args("sync_stop", &kw, None).unwrap(),
            json!({"id":"test"})
        );
        assert_eq!(
            transfer_args("sync_stop", &json!({}), None).unwrap(),
            json!({})
        );
        for invalid in [json!(null), json!(""), json!(42)] {
            assert!(transfer_args("sync_stop", &json!({"id":invalid}), None).is_err());
        }
    }
}
