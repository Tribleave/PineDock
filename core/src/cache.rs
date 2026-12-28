// SPDX-License-Identifier: MIT
//! SQLite metadata and immutable files. Engine serializes changes. A published
//! file always precedes its index commit and eviction always follows commit.
// Existing FUSE handles remain readable after unlink on Linux.
use crate::{
    Result, check_path, local,
    source::{Node, Source},
};
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub(crate) struct Entry {
    pub scope: String,
    pub path: String,
    pub rev: String,
    #[serde(flatten)]
    pub node: Node,
    pub stale: bool,
    pub pinned: bool,
    pub cached: bool,
    #[serde(skip)]
    obj: Option<String>,
    #[serde(skip)]
    digest: Option<String>,
}

fn row(r: &Row<'_>) -> rusqlite::Result<Entry> {
    let path: String = r.get("path")?;
    let name = path.rsplit('/').next().unwrap_or_default().to_owned();
    Ok(Entry {
        scope: r.get("scope")?,
        path,
        rev: r.get("rev")?,
        node: Node {
            id: r.get("id")?,
            name,
            dir: r.get("dir")?,
            size: r.get("size")?,
            mtime: r.get("mtime")?,
            version: r.get("version")?,
        },
        stale: r.get("stale")?,
        pinned: r.get("pinned")?,
        cached: false,
        obj: r.get("obj")?,
        digest: r.get("digest")?,
    })
}

fn sql<T>(r: rusqlite::Result<T>) -> Result<T> {
    r.map_err(|_| "无法读取或更新本地索引，请检查缓存目录与可用空间。".to_string())
}

pub(crate) struct Cache {
    db: Connection,
    objects: PathBuf,
    // A repeated open of the same unchanged inode avoids a second full hash.
    verified: HashMap<String, (u64, i64, i64)>,
    _owner: File,
}

fn private(path: &Path) -> Result<()> {
    if !path.exists() {
        local(fs::create_dir_all(path))?;
    }
    let m = local(fs::symlink_metadata(path))?;
    // SAFETY: geteuid takes no pointers and has no preconditions.
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return Err("请选择当前用户拥有的专用缓存目录。".into());
    }
    local(fs::set_permissions(path, fs::Permissions::from_mode(0o700)))
}

impl Cache {
    pub fn new(root: &Path) -> Result<Self> {
        private(root)?;
        let owner = local(
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(root.join("cache.lock")),
        )?;
        FileExt::try_lock_exclusive(&owner)
            .map_err(|_| "此缓存目录已由另一个 PineDock 实例使用。")?;
        let objects = root.join("objects");
        private(&objects)?;
        let path = root.join("cache.sqlite3");
        if path.is_symlink() {
            return Err("缓存索引不能是符号链接。".into());
        }
        let db = sql(Connection::open(path))?;
        sql(db.execute_batch(
            "
          CREATE TABLE IF NOT EXISTS listings(scope TEXT,path TEXT,PRIMARY KEY(scope,path));
          CREATE TABLE IF NOT EXISTS entries(
            scope TEXT,parent TEXT,path TEXT,rev TEXT,id TEXT,dir INTEGER,size INTEGER,
            mtime INTEGER,version TEXT,stale INTEGER DEFAULT 0,pinned INTEGER DEFAULT 0,
            obj TEXT UNIQUE,digest TEXT,touched INTEGER DEFAULT 0,
            PRIMARY KEY(scope,path,rev));
          CREATE UNIQUE INDEX IF NOT EXISTS live ON entries(scope,path) WHERE stale=0;
          CREATE INDEX IF NOT EXISTS children ON entries(scope,parent,stale);
          CREATE INDEX IF NOT EXISTS lru ON entries(touched) WHERE obj IS NOT NULL;
        ",
        ))?;
        if !sql(db.column_exists(None, "entries", "digest"))? {
            return Err("检测到不兼容的旧版缓存，请为此版本使用独立的数据目录。".into());
        }
        // Never discard published objects after a missing or rebuilt index.
        // Only private, unfinished transfer directories use this exact prefix.
        for child in local(fs::read_dir(&objects))?.flatten() {
            let name = child.file_name();
            let Some(suffix) = name.to_str().and_then(|s| s.strip_prefix("part-")) else {
                continue;
            };
            if suffix.len() == 24
                && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
                && child.file_type().is_ok_and(|t| t.is_dir())
            {
                let _ = fs::remove_dir_all(child.path());
            }
        }
        Ok(Self {
            db,
            objects,
            verified: HashMap::new(),
            _owner: owner,
        })
    }

    fn object(&self, name: &str) -> Option<PathBuf> {
        let suffix = name.strip_prefix("data-")?;
        (suffix.len() == 24 && suffix.bytes().all(|c| c.is_ascii_alphanumeric()))
            .then(|| self.objects.join(name))
    }

    fn valid(&self, e: &Entry) -> bool {
        e.obj
            .as_deref()
            .and_then(|s| self.object(s))
            .and_then(|p| p.symlink_metadata().ok())
            .is_some_and(|m| m.is_file() && m.len() == e.node.size as u64)
    }

    fn remove(&mut self, objects: Vec<String>) -> Result<()> {
        for name in objects {
            self.verified.remove(&name);
            if let Some(path) = self.object(&name)
                && let Err(err) = fs::remove_file(path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err("无法移除本地缓存文件。".into());
            }
        }
        Ok(())
    }

    pub fn indexed(&self, scope: &str, path: &str) -> Result<bool> {
        sql(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM listings WHERE scope=? AND path=?)",
            [scope, path],
            |r| r.get(0),
        ))
    }

    pub fn remember(&mut self, scope: &str, parent: &str, nodes: Vec<Node>) -> Result<()> {
        check_path(parent)?;
        let mut next = HashMap::with_capacity(nodes.len());
        let mut ids = HashSet::with_capacity(nodes.len());
        for n in nodes {
            if !ids.insert(n.id.clone()) {
                return Err("目录中存在重复文件标识。".into());
            }
            if n.name.contains('/') || n.name.is_empty() || n.id.is_empty() || n.size < 0 {
                return Err("远端文件信息无效。".into());
            }
            let path = format!("{}/{}", parent.trim_end_matches('/'), n.name);
            check_path(&path)?;
            let revision = serde_json::to_vec(&(scope, &path, &n)).map_err(|_| "版本信息无效。")?;
            let rev = format!("{:x}", Sha256::digest(revision));
            if next.insert(path, (rev, n)).is_some() {
                return Err("目录中存在重复文件名。".into());
            }
        }
        drop(ids);
        let tx = sql(self.db.transaction())?;
        sql(tx.execute(
            "INSERT OR IGNORE INTO listings VALUES(?,?)",
            [scope, parent],
        ))?;
        {
            let mut st =
                sql(tx.prepare("SELECT * FROM entries WHERE scope=? AND parent=? AND stale=0"))?;
            let old = sql(
                sql(st.query_map([scope, parent], row))?.collect::<rusqlite::Result<Vec<_>>>()
            )?;
            for e in old {
                let replacement = next.get(&e.path);
                if replacement.is_some_and(|(r, _)| *r == e.rev) {
                    next.remove(&e.path);
                    continue;
                }
                sql(tx.execute(
                    "UPDATE entries SET stale=1 WHERE scope=? AND path=?",
                    params![scope, e.path],
                ))?;
                if e.node.dir && !replacement.is_some_and(|(_, n)| n.dir && n.id == e.node.id) {
                    // Binary ranges match paths literally even with %, _ or Unicode in names.
                    let lo = format!("{}/", e.path);
                    let hi = format!("{}0", e.path);
                    sql(tx.execute(
                        "UPDATE entries SET stale=1 WHERE scope=? AND path>=? AND path<?",
                        params![scope, lo, hi],
                    ))?;
                    sql(tx.execute(
                        "DELETE FROM listings WHERE scope=? AND (path=? OR (path>=? AND path<?))",
                        params![scope, e.path, lo, hi],
                    ))?;
                }
            }
        }
        let garbage = {
            let mut st=sql(tx.prepare("SELECT obj FROM entries WHERE scope=? AND stale AND NOT pinned AND obj IS NOT NULL"))?;
            sql(sql(st.query_map([scope], |r| r.get(0)))?
                .collect::<rusqlite::Result<Vec<String>>>())?
        };
        sql(tx.execute(
            "DELETE FROM entries WHERE scope=? AND stale AND NOT pinned",
            [scope],
        ))?;
        {
            let mut insert = sql(tx.prepare(
                "INSERT INTO entries(scope,parent,path,rev,id,dir,size,mtime,version)
                VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(scope,path,rev) DO UPDATE SET stale=0",
            ))?;
            for (path, (rev, n)) in next {
                sql(insert.execute(params![
                    scope, parent, path, rev, n.id, n.dir, n.size, n.mtime, n.version
                ]))?;
            }
        }
        sql(tx.commit())?;
        self.remove(garbage)
    }

    pub fn entries(&self, scope: &str, parent: Option<&str>) -> Result<Vec<Value>> {
        let (query, args) = match parent {
            Some(p) => (
                "SELECT * FROM entries WHERE scope=? AND parent=? AND stale=0 ORDER BY dir DESC,path",
                vec![scope, p],
            ),
            None => (
                "SELECT * FROM entries WHERE scope=? AND obj IS NOT NULL ORDER BY path,stale",
                vec![scope],
            ),
        };
        let mut st = sql(self.db.prepare(query))?;
        let mut rows = Vec::new();
        for item in sql(st.query_map(rusqlite::params_from_iter(args), row))? {
            let mut e = sql(item)?;
            e.cached = self.valid(&e);
            if parent.is_some() || e.cached {
                rows.push(json!(e))
            }
        }
        Ok(rows)
    }

    pub fn lookup(&self, scope: &str, path: &str, rev: Option<&str>) -> Result<Entry> {
        check_path(path)?;
        let mut entry = sql(self
            .db
            .query_row(
                "SELECT * FROM entries WHERE scope=?1 AND path=?2 AND dir=0
             AND ((?3 IS NULL AND stale=0) OR rev=?3)",
                params![scope, path, rev],
                row,
            )
            .optional())?
        .ok_or("此版本已变化，请刷新后重试。")?;
        entry.cached = self.valid(&entry);
        Ok(entry)
    }

    pub fn stats(&self, scope: &str, limit: i64) -> Result<Value> {
        let mut st = sql(self
            .db
            .prepare("SELECT * FROM entries WHERE scope=? AND obj IS NOT NULL"))?;
        let (mut used, mut pinned, mut count) = (0i64, 0i64, 0usize);
        for item in sql(st.query_map([scope], row))? {
            let e = sql(item)?;
            if self.valid(&e) {
                used += e.node.size;
                if e.pinned {
                    pinned += e.node.size
                }
                count += 1;
            }
        }
        Ok(json!({"used":used,"pinned":pinned,"count":count,"limit":limit}))
    }

    /// None means automatic quota enforcement. Explicit release is scoped to
    /// the visible space, while quota enforcement spans all accounts.
    pub fn trim(&mut self, limit: i64, scope: Option<&str>) -> Result<i64> {
        let mut remaining: i64 = sql(self.db.query_row(
            "SELECT COALESCE(SUM(size),0) FROM entries WHERE obj IS NOT NULL",
            [],
            |r| r.get(0),
        ))?;
        if scope.is_none() && remaining <= limit {
            return Ok(0);
        }
        let mut freed = 0;
        let mut garbage = Vec::new();
        {
            let mut st = sql(self.db.prepare(
                "SELECT * FROM entries WHERE obj IS NOT NULL AND pinned=0
                AND (?1 IS NULL OR scope=?1) ORDER BY touched,rowid",
            ))?;
            for entry in sql(st.query_map([scope], row))? {
                let e = sql(entry)?;
                if self.valid(&e) {
                    freed += e.node.size
                }
                remaining -= e.node.size;
                if let Some(name) = e.obj {
                    garbage.push(name)
                }
                if scope.is_none() && remaining <= limit {
                    break;
                }
            }
        }
        let tx = sql(self.db.transaction())?;
        for obj in &garbage {
            sql(tx.execute("UPDATE entries SET obj=NULL,digest=NULL WHERE obj=?", [obj]))?;
        }
        sql(tx.commit())?;
        self.remove(garbage)?;
        Ok(freed)
    }

    pub fn unpin(&mut self, e: &Entry, limit: i64) -> Result<()> {
        if e.stale {
            return Err("旧版本只能读取、导出或移除。".into());
        }
        sql(self.db.execute(
            "UPDATE entries SET pinned=0 WHERE scope=? AND path=? AND rev=?",
            params![e.scope, e.path, e.rev],
        ))?;
        self.trim(limit, None)?;
        Ok(())
    }

    pub fn evict(&mut self, e: &Entry) -> Result<()> {
        if !e.stale && e.pinned {
            return Err("请先取消此文件的离线保留。".into());
        }
        let statement = if e.stale {
            "DELETE FROM entries WHERE scope=? AND path=? AND rev=?"
        } else {
            "UPDATE entries SET obj=NULL,digest=NULL WHERE scope=? AND path=? AND rev=?"
        };
        sql(self.db.execute(statement, params![e.scope, e.path, e.rev]))?;
        self.remove(e.obj.clone().into_iter().collect())
    }

    fn open_cached(&mut self, e: &Entry) -> Result<Option<File>> {
        let Some(name) = &e.obj else { return Ok(None) };
        let path = self.object(name).ok_or("缓存对象无效。")?;
        if !self.valid(e) {
            return Ok(None);
        }
        let mut file = local(
            File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path),
        )?;
        let m = local(file.metadata())?;
        if !m.is_file() || m.len() != e.node.size as u64 {
            return Ok(None);
        }
        let stamp = (m.ino(), m.ctime(), m.ctime_nsec());
        if self.verified.get(name) != Some(&stamp) {
            let mut hash = Sha256::new();
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = local(file.read(&mut buf))?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
            let got = format!("{:x}", hash.finalize());
            if e.digest.as_ref() != Some(&got) {
                return Ok(None);
            }
            local(file.rewind())?;
            self.verified.insert(name.clone(), stamp);
        }
        Ok(Some(file))
    }

    /// Returns an open descriptor and whether this read fetched new content.
    pub fn acquire(
        &mut self,
        e: &Entry,
        pin: bool,
        source: &Source,
        space: &str,
        limit: i64,
    ) -> Result<(File, bool)> {
        if e.stale && pin {
            return Err("旧版本只能读取、导出或移除。".into());
        }
        let touched = chrono::Utc::now().timestamp_micros();
        if let Some(file) = self.open_cached(e)? {
            sql(self.db.execute("UPDATE entries SET touched=?,pinned=MAX(pinned,?) WHERE scope=? AND path=? AND rev=?",
                params![touched,pin,e.scope,e.path,e.rev]))?;
            return Ok((file, false));
        }
        if e.stale {
            return Err("旧版本的本地副本已丢失或损坏。".into());
        }
        if matches!(source, Source::Offline) {
            return Err("离线期间只能读取已经完整缓存的文件。".into());
        }
        if local(fs2::available_space(&self.objects))? < e.node.size as u64 + 16 * 1024 * 1024 {
            return Err("可用磁盘空间不足，无法下载文件。".into());
        }
        let staging = local(
            tempfile::Builder::new()
                .prefix("part-")
                .rand_bytes(24)
                .tempdir_in(&self.objects),
        )?;
        let path = staging.path().join("complete");
        let digest = source.download(space, &e.path, &e.node, &path)?;
        let file = local(
            File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path),
        )?;
        let m = local(file.metadata())?;
        if !m.is_file() || m.len() != e.node.size as u64 {
            return Err("下载文件的类型或大小不符，未写入缓存。".into());
        }
        local(file.set_permissions(fs::Permissions::from_mode(0o600)))?;
        if !(pin || e.pinned) {
            let reserved: i64 = sql(self.db.query_row(
                "SELECT COALESCE(SUM(size),0) FROM entries WHERE pinned=1 AND obj IS NOT NULL",
                [],
                |r| r.get(0),
            ))?;
            // Oversized transient reads keep only the open descriptor.
            if e.node.size > limit - reserved {
                return Ok((file, true));
            }
        }
        let suffix = staging
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("part-"))
            .ok_or("暂存目录无效。")?;
        let name = format!("data-{suffix}");
        let dest = self.object(&name).ok_or("缓存对象无效。")?;
        local(fs::hard_link(&path, &dest))?;
        local(File::open(&self.objects).and_then(|d| d.sync_all()))?;
        sql(self.db.execute(
            "UPDATE entries SET obj=?,digest=?,pinned=MAX(pinned,?),touched=?
            WHERE scope=? AND path=? AND rev=? AND stale=0",
            params![name, digest, pin, touched, e.scope, e.path, e.rev],
        ))?;
        drop(staging);
        let m = local(file.metadata())?;
        self.verified
            .insert(name, (m.ino(), m.ctime(), m.ctime_nsec()));
        self.remove(e.obj.clone().into_iter().collect())?;
        self.trim(limit, None)?;
        Ok((file, true))
    }
}
