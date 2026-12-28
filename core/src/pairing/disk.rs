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
    File { hash: String, size: u64 },
    Skip,
}

impl Local {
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

    pub fn scan(&self, single: Option<&str>) -> Result<BTreeMap<String, Local>> {
        let mut found = BTreeMap::new();
        if let Some(name) = single {
            let (_parent, path) = self.target(name)?;
            found.insert(name.into(), digest(&path, None)?);
            return Ok(found);
        }
        let mut pending = vec![(String::new(), 0usize)];
        while let Some((prefix, depth)) = pending.pop() {
            let handle = if prefix.is_empty() {
                local(self.root.try_clone())?
            } else {
                let (_parent, path) = self.target(&prefix)?;
                directory(&path)?
            };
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
                let meta = local(entry.path().symlink_metadata())?;
                let value = if meta.dev() != self.device || meta.is_symlink() {
                    Local::Skip
                } else if meta.is_dir() {
                    if depth >= MAX_DEPTH {
                        return Err(TOO_DEEP.into());
                    }
                    pending.push((rel.clone(), depth + 1));
                    Local::Directory(meta.ino())
                } else if meta.is_file() {
                    digest(&entry.path(), None)?
                } else {
                    Local::Skip
                };
                found.insert(rel, value);
            }
        }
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
    ) -> Result<()> {
        let (parent, dest) = self.history(rel)?;
        let got = remote.get(path, node, &dest)?;
        if got != base || digest(&dest, None)?.hash() != Some(base) {
            return Err("远端原件与上次同步不符，已取消上传。".into());
        }
        local(File::open(&dest).and_then(|f| f.sync_all()))?;
        local(parent.sync_all())
    }

    pub fn receive(
        &mut self,
        rel: &str,
        expected: Option<&Local>,
        remote: &impl Remote,
        path: &str,
        node: &Node,
    ) -> Result<String> {
        let (parent, target) = self.target(rel)?;
        let tmp = local(
            tempfile::Builder::new()
                .prefix(".pinedock-stage-")
                .tempdir_in(fd(&parent)),
        )?;
        let staged = tmp.path().join("file");
        let got = remote.get(path, node, &staged)?;
        if digest(&staged, None)?
            != (Local::File {
                hash: got.clone(),
                size: node.size as u64,
            })
        {
            return Err("下载校验失败，未更改本地文件。".into());
        }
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
        Ok(got)
    }
}
