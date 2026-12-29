// SPDX-License-Identifier: MIT
//! Version-checked, per-file writeback for an explicitly writable FUSE link.
//! Never walk a subtree or edit an immutable cache object. A draft outlives
//! the process until its revision has been acknowledged by Drive.
use super::*;
use crate::source::{Member, Node, Upload};
use libc::{EBADF, EBUSY, EEXIST, EINVAL, EIO, EISDIR, ENOENT, ENOTDIR, EPERM, EROFS, ESTALE};
use std::{
    fs::{self, OpenOptions},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    sync::atomic::{AtomicBool, Ordering},
};

// The daemon owns the data-directory lock before this runs. Each leftover
// is a previous process's draft, never an instruction to retry a write.
pub(crate) fn leftovers(root: &Path) -> HashSet<PathBuf> {
    let parent = root.join("pending");
    if parent.is_symlink() {
        return HashSet::new();
    }
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name().as_encoded_bytes().starts_with(b"edit-")
                && e.file_type().is_ok_and(|t| t.is_dir())
        })
        .map(|e| e.path().join("data"))
        .filter(|file| file.symlink_metadata().is_ok_and(|m| m.is_file()))
        .collect()
}

type Fs<T> = std::result::Result<T, i32>;
fn lock<T>(value: &Mutex<T>) -> Fs<MutexGuard<'_, T>> {
    value.lock().map_err(|_| EIO)
}
fn io<T>(result: io::Result<T>) -> Fs<T> {
    result.map_err(|e| e.raw_os_error().unwrap_or(EIO))
}
fn split(path: &str) -> Fs<(&str, &str)> {
    let (dir, name) = path.rsplit_once('/').ok_or(EINVAL)?;
    if name.is_empty() {
        return Err(EISDIR);
    }
    Ok((if dir.is_empty() { "/" } else { dir }, name))
}
fn safe_path(path: &str) -> Fs<()> {
    check_path(path).map_err(|_| EINVAL)?;
    if path == "/" {
        return Err(EISDIR);
    }
    for name in path[1..].split('/') {
        if name.len() > 255
            || name.contains('\\')
            || name.chars().any(char::is_control)
            || name.trim() != name
            || matches!(
                name,
                ".pinedock-history" | ".DS_Store" | "@eaDir" | "#recycle" | ".directory"
            )
            || name.starts_with(".Trash")
            || name.starts_with(".fuse_hidden")
        {
            return Err(EPERM);
        }
    }
    Ok(())
}

// GTK/GIO writes a sibling, closes it, and then renames it over the original.
// These names are private to this mount. They must never reach the NAS.
fn scratch(name: &str) -> bool {
    !name.is_empty()
        && (name.starts_with(".goutputstream-")
            || name.starts_with(".goutputstream.")
            || name.starts_with(".~lock.")
            || name.starts_with("~$")
            || name.starts_with(".#")
            || (name.starts_with('.')
                && (name.ends_with(".swp") || name.ends_with(".swx") || name.ends_with(".tmp"))))
}

fn sync_dir(dir: &Path) -> Fs<()> {
    io(io(File::open(dir))?.sync_all())
}
fn create(path: &Path) -> Fs<File> {
    io(OpenOptions::new()
        .read(true)
        .write(true)
        .mode(0o600)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path))
}
fn copy_bytes(from: &File, to: &File) -> Fs<()> {
    let mut offset = 0u64;
    let mut buf = vec![0; 128 * 1024];
    loop {
        let n = io(from.read_at(&mut buf, offset))?;
        if n == 0 {
            break;
        }
        io(to.write_all_at(&buf[..n], offset))?;
        offset += n as u64;
    }
    if offset != io(from.metadata())?.len() {
        return Err(EIO);
    }
    Ok(())
}

struct Stage {
    dir: PathBuf,
    file: File,
}
impl Stage {
    fn new(root: &Path, scope: &str, path: &str, base: Option<&Node>) -> Fs<Self> {
        cache::private(root).map_err(|_| EIO)?;
        sync_dir(root.parent().ok_or(EINVAL)?)?;
        let dir = io(tempfile::Builder::new().prefix("edit-").tempdir_in(root))?;
        let file = create(&dir.path().join("data"))?;
        let info = create(&dir.path().join("info.json"))?;
        let metadata =
            json!({"scope":scope,"path":path,"base":base,"created":chrono::Utc::now().timestamp()});
        serde_json::to_writer(&info, &metadata).map_err(|_| EIO)?;
        io(info.sync_all())?;
        io(file.sync_all())?;
        sync_dir(dir.path())?;
        sync_dir(root)?;
        // TempDir cleanup ends here. Even a process crash or unmount during
        // the reply cannot discard an edit whose outcome is uncertain.
        Ok(Self {
            dir: dir.keep(),
            file,
        })
    }
    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }
    fn remove(self) {
        // Remove only our own known files. No recursive cleanup of user data.
        if fs::remove_file(self.data()).is_ok() {
            let _ = fs::remove_file(self.dir.join("info.json"));
            let _ = fs::remove_dir(self.dir);
        }
    }
    fn retarget(&self, path: &str, base: Option<&Node>) -> Fs<()> {
        let dest = self.dir.join("info.json");
        let mut meta: Value = serde_json::from_reader(io(File::open(&dest))?).map_err(|_| EIO)?;
        meta["path"] = json!(path);
        meta["base"] = json!(base);
        let tmp = io(NamedTempFile::new_in(&self.dir))?;
        serde_json::to_writer(tmp.as_file(), &meta).map_err(|_| EIO)?;
        io(tmp.as_file().sync_all())?;
        io(tmp.persist(dest).map_err(|e| e.error))?;
        sync_dir(&self.dir)
    }
}

struct Draft {
    remote: String,
    parent: Option<String>,
    base: Option<Node>,
    original: Option<File>,
    stage: Option<Stage>,
    dirty: bool,
    failed: Option<i32>,
    append: bool,
    // A scratch file can replace only a file that was already present in
    // this exact revision when the scratch file was created.
    siblings: Option<HashMap<String, (String, String)>>,
}
struct Writer {
    id: Option<u64>,
    draft: Arc<Mutex<Draft>>,
}
type DraftRef = Arc<Mutex<Draft>>;

pub(crate) struct Editor {
    shared: Shared,
    link: links::Link,
    scope: String,
    generation: u64,
    root: PathBuf,
    anchor: Option<String>,
    sealed: AtomicBool,
    // Only references are copied under this lock. Each file has its own
    // gate, so a slow fsync doesn't block readers of unrelated files.
    files: Mutex<HashMap<String, Writer>>,
    // Some editors close the read fd long before opening the writer. A
    // directory refresh must not be mistaken for reading the new contents.
    seen: Mutex<HashMap<String, (String, String)>>,
}
impl Editor {
    pub(crate) fn new(shared: &Shared, link: &links::Link) -> Result<Self> {
        let shared = shared.bind(&link.space);
        let (scope, generation, root, source) = {
            let e = shared.lock()?;
            if !link.lazy()
                || !e.settings.links.contains(link)
                || !e.settings.allows(&link.space, Some(&link.path))
                || !e.source.writable(&link.space)
            {
                return Err(tr("当前文件夹为只读。").into());
            }
            (
                shared.scope(&e),
                e.generation,
                e.root.clone(),
                e.source.clone(),
            )
        };
        let mut editor = Self {
            shared,
            link: link.clone(),
            scope,
            generation,
            root,
            anchor: None,
            sealed: AtomicBool::new(false),
            files: Mutex::default(),
            seen: Mutex::default(),
        };
        if link.path != "/" {
            editor.anchor = Some(
                editor
                    .dir_id(&source, &link.path)
                    .map_err(|_| tr(CHANGED))?,
            );
        }
        Ok(editor)
    }
    pub(crate) fn idle(&self) -> bool {
        self.files
            .try_lock()
            .is_ok_and(|files| files.values().all(|w| w.id.is_none()))
    }
    pub(crate) fn seal(&self) {
        self.sealed.store(true, Ordering::Release);
    }
    fn source(&self) -> Fs<Source> {
        if self.sealed.load(Ordering::Acquire) {
            return Err(EROFS);
        }
        let e = self.shared.lock().map_err(|_| EIO)?;
        if self.generation != e.generation
            || self.scope != self.shared.scope(&e)
            || !e.settings.links.contains(&self.link)
            || !e.settings.allows(&self.link.space, Some(&self.link.path))
            || !e.source.writable(&self.link.space)
        {
            return Err(EROFS);
        }
        Ok(e.source.clone())
    }
    fn remote(&self, path: &str) -> Fs<String> {
        safe_path(path)?;
        Ok(format!("{}{}", self.link.path.trim_end_matches('/'), path))
    }
    fn members(&self, source: &Source, parent: &str) -> Fs<Vec<Member>> {
        source.members(&self.link.space, parent).map_err(|_| EIO)
    }
    fn unique(rows: &[Member], name: &str) -> Fs<Option<Node>> {
        let folded = name.to_lowercase();
        let mut hits = rows.iter().filter(|r| r.name().to_lowercase() == folded);
        let first = hits.next();
        if hits.next().is_some() {
            return Err(EEXIST);
        }
        match first {
            Some(Member::Entry(n)) if n.name == name => Ok(Some(n.clone())),
            Some(_) => Err(EEXIST),
            None => Ok(None),
        }
    }
    fn dir_id(&self, source: &Source, path: &str) -> Fs<String> {
        let (parent, leaf) = split(path)?;
        let node = Self::unique(&self.members(source, parent)?, leaf)?.ok_or(ENOENT)?;
        if !node.dir {
            return Err(ENOTDIR);
        }
        Ok(node.id)
    }
    fn parent(&self, source: &Source, parent: &str) -> Fs<Option<String>> {
        if parent == "/" {
            return Ok(None);
        }
        let id = self.dir_id(source, parent)?;
        if let Some(anchor) = &self.anchor {
            let current = if parent == self.link.path {
                id.clone()
            } else {
                self.dir_id(source, &self.link.path)?
            };
            if *anchor != current {
                return Err(ESTALE);
            }
        }
        Ok(Some(id))
    }
    fn known(&self, path: &str) -> Fs<Option<DraftRef>> {
        Ok(lock(&self.files)?.get(path).map(|w| w.draft.clone()))
    }
    fn by_id(&self, id: u64) -> Fs<DraftRef> {
        lock(&self.files)?
            .values()
            .find(|w| w.id == Some(id))
            .map(|w| w.draft.clone())
            .ok_or(EBADF)
    }
    fn busy(&self, path: &str) -> Fs<bool> {
        let folded = path.to_lowercase();
        Ok(lock(&self.files)?
            .keys()
            .any(|p| Path::new(&p.to_lowercase()).starts_with(&folded)))
    }
    fn remember(&self, remote: &str, node: &Node) -> Fs<()> {
        lock(&self.seen)?.insert(remote.into(), (node.id.clone(), node.version.clone()));
        Ok(())
    }
    fn check_seen(&self, remote: &str, node: Option<&Node>) -> Fs<()> {
        let changed = lock(&self.seen)?
            .get(remote)
            .is_some_and(|(id, ver)| node.is_none_or(|n| *id != n.id || *ver != n.version));
        if changed {
            self.invalidate();
            return Err(ESTALE);
        }
        Ok(())
    }
    fn invalidate(&self) {
        if let Ok(mut engine) = self.shared.lock() {
            engine.invalidate(&self.scope);
        }
    }
    fn report(&self, draft: &Draft) {
        if let Some(stage) = &draft.stage
            && let Ok(mut e) = self.shared.lock()
        {
            e.recoveries.insert(stage.data());
            e.log(&trf!("未提交的改动保存在 {}", stage.data().display()));
        }
    }

    // The FUSE namespace gate serializes open-for-write, rename and mkdir.
    pub(crate) fn begin(&self, path: &str, id: u64, flags: i32, create: bool) -> Fs<()> {
        let remote = self.remote(path)?;
        let source = self.source()?;
        if self.busy(path)? {
            return Err(if create { EEXIST } else { EBUSY });
        }
        let (dir, leaf) = split(&remote)?;
        let parent = self.parent(&source, dir)?;
        let rows = self.members(&source, dir)?;
        let base = Self::unique(&rows, leaf)?;
        if base.as_ref().is_some_and(|n| n.dir) {
            return Err(EISDIR);
        }
        // FUSE sends create only for a negative lookup. Never reinterpret
        // a file arriving in the meantime as a request to overwrite it.
        if create && base.is_some() {
            self.invalidate();
            return Err(EEXIST);
        }
        if !create && base.is_none() {
            self.invalidate();
            return Err(ENOENT);
        }
        if create || flags & libc::O_TRUNC != 0 {
            self.check_seen(&remote, base.as_ref())?;
        }
        let siblings = if scratch(leaf) {
            if base.is_some() {
                return Err(EPERM);
            }
            Some(
                rows.into_iter()
                    .filter_map(|r| match r {
                        Member::Entry(n) if !n.dir => Some((n.name, (n.id, n.version))),
                        _ => None,
                    })
                    .collect(),
            )
        } else {
            None
        };
        let mut draft = Draft {
            remote,
            parent,
            base,
            original: None,
            stage: None,
            dirty: false,
            failed: None,
            append: flags & libc::O_APPEND != 0,
            siblings,
        };
        if create || flags & libc::O_TRUNC != 0 {
            self.stage(&mut draft, true)?;
            draft.dirty = true;
        }
        lock(&self.files)?.insert(
            path.into(),
            Writer {
                id: Some(id),
                draft: Arc::new(Mutex::new(draft)),
            },
        );
        Ok(())
    }
    fn original<'a>(&self, draft: &'a mut Draft) -> Fs<&'a File> {
        if draft.original.is_none() {
            let node = draft.base.as_ref().ok_or(ENOENT)?;
            let (dir, _) = split(&draft.remote)?;
            // A cache hit may still refer to a different revision. Refresh
            // just this parent if needed, then acquire exactly the open base.
            let lookup = || -> Fs<Option<Entry>> {
                let e = self.shared.lock().map_err(|_| EIO)?;
                Ok(e.cache
                    .lookup(&self.scope, &draft.remote, None)
                    .ok()
                    .filter(|item| {
                        item.node.id == node.id && item.node.version == node.version && !item.stale
                    }))
            };
            let entry = match lookup()? {
                Some(e) => e,
                None => {
                    self.shared.ensure_index(dir, true).map_err(|_| EIO)?;
                    lookup()?.ok_or(ESTALE)?
                }
            };
            let file = self.shared.acquire(&entry, false).map_err(|_| ESTALE)?;
            if io(file.metadata())?.len() != node.size as u64 {
                return Err(ESTALE);
            }
            draft.original = Some(file);
        }
        draft.original.as_ref().ok_or(EIO)
    }
    fn stage<'a>(&self, draft: &'a mut Draft, empty: bool) -> Fs<&'a Stage> {
        if let Some(errno) = draft.failed {
            return Err(errno);
        }
        if draft.stage.is_none() {
            let stage = Stage::new(
                &self.root.join("pending"),
                &self.scope,
                &draft.remote,
                draft.base.as_ref(),
            )?;
            if !empty && draft.base.is_some() {
                let copied = self
                    .original(draft)
                    .and_then(|f| copy_bytes(f, &stage.file));
                if let Err(errno) = copied {
                    // No user bytes have been accepted yet.
                    stage.remove();
                    return Err(errno);
                }
            }
            draft.stage = Some(stage);
        }
        draft.stage.as_ref().ok_or(EIO)
    }
    fn read_snapshot(&self, draft: &mut Draft) -> Fs<File> {
        if let Some(stage) = &draft.stage {
            return io(stage.file.try_clone());
        }
        let file = io(self.original(draft)?.try_clone())?;
        self.remember(&draft.remote, draft.base.as_ref().ok_or(ESTALE)?)?;
        Ok(file)
    }
    pub(crate) fn reader(&self, id: u64) -> Fs<File> {
        let slot = self.by_id(id)?;
        let mut draft = lock(&slot)?;
        self.read_snapshot(&mut draft)
    }
    pub(crate) fn open_reader(&self, path: &str, remote: &str) -> Fs<File> {
        if let Some(slot) = self.known(path)? {
            let mut draft = lock(&slot)?;
            return self.read_snapshot(&mut draft);
        }
        let (file, node) = self.shared.open_version(remote).map_err(|_| EIO)?;
        self.remember(remote, &node)?;
        Ok(file)
    }
    pub(crate) fn metadata(&self, path: &str) -> Fs<Option<(i64, i64)>> {
        let Some(slot) = self.known(path)? else {
            return Ok(None);
        };
        let draft = lock(&slot)?;
        if let Some(stage) = &draft.stage {
            let meta = io(stage.file.metadata())?;
            return Ok(Some((meta.size() as i64, meta.mtime())));
        }
        Ok(draft.base.as_ref().map(|n| (n.size, n.mtime)))
    }
    pub(crate) fn include_pending(&self, dir: &str, rows: &mut Vec<Value>) -> Fs<()> {
        let files = lock(&self.files)?;
        for path in files.keys() {
            let (parent, name) = split(path)?;
            if parent == dir && !rows.iter().any(|r| r["name"] == name) {
                // getattr reads the current size from the draft itself.
                rows.push(json!({"name":name,"dir":false,"mtime":0,"size":0}));
            }
        }
        Ok(())
    }
    fn mutate(&self, id: u64, empty: bool, f: impl FnOnce(&File, bool) -> Fs<()>) -> Fs<()> {
        let slot = self.by_id(id)?;
        let mut draft = lock(&slot)?;
        self.check_seen(&draft.remote, draft.base.as_ref())?;
        let append = draft.append;
        if !draft.dirty
            && let Some(stage) = &draft.stage
        {
            // A previous fsync advanced the NAS revision on this same fd.
            stage.retarget(&draft.remote, draft.base.as_ref())?;
        }
        let result = self
            .stage(&mut draft, empty)
            .and_then(|stage| f(&stage.file, append));
        // A failed short write must never publish a truncated prefix on close.
        draft.dirty = true;
        if let Err(errno) = result {
            draft.failed = Some(errno);
            self.report(&draft);
        }
        result
    }
    pub(crate) fn write(&self, id: u64, bytes: &[u8], offset: u64) -> Fs<()> {
        self.mutate(id, false, |file, append| {
            let at = if append {
                io(file.metadata())?.len()
            } else {
                offset
            };
            if at.saturating_add(bytes.len() as u64) > i64::MAX as u64 {
                return Err(libc::EFBIG);
            }
            io(file.write_all_at(bytes, at))
        })
    }
    pub(crate) fn truncate(&self, id: u64, len: u64) -> Fs<()> {
        self.mutate(id, len == 0, |file, _| io(file.set_len(len)))
    }
    fn backup(&self, draft: &mut Draft) -> Fs<()> {
        if draft.base.is_none() {
            return Ok(());
        }
        // Before replacing an existing revision, retain its verified bytes
        // separately from both the LRU and the user's uncommitted edit.
        self.original(draft)?;
        let history = Stage::new(
            &self.root.join("history"),
            &self.scope,
            &draft.remote,
            draft.base.as_ref(),
        )?;
        let original = draft.original.as_ref().ok_or(EIO)?;
        if let Err(errno) =
            copy_bytes(original, &history.file).and_then(|_| io(history.file.sync_all()))
        {
            history.remove();
            return Err(errno);
        }
        Ok(())
    }
    /// The verifier has already downloaded this exact revision. Reuse that
    /// immutable copy if the parent still lists it, never the open draft.
    fn keep_verified(
        &self,
        path: &str,
        node: &Node,
        staging: tempfile::TempDir,
        digest: String,
    ) -> Result<File> {
        let parent = path.rsplit_once('/').ok_or(tr(CHANGED))?.0;
        self.shared
            .ensure_index(if parent.is_empty() { "/" } else { parent }, false)?;
        let entry = self.shared.lock()?.cache.lookup(&self.scope, path, None)?;
        if entry.stale || entry.node.id != node.id || entry.node.version != node.version {
            return Err(tr(CHANGED).into());
        }
        self.shared.acquire_with(&entry, false, |transfer, _, _| {
            transfer.accept(staging, digest)
        })
    }
    fn commit(&self, draft: &mut Draft) -> Fs<()> {
        if let Some(e) = draft.failed {
            return Err(e);
        }
        if !draft.dirty {
            return Ok(());
        }
        let stage = draft.stage.as_ref().ok_or(EIO)?;
        io(stage.file.sync_all())?;
        if draft.siblings.is_some() {
            return Ok(());
        }
        self.check_seen(&draft.remote, draft.base.as_ref())?;
        let data = stage.data();
        let size = io(stage.file.metadata())?.len();
        let source = self.source()?;
        let (dir, leaf) = split(&draft.remote)?;
        if self.parent(&source, dir)? != draft.parent {
            return Err(ESTALE);
        }
        // Don't fetch a superseded version just to back it up. The protocol
        // checks again after the backup, immediately before publishing.
        if let Some(expected) = &draft.base {
            let current = Self::unique(&self.members(&source, dir)?, leaf)?.ok_or(ESTALE)?;
            if current.dir || current.id != expected.id || current.version != expected.version {
                return Err(ESTALE);
            }
        }
        self.backup(draft)?;
        let staging = self
            .shared
            .lock()
            .map_err(|_| EIO)?
            .cache
            .stage_readback(size)
            .map_err(|_| EIO)?;
        // upload() re-lists the parent under the protocol's gate, validates
        // id/revision or absence, and checks the final transfer receipt.
        let result = source.upload(
            &self.link.space,
            &draft.remote,
            draft.base.as_ref(),
            &data,
            draft.parent.as_deref(),
            Upload::Mounted(&staging.path().join("complete")),
        );
        self.invalidate();
        let (node, digest) = result.map_err(|_| EIO)?;
        self.remember(&draft.remote, &node)?;
        // A cache miss after a confirmed commit must not trigger a retry.
        draft.original =
            digest.and_then(|hash| self.keep_verified(&draft.remote, &node, staging, hash).ok());
        draft.base = Some(node);
        draft.dirty = false;
        if let Ok(mut e) = self.shared.lock() {
            e.log(&trf!("已同步 {}", draft.remote));
        }
        Ok(())
    }
    fn finish(&self, draft: &mut Draft) -> Fs<()> {
        if let Some(errno) = draft.failed {
            return Err(errno);
        }
        let result = self.commit(draft);
        if let Err(errno) = result {
            draft.failed = Some(errno);
            self.invalidate();
            self.report(draft);
        }
        result
    }
    pub(crate) fn flush(&self, id: u64) -> Fs<()> {
        let slot = self.by_id(id)?;
        let mut draft = lock(&slot)?;
        self.finish(&mut draft)
    }
    pub(crate) fn release(&self, id: u64) -> Fs<()> {
        let mut files = lock(&self.files)?;
        let name = files
            .iter()
            .find(|(_, w)| w.id == Some(id))
            .map(|(s, _)| s.clone())
            .ok_or(EBADF)?;
        let slot = files.get(&name).ok_or(EBADF)?.draft.clone();
        let mut draft = lock(&slot)?;
        if draft.siblings.is_some() {
            files.get_mut(&name).ok_or(EBADF)?.id = None;
            return Ok(());
        }
        files.remove(&name);
        drop(files);
        if draft.failed.is_some() || draft.dirty {
            // FUSE release has no reliable error channel. Never upload on
            // release or retry an ambiguous fsync. Keep the durable draft.
            if draft.failed.is_none() {
                self.report(&draft);
            }
        } else if let Some(stage) = draft.stage.take() {
            stage.remove();
        }
        Ok(())
    }

    pub(crate) fn mkdir(&self, path: &str) -> Fs<()> {
        let remote = self.remote(path)?;
        let source = self.source()?;
        if self.busy(path)? {
            return Err(EEXIST);
        }
        let (dir, name) = split(&remote)?;
        if scratch(name) {
            return Err(EPERM);
        }
        let parent = self.parent(&source, dir)?;
        if Self::unique(&self.members(&source, dir)?, name)?.is_some() {
            return Err(EEXIST);
        }
        let result = source.mkdir(&self.link.space, &remote, parent.as_deref());
        self.invalidate();
        result.map(|_| ()).map_err(|_| EIO)
    }
    pub(crate) fn unlink(&self, path: &str) -> Fs<()> {
        // Only discard a local-only scratch name. No Drive remove operation.
        let mut files = lock(&self.files)?;
        let entry = files.get(path).ok_or(EPERM)?;
        if entry.id.is_some() {
            return Err(EBUSY);
        }
        let slot = entry.draft.clone();
        let mut draft = lock(&slot)?;
        if draft.siblings.is_none() {
            return Err(EPERM);
        }
        files.remove(path);
        drop(files);
        if draft.failed.is_none()
            && let Some(stage) = draft.stage.take()
        {
            stage.remove();
        }
        Ok(())
    }
    fn publish_scratch(
        &self,
        from: &str,
        to: &str,
        remote: String,
        target: Option<Node>,
        parent: Option<String>,
    ) -> Fs<()> {
        let mut files = lock(&self.files)?;
        let entry = files.get(from).ok_or(ENOENT)?;
        let slot = entry.draft.clone();
        let mut draft = lock(&slot)?;
        let siblings = draft.siblings.as_ref().ok_or(EBUSY)?;
        let (dir, name) = split(&remote)?;
        if split(&draft.remote)?.0 != dir || parent != draft.parent {
            return Err(libc::EXDEV);
        }
        let present = target.as_ref().map(|n| (n.id.clone(), n.version.clone()));
        if target.as_ref().is_some_and(|n| n.dir) || siblings.get(name) != present.as_ref() {
            draft.failed = Some(ESTALE);
            self.report(&draft);
            return Err(ESTALE);
        }
        if let Some(errno) = draft.failed {
            return Err(errno);
        }
        draft
            .stage
            .as_ref()
            .ok_or(EIO)?
            .retarget(&remote, target.as_ref())?;
        draft.siblings = None;
        draft.remote = remote;
        draft.base = target;
        let entry = files.remove(from).ok_or(ENOENT)?;
        let closed = entry.id.is_none();
        files.insert(to.into(), entry);
        drop(files);
        let result = self.finish(&mut draft);
        drop(draft);
        if closed || result.is_err() {
            let mut files = lock(&self.files)?;
            if let Some(entry) = files.remove(to) {
                if !closed {
                    files.insert(from.into(), entry);
                } else if result.is_ok()
                    && let Some(stage) = lock(&slot)?.stage.take()
                {
                    stage.remove();
                }
            }
        }
        result
    }
    pub(crate) fn rename(&self, from: &str, to: &str, flags: u32) -> Fs<()> {
        if flags & !libc::RENAME_NOREPLACE != 0 {
            return Err(EINVAL);
        }
        let old = self.remote(from)?;
        let new = self.remote(to)?;
        let source = self.source()?;
        if from == to {
            return Ok(());
        }
        if self.busy(to)? {
            return Err(EBUSY);
        }
        let (src, old_name) = split(&old)?;
        let (dst, new_name) = split(&new)?;
        if scratch(new_name) {
            return Err(EPERM);
        }
        let dp = self.parent(&source, dst)?;
        let target = Self::unique(&self.members(&source, dst)?, new_name)?;
        if target.is_some() && flags != 0 {
            return Err(EEXIST);
        }
        if scratch(old_name) {
            return self.publish_scratch(from, to, new, target, dp);
        }
        if target.is_some() {
            return Err(EEXIST);
        }
        if self.busy(from)? {
            return Err(EBUSY);
        }
        let sp = self.parent(&source, src)?;
        let node = Self::unique(&self.members(&source, src)?, old_name)?.ok_or(ENOENT)?;
        self.check_seen(&old, Some(&node))?;
        self.check_seen(&new, None)?;
        let result = source.rename(
            &self.link.space,
            sproto::read_session::RenameTarget {
                from: &old,
                to: &new,
                file_id: &node.id,
                revision: &node.version,
                directory: node.dir,
                source_parent: sp.as_deref(),
                destination_parent: dp.as_deref(),
            },
        );
        self.invalidate();
        let after = result.map_err(|_| EIO)?;
        lock(&self.seen)?.retain(|s, _| !Path::new(s).starts_with(&old));
        if !after.dir {
            self.remember(&new, &after)?;
        }
        Ok(())
    }
}
