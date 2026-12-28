// SPDX-License-Identifier: MIT
//! The desktop owns the native save dialog and sends commands to one worker.
//! Its JS frontend can neither choose an arbitrary export path nor run a shell.
use pinedock_core::App;
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    sync::mpsc::{self, Sender},
};
use tauri::State;
use tokio::sync::oneshot;

type Response = Result<Value, String>;
struct Job(String, Value, oneshot::Sender<Response>);
struct Client(Sender<Job>);

#[tauri::command]
async fn perform(client: State<'_, Client>, action: String, mut kw: Value) -> Response {
    if !kw.is_object() {
        return Err("请求格式无效".into());
    }
    let op = match action.as_str() {
        "save" => {
            let file = kw["path"]
                .as_str()
                .and_then(|s| Path::new(s).file_name())
                .and_then(|s| s.to_str())
                .ok_or("文件名无效")?;
            let Some(dest) = rfd::AsyncFileDialog::new()
                .set_title("另存副本 · 请使用新文件名")
                .set_file_name(file)
                .save_file()
                .await
            else {
                return Ok(json!({"cancelled":true}));
            };
            kw = json!({"path":kw["path"],"rev":kw["rev"],"dest":dest.path()});
            "export"
        }
        "state" | "connect" | "space" | "demo" | "offline" | "list" | "cached" | "pin"
        | "unpin" | "evict" | "preview" | "limit" | "release" | "mount" | "unmount" => &action,
        _ => return Err("不支持的操作".into()),
    };
    let (tx, rx) = oneshot::channel();
    client
        .0
        .send(Job(op.into(), kw, tx))
        .map_err(|_| "文件服务已关闭")?;
    rx.await.map_err(|_| "文件服务未响应")?
}

fn run() -> Result<(), String> {
    let home = PathBuf::from(env::var_os("HOME").ok_or("未设置 HOME")?);
    let root = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|d| d.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"))
        .join("pinedock-v2");
    let mut point = home.join("PineDock");
    let mut demo = false;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--demo") => demo = true,
            Some("--mountpoint") => {
                point = PathBuf::from(args.next().ok_or("--mountpoint 需要目录")?);
                if !point.is_absolute() {
                    return Err("请使用绝对路径".into());
                }
            }
            Some("--version" | "-V") => {
                println!("PineDock {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!("pinedock-desktop [--demo] [--mountpoint /path]");
                return Ok(());
            }
            _ => return Err("无法识别的参数，请运行 --help".into()),
        }
    }
    let (tx, rx) = mpsc::channel::<Job>();
    let (ready, wait) = mpsc::sync_channel(1);
    let handle = std::thread::spawn(move || {
        let mut app = match App::new(root, point, demo) {
            Ok(app) => app,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        while let Ok(Job(action, kw, reply)) = rx.recv() {
            if action == "quit" {
                break;
            }
            let _ = reply.send(app.call(&action, kw));
        }
    });
    wait.recv().map_err(|_| "无法创建文件服务")??;
    let app = tauri::Builder::default()
        .manage(Client(tx.clone()))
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

fn main() {
    if let Err(message) = run() {
        eprintln!("PineDock · {message}");
        if env::var_os("DISPLAY").is_some() || env::var_os("WAYLAND_DISPLAY").is_some() {
            rfd::MessageDialog::new()
                .set_title("PineDock")
                .set_description(&message)
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
        std::process::exit(1);
    }
}
