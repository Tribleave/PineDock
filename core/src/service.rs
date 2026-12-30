// SPDX-License-Identifier: MIT
//! An optional, same-user Unix socket host for one App. Keep the App and all
//! mutating commands on one thread, whether a UI is attached or not.
use crate::i18n::tr;
use crate::{App, Result, local};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PERIOD: Duration = Duration::from_secs(1);
const MAX_REQUEST: usize = 1024 * 1024;
const MAX_REPLY: usize = 64 * 1024 * 1024;
const ABSENT: &str = "后台服务未运行。请先启动 pinedock --daemon。";
const PRIVATE: &str = "后台服务的目录、套接字权限或用户身份无效。";
const CLOSED: &str = "后台连接已中断，请重新打开客户端并核对任务状态。操作不会自动重发。";
const BUSY: &str = "后台服务正忙或未响应，请稍后再试。";

fn uid() -> u32 {
    // SAFETY: geteuid takes no arguments.
    unsafe { libc::geteuid() }
}

// Both ends check the kernel's peer credentials before sending any secrets.
pub fn check_peer(stream: &UnixStream) -> Result<()> {
    let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most len bytes into the provided storage.
    // Only read the result if the syscall succeeded with a complete ucred.
    let same_user = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            cred.as_mut_ptr().cast(),
            &mut len,
        ) == 0
            && len as usize == size_of::<libc::ucred>()
            && cred.assume_init().uid == uid()
    };
    if !same_user {
        return Err(tr(PRIVATE).into());
    }
    local(stream.set_read_timeout(Some(Duration::from_secs(5))))?;
    local(stream.set_write_timeout(Some(Duration::from_secs(5))))
}

// Use the open directory as an anchor. XDG_DATA_HOME may exceed the Linux
// sockaddr_un length limit, while this path stays short even in a deep tree.
fn socket_path(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}/service.sock", dir.as_raw_fd()))
}

fn connect(root: &Path) -> Result<Option<UnixStream>> {
    if root.is_symlink() {
        return Err(tr(PRIVATE).into());
    }
    if !local(root.join("service.sock").try_exists())? {
        return Ok(None);
    }
    let dir = local(File::open(root))?;
    let m = local(dir.metadata())?;
    let path = socket_path(&dir);
    let s = local(path.symlink_metadata())?;
    if m.uid() != uid()
        || m.mode() & 0o077 != 0
        || s.uid() != uid()
        || !s.file_type().is_socket()
        || s.mode() & 0o077 != 0
    {
        return Err(tr(PRIVATE).into());
    }
    match UnixStream::connect(&path) {
        Ok(stream) => {
            check_peer(&stream)?;
            Ok(Some(stream))
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
            ) =>
        {
            Ok(None)
        }
        Err(_) => Err(tr("无法连接本机后台服务。").into()),
    }
}

struct Server {
    listener: UnixListener,
    dir: File,
    inode: u64,
}

impl Server {
    // Called only after App::new has locked and validated the private cache.
    fn bind(root: &Path) -> Result<Self> {
        let dir = local(File::open(root))?;
        let path = socket_path(&dir);
        if let Ok(m) = path.symlink_metadata() {
            if !m.file_type().is_socket()
                || m.uid() != uid()
                || !matches!(UnixStream::connect(&path), Err(e) if e.kind()==io::ErrorKind::ConnectionRefused)
            {
                return Err(tr("服务路径被占用，未覆盖现有文件。").into());
            }
            local(fs::remove_file(&path))?;
        }
        let listener = local(UnixListener::bind(&path))?;
        let server = Self {
            listener,
            dir,
            inode: local(path.symlink_metadata())?.ino(),
        };
        local(fs::set_permissions(
            &path,
            fs::Permissions::from_mode(0o600),
        ))?;
        local(server.listener.set_nonblocking(true))?;
        Ok(server)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let path = socket_path(&self.dir);
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket() && m.ino() == self.inode)
        {
            let _ = fs::remove_file(path);
        }
    }
}

/// Optional read-only migration check from a same-user client. No local
/// filename is opened by the service and no submitted checksum goes to Drive.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Compare {
    space: String,
    scope: String,
    path: String,
    files: Vec<crate::source::Candidate>,
}
impl Compare {
    fn run(self, app: &App) -> Result<Value> {
        let source = {
            let e = app.lock()?;
            if e.settings.scope_for(&self.space) != self.scope
                || !e.settings.spaces.iter().any(|s| s.id == self.space)
                || self.files.is_empty()
                || self.files.len() > 2048
            {
                return Err(tr("操作参数不完整。").into());
            }
            e.source.clone()
        };
        let matches = source.compare(&self.space, &self.path, self.files)?;
        Ok(json!({"matches":matches}))
    }
}

#[derive(Serialize, Deserialize)]
enum Mode {
    Attach(Option<PathBuf>),
    Status,
    Stop,
    Upgrade,
    Compare(Compare),
}

// There is exactly one in-flight request per stream. A broken frame closes
// the session. Never reconnect and retry an operation on the user's behalf.
fn send(stream: &mut UnixStream, msg: &impl Serialize, limit: usize) -> Result<()> {
    let bytes = serde_json::to_vec(msg).map_err(|_| tr("无法编码服务消息。"))?;
    if bytes.len() > limit {
        return Err(tr("服务消息过大，请缩小操作范围。").into());
    }
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .and_then(|_| stream.write_all(&bytes))
        .map_err(|_| tr(CLOSED).into())
}

fn read<T: DeserializeOwned>(stream: &mut UnixStream, limit: usize) -> Result<T> {
    // A client that trickles bytes into a partial command must not hold the
    // single scheduler indefinitely. Replies instead wait for the NAS call.
    let deadline = Instant::now() + PERIOD;
    let mut fill = |mut part: &mut [u8]| -> Result<()> {
        if limit == MAX_REPLY {
            return stream.read_exact(part).map_err(|_| tr(CLOSED).into());
        }
        while !part.is_empty() {
            let timeout = deadline
                .checked_duration_since(Instant::now())
                .ok_or(tr(CLOSED))?;
            local(stream.set_read_timeout(Some(timeout)))?;
            let n = stream.read(part).map_err(|_| tr(CLOSED))?;
            if n == 0 {
                return Err(tr(CLOSED).into());
            }
            part = &mut part[n..];
        }
        Ok(())
    };
    let mut header = [0; 4];
    fill(&mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > limit {
        return Err(tr(CLOSED).into());
    }
    let mut bytes = vec![0; len];
    fill(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|_| tr(CLOSED).into())
}

fn hello(stream: &mut UnixStream, mode: Mode) -> Result<Value> {
    send(stream, &(VERSION, mode), MAX_REQUEST)?;
    read::<Result<Value>>(stream, MAX_REPLY).map_err(|_| tr(BUSY))?
}

/// The only interface the desktop and terminal workers need. Demo mode
/// deliberately skips service discovery even if the daemon is online.
pub struct Client(Backend);
enum Backend {
    Local(Box<App>, Instant),
    Remote(UnixStream),
}

impl Client {
    /// None is reserved for a missing service. Refused connections, occupied
    /// UI slots and incompatible versions must never start another engine.
    pub fn attach(root: &Path, point: Option<&Path>) -> Result<Option<Self>> {
        if let Some(mut stream) = connect(root)? {
            hello(&mut stream, Mode::Attach(point.map(Path::to_path_buf)))?;
            // A legitimate transfer may take minutes. The service controls the
            // underlying NAS timeouts and will close the stream on failure.
            local(stream.set_read_timeout(None))?;
            return Ok(Some(Self(Backend::Remote(stream))));
        }
        Ok(None)
    }

    pub fn new(root: PathBuf, point: PathBuf, demo: bool, custom_point: bool) -> Result<Self> {
        if !demo && let Some(client) = Self::attach(&root, custom_point.then_some(point.as_path()))?
        {
            return Ok(client);
        }
        let app = App::new(root, point, demo)?;
        Ok(Self(Backend::Local(Box::new(app), Instant::now() + PERIOD)))
    }

    pub fn call(&mut self, action: &str, kw: Value) -> Result<Value> {
        let changed = if action == "language" {
            kw.get("language").cloned()
        } else {
            None
        };
        let mut value = self.request(action, kw).map_err(crate::i18n::error)?;
        let language = if action == "state" {
            value.get("language")
        } else {
            changed.as_ref()
        };
        if let Some(language) = language
            && let Ok(language) = serde_json::from_value(language.clone())
        {
            crate::i18n::apply(language);
        }
        if action == "check_update" {
            // Wait only in the requesting UI worker. The daemon or local
            // scheduler continues to advance transfers and collect results.
            let deadline = Instant::now() + Duration::from_secs(12);
            while value["checking"] == true && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(200));
                value = self.request("update_status", json!({}))?;
            }
        }
        Ok(value)
    }

    fn request(&mut self, action: &str, kw: Value) -> Result<Value> {
        match &mut self.0 {
            Backend::Local(app, deadline) => {
                // A queued stop or a session switch gets priority over a
                // new scan. For ordinary work, keep checking the deadline
                // even under a continuous stream of UI requests.
                if !matches!(
                    action,
                    "sync_stop" | "demo" | "space" | "offline" | "connect"
                ) {
                    pulse(app, deadline);
                }
                app.call(action, kw)
            }
            Backend::Remote(stream) => {
                let response = send(stream, &(action, kw), MAX_REQUEST)
                    .and_then(|_| read::<Result<Value>>(stream, MAX_REPLY));
                if response.is_err() {
                    let _ = stream.shutdown(Shutdown::Both);
                }
                response?
            }
        }
    }

    /// Foreground workers own a timer. A connected client leaves scheduling
    /// to the background App, even while the UI is idle.
    pub fn receive<T>(&mut self, jobs: &Receiver<T>) -> Option<T> {
        let Backend::Local(app, deadline) = &mut self.0 else {
            return jobs.recv().ok();
        };
        loop {
            match jobs.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(job) => return Some(job),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => pulse(app, deadline),
            }
        }
    }
}

fn pulse(app: &mut App, deadline: &mut Instant) {
    if Instant::now() >= *deadline {
        // The coordinator records individual task errors in sync_status.
        let _ = app.pulse();
        *deadline = Instant::now() + PERIOD;
    }
}

/// Query the live process without taking the UI slot or opening the cache.
pub fn status(root: &Path) -> Result<Value> {
    hello(&mut connect(root)?.ok_or(tr(ABSENT))?, Mode::Status)
}

/// Allow the current command to finish before closing the cache and mount.
pub fn stop(root: &Path) -> Result<()> {
    let mut stream = connect(root)?.ok_or(tr(ABSENT))?;
    local(stream.set_read_timeout(None))?;
    hello(&mut stream, Mode::Stop).map(|_| ())
}

/// An updater may close the service only with a restorable, idle profile.
pub fn stop_for_upgrade(root: &Path) -> Result<()> {
    let mut stream = connect(root)?.ok_or(tr(ABSENT))?;
    local(stream.set_read_timeout(None))?;
    hello(&mut stream, Mode::Upgrade).map(|_| ())
}

fn command(app: &mut App, action: &str, args: Value) -> Result<Value> {
    let mut value = app.call(action, args)?;
    if matches!(action, "state" | "sync_status") {
        value["background"] = json!(true);
    }
    Ok(value)
}

fn dispatch(app: &mut App, stream: &mut UnixStream) -> Result<()> {
    let (action, args): (String, Value) = read(stream, MAX_REQUEST)?;
    let reply = command(app, &action, args);
    send(stream, &reply, MAX_REPLY)
}

fn accept(
    app: &mut App,
    mut stream: UnixStream,
    ui: &mut Option<UnixStream>,
) -> Result<Option<UnixStream>> {
    check_peer(&stream)?;
    let (version, mode): (String, Mode) = read(&mut stream, MAX_REQUEST)?;
    let mut attach = false;
    let reply: Result<Value> = if version != VERSION {
        Err(tr("客户端与后台服务版本不同，请先停止旧版服务。").into())
    } else {
        match mode {
            Mode::Compare(batch) => batch.run(app),
            Mode::Upgrade => match app.prepare_upgrade() {
                Ok(()) => return Ok(Some(stream)),
                Err(message) => Err(message),
            },
            Mode::Stop => match app.mount.stop() {
                Ok(()) => return Ok(Some(stream)),
                Err(message) => Err(message),
            },
            Mode::Status => command(app, "sync_status", json!({})).and_then(|mut status| {
                let state = app.call("state", json!({}))?;
                for key in [
                    "online",
                    "remembered",
                    "restoring",
                    "restoreIssue",
                    "retryIn",
                    "demo",
                    "mounted",
                    "notifications",
                    "update",
                    "mountpoint",
                    "locations",
                    "perFolder",
                    "pendingEdits",
                    "folderWatch",
                ] {
                    status[key] = state[key].clone();
                }
                // A numeric reply helps diagnose version-specific challenges.
                // Keep names, secrets and server-supplied reasons out of status.
                if let Some(code) = app.setup.auth_code {
                    status["loginCode"] = json!(format!("{code:#06x}"));
                }
                status["version"] = json!(VERSION);
                status["upgradeReady"] = json!(
                    !app.resume.busy()
                        && !app.setup.busy_for_upgrade()
                        && !app.pairing.busy_for_upgrade()
                        && status["pendingEdits"] == 0
                );
                status["attached"] = json!(ui.is_some());
                Ok(status)
            }),
            Mode::Attach(_) if ui.is_some() => {
                Err(tr("已有客户端连接后台服务，请先关闭另一个界面。").into())
            }
            Mode::Attach(point) => {
                if point.is_some_and(|p| crate::location(&p).as_ref() != Ok(&app.mountpoint)) {
                    Err(tr("挂载目录与后台服务不同，请在启动服务时指定挂载目录。").into())
                } else {
                    attach = true;
                    Ok(json!({}))
                }
            }
        }
    };
    send(&mut stream, &reply, MAX_REPLY)?;
    if attach {
        *ui = Some(stream);
    }
    Ok(None)
}

fn wait(server: &Server, ui: &Option<UnixStream>, deadline: Instant) -> Result<(bool, bool)> {
    let watch = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut fds = [
        watch(server.listener.as_raw_fd()),
        watch(ui.as_ref().map_or(-1, AsRawFd::as_raw_fd)),
    ];
    let ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as i32
        + 1;
    // SAFETY: fds is a valid array of pollfd records, live for the duration
    // of this call. The kernel ignores the negative fd when detached.
    let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
    if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
        return Err(tr("后台服务等待请求失败。").into());
    }
    Ok((fds[0].revents != 0, fds[1].revents != 0))
}

/// Install once in the terminal or daemon entry point. The main loop must
/// return normally so it can restore the terminal and unmount its own folders.
/// The desktop uses the GLib event loop to handle these signals instead.
pub fn termination_flag() -> Result<&'static AtomicBool> {
    static EXIT: AtomicBool = AtomicBool::new(false);
    extern "C" fn terminate(_: libc::c_int) {
        EXIT.store(true, Ordering::Relaxed);
    }
    // SAFETY: only a lock-free store is performed in the signal handler.
    unsafe {
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            if libc::signal(signal, terminate as *const () as libc::sighandler_t) == libc::SIG_ERR {
                return Err(tr("无法注册服务退出信号。").into());
            }
        }
    }
    Ok(&EXIT)
}

/// Serve until stopped, independently of attached UI processes.
pub fn run(root: PathBuf, point: PathBuf) -> Result<()> {
    host(root, point, termination_flag()?)
}

fn host(root: PathBuf, point: PathBuf, shutdown: &AtomicBool) -> Result<()> {
    serve(root, point, shutdown, None)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountedFolder {
    pub path: PathBuf,
    pub writable: bool,
}

/// Local UI state only. Building it never queries the NAS, enumerates folders,
/// consumes pending notifications or reserves the interactive client slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Indicator {
    pub online: bool,
    pub mounts: Vec<MountedFolder>,
    pub recoveries: bool,
    pub review: bool,
    pub jobs: bool,
    pub english: bool,
}

type Sender = std::sync::mpsc::SyncSender<Indicator>;

pub fn run_with_indicator(root: PathBuf, point: PathBuf, tx: Sender) -> Result<()> {
    serve(root, point, termination_flag()?, Some(tx))
}

fn report(app: &App, tx: &Sender) {
    let Ok(engine) = app.engine.try_lock() else {
        return;
    };
    let _ = tx.try_send(Indicator {
        online: matches!(engine.source, crate::Source::Drive(_)),
        mounts: app.mount.paths(),
        recoveries: engine.recoveries.iter().any(|p| p.is_file()),
        review: app.pairing.needs_review(),
        jobs: app.pairing.has_jobs(),
        english: crate::i18n::english(),
    });
}

fn serve(
    root: PathBuf,
    point: PathBuf,
    shutdown: &AtomicBool,
    indicator: Option<Sender>,
) -> Result<()> {
    let mut app = App::new(root, point, false)?;
    let server = Server::bind(&app.root)?;
    let mut client = None;
    if let Some(tx) = &indicator {
        report(&app, tx);
    }
    let mut deadline = Instant::now() + PERIOD;
    loop {
        let (incoming, ready) = wait(&server, &client, deadline)?;
        if shutdown.load(Ordering::Relaxed) {
            return Ok(());
        }
        if ready
            && let Some(stream) = &mut client
            && dispatch(&mut app, stream).is_err()
        {
            client = None;
            app.detach();
        }
        if incoming {
            let (stream, _) = match server.listener.accept() {
                Ok(conn) => conn,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => return Err(tr("无法接受后台服务请求。").into()),
            };
            // A disconnected peer or invalid handshake affects only that peer.
            if let Ok(Some(mut stop)) = accept(&mut app, stream, &mut client) {
                drop(client);
                drop(server);
                drop(app);
                let _ = send(&mut stop, &Result::Ok(json!({})), MAX_REPLY);
                return Ok(());
            }
        }
        if shutdown.load(Ordering::Relaxed) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            pulse(&mut app, &mut deadline);
            if let Some(tx) = &indicator {
                report(&app, tx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};

    #[test]
    fn service_owns_the_cache_across_ui_sessions_and_stops_cleanly() {
        let temp = tempfile::tempdir().unwrap();
        // Long temporary roots exercise the /proc/self/fd socket address.
        let root = temp.path().join("directory".repeat(16));
        let point = temp.path().join("mount");
        let (r, p) = (root.clone(), point.clone());
        let daemon = thread::spawn(move || host(r, p, &AtomicBool::new(false)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while status(&root).is_err() {
            assert!(!daemon.is_finished() && Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let socket = root.join("service.sock");
        assert_eq!(socket.symlink_metadata().unwrap().mode() & 0o777, 0o600);
        assert!(host(root.clone(), point.clone(), &AtomicBool::new(false)).is_err());
        assert!(Client::new(root.clone(), point.clone(), true, false).is_err());
        assert!(Client::new(root.clone(), temp.path().join("other"), false, true).is_err());
        let start = || Client::new(root.clone(), point.clone(), false, false);
        let mut ui = start().unwrap();
        let state = ui.call("state", json!({})).unwrap();
        assert_eq!(state["background"], true);
        assert_eq!(state["demo"], false);
        assert_eq!(state["hasSaved"], false);
        assert_eq!(state["stats"]["count"], 0);
        assert_eq!(
            ui.call("sync_status", json!({})).unwrap()["background"],
            true
        );
        assert!(ui.call("sync_apply", json!({})).is_err());
        assert!(start().is_err());
        let report = status(&root).unwrap();
        assert_eq!(report["attached"], true);
        assert_eq!(report["tasks"], json!([]));
        assert!(report.get("last").is_none());
        ui.call("limit", json!({"limit":12345678})).unwrap();
        drop(ui);
        assert_eq!(status(&root).unwrap()["attached"], false);
        let mut ui = start().unwrap();
        assert_eq!(
            ui.call("state", json!({})).unwrap()["stats"]["limit"],
            12345678
        );
        stop(&root).unwrap();
        daemon.join().unwrap().unwrap();
        assert!(ui.call("state", json!({})).is_err());
        assert!(!socket.exists());
        assert!(status(&root).is_err());
        let mut local = start().unwrap();
        assert_eq!(local.call("state", json!({})).unwrap()["background"], false);
    }

    #[test]
    fn stalled_handshake_does_not_block_status_or_shutdown() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let point = temp.path().join("point");
        let r = root.clone();
        let daemon = thread::spawn(move || host(r, point, &AtomicBool::new(false)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while status(&root).is_err() {
            assert!(!daemon.is_finished() && Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let mut slow = connect(&root).unwrap().unwrap();
        slow.write_all(&[0, 0]).unwrap();
        assert_eq!(status(&root).unwrap()["attached"], false);
        stop(&root).unwrap();
        daemon.join().unwrap().unwrap();
    }

    #[test]
    fn an_unrecognized_frame_or_version_cannot_become_an_app_command() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(temp.path().join("data"), temp.path().join("mount"), true).unwrap();
        let mut ui = None;
        let (mut client, server) = UnixStream::pair().unwrap();
        send(
            &mut client,
            &("incompatible", Mode::Attach(None)),
            MAX_REQUEST,
        )
        .unwrap();
        assert!(accept(&mut app, server, &mut ui).unwrap().is_none());
        assert!(
            read::<Result<Value>>(&mut client, MAX_REPLY)
                .unwrap()
                .is_err()
        );
        assert!(ui.is_none());
        let (mut client, server) = UnixStream::pair().unwrap();
        client.write_all(&u32::MAX.to_be_bytes()).unwrap();
        assert!(accept(&mut app, server, &mut ui).is_err());
        assert!(ui.is_none());
    }

    #[test]
    fn stale_socket_recovery_never_unlinks_an_unrelated_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let socket = root.join("service.sock");
        fs::write(&socket, b"important").unwrap();
        assert!(Server::bind(root).is_err());
        assert_eq!(fs::read(&socket).unwrap(), b"important");
        fs::remove_file(&socket).unwrap();
        drop(UnixListener::bind(socket_path(&File::open(root).unwrap())).unwrap());
        let server = Server::bind(root).unwrap();
        fs::remove_file(&socket).unwrap();
        fs::write(&socket, b"replaced").unwrap();
        drop(server);
        assert_eq!(fs::read(socket).unwrap(), b"replaced");
    }

    #[test]
    fn foreground_worker_services_deadlines_even_with_queued_commands() {
        let temp = tempfile::tempdir().unwrap();
        let mut client = Client::new(
            temp.path().join("cache"),
            temp.path().join("mount"),
            true,
            false,
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send("state").unwrap();
        let Backend::Local(_, deadline) = &mut client.0 else {
            panic!()
        };
        *deadline = Instant::now();
        let action = client.receive(&rx).unwrap();
        client.call(action, json!({})).unwrap();
        let Backend::Local(_, deadline) = &client.0 else {
            panic!()
        };
        assert!(*deadline > Instant::now());
        drop(tx);
        assert_eq!(client.receive(&rx), None);
    }
}
