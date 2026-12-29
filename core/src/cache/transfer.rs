// SPDX-License-Identifier: MIT
//! A transfer owns only the request and a private temporary directory. The
//! network and staging writes require neither an engine lock nor a DB handle.
use super::*;
use crate::i18n::tr;

pub(crate) enum Prepared {
    Hit(File),
    Miss(Box<Transfer>),
}

pub(crate) struct Transfer {
    scope: String,
    path: String,
    rev: String,
    node: Node,
    objects: PathBuf,
}

pub(crate) struct Downloaded {
    transfer: Transfer,
    staging: tempfile::TempDir,
    file: File,
    digest: String,
}

fn stage(objects: &Path, size: u64) -> Result<tempfile::TempDir> {
    if local(fs2::available_space(objects))? < size.saturating_add(16 * 1024 * 1024) {
        return Err(tr("可用磁盘空间不足，无法下载文件。").into());
    }
    local(
        tempfile::Builder::new()
            .prefix("part-")
            .rand_bytes(24)
            .tempdir_in(objects),
    )
}

impl Transfer {
    pub fn download(self, source: &Source, space: &str) -> Result<Downloaded> {
        if matches!(source, Source::Offline) {
            return Err(tr("离线期间只能读取已经完整缓存的文件。").into());
        }
        let staging = stage(&self.objects, self.node.size as u64)?;
        let path = staging.path().join("complete");
        let digest = source.download(space, &self.path, &self.node, &path)?;
        self.accept(staging, digest)
    }

    pub fn accept(self, staging: tempfile::TempDir, digest: String) -> Result<Downloaded> {
        let path = staging.path().join("complete");
        let file = local(
            File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path),
        )?;
        let m = local(file.metadata())?;
        if !m.is_file() || m.len() != self.node.size as u64 {
            return Err(tr("下载文件的类型或大小不符，未写入缓存。").into());
        }
        local(file.set_permissions(fs::Permissions::from_mode(0o600)))?;
        Ok(Downloaded {
            transfer: self,
            staging,
            file,
            digest,
        })
    }
}

impl Cache {
    pub fn stage_readback(&self, size: u64) -> Result<tempfile::TempDir> {
        stage(&self.objects, size)
    }

    pub fn prepare(&mut self, e: &Entry, pin: bool) -> Result<Prepared> {
        if e.stale && pin {
            return Err(tr("旧版本只能读取、导出或移除。").into());
        }
        if let Some(file) = self.open_cached(e)? {
            let name = e.obj.as_ref().ok_or(tr("缓存对象无效。"))?;
            let now = chrono::Utc::now().timestamp_micros();
            if pin && !e.pinned {
                if sql(self.db.execute(
                    "UPDATE entries SET pinned=1,touched=? WHERE obj=? AND stale=0",
                    params![now, name],
                ))? != 1
                {
                    return Err(tr("文件已更改，请刷新后重试。").into());
                }
                self.recent.remove(name);
            } else if !e.stale {
                self.recent.insert(name.clone(), now);
                if self.last_flush.elapsed() >= TOUCH_INTERVAL {
                    // Recency is only a hint. Metadata write failures should
                    // not prevent reading an otherwise valid offline copy.
                    let _ = self.flush_recent();
                }
            }
            return Ok(Prepared::Hit(file));
        }
        if e.stale {
            return Err(tr("旧版本的本地副本已丢失或损坏。").into());
        }
        Ok(Prepared::Miss(Box::new(Transfer {
            scope: e.scope.clone(),
            path: e.path.clone(),
            rev: e.rev.clone(),
            node: e.node.clone(),
            objects: self.objects.clone(),
        })))
    }

    pub fn finish(&mut self, downloaded: Downloaded, pin: bool, limit: i64) -> Result<File> {
        let Downloaded {
            transfer: t,
            staging,
            file,
            digest,
        } = downloaded;
        let e = self.lookup(&t.scope, &t.path, None)?;
        if t.objects != self.objects || e.rev != t.rev {
            return Err(tr("下载期间文件已更改，请刷新后重试。").into());
        }
        // A second download might already have published this revision.
        if e.cached
            && let Prepared::Hit(other) = self.prepare(&e, pin)?
        {
            return Ok(other);
        }
        if !(pin || e.pinned) {
            let reserved: i64 = sql(self.db.query_row(
                "SELECT COALESCE(SUM(size),0) FROM entries WHERE pinned=1 AND obj IS NOT NULL",
                [],
                |r| r.get(0),
            ))?;
            if e.node.size > limit - reserved {
                return Ok(file);
            }
        }
        let suffix = staging
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("part-"))
            .ok_or(tr("暂存目录无效。"))?;
        let name = format!("data-{suffix}");
        let dest = self.object(&name).ok_or(tr("缓存对象无效。"))?;
        let staged = staging.path().join("complete");
        let stamp = local(file.metadata())?;
        local(fs::hard_link(&staged, &dest))?;
        let published = (|| -> Result<()> {
            local(File::open(&self.objects).and_then(|d| d.sync_all()))?;
            let now = chrono::Utc::now().timestamp_micros();
            let changed = sql(self.db.execute(
                "UPDATE entries SET obj=?,digest=?,pinned=MAX(pinned,?),touched=?
                 WHERE scope=? AND path=? AND rev=? AND stale=0",
                params![name, digest, pin, now, e.scope, e.path, e.rev],
            ))?;
            if changed != 1 {
                return Err(tr("下载期间文件已更改，请刷新后重试。").into());
            }
            Ok(())
        })();
        if let Err(error) = published {
            // hard_link succeeded, so this name was newly created by us.
            // A failed commit can be ambiguous. Only remove the same inode
            // after confirming no database row owns it.
            let unowned = self.db.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM entries WHERE obj=?)",
                [&name],
                |r| r.get::<_, bool>(0),
            );
            if matches!(unowned, Ok(true))
                && dest
                    .symlink_metadata()
                    .is_ok_and(|m| m.dev() == stamp.dev() && m.ino() == stamp.ino())
                && fs::remove_file(&dest).is_ok()
            {
                let _ = File::open(&self.objects).and_then(|d| d.sync_all());
            } else if let Ok(bytes) = inventory(&self.db, &self.objects, false) {
                self.untracked = bytes;
            }
            return Err(error);
        }
        drop(staging);
        let m = local(file.metadata())?;
        self.verified
            .insert(name, (m.ino(), m.ctime(), m.ctime_nsec()));
        self.remove(e.obj.into_iter().collect())?;
        self.trim(limit, None)?;
        Ok(file)
    }

    pub fn acquire(
        &mut self,
        e: &Entry,
        pin: bool,
        source: &Source,
        space: &str,
        limit: i64,
    ) -> Result<(File, bool)> {
        match self.prepare(e, pin)? {
            Prepared::Hit(file) => Ok((file, false)),
            Prepared::Miss(t) => Ok((self.finish(t.download(source, space)?, pin, limit)?, true)),
        }
    }
}
