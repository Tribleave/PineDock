// SPDX-License-Identifier: MIT
//! Linux-only, optional on-demand FUSE bridge. No FUSE link dependency for the UI.
use crate::{i18n::tr, shared::writeback::Editor};

use libc::{EINVAL, EIO, EISDIR, ENOENT, ENOMEM, EOVERFLOW};
use libloading::Library;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    env,
    ffi::{CStr, CString, c_char, c_int, c_void},
    fs::{self, File, OpenOptions},
    os::fd::AsRawFd,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Handle = *mut c_void;
type Context = *const c_void;
type Emit = unsafe extern "C" fn(Handle, *const c_char) -> c_int;

struct Bridge {
    mount: unsafe extern "C" fn(*const c_char, Context) -> Handle,
    serve: unsafe extern "C" fn(Handle) -> c_int,
    stop: unsafe extern "C" fn(Handle),
    close: unsafe extern "C" fn(Handle),
    emit: Emit,
    _library: Library,
}

impl Bridge {
    fn load(dir: &Path) -> Result<Self, String> {
        for name in ["pinedock-fuse.so", "pinedock-fuse3.so"] {
            // Only load the explicitly configured or packaged bridge, never a bare soname.
            if let Ok(bridge) = unsafe { Self::load_one(&dir.join(name)) } {
                return Ok(bridge);
            }
        }
        Err(
            tr("无法加载挂载组件，请安装 FUSE 3.12 或更高版本，或在源码包运行 ./fuse/build.sh。")
                .into(),
        )
    }

    unsafe fn load_one(path: &Path) -> Result<Self, libloading::Error> {
        // These signatures match fuse/bridge.c. Keep the library alive through pd_close.
        unsafe {
            let lib = Library::new(path)?;
            Ok(Self {
                mount: *lib.get(b"pd_mount_v5")?,
                serve: *lib.get(b"pd_loop")?,
                stop: *lib.get(b"pd_stop")?,
                close: *lib.get(b"pd_close")?,
                emit: *lib.get(b"pd_emit")?,
                _library: lib,
            })
        }
    }
}

fn helper_restricted(status: &str) -> bool {
    let field = |key: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(key).map(str::trim))
    };
    // Unprivileged fusermount3 normally relies on a setuid helper. Don't
    // report this for a process with an effective CAP_SYS_ADMIN of its own.
    field("NoNewPrivs:") == Some("1")
        && field("CapEff:")
            .and_then(|cap| u64::from_str_radix(cap, 16).ok())
            .is_some_and(|cap| cap & (1 << 21) == 0)
}
fn available() -> Result<Bridge, String> {
    if !Path::new("/dev/fuse").exists() {
        return Err(tr("缺少 /dev/fuse，请启用 FUSE 内核模块并允许应用访问该设备。").into());
    }
    if fs::read_to_string("/proc/self/status").is_ok_and(|s| helper_restricted(&s)) {
        return Err(tr("当前启动环境限制了 FUSE 挂载（NoNewPrivs）。可在应用内读取，或从桌面应用菜单、普通终端重新启动 PineDock。").into());
    }
    if OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/fuse")
        .is_err()
    {
        return Err(tr("无法访问 /dev/fuse，请检查当前用户的设备权限。").into());
    }
    if !env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|dir| {
        dir.join("fusermount3")
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }) {
        return Err(tr("未找到 fusermount3，请安装 fuse3。").into());
    }
    let dir = env::var_os("PINEDOCK_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::current_exe().ok()?.parent().map(Path::to_owned))
        .ok_or(tr("找不到挂载组件目录。"))?;
    if !dir.is_absolute() {
        return Err(tr("请将 PINEDOCK_BIN 设置为绝对路径。").into());
    }
    Bridge::load(&dir)
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Metadata {
    directory: i64,
    size: i64,
    mtime: i64,
}

#[repr(C)]
struct Callbacks {
    ready: unsafe extern "C" fn(Context),
    lookup: unsafe extern "C" fn(Context, *const c_char, *mut Metadata) -> c_int,
    list: unsafe extern "C" fn(Context, *const c_char, Handle) -> c_int,
    open: unsafe extern "C" fn(Context, u64) -> c_int,
    read: unsafe extern "C" fn(Context, *const c_char, u64, Handle, usize, i64) -> c_int,
    release: unsafe extern "C" fn(Context, u64) -> c_int,
    writable: c_int,
    begin: unsafe extern "C" fn(Context, *const c_char, u64, c_int, c_int) -> c_int,
    write: unsafe extern "C" fn(Context, u64, Context, usize, i64) -> c_int,
    truncate: unsafe extern "C" fn(Context, u64, i64) -> c_int,
    flush: unsafe extern "C" fn(Context, u64) -> c_int,
    mkdir: unsafe extern "C" fn(Context, *const c_char) -> c_int,
    rename: unsafe extern "C" fn(Context, *const c_char, *const c_char, u32) -> c_int,
    unlink: unsafe extern "C" fn(Context, *const c_char, c_int) -> c_int,
}

pub(crate) trait Source: Send + Sync {
    fn editor(&self) -> Option<&Editor> {
        None
    }
    fn list(&self, path: &str) -> Result<Vec<Value>, c_int>;
    fn open(&self, path: &str) -> Result<File, c_int>;
}

fn lock<T>(value: &Mutex<T>) -> Result<MutexGuard<'_, T>, c_int> {
    value.lock().map_err(|_| EIO)
}

const MAX_DIRECTORIES: usize = 32;
const MAX_ENTRIES: usize = 65_536;
const LISTING_TTL: Duration = Duration::from_secs(1);

struct Listing {
    expires: Instant,
    order: Vec<Arc<str>>,
    entries: HashMap<Arc<str>, Metadata>,
}

impl Listing {
    fn build(rows: Vec<Value>) -> Result<Arc<Self>, c_int> {
        let mut order = Vec::new();
        let mut entries = HashMap::new();
        for row in rows {
            let Some(name) = row["name"].as_str().filter(|name| component(name)) else {
                continue;
            };
            let directory = row["dir"].as_bool().ok_or(EIO)?;
            let size = if directory {
                0
            } else {
                row["size"].as_i64().filter(|n| *n >= 0).ok_or(EOVERFLOW)?
            };
            if let Entry::Vacant(entry) = entries.entry(Arc::<str>::from(name)) {
                order.push(entry.key().clone());
                entry.insert(Metadata {
                    directory: i64::from(directory),
                    size,
                    mtime: row["mtime"].as_i64().unwrap_or(0),
                });
            }
        }
        Ok(Arc::new(Self {
            expires: Instant::now() + LISTING_TTL,
            order,
            entries,
        }))
    }
}

// Each directory has its own single-flight initializer. Only the short LRU
// operations use the shared lock. Active readers pin their immutable snapshots.
type Slot = Arc<OnceLock<Result<Arc<Listing>, c_int>>>;
#[derive(Default)]
struct Directories(VecDeque<(String, Slot)>);

impl Directories {
    fn slot(&mut self, path: &str) -> Slot {
        if let Some(i) = self.0.iter().position(|(dir, _)| dir == path) {
            let (dir, slot) = self.0.remove(i).unwrap();
            let fresh = match slot.get() {
                None => true,
                Some(Ok(snapshot)) => snapshot.expires > Instant::now(),
                Some(Err(_)) => false,
            };
            if fresh {
                self.0.push_front((dir, slot.clone()));
                return slot;
            }
        }
        let slot = Arc::new(OnceLock::new());
        self.0.push_front((path.to_owned(), slot.clone()));
        self.0.truncate(MAX_DIRECTORIES);
        slot
    }

    fn trim(&mut self, mut available: usize) {
        let now = Instant::now();
        self.0.retain(|(_, slot)| match slot.get() {
            None => true,
            Some(Ok(s)) if s.expires > now && s.entries.len() <= available => {
                available -= s.entries.len();
                true
            }
            _ => false,
        });
    }
}

// The map owns one slot per successful FUSE open. Release removes the slot
// immediately. Already-started reads retain it without ever reinserting it.
type OpenFile = Arc<Mutex<Option<Arc<File>>>>;

// The address registered with C points to this stable allocation. The C code reads
// only the first repr(C) field, then passes the original pointer back unchanged.
#[repr(C)]
struct Registration {
    callbacks: Callbacks,
    source: Arc<dyn Source>,
    emit: Emit,
    ready: mpsc::Sender<bool>,
    directories: Mutex<Directories>,
    files: Mutex<HashMap<u64, OpenFile>>,
    namespace: Mutex<()>,
    stopping: AtomicBool,
}

impl Registration {
    fn new(source: Arc<dyn Source>, emit: Emit, ready: mpsc::Sender<bool>) -> Self {
        Self {
            callbacks: Callbacks {
                ready: notify_ready,
                lookup,
                list,
                open: register,
                read,
                release,
                writable: i32::from(source.editor().is_some()),
                begin,
                write,
                truncate,
                flush,
                mkdir,
                rename,
                unlink,
            },
            source,
            emit,
            ready,
            directories: Mutex::default(),
            namespace: Mutex::new(()),
            stopping: AtomicBool::new(false),
            files: Mutex::new(HashMap::new()),
        }
    }

    fn editor(&self) -> Result<&Editor, c_int> {
        self.active()?;
        self.source.editor().ok_or(libc::EROFS)
    }

    fn change(&self, f: impl FnOnce(&Editor) -> Result<(), c_int>) -> Result<c_int, c_int> {
        let _namespace = lock(&self.namespace)?;
        let result = f(self.editor()?);
        *lock(&self.directories)? = Directories::default();
        result.map(|_| 0)
    }

    fn active(&self) -> Result<(), c_int> {
        if self.stopping.load(Ordering::Acquire) {
            Err(libc::ESHUTDOWN)
        } else {
            Ok(())
        }
    }

    fn rows(&self, path: &str) -> Result<Arc<Listing>, c_int> {
        self.active()?;
        let slot = lock(&self.directories)?.slot(path);
        let mut initialized = false;
        let result = slot
            .get_or_init(|| {
                initialized = true;
                self.active()?;
                Listing::build(self.source.list(path)?)
            })
            .clone();
        if initialized {
            lock(&self.directories)?.trim(MAX_ENTRIES);
        }
        result
    }
}

fn component(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && name.len() <= 255 && !name.contains(['/', '\0'])
}

// C owns all buffer and path pointers for exactly the duration of the callback.
// Libfuse supplies NUL-terminated paths and a writable read buffer of the given size.
unsafe fn path_of<'a>(raw: *const c_char) -> Result<&'a str, c_int> {
    if raw.is_null() {
        return Err(EINVAL);
    }
    let path = unsafe { CStr::from_ptr(raw) }
        .to_str()
        .map_err(|_| libc::EILSEQ)?;
    if path == "/"
        || path
            .strip_prefix('/')
            .is_some_and(|s| s.split('/').all(component))
    {
        Ok(path)
    } else {
        Err(EINVAL)
    }
}

fn guard(f: impl FnOnce() -> Result<c_int, c_int>) -> c_int {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or(Err(EIO))
        .unwrap_or_else(|e| -e)
}

unsafe extern "C" fn notify_ready(ctx: Context) {
    let _ = guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        reg.ready.send(true).map_err(|_| EIO)?;
        Ok(0)
    });
}

unsafe extern "C" fn lookup(ctx: Context, raw: *const c_char, out: *mut Metadata) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let path = unsafe { path_of(raw) }?;
        let pending = reg
            .source
            .editor()
            .map(|editor| editor.metadata(path))
            .transpose()?
            .flatten();
        let meta = if let Some((directory, size, mtime)) = pending {
            Metadata {
                directory: i64::from(directory),
                size,
                mtime,
            }
        } else if path == "/" {
            Metadata {
                directory: 1,
                ..Default::default()
            }
        } else {
            let (parent, name) = path.rsplit_once('/').ok_or(EINVAL)?;
            let rows = reg.rows(if parent.is_empty() { "/" } else { parent })?;
            rows.entries.get(name).copied().ok_or(ENOENT)?
        };
        unsafe { out.write(meta) };
        Ok(0)
    })
}

unsafe extern "C" fn list(ctx: Context, raw: *const c_char, out: Handle) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let rows = reg.rows(unsafe { path_of(raw) }?)?;
        for name in &rows.order {
            reg.active()?;
            let name = CString::new(name.as_bytes()).map_err(|_| EINVAL)?;
            if unsafe { (reg.emit)(out, name.as_ptr()) } != 0 {
                return Err(ENOMEM);
            }
        }
        Ok(0)
    })
}

unsafe extern "C" fn register(ctx: Context, id: u64) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        reg.active()?;
        let mut files = lock(&reg.files)?;
        if let Entry::Vacant(slot) = files.entry(id) {
            slot.insert(Arc::default());
            Ok(0)
        } else {
            Err(libc::EBADF)
        }
    })
}

unsafe extern "C" fn read(
    ctx: Context,
    raw: *const c_char,
    id: u64,
    out: Handle,
    len: usize,
    offset: i64,
) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let path = unsafe { path_of(raw) }?;
        if path == "/" {
            return Err(EISDIR);
        }
        if offset < 0 || len > c_int::MAX as usize {
            return Err(EINVAL);
        }
        if len == 0 {
            return Ok(0);
        }
        reg.active()?;
        let slot = lock(&reg.files)?.get(&id).cloned();
        let file = if let Some(slot) = slot {
            let mut current = lock(&slot)?;
            if let Some(file) = current.as_ref() {
                file.clone()
            } else {
                reg.active()?;
                let file = Arc::new(reg.source.open(path)?);
                *current = Some(file.clone());
                file
            }
        } else {
            Arc::new(reg.source.editor().ok_or(libc::EBADF)?.reader(id)?)
        };
        // pread accepts uninitialized output and doesn't share a seek cursor.
        loop {
            let n = unsafe { libc::pread(file.as_raw_fd(), out, len, offset) };
            if n >= 0 {
                return Ok(n as i32);
            }
            let error = std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(EIO);
            if error != libc::EINTR {
                return Err(error);
            }
        }
    })
}

unsafe extern "C" fn release(ctx: Context, id: u64) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        if lock(&reg.files)?.remove(&id).is_none()
            && let Some(editor) = reg.source.editor()
        {
            editor.release(id)?;
            *lock(&reg.directories)? = Directories::default();
        }
        Ok(0)
    })
}

unsafe extern "C" fn begin(
    ctx: Context,
    raw: *const c_char,
    id: u64,
    flags: c_int,
    create: c_int,
) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let path = unsafe { path_of(raw) }?;
        reg.change(|editor| editor.begin(path, id, flags, create != 0))
    })
}
unsafe extern "C" fn write(ctx: Context, id: u64, buf: Context, len: usize, offset: i64) -> c_int {
    guard(|| {
        if buf.is_null() || offset < 0 || len > c_int::MAX as usize {
            return Err(EINVAL);
        }
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let bytes = unsafe { std::slice::from_raw_parts(buf.cast::<u8>(), len) };
        reg.editor()?.write(id, bytes, offset as u64)?;
        Ok(len as c_int)
    })
}
unsafe extern "C" fn truncate(ctx: Context, id: u64, len: i64) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        reg.editor()?
            .truncate(id, u64::try_from(len).map_err(|_| EINVAL)?)?;
        Ok(0)
    })
}
unsafe extern "C" fn flush(ctx: Context, id: u64) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        if lock(&reg.files)?.contains_key(&id) {
            return Ok(0);
        }
        let result = reg.editor()?.flush(id);
        *lock(&reg.directories)? = Directories::default();
        result.map(|_| 0)
    })
}
unsafe extern "C" fn mkdir(ctx: Context, raw: *const c_char) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let path = unsafe { path_of(raw) }?;
        reg.change(|editor| editor.mkdir(path))
    })
}
unsafe extern "C" fn rename(
    ctx: Context,
    from: *const c_char,
    to: *const c_char,
    flags: u32,
) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let from = unsafe { path_of(from) }?;
        let to = unsafe { path_of(to) }?;
        reg.change(|editor| editor.rename(from, to, flags))
    })
}
unsafe extern "C" fn unlink(ctx: Context, raw: *const c_char, directory: c_int) -> c_int {
    guard(|| {
        let reg = unsafe { &*ctx.cast::<Registration>() };
        let path = unsafe { path_of(raw) }?;
        reg.change(|editor| editor.unlink(path, directory != 0))
    })
}

// Only libfuse's thread-safe exit request runs concurrently with the event loop.
// Removal and destruction of the handle are serialized with stop by the mutex.
struct Live(Handle);
unsafe impl Send for Live {}

struct Session {
    bridge: Bridge,
    registration: Arc<Registration>,
    handle: Mutex<Option<Live>>,
}

impl Session {
    fn run(&self) {
        let raw = match self
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            Some(live) => live.0,
            None => return,
        };
        unsafe { (self.bridge.serve)(raw) };
        self.close();
        let _ = self.registration.ready.send(false);
    }

    fn stop(&self) {
        if let Some(live) = self
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            unsafe { (self.bridge.stop)(live.0) };
        }
    }

    fn close(&self) {
        let live = self.handle.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(live) = live {
            unsafe { (self.bridge.close)(live.0) };
            // A lazy or external unmount can bypass individual release callbacks.
            self.registration
                .files
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Also covers failure to spawn the event loop after a successful mount.
        self.close();
    }
}

fn prepare(path: &Path) -> Result<CString, String> {
    let access = tr("无法创建或访问挂载目录，请检查路径和权限。");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|_| access)?;
    let meta = fs::symlink_metadata(path).map_err(|_| access)?;
    if !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || fs::read_dir(path).map_err(|_| access)?.next().is_some()
    {
        return Err(tr("请选择当前用户拥有的空目录，不能使用符号链接。").into());
    }
    let path = path.canonicalize().map_err(|_| access)?;
    let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| access)?;
    // Linux statx also identifies a bind mount on the same device.
    let mut st: libc::statx = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::statx(
            libc::AT_FDCWD,
            name.as_ptr(),
            0,
            libc::STATX_BASIC_STATS,
            &mut st,
        )
    } == 0
        && st.stx_attributes & libc::STATX_ATTR_MOUNT_ROOT as u64 != 0
    {
        return Err(tr("该目录已挂载，请选择其他空目录。").into());
    }
    Ok(name)
}

#[derive(Default)]
pub(crate) struct Mount {
    worker: Option<(Arc<Session>, JoinHandle<()>)>,
}

impl Mount {
    pub fn item_change(&self, kw: &Value) -> Result<(), String> {
        let (session, _) = self
            .worker
            .as_ref()
            .filter(|_| self.running())
            .ok_or(tr("本地目录不可用。"))?;
        session
            .registration
            .change(|editor| editor.item_change(kw))
            .map(|_| ())
            .map_err(|errno| {
                tr(match errno {
                    libc::EBUSY => "请先关闭正在编辑的文件。",
                    libc::EEXIST => "已经有同名文件或文件夹。",
                    libc::ESTALE | libc::ENOENT => "此版本已变化，请刷新后重试。",
                    libc::EACCES | libc::EROFS | libc::EPERM => "当前文件夹为只读。",
                    libc::EINVAL => "名称无效，已停止。",
                    _ => "未能确认操作结果，请刷新目录核对。",
                })
                .to_owned()
            })
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|(_, thread)| !thread.is_finished())
    }

    pub fn writable(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|(session, _)| session.registration.source.editor().is_some())
    }

    pub fn reason(&self) -> String {
        if self.running() {
            String::new()
        } else {
            available().err().unwrap_or_default()
        }
    }

    pub fn start(&mut self, mountpoint: &Path, source: Arc<dyn Source>) -> Result<(), String> {
        if self.running() {
            return Err(tr("请先卸载当前目录。").into());
        }
        self.stop()?;
        let bridge = available()?;
        let path = prepare(mountpoint)?;
        let (tx, rx) = mpsc::channel();
        let registration = Arc::new(Registration::new(source, bridge.emit, tx));
        let raw = unsafe { (bridge.mount)(path.as_ptr(), Arc::as_ptr(&registration).cast()) };
        if raw.is_null() {
            return Err(tr(
                "挂载失败，请检查目录写入权限、/dev/fuse 和 fusermount3，或改用应用内浏览。",
            )
            .into());
        }
        let session = Arc::new(Session {
            bridge,
            registration,
            handle: Mutex::new(Some(Live(raw))),
        });
        let worker = session.clone();
        let thread = thread::Builder::new()
            .name("PineDock-FUSE".into())
            .spawn(move || worker.run())
            .map_err(|_| tr("无法启动挂载服务线程。"))?;
        self.worker = Some((session, thread));
        if rx.recv_timeout(Duration::from_secs(10)) != Ok(true) || !self.running() {
            self.stop()?;
            return Err(tr("FUSE 服务启动失败，请检查内核支持和设备权限。").into());
        }
        Ok(())
    }

    // Acquire every writable namespace before changing any of them. An open
    // editor on one mount must not make another mount disappear on a failed quit.
    pub fn seal_all<'a>(mounts: impl IntoIterator<Item = &'a Self>) -> Result<(), String> {
        let mut guards = Vec::new();
        for mount in mounts {
            if let Some((session, worker)) = &mount.worker
                && !worker.is_finished()
                && let Some(editor) = session.registration.source.editor()
            {
                let message = tr("请先关闭正在编辑的文件。");
                let gate = session
                    .registration
                    .namespace
                    .try_lock()
                    .map_err(|_| message)?;
                if !editor.idle() {
                    return Err(message.into());
                }
                guards.push((gate, editor));
            }
        }
        for (_, editor) in &guards {
            editor.seal();
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), String> {
        Self::seal_all([&*self])?;
        self.stop_sealed()
    }

    pub fn stop_sealed(&mut self) -> Result<(), String> {
        self.stop_with_timeout(Duration::from_secs(2))
    }

    // Keep both the native library and registration alive if a request outlives
    // the UI's wait budget. A later stop can reap it. No detached C callback
    // ever borrows from the Mount itself.
    fn stop_with_timeout(&mut self, budget: Duration) -> Result<(), String> {
        if let Some((session, worker)) = &self.worker {
            if !worker.is_finished() && !session.registration.stopping.swap(true, Ordering::AcqRel)
            {
                let stop = session.clone();
                // Even the legacy libfuse unmount helper can wait for the kernel.
                if thread::Builder::new()
                    .name("PineDock-FUSE-stop".into())
                    .spawn(move || stop.stop())
                    .is_err()
                {
                    session
                        .registration
                        .stopping
                        .store(false, Ordering::Release);
                    return Err(tr("无法启动卸载线程，请重试。").into());
                }
            }
            let deadline = Instant::now() + budget;
            while !worker.is_finished() {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(tr("挂载正在停止，仍有请求尚未结束。请稍后重试。").into());
                }
                thread::sleep(left.min(Duration::from_millis(5)));
            }
        }
        if let Some((_, thread)) = self.worker.take() {
            thread
                .join()
                .map_err(|_| tr("挂载服务异常退出，请检查挂载目录。"))?;
        }
        Ok(())
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        let _ = self.stop_with_timeout(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::Write,
        os::unix::fs::symlink,
        sync::atomic::{AtomicUsize, Ordering},
    };

    #[derive(Default)]
    struct Sample(AtomicUsize);
    impl Source for Sample {
        fn list(&self, path: &str) -> Result<Vec<Value>, c_int> {
            assert_eq!(path, "/文档");
            Ok(["文稿", "文稿", "", ".", "..", "a/b", "a\0b"]
                .into_iter()
                .map(|name| json!({"name":name,"dir":false,"size":6,"mtime":22}))
                .collect())
        }
        fn open(&self, path: &str) -> Result<File, c_int> {
            assert_eq!(path, "/文档/文稿");
            self.0.fetch_add(1, Ordering::SeqCst);
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(b"ab\0def").unwrap();
            Ok(file)
        }
    }

    unsafe extern "C" fn collect(output: Handle, name: *const c_char) -> c_int {
        unsafe {
            (*output.cast::<Vec<String>>())
                .push(CStr::from_ptr(name).to_string_lossy().into_owned())
        };
        0
    }

    #[test]
    fn restricted_helpers_do_not_affect_normal_desktops() {
        assert!(helper_restricted(
            "Name: test\nNoNewPrivs:\t1\nCapEff:\t00000000\n"
        ));
        assert!(!helper_restricted("NoNewPrivs: 0\nCapEff: 0\n"));
        assert!(!helper_restricted("NoNewPrivs: 1\nCapEff: 00200000\n"));
        assert!(!helper_restricted("NoNewPrivs: 1\n"));
    }

    #[test]
    fn lazy_read_and_release() {
        let sample = Arc::new(Sample::default());
        let (tx, rx) = mpsc::channel();
        let reg = Registration::new(sample.clone(), collect, tx);
        let ctx = std::ptr::from_ref(&reg).cast();
        let mut meta = Metadata::default();
        let path = c"/文档/文稿".as_ptr();
        let mut names = Vec::<String>::new();
        let mut bytes = [0u8; 8];
        let buf = bytes.as_mut_ptr().cast();
        unsafe {
            (reg.callbacks.ready)(ctx);
            assert!(rx.recv().unwrap());
            assert_eq!(lookup(ctx, c"/".as_ptr(), &mut meta), 0);
            assert_eq!(meta.directory, 1);
            assert_eq!(
                list(
                    ctx,
                    c"/文档".as_ptr(),
                    std::ptr::from_mut(&mut names).cast()
                ),
                0
            );
            assert_eq!(names, ["文稿"]);
            assert_eq!(lookup(ctx, path, &mut meta), 0);
            assert_eq!((meta.directory, meta.size, meta.mtime), (0, 6, 22));
            assert_eq!(lookup(ctx, c"/文档/other".as_ptr(), &mut meta), -ENOENT);
            for name in [c"/../a", c"//a", c"./a", c"/a/"] {
                assert_eq!(lookup(ctx, name.as_ptr(), &mut meta), -EINVAL);
            }
            assert_eq!(register(ctx, 1), 0);
            assert_eq!(read(ctx, path, 1, buf, 1, -1), -EINVAL);
            assert_eq!(read(ctx, path, 1, buf, 0, 0), 0);
            assert_eq!(sample.0.load(Ordering::SeqCst), 0);
            assert_eq!(read(ctx, path, 1, buf, 3, 2), 3);
            assert_eq!(&bytes[..3], b"\0de");
            assert_eq!(read(ctx, path, 1, buf, 8, 0), 6);
            assert_eq!(&bytes[..6], b"ab\0def");
            assert_eq!(read(ctx, path, 1, buf, 1, 6), 0);
            assert_eq!(sample.0.load(Ordering::SeqCst), 1);
            assert_eq!(release(ctx, 1), 0);
            assert!(reg.files.lock().unwrap().is_empty());
            assert_eq!(read(ctx, path, 1, buf, 1, 0), -libc::EBADF);
        }
    }

    #[test]
    fn protects_existing_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let point = tmp.path().join("mount");
        prepare(&point).unwrap();
        let link = tmp.path().join("link");
        symlink(&point, &link).unwrap();
        assert!(prepare(&link).is_err());
        fs::write(point.join("keep"), "keep").unwrap();
        assert!(prepare(&point).is_err());
        assert_eq!(fs::read(point.join("keep")).unwrap(), b"keep");
        let mut mount = Mount::new();
        assert!(!mount.running());
        mount.stop().unwrap();
        mount.stop().unwrap();
    }
}

#[cfg(test)]
mod regression;
