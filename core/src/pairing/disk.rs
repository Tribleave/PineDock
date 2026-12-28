// SPDX-License-Identifier: MIT
//! Linux directory descriptors anchor all I/O below the folder the user chose.
//! Symlinks, special files and entries on a different device are skipped.
use super::*;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
};

#[derive(Clone, Eq, PartialEq, Serialize, Debug)]
pub(super) enum Local {
    Directory(u64),
    File {
        hash: String,
        size: u64,
        ino: u64,
        links: u64,
    },
    Skip,
}

impl Local {
    pub fn inode(&self) -> Option<u64> {
        match self {
            Self::Directory(ino) | Self::File { ino, links: 1, .. } => Some(*ino),
            _ => None,
        }
    }
    pub fn hash(&self) -> Option<&str> {
        match self {
            Self::File { hash, .. } => Some(hash),
            _ => None,
        }
    }
}

fn no_links() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    opts
}

fn fd(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn directory(path: &Path) -> Result<File> {
    local(
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path),
    )
}

pub(super) fn digest(path: &Path, mut copy: Option<&mut File>) -> Result<Local> {
    let mut file = local(no_links().open(path))?;
    let meta = local(file.metadata())?;
    if !meta.is_file() {
        return Err("仅支持普通文件。".into());
    }
    let stamp = |m: &fs::Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
    let mut hash = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut size = 0;
    loop {
        let n = local(file.read(&mut buf))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        if let Some(w) = copy.as_mut() {
            local(w.write_all(&buf[..n]))?;
        }
        size += n as u64;
    }
    if size != meta.len() || stamp(&meta) != stamp(&local(path.symlink_metadata())?) {
        return Err(CHANGED.into());
    }
    Ok(Local::File {
        hash: format!("{:x}", hash.finalize()),
        ino: meta.ino(),
        links: meta.nlink(),
        size,
    })
}

// renameat2(RENAME_EXCHANGE) leaves the previous file safely in the history
// directory, even if an editor writes to the target during the final swap.
fn exchange(a: &Path, b: &Path) -> Result<()> {
    let cstr = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| CHANGED);
    let (a, b) = (cstr(a)?, cstr(b)?);
    // SAFETY: both byte strings are NUL terminated and live throughout the call.
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if r != 0 {
        return Err("本地文件系统不支持安全交换，或文件已变化。已停止替换。".into());
    }
    Ok(())
}

fn child(dir: &File, name: &str, create: bool) -> Result<File> {
    let path = fd(dir).join(name);
    if create && !local(path.try_exists())? {
        local(fs::DirBuilder::new().mode(0o700).create(&path))?;
    }
    directory(&path)
}

const REHASH_INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    mode: u32,
    links: u64,
}

impl Stamp {
    fn new(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
            mode: m.mode(),
            links: m.nlink(),
        }
    }

    fn stable(&self) -> bool {
        // ctime cannot be restored by an editor preserving mtime. Reject
        // whole-second ctimes and writes in the current coarse clock tick.
        let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
            return false;
        };
        self.ctime.0 >= 0
            && self.ctime.1 > 0
            && now.saturating_sub(Duration::new(self.ctime.0 as u64, self.ctime.1 as u32))
                >= Duration::from_millis(10)
    }
}

fn trusted_fs(dir: &File) -> bool {
    let mut stat = std::mem::MaybeUninit::uninit();
    // SAFETY: dir remains open, and fstatfs initializes the buffer on success.
    let kind = unsafe {
        if libc::fstatfs(dir.as_raw_fd(), stat.as_mut_ptr()) != 0 {
            return false;
        }
        stat.assume_init().f_type
    };
    matches!(
        kind,
        libc::EXT4_SUPER_MAGIC
            | libc::BTRFS_SUPER_MAGIC
            | libc::XFS_SUPER_MAGIC
            | libc::TMPFS_MAGIC
            | libc::F2FS_SUPER_MAGIC
    )
}

struct Cached {
    stamp: Stamp,
    checked: Instant,
    value: Local,
}

/// Owned by one active pair. An entry survives only contiguous scans, and
/// hits never advance the deadline for the next full content check.
#[derive(Default)]
pub(super) struct ScanCache {
    entries: BTreeMap<String, Cached>,
    #[cfg(test)]
    hashes: usize,
}

impl ScanCache {
    #[cfg(test)]
    pub(super) fn hash_count(&self) -> usize {
        self.hashes
    }

    fn read(&mut self, path: &Path) -> Result<Local> {
        #[cfg(test)]
        {
            self.hashes += 1;
        }
        digest(path, None)
    }
}

pub(super) struct Tree {
    root: File,
    device: u64,
    history: Option<File>,
}

impl Tree {
    pub fn open(path: &Path) -> Result<Self> {
        if path.canonicalize().as_deref().ok() != Some(path) {
            return Err("同步路径必须是真实目录，不能经过符号链接。".into());
        }
        let root = directory(path)?;
        let device = local(root.metadata())?.dev();
        Ok(Self {
            root,
            device,
            history: None,
        })
    }

    pub fn identity(&self) -> Result<String> {
        let m = local(self.root.metadata())?;
        Ok(format!("{}:{}", m.dev(), m.ino()))
    }

    // The caller must retain the File for the lifetime of the returned path.
    fn under(root: &File, path: &str, create: bool) -> Result<(File, PathBuf)> {
        let mut dir = local(root.try_clone())?;
        let mut parts = path.split('/').peekable();
        while let Some(name) = parts.next() {
            leaf(name)?;
            if parts.peek().is_none() {
                let target = fd(&dir).join(name);
                return Ok((dir, target));
            }
            dir = child(&dir, name, create)?;
        }
        Err(CHANGED.into())
    }

    pub fn target(&self, path: &str) -> Result<(File, PathBuf)> {
        let (dir, p) = Self::under(&self.root, path, false)?;
        if local(dir.metadata())?.dev() != self.device {
            return Err(CHANGED.into());
        }
        Ok((dir, p))
    }

    fn history(&mut self, path: &str) -> Result<(File, PathBuf)> {
        if self.history.is_none() {
            let dir = child(&self.root, ".pinedock-history", true)?;
            let tmp = local(tempfile::Builder::new().prefix("run-").tempdir_in(fd(&dir)))?;
            self.history = Some(directory(&tmp.keep())?);
        }
        let (parent, dest) = Self::under(self.history.as_ref().unwrap(), path, true)?;
        if local(dest.try_exists())? {
            return Err(CHANGED.into());
        }
        Ok((parent, dest))
    }

    pub fn directory_id(&self, rel: &str) -> Result<u64> {
        let (_parent, path) = self.target(rel)?;
        let m = local(directory(&path)?.metadata())?;
        if m.dev() != self.device {
            return Err(CHANGED.into());
        }
        Ok(m.ino())
    }

    pub(super) fn watch_dir(&self, rel: &str, expected: Option<u64>) -> Result<File> {
        if rel.is_empty() {
            return local(self.root.try_clone());
        }
        let (_parent, path) = self.target(rel)?;
        let dir = directory(&path)?;
        let m = local(dir.metadata())?;
        if m.dev() != self.device || Some(m.ino()) != expected {
            return Err(CHANGED.into());
        }
        Ok(dir)
    }

    pub fn scan(
        &self,
        single: Option<&str>,
        cache: &mut ScanCache,
    ) -> Result<BTreeMap<String, Local>> {
        self.scan_region(single, cache, &Region::all())
    }

    pub fn scan_region(
        &self,
        single: Option<&str>,
        cache: &mut ScanCache,
        region: &Region,
    ) -> Result<BTreeMap<String, Local>> {
        if region.full {
            cache
                .entries
                .retain(|_, r| r.checked.elapsed() < REHASH_INTERVAL);
        }
        let mut found = BTreeMap::new();
        if let Some(name) = single {
            let (_parent, path) = self.target(name)?;
            found.insert(name.into(), cache.read(&path)?);
            return Ok(found);
        }
        let reuse = trusted_fs(&self.root);
        let mut pending = vec![(String::new(), 0usize)];
        while let Some((prefix, depth)) = pending.pop() {
            let handle = if prefix.is_empty() {
                local(self.root.try_clone())?
            } else {
                let (_parent, path) = self.target(&prefix)?;
                directory(&path)?
            };
            let m = local(handle.metadata())?;
            if m.dev() != self.device
                || (!prefix.is_empty() && found.get(&prefix) != Some(&Local::Directory(m.ino())))
            {
                return Err(CHANGED.into());
            }
            for entry in local(fs::read_dir(fd(&handle)))? {
                let entry = local(entry)?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| "发现非 UTF-8 文件名，请先改名。")?;
                leaf(&name)?;
                if hidden(&name) {
                    continue;
                }
                let rel = relative(&prefix, &name);
                if !region.includes(&prefix, &rel) {
                    continue;
                }
                let meta = local(entry.path().symlink_metadata())?;
                let value = if meta.dev() != self.device || meta.is_symlink() {
                    Local::Skip
                } else if meta.is_dir() {
                    if depth >= MAX_DEPTH {
                        return Err(TOO_DEEP.into());
                    }
                    if region.descends(&rel) {
                        pending.push((rel.clone(), depth + 1));
                    }
                    Local::Directory(meta.ino())
                } else if meta.is_file() {
                    let stamp = Stamp::new(&meta);
                    if reuse && stamp.stable() {
                        let record =
                            if let Some(hit) = cache.entries.remove(&rel).filter(|r| {
                                r.stamp == stamp && r.checked.elapsed() < REHASH_INTERVAL
                            }) {
                                hit
                            } else {
                                let value = cache.read(&entry.path())?;
                                if Stamp::new(&local(entry.path().symlink_metadata())?) != stamp {
                                    return Err(CHANGED.into());
                                }
                                Cached {
                                    stamp,
                                    checked: Instant::now(),
                                    value,
                                }
                            };
                        let value = record.value.clone();
                        cache.entries.insert(rel.clone(), record);
                        value
                    } else {
                        cache.entries.remove(&rel);
                        cache.read(&entry.path())?
                    }
                } else {
                    Local::Skip
                };
                found.insert(rel, value);
            }
        }
        cache.entries.retain(|path, _| {
            let parent = path.rsplit_once('/').map_or("", |(p, _)| p);
            !region.includes(parent, path) || matches!(found.get(path), Some(Local::File { .. }))
        });
        Ok(found)
    }

    pub fn mkdir(&self, rel: &str) -> Result<()> {
        let (parent, p) = self.target(rel)?;
        local(fs::DirBuilder::new().mode(0o700).create(p))?;
        local(parent.sync_all())
    }

    pub fn snapshot(
        &self,
        rel: &str,
        expected: &Local,
        work: &Path,
    ) -> Result<tempfile::NamedTempFile> {
        let (_parent, path) = self.target(rel)?;
        let mut tmp = local(tempfile::NamedTempFile::new_in(work))?;
        if &digest(&path, Some(tmp.as_file_mut()))? != expected {
            return Err(CHANGED.into());
        }
        local(tmp.as_file().sync_all())?;
        Ok(tmp)
    }

    pub fn backup_remote(
        &mut self,
        rel: &str,
        base: &str,
        remote: &impl Remote,
        path: &str,
        node: &Node,
    ) -> Result<File> {
        let (parent, dest) = self.history(rel)?;
        let got = remote.get(path, node, &dest)?;
        if got != base || digest(&dest, None)?.hash() != Some(base) {
            return Err("远端原件与上次同步不符，已取消上传。".into());
        }
        let backup = local(no_links().open(&dest))?;
        local(backup.sync_all())?;
        local(parent.sync_all())?;
        Ok(backup)
    }

    pub fn receive(
        &mut self,
        rel: &str,
        expected: Option<&Local>,
        remote: &impl Remote,
        path: &str,
        node: &Node,
        previous: Option<&Base>,
    ) -> Result<(String, u64)> {
        let (parent, target) = self.target(rel)?;
        let tmp = local(
            tempfile::Builder::new()
                .prefix(".pinedock-stage-")
                .tempdir_in(fd(&parent)),
        )?;
        let staged = tmp.path().join("file");
        let basis = match (expected, previous) {
            (Some(old), Some(base))
                if old.hash() == Some(&base.hash) && node.id == base.id && node.size >= 1 << 20 =>
            {
                base.basis(local(no_links().open(&target))?)
            }
            _ => None,
        };
        let got = remote.get_update(path, node, &staged, basis)?;
        let received = digest(&staged, None)?;
        if !matches!(&received,Local::File{hash,size,..} if *hash==got && *size==node.size as u64) {
            return Err("下载校验失败，未更改本地文件。".into());
        }
        let ino = received.inode().ok_or(CHANGED)?;
        let file = local(no_links().open(&staged))?;
        if let Some(old) = expected {
            let (prevdir, prev) = self.history(rel)?;
            let perms = local(target.symlink_metadata())?.permissions();
            use std::os::unix::fs::PermissionsExt;
            local(file.set_permissions(fs::Permissions::from_mode(perms.mode() & 0o777)))?;
            local(file.sync_all())?;
            // Move the new content to a durable, private path *before* swapping.
            // A failed swap can leave a redundant copy, but cannot drop the old file.
            local(fs::hard_link(&staged, &prev))?;
            if &digest(&target, None)? != old {
                return Err(CHANGED.into());
            }
            exchange(&prev, &target)?;
            local(prevdir.sync_all())?;
            if &digest(&prev, None)? != old {
                return Err(
                    "替换时本地文件发生变化，两份内容均已保留。请核对 .pinedock-history。".into(),
                );
            }
        } else {
            local(file.sync_all())?;
            local(fs::hard_link(&staged, &target))?;
        }
        local(parent.sync_all())?;
        Ok((got, ino))
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn warm_scan_expires_and_detects_preserved_mtime_and_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        fs::write(&file, "old").unwrap();
        let tree = Tree::open(tmp.path()).unwrap();
        std::thread::sleep(Duration::from_millis(25));
        let m = file.metadata().unwrap();
        let reuse = trusted_fs(&tree.root) && Stamp::new(&m).stable();
        let mut cache = ScanCache::default();
        let first = tree.scan(None, &mut cache).unwrap();
        assert_eq!(cache.hash_count(), 1);
        assert_eq!(first, tree.scan(None, &mut cache).unwrap());
        assert_eq!(cache.hash_count(), if reuse { 1 } else { 2 });
        if reuse {
            cache.entries.get_mut("a").unwrap().checked -= REHASH_INTERVAL;
            assert_eq!(first, tree.scan(None, &mut cache).unwrap());
            assert_eq!(cache.hash_count(), 2);
        }
        fs::write(&file, "new").unwrap();
        File::open(&file)
            .unwrap()
            .set_modified(m.modified().unwrap())
            .unwrap();
        std::thread::sleep(Duration::from_millis(25));
        let changed = tree.scan(None, &mut cache).unwrap();
        assert_ne!(first, changed);
        assert_eq!(cache.hash_count(), 3);
        let other = tmp.path().join(".replacement");
        fs::write(&other, "alt").unwrap();
        fs::rename(other, &file).unwrap();
        assert_ne!(changed, tree.scan(None, &mut cache).unwrap());
        assert_eq!(cache.hash_count(), 4);
        fs::remove_file(file).unwrap();
        assert!(tree.scan(None, &mut cache).unwrap().is_empty());
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn directory_identity_refuses_links_and_tracks_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("dir");
        fs::create_dir(&p).unwrap();
        let tree = Tree::open(tmp.path()).unwrap();
        let id = tree.directory_id("dir").unwrap();
        fs::rename(&p, tmp.path().join("old")).unwrap();
        symlink("old", &p).unwrap();
        assert!(tree.directory_id("dir").is_err());
        fs::remove_file(&p).unwrap();
        fs::create_dir(&p).unwrap();
        assert_ne!(tree.directory_id("dir").unwrap(), id);
    }
}
