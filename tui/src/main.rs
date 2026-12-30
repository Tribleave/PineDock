//! PineDock's terminal client. The core lives entirely on one worker thread.
use pinedock_core::i18n::tr;
use pinedock_core::trf;
mod folders;
mod model;
mod transfers;
mod tray;
mod ui;

use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use model::{Browser, Job, Reply};
#[cfg(test)]
use pinedock_core::App;
use pinedock_core::service;
use ratatui::{Terminal, backend::CrosstermBackend};
use serde_json::json;
use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::atomic::Ordering,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

const HELP: &str = "PineDock · 群晖 Drive 终端客户端

用法  pinedock-tui [--demo] [--mountpoint /绝对路径]
      pinedock-tui --daemon [--mountpoint /绝对路径]
      pinedock-tui --status | --stop-daemon
      pinedock-tui --autostart on|off|status

  --demo          打开本地演示空间
  --mountpoint    指定空目录，默认为 ~/PineDock
  --daemon        运行独立服务，界面退出后继续同步
  --status        输出服务和任务的 JSON 状态
  --stop-daemon   等待当前操作结束后停止服务
  --help, -h      查看帮助
  --version, -V   查看版本

按 c 登录，u 上传，y 添加双向同步，t 管理任务，Shift+Y 停止全部任务。
按 n 设置通知与更新，按 ? 查看全部快捷键，按 q 退出。";

struct Options {
    root: PathBuf,
    mountpoint: PathBuf,
    custom_point: bool,
    demo: bool,
}

fn options() -> Result<Option<Options>, String> {
    let mut demo = false;
    let mut mountpoint = None;
    let mut mode = None;
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|flag| flag == "--autostart") {
        args.next();
        let change = match (
            args.next().as_deref().and_then(|arg| arg.to_str()),
            args.next(),
        ) {
            (Some("on"), None) => Some(true),
            (Some("off"), None) => Some(false),
            (Some("status"), None) => None,
            _ => return Err("pinedock --autostart on|off|status".into()),
        };
        let result = pinedock_core::autostart::configure(change)?;
        if let Some(enabled) = change
            && result["enabled"] != enabled
        {
            return Err(tr("无法更改自启动，请检查安装位置和已有的启动项。").into());
        }
        println!("{result}");
        return Ok(None);
    }
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("-h" | "--help") => {
                println!("{}", tr(HELP));
                return Ok(None);
            }
            Some("-V" | "--version") => {
                println!("PineDock {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            Some("--demo") => demo = true,
            Some(m @ ("--daemon" | "--status" | "--stop-daemon" | "--quit-for-upgrade")) => {
                if mode.replace(m.to_owned()).is_some() {
                    return Err(tr("一次只能选择一个服务命令。").into());
                }
            }
            Some("--mountpoint") => {
                let path = args
                    .next()
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .ok_or(tr("请指定挂载目录的绝对路径。"))?;
                mountpoint = Some(path);
            }
            _ => return Err(trf!("参数无效。\n{HELP}", HELP = tr(HELP))),
        }
    }
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(tr("请设置 HOME 为绝对路径。"))?;
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    let root = data.join("pinedock-v2");
    let custom_point = mountpoint.is_some();
    let mountpoint = mountpoint.unwrap_or_else(|| home.join("PineDock"));
    match mode.as_deref() {
        None => {
            return Ok(Some(Options {
                root,
                mountpoint,
                custom_point,
                demo,
            }));
        }
        Some(_) if demo => return Err(tr("演示选项不能与服务命令一起使用。").into()),
        Some("--daemon") => tray::run(root, mountpoint)?,
        Some(_) if custom_point => return Err(tr("请在启动服务时设置挂载目录。").into()),
        Some("--status") => println!("{}", service::status(&root)?),
        Some("--quit-for-upgrade") => service::stop_for_upgrade(&root)?,
        Some("--stop-daemon") => {
            service::stop(&root)?;
            println!("{}", tr("PineDock 后台服务已停止。"));
        }
        _ => return Err(tr(HELP).into()),
    }
    Ok(None)
}

fn worker(opts: Options, jobs: Receiver<Job>, replies: Sender<Result<Reply, String>>) {
    let mut app =
        match service::Client::new(opts.root, opts.mountpoint, opts.demo, opts.custom_point) {
            Ok(app) => app,
            Err(e) => {
                let _ = replies.send(Err(e));
                return;
            }
        };
    while app
        .call("state", serde_json::json!({}))
        .is_ok_and(|s| s["restoring"] == true)
    {
        std::thread::sleep(Duration::from_millis(250));
    }
    while let Some(job) = app.receive(&jobs) {
        let result = job.execute(|action, args| app.call(action, args));
        if replies.send(result).is_err() {
            break;
        }
    }
}

// Restore normal terminal behavior on both unwinding and early I/O failures.
struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
    }
}

fn session(jobs: &Sender<Job>, replies: Receiver<Result<Reply, String>>) -> Result<(), String> {
    let shutdown = service::termination_flag()?;
    enable_raw_mode().map_err(|e| e.to_string())?;
    let _screen = Screen;
    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)
        .map_err(|e| e.to_string())?;
    let mut terminal =
        Terminal::new(CrosstermBackend::new(io::stdout())).map_err(|e| e.to_string())?;
    let mut browser = Browser::default();
    let mut next = Some(browser.job("", json!({})));
    let mut dirty = true;
    let mut tiny = false;
    while !shutdown.load(Ordering::Relaxed) {
        if next.is_none() && !tiny {
            next = browser.automatic_job(Instant::now());
        }
        if let Some(job) = next.take() {
            browser.busy = Some(job.label());
            if !matches!(job.action, "sync_status" | "folder_changes") {
                browser.message.clear();
            }
            if jobs.send(job).is_err() {
                return Err(replies
                    .recv()
                    .ok()
                    .and_then(Result::err)
                    .unwrap_or_else(|| tr("后台服务已停止。").to_string()));
            }
        }
        if browser.busy.is_some() {
            match replies.try_recv() {
                Ok(Err(e)) if browser.state.is_null() => return Err(e),
                Ok(reply) => browser.complete(reply),
                Err(TryRecvError::Disconnected) => return Err(tr("后台服务已停止。").into()),
                Err(TryRecvError::Empty) => browser.tick = browser.tick.wrapping_add(1),
            }
            dirty = true;
        }
        if dirty {
            terminal
                .draw(|f| {
                    tiny = ui::too_small(f.area());
                    ui::draw(f, &mut browser)
                })
                .map_err(|e| e.to_string())?;
            dirty = false;
        }
        let timeout = if browser.busy.is_some() { 90 } else { 1000 };
        if !event::poll(Duration::from_millis(timeout)).map_err(|e| e.to_string())? {
            continue;
        }
        let event = event::read().map_err(|e| e.to_string())?;
        dirty = true;
        match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
                    break;
                }
                if tiny && k.code == KeyCode::Char('q') {
                    break;
                }
                if browser.busy.is_some() && k.code == KeyCode::Esc {
                    browser.cancel_scan();
                }
                if browser.busy.is_some() && k.code == KeyCode::Char('Y') {
                    browser.stop_after_current();
                }
                if browser.busy.is_none() && (!tiny || k.code == KeyCode::Esc) {
                    next = browser.key(k);
                    if browser.exit {
                        break;
                    }
                }
            }
            Event::Paste(s) if !tiny && browser.busy.is_none() => browser.paste(&s),
            _ => (),
        }
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let Some(opts) = options()? else {
        return Ok(());
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(tr("请在交互式终端运行 pinedock-tui。").into());
    }
    let (jobs, requests) = mpsc::channel();
    let (tx, replies) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("pinedock-core".into())
        .spawn(move || worker(opts, requests, tx))
        .map_err(|e| e.to_string())?;
    let result = session(&jobs, replies);
    drop(jobs);
    worker.join().map_err(|_| tr("后台服务意外停止。"))?;
    result
}

fn main() {
    pinedock_core::i18n::apply(pinedock_core::i18n::system());
    if let Err(e) = run() {
        let _ = writeln!(
            io::stderr(),
            "PineDock · {}",
            e.lines().map(model::clean).collect::<Vec<_>>().join("\n")
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
