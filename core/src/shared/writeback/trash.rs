// SPDX-License-Identifier: MIT
//! Mount-local freedesktop trash. Metadata stays on this machine; the Drive
//! object is moved once to its recoverable name in the original directory.
//! A missing record can never trigger a remote write.
use super::*;

const LIMIT: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
struct Record {
    path: String,
    id: String,
    dir: bool,
    size: i64,
    mtime: i64,
}

pub(super) struct DesktopTrash {
    root: PathBuf,
    pub(super) prefix: String,
    pub(super) enabled: bool,
    handles: Mutex<HashMap<u64, File>>,
}

impl DesktopTrash {
    pub(super) fn new(root: &Path, scope: &str, link: &links::Link) -> Self {
        let key = Sha256::digest(format!("{scope}\0{}\0{}", link.path, link.name));
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        Self {
            root: root.join(format!("trash-{key:x}")),
            prefix: format!("/.Trash-{uid}"),
            enabled: true,
            handles: Mutex::new(HashMap::new()),
        }
    }
    pub(super) fn idle(&self) -> bool {
        self.handles.try_lock().is_ok_and(|h| h.is_empty())
    }
    pub(super) fn relative<'a>(&self, path: &'a str) -> Option<&'a str> {
        if !self.enabled {
            return None;
        }
        path.strip_prefix(&self.prefix)
            .filter(|p| p.is_empty() || p.starts_with('/'))
    }
    fn dir(&self, name: &str) -> Fs<PathBuf> {
        let dir = self.root.join(name);
        cache::private(&self.root).map_err(|_| EIO)?;
        cache::private(&dir).map_err(|_| EIO)?;
        Ok(dir)
    }
    fn leaf<'a>(&self, path: &'a str, kind: &str) -> Fs<&'a str> {
        let (parent, name) = split(path)?;
        if parent != kind
            || matches!(name, "." | "..")
            || name.len() > 255
            || name.chars().any(char::is_control)
        {
            return Err(EPERM);
        }
        Ok(name)
    }
    fn info(&self, path: &str) -> Fs<PathBuf> {
        let name = self.leaf(path, "/info")?;
        // GLib writes metadata via a sibling ending in six random ASCII
        // characters before replacing its own empty reservation.
        if !name.ends_with(".trashinfo") && !Self::temporary(name) {
            return Err(EPERM);
        }
        Ok(self.dir("info")?.join(name))
    }
    fn temporary(name: &str) -> bool {
        name.rsplit_once(".trashinfo.")
            .is_some_and(|(base, suffix)| {
                !base.is_empty()
                    && suffix.len() == 6
                    && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            })
    }
    fn editable_info(&self, relative: &str) -> Fs<PathBuf> {
        let path = self.info(relative)?;
        if let Some(name) = self.leaf(relative, "/info")?.strip_suffix(".trashinfo")
            && io(self.record_file(&format!("/files/{name}"))?.try_exists())?
        {
            return Err(EPERM);
        }
        Ok(path)
    }
    fn publish_info(&self, from: &str, to: &str, flags: u32) -> Fs<()> {
        let name = self.leaf(to, "/info")?;
        let src = self.leaf(from, "/info")?;
        if !name.ends_with(".trashinfo")
            || !Self::temporary(src)
            || src.rsplit_once('.').map(|(p, _)| p) != Some(name)
        {
            return Err(EPERM);
        }
        let from = self.info(from)?;
        let to = self.editable_info(to)?;
        if !io(from.symlink_metadata())?.is_file() {
            return Err(EPERM);
        }
        if io(to.try_exists())? {
            if flags != 0 {
                return Err(EEXIST);
            }
            let old = io(to.symlink_metadata())?;
            if !old.is_file() || old.len() != 0 {
                return Err(EEXIST);
            }
        }
        io(fs::rename(&from, &to))?;
        sync_dir(to.parent().ok_or(EIO)?)
    }
    fn record_file(&self, alias: &str) -> Fs<PathBuf> {
        let name = self.leaf(alias, "/files")?;
        Ok(self.dir("records")?.join(name))
    }
    fn record(&self, alias: &str) -> Fs<Record> {
        let file = io(File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.record_file(alias)?))?;
        let meta = io(file.metadata())?;
        if !meta.is_file() || meta.len() > LIMIT {
            return Err(EIO);
        }
        let item: Record = serde_json::from_reader(file).map_err(|_| EIO)?;
        let (dir, name) = split(&item.path)?;
        if !protected(name) || protected(dir) || safe_path(&item.path).is_err() {
            return Err(EIO);
        }
        Ok(item)
    }
    fn resolve<'a>(&self, relative: &'a str) -> Fs<(Record, &'a str)> {
        let path = relative.strip_prefix("/files/").ok_or(ENOENT)?;
        let root = path.split('/').next().ok_or(ENOENT)?;
        let rec = self.record(&format!("/files/{root}"))?;
        let suffix = &path[root.len()..];
        if !suffix.is_empty() {
            if !rec.dir {
                return Err(ENOTDIR);
            }
            check_path(suffix).map_err(|_| EINVAL)?;
        }
        Ok((rec, suffix))
    }
    pub(super) fn begin(&self, relative: &str, id: u64, flags: i32, create: bool) -> Fs<()> {
        let path = self.editable_info(relative)?;
        let file = io(OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(create)
            .truncate(flags & libc::O_TRUNC != 0)
            .append(flags & libc::O_APPEND != 0)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(path))?;
        if !io(file.metadata())?.is_file() {
            return Err(EINVAL);
        }
        lock(&self.handles)?.insert(id, file);
        Ok(())
    }
    pub(super) fn file(&self, id: u64) -> Fs<Option<File>> {
        lock(&self.handles)?
            .get(&id)
            .map(|file| io(file.try_clone()))
            .transpose()
    }
    pub(super) fn release(&self, id: u64) -> Fs<bool> {
        Ok(lock(&self.handles)?.remove(&id).is_some())
    }
    pub(super) fn write(&self, file: &File, bytes: &[u8], offset: u64) -> Fs<()> {
        if offset.saturating_add(bytes.len() as u64) > LIMIT {
            return Err(libc::EFBIG);
        }
        io(file.write_all_at(bytes, offset))
    }
    pub(super) fn truncate(&self, file: &File, size: u64) -> Fs<()> {
        if size > LIMIT {
            return Err(libc::EFBIG);
        }
        io(file.set_len(size))
    }
    pub(super) fn mkdir(&self, relative: &str) -> Fs<()> {
        match relative {
            "" | "/info" | "/files" => Err(EEXIST),
            _ => Err(EPERM),
        }
    }
    pub(super) fn unlink(&self, relative: &str) -> Fs<()> {
        // Emptying the desktop trash cannot purge NAS objects or erase
        // metadata that is still needed to restore an active record.
        let info = self.editable_info(relative)?;
        io(fs::remove_file(info))
    }
}

impl Editor {
    fn recycled_path(&self, relative: &str) -> Fs<String> {
        let (entry, suffix) = self.trash.resolve(relative)?;
        let remote = self.remote(&entry.path)?;
        let (dir, _) = split(&remote)?;
        self.shared.ensure_index(dir, false).map_err(|_| EIO)?;
        let live = self.displayed(&remote, None)?;
        if live.id != entry.id || live.dir != entry.dir {
            return Err(ESTALE);
        }
        Ok(format!("{remote}{suffix}"))
    }
    pub(super) fn trash_reader(&self, relative: &str) -> Fs<File> {
        if relative.starts_with("/info/") {
            return io(File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(self.trash.info(relative)?));
        }
        let remote = self.recycled_path(relative)?;
        self.shared.open_file(&remote).map_err(|_| EIO)
    }
    pub(super) fn trash_stat(&self, relative: &str) -> Fs<(bool, i64, i64)> {
        let t = &self.trash;
        if matches!(relative, "" | "/info" | "/files") {
            return Ok((true, 0, 0));
        }
        if relative.starts_with("/info/") {
            let meta = io(t.info(relative)?.symlink_metadata())?;
            if !meta.is_file() {
                return Err(ENOENT);
            }
            return Ok((false, meta.size() as i64, meta.mtime()));
        }
        let (item, suffix) = t.resolve(relative)?;
        if suffix.is_empty() {
            return Ok((item.dir, item.size, item.mtime));
        }
        let remote = self.recycled_path(relative)?;
        self.shared
            .ensure_index(split(&remote)?.0, false)
            .map_err(|_| EIO)?;
        let node = self.displayed(&remote, None).map_err(|_| ENOENT)?;
        Ok((node.dir, node.size, node.mtime))
    }
    pub(crate) fn trash_list(&self, path: &str) -> Fs<Option<Vec<Value>>> {
        let t = &self.trash;
        let Some(rel) = t.relative(path) else {
            return Ok(None);
        };
        if rel.is_empty() {
            return Ok(Some(vec![
                json!({"name":"files","dir":true,"size":0,"mtime":0}),
                json!({"name":"info","dir":true,"size":0,"mtime":0}),
            ]));
        }
        let dir = match rel {
            "/info" => t.dir("info")?,
            "/files" => t.dir("records")?,
            _ => {
                return self
                    .shared
                    .listing(&self.recycled_path(rel)?, false)
                    .map(Some)
                    .map_err(|_| EIO);
            }
        };
        let mut rows = Vec::new();
        for entry in io(fs::read_dir(dir))? {
            let Ok(entry) = entry else { continue };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if let Ok((dir, size, mtime)) = self.trash_stat(&format!("{rel}/{name}")) {
                rows.push(json!({"name":name,"dir":dir,"size":size,"mtime":mtime}));
            }
        }
        Ok(Some(rows))
    }

    pub(super) fn trash_move(&self, from: &str, to: &str, flags: u32) -> Fs<()> {
        if flags & !libc::RENAME_NOREPLACE != 0 {
            return Err(EINVAL);
        }
        let t = &self.trash;
        match (t.relative(from), t.relative(to)) {
            (Some(src), Some(dst)) => {
                self.source()?;
                t.publish_info(src, dst, flags)
            }
            (None, Some(alias)) => {
                let record = t.record_file(alias)?;
                let remote = self.remote(from)?;
                let (dir, leaf) = split(from)?;
                if protected(&remote) || scratch(leaf) {
                    return Err(EPERM);
                }
                if io(record.try_exists())? {
                    return Err(EEXIST);
                }
                let name = t.leaf(alias, "/files")?;
                // The caller reserves its alias by creating this file first.
                // Never parse its contents as a path or as write authority.
                let info = t.info(&format!("/info/{name}.trashinfo"))?;
                if !io(info.symlink_metadata())?.is_file() {
                    return Err(EPERM);
                }
                let node = self.displayed(&remote, None)?;
                let hidden = crate::pairing::trash_name(leaf).map_err(|_| EIO)?;
                let dest = format!("{}/{}", dir.trim_end_matches('/'), hidden);
                let receipt = Record {
                    path: dest.clone(),
                    id: node.id.clone(),
                    dir: node.dir,
                    size: node.size,
                    mtime: node.mtime,
                };
                let stage = io(NamedTempFile::new_in(&t.root))?;
                serde_json::to_writer(stage.as_file(), &receipt).map_err(|_| EIO)?;
                io(stage.as_file().sync_all())?;
                self.move_checked(from, &dest, libc::RENAME_NOREPLACE, Some(&node), true)?;
                // A process interruption can at worst leave the reversible
                // sibling visible in PineDock's per-directory recycle view.
                io(stage.persist_noclobber(&record).map_err(|e| e.error))?;
                sync_dir(record.parent().ok_or(EIO)?)
            }
            (Some(alias), None) => {
                let entry = t.record(alias)?;
                let remote = self.recycled_path(alias)?;
                let expected = self.displayed(&remote, None)?;
                if entry.id != expected.id || entry.dir != expected.dir {
                    return Err(ESTALE);
                }
                self.move_checked(
                    &entry.path,
                    to,
                    libc::RENAME_NOREPLACE,
                    Some(&expected),
                    false,
                )?;
                Ok(())
            }
            _ => Err(EPERM),
        }
    }

    // A restore initiated through the app (or mv -n) may bypass the
    // desktop's trash view. Retire only a record for this exact object.
    pub(super) fn forget_trash(&self, path: &str, node: &Node) {
        let t = &self.trash;
        if !t.root.is_dir() {
            return;
        }
        let Ok(dir) = t.dir("records").and_then(|d| io(fs::read_dir(d))) else {
            return;
        };
        for entry in dir.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let alias = format!("/files/{name}");
            if let Ok(r) = t.record(&alias)
                && r.path == path
                && r.id == node.id
                && fs::remove_file(entry.path()).is_ok()
            {
                let _ = t.unlink(&format!("/info/{name}.trashinfo"));
            }
        }
    }

    pub(super) fn include_trash(&self, dir: &str, rows: &mut Vec<Value>) {
        if dir == "/" && self.trash.enabled && self.trash.root.is_dir() {
            let name = &self.trash.prefix[1..];
            if !rows.iter().any(|row| row["name"] == name) {
                rows.push(json!({"name":name,"dir":true,"size":0,"mtime":0}));
            }
        }
    }
}
