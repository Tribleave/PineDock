// SPDX-License-Identifier: MIT
//! Exercise the actual callbacks with local fixtures. No /dev/fuse or network.
use super::*;
use crate::{App, Shared, source::Node};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

const TIMEOUT: Duration = Duration::from_secs(3);

// Synchronize on the blocked operation instead of asserting wall-clock speed.
struct Pause {
    entered: mpsc::Sender<()>,
    proceed: Mutex<mpsc::Receiver<()>>,
}
fn pause() -> (Pause, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (entered, start) = mpsc::channel();
    let (done, proceed) = mpsc::channel();
    (
        Pause {
            entered,
            proceed: Mutex::new(proceed),
        },
        start,
        done,
    )
}
impl Pause {
    fn wait(&self) -> Result<(), i32> {
        self.entered.send(()).map_err(|_| EIO)?;
        lock(&self.proceed)?.recv_timeout(TIMEOUT).map_err(|_| EIO)
    }
}

struct Probe {
    shared: Arc<Shared>,
    listings: AtomicUsize,
    opens: AtomicUsize,
    slow: Option<Pause>,
}
impl Source for Probe {
    fn list(&self, path: &str) -> Result<Vec<Value>, i32> {
        self.listings.fetch_add(1, SeqCst);
        self.shared.list(path)
    }
    fn open(&self, path: &str) -> Result<File, i32> {
        self.opens.fetch_add(1, SeqCst);
        // Pause at the source boundary; no global engine lock is involved.
        if path == "/林间声音笔记.txt" {
            self.slow.as_ref().unwrap().wait()?;
        }
        self.shared.open(path)
    }
}
struct Output {
    names: Vec<String>,
    pause: Option<Pause>,
}
unsafe extern "C" fn sink(out: Handle, name: *const c_char) -> i32 {
    let out = unsafe { &mut *out.cast::<Output>() };
    out.names.push(
        unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned(),
    );
    if out.pause.take().is_some_and(|pause| pause.wait().is_err()) {
        return 1;
    }
    0
}
fn context(reg: &Registration) -> Context {
    std::ptr::from_ref(reg).cast()
}
fn listdir(reg: &Registration, path: &CStr, pause: Option<Pause>) -> Vec<String> {
    let mut out = Output {
        names: Vec::new(),
        pause,
    };
    assert_eq!(
        unsafe {
            list(
                context(reg),
                path.as_ptr(),
                std::ptr::from_mut(&mut out).cast(),
            )
        },
        0
    );
    out.names
}
fn stat(reg: &Registration, path: &CStr) {
    let mut meta = Metadata::default();
    assert_eq!(unsafe { lookup(context(reg), path.as_ptr(), &mut meta) }, 0);
}
fn get(reg: &Registration, path: &CStr, id: u64) -> i32 {
    let mut data = [0u8; 8];
    unsafe {
        read(
            context(reg),
            path.as_ptr(),
            id,
            data.as_mut_ptr().cast(),
            data.len(),
            0,
        )
    }
}
fn fixture(slow: Option<Pause>) -> (tempfile::TempDir, App, Arc<Probe>, Arc<Registration>) {
    let tmp = tempfile::tempdir().unwrap();
    let app = App::new(tmp.path().join("cache"), tmp.path().join("mount"), true).unwrap();
    let probe = Arc::new(Probe {
        shared: app.shared.clone(),
        opens: AtomicUsize::new(0),
        listings: AtomicUsize::new(0),
        slow,
    });
    let reg = Arc::new(Registration::new(probe.clone(), sink, mpsc::channel().0));
    (tmp, app, probe, reg)
}
fn seed(app: &App, path: &str, count: usize) {
    let mut engine = app.engine.lock().unwrap();
    let scope = engine.scope();
    let nodes = (0..count)
        .map(|i| Node {
            native: None,
            name: format!("item{i}"),
            id: format!("{path}-{i}"),
            size: 42,
            mtime: 999,
            dir: false,
            version: "1".into(),
        })
        .collect();
    engine.cache.remember(&scope, path, nodes).unwrap();
    engine
        .fresh
        .insert(format!("{scope}{path}"), (Instant::now(), 0));
}
unsafe extern "C" fn no_mount(_: *const c_char, _: Context) -> Handle {
    std::ptr::null_mut()
}
unsafe extern "C" fn no_serve(_: Handle) -> c_int {
    0
}
unsafe extern "C" fn noop(_: Handle) {}
fn mock_session(reg: Arc<Registration>) -> Arc<Session> {
    Arc::new(Session {
        bridge: Bridge {
            mount: no_mount,
            serve: no_serve,
            stop: noop,
            close: noop,
            emit: sink,
            _library: libloading::os::unix::Library::this().into(),
        },
        registration: reg,
        handle: Mutex::new(Some(Live(std::ptr::null_mut()))),
    })
}
#[test]
fn alternating_scans_use_two_snapshots_and_never_open_files() {
    let (_tmp, app, probe, reg) = fixture(None);
    for dir in ["/a", "/b"] {
        seed(&app, dir, 2000)
    }
    let expected: Vec<_> = app
        .shared
        .listing("/a", false)
        .unwrap()
        .into_iter()
        .map(|v| v["name"].as_str().unwrap().to_owned())
        .collect();
    let t = Instant::now();
    assert_eq!(listdir(&reg, c"/a", None), expected);
    for name in &expected {
        stat(&reg, &CString::new(format!("/a/{name}")).unwrap())
    }
    println!("readdir + 2000 lookups {:?}", t.elapsed());
    assert_eq!(probe.listings.load(SeqCst), 1);
    let t = Instant::now();
    for _ in 0..50 {
        stat(&reg, c"/b/item3");
        stat(&reg, c"/a/item3");
    }
    println!("100 alternating lookups (one cold) {:?}", t.elapsed());
    let t = Instant::now();
    for _ in 0..50 {
        stat(&reg, c"/b/item3");
        stat(&reg, c"/a/item3");
    }
    println!("100 alternating lookups (warm) {:?}", t.elapsed());
    assert_eq!(probe.listings.load(SeqCst), 2);
    assert_eq!(probe.opens.load(SeqCst), 0);
}

#[test]
fn directory_emit_allows_unrelated_cache_miss() {
    let (_tmp, app, _, reg) = fixture(None);
    for dir in ["/a", "/b"] {
        seed(&app, dir, 10)
    }
    let (gate, start, done) = pause();
    thread::scope(|scope| {
        let other = &reg;
        let paused = scope.spawn(move || listdir(other, c"/a", Some(gate)));
        start.recv_timeout(TIMEOUT).unwrap();
        stat(&reg, c"/b/item3");
        done.send(()).unwrap();
        assert_eq!(paused.join().unwrap().len(), 10);
    });
}

#[test]
fn slow_open_does_not_block_warm_handles_or_resurrect_released_slot() {
    let (gate, start, done) = pause();
    let (_tmp, _app, probe, reg) = fixture(Some(gate));
    let hot = c"/山径徒步计划.md";
    let cold = c"/林间声音笔记.txt";
    for id in [1, 2] {
        assert_eq!(unsafe { register(context(&reg), id) }, 0)
    }
    assert_eq!(get(&reg, hot, 1), 8);
    stat(&reg, hot);
    let other = reg.clone();
    let pending = thread::spawn(move || get(&other, cold, 2));
    start.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(get(&reg, hot, 1), 8);
    stat(&reg, hot);
    assert_eq!(unsafe { release(context(&reg), 2) }, 0);
    assert_eq!(get(&reg, cold, 2), -libc::EBADF);
    done.send(()).unwrap();
    assert_eq!(pending.join().unwrap(), 8);
    assert_eq!(get(&reg, cold, 2), -libc::EBADF);
    assert_eq!(probe.opens.load(SeqCst), 2);
}

#[test]
fn stop_retains_live_session_and_reaps_it_after_timeout() {
    let (gate, start, done) = pause();
    let (_tmp, _app, _, reg) = fixture(Some(gate));
    assert_eq!(unsafe { register(context(&reg), 9) }, 0);
    let session = mock_session(reg.clone());
    let active = session.clone();
    let worker = thread::spawn(move || {
        let n = get(&active.registration, c"/林间声音笔记.txt", 9);
        active.close();
        assert_eq!(n, 8);
    });
    let mut mount = Mount {
        worker: Some((session, worker)),
    };
    start.recv_timeout(TIMEOUT).unwrap();
    assert!(mount.stop_with_timeout(Duration::from_millis(20)).is_err());
    assert!(mount.running());
    assert_eq!(unsafe { register(context(&reg), 10) }, -libc::ESHUTDOWN);
    done.send(()).unwrap();
    mount.stop().unwrap();
    assert!(!mount.running());
    assert!(lock(&reg.files).unwrap().is_empty());
    mount.stop().unwrap();
}

#[test]
fn snapshot_cache_bounds_expiry_and_lru() {
    let mut cache = Directories::default();
    let entry = || serde_json::json!({"name":"file","dir":false,"size":1});
    let mut slots = Vec::new();
    for i in 0..=MAX_DIRECTORIES {
        let slot = cache.slot(&format!("/{i}"));
        slot.get_or_init(|| Listing::build(vec![entry()]))
            .as_ref()
            .unwrap();
        slots.push(slot);
    }
    assert_eq!(cache.0.len(), MAX_DIRECTORIES);
    assert_eq!(cache.0.back().unwrap().0, "/1");
    assert!(Arc::ptr_eq(&cache.slot("/1"), &slots[1]));
    cache.trim(1);
    assert_eq!(cache.0.len(), 1);
    assert_eq!(cache.0[0].0, "/1");
    let expired = cache.slot("/old");
    expired
        .get_or_init(|| {
            Ok(Arc::new(Listing {
                expires: Instant::now(),
                entries: HashMap::new(),
                order: Vec::new(),
            }))
        })
        .as_ref()
        .unwrap();
    assert!(!Arc::ptr_eq(&expired, &cache.slot("/old")));
}
