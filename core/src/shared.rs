// SPDX-License-Identifier: MIT
//! Shared by the application worker and the parallel FUSE callbacks.
//! No directory request or transfer to the NAS runs under the SQLite mutex.
use super::*;
pub(crate) mod writeback;
use crate::i18n::tr;
use cache::{Downloaded, Prepared, Transfer};
use std::sync::Weak;

const CHANGED: &str = "连接或目录已变化，请刷新后重试。";

/// Same-key operations serialize. Do not take a lane while holding Engine.
#[derive(Default)]
struct Lanes(Mutex<HashMap<String, Weak<Mutex<()>>>>);
impl Lanes {
    fn get(&self, key: &str) -> Result<Arc<Mutex<()>>> {
        let mut map = self.0.lock().map_err(|_| tr(CHANGED))?;
        if let Some(v) = map.get(key).and_then(Weak::upgrade) {
            return Ok(v);
        }
        map.retain(|_, v| v.strong_count() > 0);
        let lane = Arc::new(Mutex::new(()));
        map.insert(key.to_owned(), Arc::downgrade(&lane));
        Ok(lane)
    }
}

pub(crate) struct Shared {
    engine: Arc<Mutex<Engine>>,
    directories: Arc<Lanes>,
    files: Arc<Lanes>,
    view: Option<String>,
}
impl Shared {
    pub(crate) fn new(engine: Arc<Mutex<Engine>>) -> Self {
        Self {
            engine,
            directories: Arc::default(),
            files: Arc::default(),
            view: None,
        }
    }

    pub(crate) fn bind(&self, space: &str) -> Self {
        Self {
            engine: self.engine.clone(),
            directories: self.directories.clone(),
            files: self.files.clone(),
            view: Some(space.to_string()),
        }
    }
    fn space<'a>(&'a self, engine: &'a Engine) -> &'a str {
        self.view.as_deref().unwrap_or_else(|| engine.space())
    }
    fn scope(&self, engine: &Engine) -> String {
        match &self.view {
            Some(view) => engine.settings.scope_for(view),
            None => engine.scope(),
        }
    }
    fn lock(&self) -> Result<MutexGuard<'_, Engine>> {
        self.engine
            .lock()
            .map_err(|_| tr("本地服务异常，请重新启动。").to_owned())
    }

    pub(crate) fn ensure_index(&self, path: &str, refresh: bool) -> Result<()> {
        self.fetch_index(path, refresh, |src, space, p| src.listing(space, p))
    }

    fn fetch_index(
        &self,
        path: &str,
        refresh: bool,
        fetch: impl FnOnce(&Source, &str, &str) -> Result<Vec<source::Node>>,
    ) -> Result<()> {
        check_path(path)?;
        let scope = {
            let e = self.lock()?;
            self.scope(&e)
        };
        let key = format!("{scope}{path}");
        let lane = self.directories.get(&key)?;
        let _turn = lane.lock().map_err(|_| tr(CHANGED))?;
        let (source, space, session, revision) = {
            let mut engine = self.lock()?;
            if scope != self.scope(&engine) {
                return Err(tr(CHANGED).into());
            }
            let indexed = engine.cache.indexed(&scope, path)?;
            if matches!(engine.source, Source::Offline) {
                return if indexed {
                    Ok(())
                } else {
                    Err(tr("这个目录还没有本地索引，请先连接 NAS。").into())
                };
            }
            // Sample before I/O. A change while the listing is in flight must
            // invalidate that result for the next lookup, even inside the TTL.
            let revision = engine.source.revision(self.space(&engine));
            if indexed
                && !refresh
                && engine
                    .fresh
                    .get(&key)
                    .is_some_and(|(t, seen)| *seen == revision && t.elapsed() < TTL)
            {
                return Ok(());
            }
            // A failed refresh must not let an immediate retry treat the old
            // listing as current. Keep the offline index and other folders.
            engine.fresh.remove(&key);
            engine.pending.insert(key.clone());
            (
                engine.source.clone(),
                self.space(&engine).to_owned(),
                engine.version(&scope),
                revision,
            )
        };
        let result = fetch(&source, &space, path);
        let mut engine = self.lock()?;
        // A parent may have removed or replaced this directory in flight.
        if session != engine.version(&scope)
            || !engine.pending.remove(&key)
            || scope != self.scope(&engine)
        {
            return Err(tr(CHANGED).into());
        }
        let replaced = match engine.cache.remember(&scope, path, result?) {
            Ok(dirs) => dirs,
            Err(e) => {
                // Cleanup can fail after the transaction committed.
                engine.pending.retain(|p| !Path::new(p).starts_with(&key));
                return Err(e);
            }
        };
        if !replaced.is_empty() {
            let unchanged = |p: &String| {
                let Some(rel) = p.strip_prefix(&scope) else {
                    return true;
                };
                !Path::new(rel)
                    .ancestors()
                    .any(|ancestor| ancestor.to_str().is_some_and(|s| replaced.contains(s)))
            };
            engine.pending.retain(unchanged);
            engine.fresh.retain(|p, _| unchanged(p));
        }
        engine.fresh.retain(|_, (t, _)| t.elapsed() < TTL);
        engine.fresh.insert(key, (Instant::now(), revision));
        Ok(())
    }

    pub(crate) fn listing(&self, path: &str, refresh: bool) -> Result<Vec<Value>> {
        self.ensure_index(path, refresh)?;
        let engine = self.lock()?;
        engine.cache.entries(&self.scope(&engine), Some(path))
    }

    pub(crate) fn acquire(&self, e: &Entry, pin: bool) -> Result<File> {
        self.acquire_with(e, pin, |transfer, source, space| {
            transfer.download(source, space)
        })
    }

    fn acquire_with(
        &self,
        e: &Entry,
        pin: bool,
        fetch: impl FnOnce(Transfer, &Source, &str) -> Result<Downloaded>,
    ) -> Result<File> {
        // Account, path and version are all included in this revision key.
        let lane = self.files.get(&e.rev)?;
        let _turn = lane.lock().map_err(|_| tr(CHANGED))?;
        let (transfer, source, space, session) = {
            let mut engine = self.lock()?;
            if e.scope != self.scope(&engine) {
                return Err(tr(CHANGED).into());
            }
            // A previous reader might have hydrated the file while we waited.
            let current = engine.cache.lookup(&e.scope, &e.path, Some(&e.rev))?;
            if current.stale != e.stale {
                return Err(tr(CHANGED).into());
            }
            match engine.cache.prepare(&current, pin)? {
                Prepared::Hit(file) => return Ok(file),
                Prepared::Miss(t) => (
                    t,
                    engine.source.clone(),
                    self.space(&engine).to_owned(),
                    engine.version(&e.scope),
                ),
            }
        };
        let complete = fetch(*transfer, &source, &space)?;
        let mut engine = self.lock()?;
        if session != engine.version(&e.scope) || e.scope != self.scope(&engine) {
            return Err(tr(CHANGED).into());
        }
        let limit = engine.settings.limit;
        // finish also checks the current live revision before publication.
        let file = engine.cache.finish(complete, pin, limit)?;
        engine.log(&trf!("已读取 {}", e.node.name));
        Ok(file)
    }

    pub(crate) fn open_file(&self, path: &str) -> Result<File> {
        self.open_version(path).map(|(file, _)| file)
    }
    fn open_version(&self, path: &str) -> Result<(File, source::Node)> {
        check_path(path)?;
        let (parent, _) = path.rsplit_once('/').ok_or(tr("文件路径无效。"))?;
        self.ensure_index(if parent.is_empty() { "/" } else { parent }, false)?;
        let e = {
            let engine = self.lock()?;
            engine.cache.lookup(&self.scope(&engine), path, None)?
        };
        let file = self.acquire(&e, false)?;
        Ok((file, e.node))
    }
}
impl mount::Source for Shared {
    fn list(&self, path: &str) -> std::result::Result<Vec<Value>, libc::c_int> {
        self.listing(path, false).map_err(|_| libc::EIO)
    }
    fn open(&self, path: &str) -> std::result::Result<File, libc::c_int> {
        self.open_file(path).map_err(|_| libc::EIO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};
    use tempfile::TempDir;

    const SCRIPT: &str = "/照片索引.py";
    const FOLDER: &str = "/旅行影像";
    const WAIT: Duration = Duration::from_secs(5);

    fn fixture() -> (TempDir, App) {
        let tmp = tempfile::tempdir().unwrap();
        let app = App::new(tmp.path().join("data"), tmp.path().join("mount"), true).unwrap();
        (tmp, app)
    }

    fn script(shared: &Shared) -> Entry {
        let engine = shared.lock().unwrap();
        engine.cache.lookup(&engine.scope(), SCRIPT, None).unwrap()
    }

    #[test]
    fn one_slow_download_allows_state_and_unrelated_reads_and_coalesces_its_waiters() {
        let (_tmp, mut app) = fixture();
        let shared = &*app.shared.clone();
        let entry = script(shared);
        assert!(!entry.cached);
        let (start, started) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        thread::scope(|scope| {
            let entry = &entry;
            let slow = scope.spawn(move || {
                shared.acquire_with(entry, false, |t, src, space| {
                    start.send(()).unwrap();
                    resume
                        .recv_timeout(WAIT)
                        .expect("unrelated work blocked on the transfer");
                    t.download(src, space)
                })
            });
            started.recv_timeout(WAIT).unwrap();
            let waiter = scope.spawn(move || {
                shared.acquire_with(entry, true, |_, _, _| panic!("duplicate download"))
            });
            let start = Instant::now();
            assert_eq!(app.call("state", json!({})).unwrap()["stats"]["count"], 3);
            let mut bytes = vec![];
            shared
                .open_file("/山径徒步计划.md")
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            assert_eq!(bytes, include_bytes!("../../demo/山径徒步计划.md"));
            assert!(!shared.listing(FOLDER, false).unwrap().is_empty());
            eprintln!(
                "state, hot read and cold listing while download paused: {:?}",
                start.elapsed()
            );
            release.send(()).unwrap();
            for worker in [slow, waiter] {
                let mut text = String::new();
                worker
                    .join()
                    .unwrap()
                    .unwrap()
                    .read_to_string(&mut text)
                    .unwrap();
                assert_eq!(text, include_str!("../../demo/照片索引.py"));
            }
        });
        assert!(script(shared).pinned);
    }

    #[test]
    fn failed_refresh_keeps_the_index_but_invalidates_its_freshness() {
        let (_tmp, app) = fixture();
        let shared = &app.shared;
        let original = script(shared);
        shared.ensure_index(FOLDER, true).unwrap();
        shared.ensure_index("/", true).unwrap();
        let denied = |_: &Source, _: &str, _: &str| Err("refused".to_owned());
        assert_eq!(
            shared.fetch_index("/", true, denied).unwrap_err(),
            "refused"
        );
        assert_eq!(script(shared).rev, original.rev);
        // The first normal lookup must revalidate, even inside the cache TTL.
        assert_eq!(
            shared.fetch_index("/", false, denied).unwrap_err(),
            "refused"
        );
        shared
            .fetch_index(FOLDER, false, |_, _, _| panic!("evicted unrelated folder"))
            .unwrap();
        shared.ensure_index("/", false).unwrap();
        shared
            .fetch_index("/", false, |_, _, _| panic!("successful retry not cached"))
            .unwrap();
    }

    #[test]
    fn sync_invalidation_is_scoped_to_the_affected_view() {
        for same in [false, true] {
            let (_tmp, app) = fixture();
            let shared = &app.shared;
            let invalidate = || {
                let mut engine = shared.engine.try_lock().unwrap();
                let target = if same {
                    engine.scope()
                } else {
                    engine.settings.scope_for("other-team")
                };
                engine.invalidate(&target);
            };
            let request = shared.fetch_index(FOLDER, true, |src, space, path| {
                invalidate();
                src.listing(space, path)
            });
            assert_eq!(request.is_err(), same);
            let file = shared.acquire_with(&script(shared), false, |t, src, space| {
                invalidate();
                t.download(src, space)
            });
            assert_eq!(file.is_err(), same);
            assert_eq!(script(shared).cached, !same);
        }
    }

    #[test]
    fn session_switch_or_changed_revision_discards_the_in_flight_file() {
        for switch in [false, true] {
            let (_tmp, app) = fixture();
            let shared = &app.shared;
            let count = || std::fs::read_dir(app.root.join("objects")).unwrap().count();
            let before = count();
            let result = shared.acquire_with(&script(shared), false, |t, src, space| {
                let file = t.download(src, space)?;
                let mut engine = shared.engine.try_lock().expect("lock held over network");
                if switch {
                    engine.reset_session();
                } else {
                    let mut rows = src.listing(space, "/")?;
                    rows.iter_mut()
                        .find(|n| n.name == SCRIPT[1..])
                        .unwrap()
                        .version = "changed".into();
                    let scope = engine.scope();
                    engine.cache.remember(&scope, "/", rows)?;
                }
                Ok(file)
            });
            assert!(result.is_err());
            assert!(!script(shared).cached);
            assert_eq!(count(), before);
        }
    }

    #[test]
    fn parent_refresh_cancels_only_replaced_directories() {
        for replace in [false, true] {
            let (_tmp, app) = fixture();
            let shared = &app.shared;
            let result = shared.fetch_index(FOLDER, true, |src, space, path| {
                assert!(shared.engine.try_lock().is_ok());
                shared.fetch_index("/", true, |source, view, parent| {
                    let mut rows = source.listing(view, parent)?;
                    if replace {
                        rows.iter_mut().find(|n| n.name == FOLDER[1..]).unwrap().id = "new".into();
                    }
                    Ok(rows)
                })?;
                src.listing(space, path)
            });
            assert_eq!(result.is_err(), replace);
            let engine = shared.lock().unwrap();
            assert!(engine.pending.is_empty());
            assert_eq!(
                engine.cache.indexed(&engine.scope(), FOLDER).unwrap(),
                !replace
            );
        }
    }
}
