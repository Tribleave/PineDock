// SPDX-License-Identifier: MIT
//! Version-checked, per-file writeback for an explicitly writable FUSE link.
//! Never walk a subtree or edit an immutable cache object. A draft outlives
//! the process until its revision has been acknowledged by Drive.
mod namespace;
mod trash;
use super::*;
use crate::source::{Member, Node, Upload};
use libc::{EBADF, EBUSY, EEXIST, EINVAL, EIO, EISDIR, ENOENT, ENOTDIR, EPERM, EROFS, ESTALE};
use namespace::protected;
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

// Only *new* siblings can be save candidates. A real NAS file named
// notes.part or report.tmp keeps ordinary open/rename semantics. sed uses
// mkstemp("sedXXXXXX"); do not reserve that common shape for other programs.
fn save_candidate(name: &str, creator: i32, flags: i32) -> bool {
    if creator <= 0 {
        return false;
    }
    if name.ends_with(".tmp") || name.ends_with(".part") {
        return true;
    }
    creator > 1
        && flags & libc::O_EXCL != 0
        && name
            .strip_prefix("sed")
            .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        && fs::read_link(format!("/proc/{creator}/exe"))
            .is_ok_and(|p| p.file_name().is_some_and(|n| n == "sed"))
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
    fn new(root: &Path, scope: &str, database: &str, path: &str, base: Option<&Node>) -> Fs<Self> {
        cache::private(root).map_err(|_| EIO)?;
        sync_dir(root.parent().ok_or(EINVAL)?)?;
        let dir = io(tempfile::Builder::new().prefix("edit-").tempdir_in(root))?;
        let file = create(&dir.path().join("data"))?;
        // Recovery must never move or copy a live writer, even if an fsync
        // failed and the application kept the descriptor open.
        io(fs2::FileExt::try_lock_exclusive(&file))?;
        let info = create(&dir.path().join("info.json"))?;
        let metadata = json!({"scope":scope,"database":database,"path":path,"base":base,"phase":"editing","created":chrono::Utc::now().timestamp()});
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
        self.update(|meta| {
            meta["path"] = json!(path);
            meta["base"] = json!(base);
            meta["phase"] = json!("editing");
        })
    }
    fn update(&self, change: impl FnOnce(&mut Value)) -> Fs<()> {
        let dest = self.dir.join("info.json");
        let mut meta: Value = serde_json::from_reader(io(File::open(&dest))?).map_err(|_| EIO)?;
        change(&mut meta);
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
    database: String,
    generation: u64,
    root: PathBuf,
    anchor: Option<String>,
    sealed: AtomicBool,
    trash: trash::DesktopTrash,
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
            if e.settings
                .links
                .iter()
                .position(|l| l == link)
                .is_some_and(|i| e.pending_by_link()[i] > 0)
            {
                return Err(tr("此目录有待恢复的改动").into());
            }
            if protected(&link.path)
                || !link.lazy()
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
            trash: trash::DesktopTrash::new(&root, &scope, link),
            scope,
            database: recovery::database(&source),
            generation,
            root,
            anchor: None,
            sealed: AtomicBool::new(false),
            files: Mutex::default(),
            seen: Mutex::default(),
        };
        // Never shadow an existing remote directory with the desktop trash.
        let remote_trash = format!("{}{}", link.path.trim_end_matches('/'), editor.trash.prefix);
        editor.trash.enabled = editor
            .shared
            .lock()?
            .cache
            .live_node(&editor.scope, &remote_trash, None)
            .is_err();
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
        self.trash.idle()
            && self
                .files
                .try_lock()
                .is_ok_and(|files| files.values().all(|w| w.id.is_none()))
    }
    pub(crate) fn seal(&self) {
        self.sealed.store(true, Ordering::Release);
        // Closed temporary files which were never renamed still belong to
        // the user. Surface them before the in-memory namespace disappears.
        if let Ok(files) = lock(&self.files) {
            for w in files.values() {
                if let Ok(d) = lock(&w.draft)
                    && d.siblings.is_some()
                    && d.dirty
                {
                    self.report(&d);
                }
            }
        }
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
    fn check_unresolved(&self, remote: &str) -> Fs<()> {
        if self
            .shared
            .lock()
            .map_err(|_| EIO)?
            .unresolved(&self.scope, remote)
        {
            return Err(EBUSY);
        }
        Ok(())
    }

    fn staged(&self, path: &str) -> Fs<bool> {
        let Some(slot) = self.known(path)? else {
            return Ok(false);
        };
        Ok(lock(&slot)?.siblings.is_some())
    }

    // LibreOffice closes a newly created empty sibling, reopens it for
    // writing and fsyncs it before the final rename. Reuse the exact same
    // draft and the original snapshot of sibling identities.
    fn reopen_staged(&self, path: &str, id: u64, flags: i32) -> Fs<bool> {
        let mut files = lock(&self.files)?;
        let Some(writer) = files.get_mut(path) else {
            return Ok(false);
        };
        if writer.id.is_some() {
            return Err(EBUSY);
        }
        let mut d = lock(&writer.draft)?;
        if d.siblings.is_none() || d.failed.is_some() {
            return Err(EBUSY);
        }
        if flags & libc::O_TRUNC != 0 {
            io(d.stage.as_ref().ok_or(EIO)?.file.set_len(0))?;
            d.dirty = true;
        }
        d.append = flags & libc::O_APPEND != 0;
        writer.id = Some(id);
        Ok(true)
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
        if let Some(stage) = &draft.stage {
            if draft.failed == Some(ESTALE) {
                let _ = stage.update(|m| m["phase"] = json!("conflict"));
            }
            if let Ok(mut e) = self.shared.lock()
                && e.recoveries.insert(stage.data())
            {
                e.log(&trf!("未提交的改动保存在 {}", stage.data().display()));
            }
        }
    }

    // The FUSE namespace gate serializes open-for-write, rename and mkdir.
    pub(crate) fn begin(&self, path: &str, id: u64, flags: i32, creator: i32) -> Fs<()> {
        let create = creator != 0;
        if let Some(rel) = self.trash.relative(path) {
            self.source()?;
            return self.trash.begin(rel, id, flags, create);
        }
        let remote = self.remote(path)?;
        if protected(&remote) {
            return Err(EPERM);
        }
        let source = self.source()?;
        self.check_unresolved(&remote)?;
        if !create && self.reopen_staged(path, id, flags)? {
            return Ok(());
        }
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
        let siblings = if scratch(leaf) || save_candidate(leaf, creator, flags) {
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
                &self.database,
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
        if let Some(file) = self.trash.file(id)? {
            return Ok(file);
        }
        let slot = self.by_id(id)?;
        let mut draft = lock(&slot)?;
        self.read_snapshot(&mut draft)
    }
    pub(crate) fn open_reader(&self, path: &str, remote: &str) -> Fs<File> {
        if let Some(rel) = self.trash.relative(path) {
            return self.trash_reader(rel);
        }
        if let Some(slot) = self.known(path)? {
            let mut draft = lock(&slot)?;
            return self.read_snapshot(&mut draft);
        }
        let (file, node) = self.shared.open_version(remote).map_err(|_| EIO)?;
        self.remember(remote, &node)?;
        Ok(file)
    }
    pub(crate) fn metadata(&self, path: &str) -> Fs<Option<(bool, i64, i64)>> {
        if let Some(rel) = self.trash.relative(path) {
            return self.trash_stat(rel).map(Some);
        }
        let Some(slot) = self.known(path)? else {
            return Ok(None);
        };
        let draft = lock(&slot)?;
        if let Some(stage) = &draft.stage {
            let meta = io(stage.file.metadata())?;
            return Ok(Some((false, meta.size() as i64, meta.mtime())));
        }
        Ok(draft.base.as_ref().map(|n| (false, n.size, n.mtime)))
    }
    pub(crate) fn include_pending(&self, dir: &str, rows: &mut Vec<Value>) -> Fs<()> {
        let files = lock(&self.files)?;
        self.include_trash(dir, rows);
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
        if let Some(file) = self.trash.file(id)? {
            return self.trash.write(&file, bytes, offset);
        }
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
        if let Some(file) = self.trash.file(id)? {
            return self.trash.truncate(&file, len);
        }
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
            &self.database,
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
        self.check_unresolved(&draft.remote)?;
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
        // Persist intent before the first byte can leave this process. A
        // missing reply is not evidence that a write is safe to repeat.
        draft
            .stage
            .as_ref()
            .ok_or(EIO)?
            .update(|m| m["phase"] = json!("unconfirmed"))?;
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
        if let Some(file) = self.trash.file(id)? {
            return io(file.sync_all());
        }
        let slot = self.by_id(id)?;
        let mut draft = lock(&slot)?;
        self.finish(&mut draft)
    }
    pub(crate) fn release(&self, id: u64) -> Fs<()> {
        if self.trash.release(id)? {
            return Ok(());
        }
        let mut files = lock(&self.files)?;
        let name = files
            .iter()
            .find(|(_, w)| w.id == Some(id))
            .map(|(s, _)| s.clone())
            .ok_or(EBADF)?;
        let slot = files.get(&name).ok_or(EBADF)?.draft.clone();
        let mut draft = lock(&slot)?;
        if draft.siblings.is_some() && draft.failed.is_none() {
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
}
