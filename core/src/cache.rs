// SPDX-License-Identifier: MIT
//! SQLite metadata and immutable files. Engine serializes changes. A published
//! file always precedes its index commit and eviction always follows commit.
// Existing FUSE handles remain readable after unlink on Linux.
use crate::i18n::tr;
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
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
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
            native: None,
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
    r.map_err(|_| tr("无法读取或更新本地索引，请检查缓存目录与可用空间。").to_string())
}

mod transfer;
pub(crate) use transfer::{Downloaded, Prepared, Transfer};

const VALIDATION_INTERVAL: Duration = Duration::from_secs(30);
const TOUCH_INTERVAL: Duration = Duration::from_secs(30);

struct Summary {
    scope: String,
    generation: u64,
    checked: Instant,
    used: i64,
    total: i64,
    pinned: i64,
    count: usize,
}

pub(crate) struct Cache {
    db: Connection,
    objects: PathBuf,
    // A repeated open of the same unchanged inode avoids a second full hash.
    verified: HashMap<String, (u64, i64, i64)>,
    recent: HashMap<String, i64>,
    last_flush: Instant,
    summary: RefCell<Option<Summary>>,
    untracked: u64,
    eviction_epoch: u64,
    #[cfg(test)]
    summary_scans: std::cell::Cell<usize>,
    _owner: File,
}

pub(crate) fn private(path: &Path) -> Result<()> {
    if !path.exists() {
        local(fs::create_dir_all(path))?;
    }
    let m = local(fs::symlink_metadata(path))?;
    // SAFETY: geteuid takes no pointers and has no preconditions.
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return Err(tr("请选择当前用户拥有的专用缓存目录。").into());
    }
    local(fs::set_permissions(path, fs::Permissions::from_mode(0o700)))
}

/// Count regular files missing from the index, including objects left after an
/// index loss. They are never LRU candidates. Do not follow symlinks.
fn inventory(db: &Connection, objects: &Path, startup: bool) -> Result<u64> {
    let mut query = sql(db.prepare("SELECT obj FROM entries WHERE obj IS NOT NULL"))?;
    let known =
        sql(sql(query.query_map([], |row| row.get(0)))?
            .collect::<rusqlite::Result<HashSet<String>>>())?;
    let mut bytes = 0u64;
    for child in local(fs::read_dir(objects))? {
        let child = local(child)?;
        let name = child.file_name();
        if name.to_str().is_some_and(|s| known.contains(s)) {
            continue;
        }
        let ty = local(child.file_type())?;
        if ty.is_file() {
            bytes = bytes.saturating_add(local(child.metadata())?.len());
        } else if startup
            && ty.is_dir()
            && let Some(suffix) = name.to_str().and_then(|s| s.strip_prefix("part-"))
            && suffix.len() == 24
            && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            // Only remove the known staging file and an empty directory.
            let dir = child.path();
            let _ = fs::remove_file(dir.join("complete"));
            let _ = fs::remove_dir(dir);
        }
    }
    Ok(bytes)
}

impl Drop for Cache {
    fn drop(&mut self) {
        let _ = self.flush_recent();
    }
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
            .map_err(|_| tr("此缓存目录已由另一个 PineDock 实例使用。"))?;
        let objects = root.join("objects");
        private(&objects)?;
        let path = root.join("cache.sqlite3");
        if path.is_symlink() {
            return Err(tr("缓存索引不能是符号链接。").into());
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
          CREATE INDEX IF NOT EXISTS payloads ON entries(scope,obj,size,pinned) WHERE obj IS NOT NULL;
          CREATE INDEX IF NOT EXISTS lru ON entries(touched) WHERE obj IS NOT NULL;
        ",
        ))?;
        if !sql(db.column_exists(None, "entries", "digest"))? {
            return Err(tr("检测到不兼容的旧版缓存，请为此版本使用独立的数据目录。").into());
        }
        let untracked = inventory(&db, &objects, true)?;
        Ok(Self {
            db,
            objects,
            verified: HashMap::new(),
            recent: HashMap::new(),
            last_flush: Instant::now(),
            summary: RefCell::new(None),
            untracked,
            eviction_epoch: 0,
            #[cfg(test)]
            summary_scans: std::cell::Cell::new(0),
            _owner: owner,
        })
    }

    pub fn eviction_epoch(&self) -> u64 {
        self.eviction_epoch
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
        let mut failed = false;
        for name in objects {
            self.recent.remove(&name);
            self.verified.remove(&name);
            if let Some(path) = self.object(&name)
                && let Err(err) = fs::remove_file(path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                failed = true;
            }
        }
        if failed {
            self.untracked = inventory(&self.db, &self.objects, false)?;
            return Err(tr("无法移除本地缓存文件。").into());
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

    // Return the roots whose directory identity has changed. A caller can
    // discard only affected in-flight listings after this transaction.
    pub fn remember(
        &mut self,
        scope: &str,
        parent: &str,
        nodes: Vec<Node>,
    ) -> Result<HashSet<String>> {
        check_path(parent)?;
        let mut replaced = HashSet::new();
        let mut next = HashMap::with_capacity(nodes.len());
        let mut ids = HashSet::with_capacity(nodes.len());
        for n in nodes {
            if !ids.insert(n.id.clone()) {
                return Err(tr("目录中存在重复文件标识。").into());
            }
            if n.name.contains('/') || n.name.is_empty() || n.id.is_empty() || n.size < 0 {
                return Err(tr("远端文件信息无效。").into());
            }
            let path = format!("{}/{}", parent.trim_end_matches('/'), n.name);
            check_path(&path)?;
            let revision =
                serde_json::to_vec(&(scope, &path, &n)).map_err(|_| tr("版本信息无效。"))?;
            let rev = format!("{:x}", Sha256::digest(revision));
            if next.insert(path, (rev, n)).is_some() {
                return Err(tr("目录中存在重复文件名。").into());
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
                    replaced.insert(e.path);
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
        self.remove(garbage)?;
        Ok(replaced)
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

    /// Bind a namespace operation to a live file or directory, without
    /// opening its payload. Stale and pinned historical rows cannot match.
    pub fn live_node(&self, scope: &str, path: &str, rev: Option<&str>) -> Result<Node> {
        check_path(path)?;
        let live = sql(self
            .db
            .query_row(
                "SELECT * FROM entries WHERE scope=?1 AND path=?2 AND stale=0
             AND (?3 IS NULL OR rev=?3)",
                params![scope, path, rev],
                row,
            )
            .optional())?;
        Ok(live.ok_or(tr("此版本已变化，请刷新后重试。"))?.node)
    }

    pub fn directory_rev(&self, scope: &str, path: &str) -> Result<Option<String>> {
        sql(self
            .db
            .query_row(
                "SELECT rev FROM entries WHERE scope=?1 AND path=?2 AND dir=1 AND stale=0",
                params![scope, path],
                |row| row.get(0),
            )
            .optional())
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
        .ok_or(tr("此版本已变化，请刷新后重试。"))?;
        entry.cached = self.valid(&entry);
        Ok(entry)
    }

    pub fn stats(&self, scope: &str, limit: i64) -> Result<Value> {
        let generation = self.db.total_changes();
        let mut memo = self.summary.borrow_mut();
        if !memo.as_ref().is_some_and(|m| {
            m.scope == scope
                && m.generation == generation
                && m.checked.elapsed() < VALIDATION_INTERVAL
        }) {
            #[cfg(test)]
            self.summary_scans.set(self.summary_scans.get() + 1);
            let mut st=sql(self.db.prepare_cached("SELECT obj,size,pinned,scope=? FROM entries INDEXED BY payloads WHERE obj IS NOT NULL"))?;
            let mut rows = sql(st.query([scope]))?;
            let mut m = Summary {
                scope: scope.into(),
                generation,
                checked: Instant::now(),
                used: 0,
                total: 0,
                pinned: 0,
                count: 0,
            };
            while let Some(r) = sql(rows.next())? {
                let name: String = sql(r.get(0))?;
                let size: i64 = sql(r.get(1))?;
                if self
                    .object(&name)
                    .and_then(|p| p.symlink_metadata().ok())
                    .is_some_and(|meta| meta.is_file() && meta.len() == size as u64)
                {
                    m.total += size;
                    if !sql(r.get::<_, bool>(3))? {
                        continue;
                    }
                    m.used += size;
                    if sql(r.get::<_, bool>(2))? {
                        m.pinned += size;
                    }
                    m.count += 1;
                }
            }
            *memo = Some(m);
        }
        let m = memo.as_ref().expect("summary initialized");
        Ok(
            json!({"used":m.used,"total":m.total,"pinned":m.pinned,"count":m.count,"limit":limit,"untracked":self.untracked}),
        )
    }

    /// Batch hints. Persist each object's latest timestamp before pressure
    /// eviction so coalescing does not compromise LRU ordering.
    fn flush_recent(&mut self) -> Result<()> {
        self.last_flush = Instant::now();
        if !self.recent.is_empty() {
            let tx = sql(self.db.transaction())?;
            {
                let mut update = sql(tx.prepare("UPDATE entries SET touched=? WHERE obj=?"))?;
                for (name, touched) in &self.recent {
                    sql(update.execute(params![touched, name]))?;
                }
            }
            sql(tx.commit())?;
            self.recent.clear();
        }
        Ok(())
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
        if scope.is_none() {
            self.flush_recent()?;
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
        {
            let mut clear = sql(tx.prepare("UPDATE entries SET obj=NULL,digest=NULL WHERE obj=?"))?;
            for obj in &garbage {
                sql(clear.execute([obj]))?;
            }
        }
        sql(tx.commit())?;
        if !garbage.is_empty() {
            self.eviction_epoch = self.eviction_epoch.wrapping_add(1);
        }
        self.remove(garbage)?;
        Ok(freed)
    }

    pub fn unpin(&mut self, e: &Entry, limit: i64) -> Result<()> {
        if e.stale {
            return Err(tr("旧版本只能读取、导出或移除。").into());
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
            return Err(tr("请先取消此文件的离线保留。").into());
        }
        if !e.stale && !e.cached {
            return Err(tr("此文件没有可释放的本地缓存。").into());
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
        let path = self.object(name).ok_or(tr("缓存对象无效。"))?;
        if !self.valid(e) {
            self.summary.get_mut().take();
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
}

#[cfg(test)]
mod tests;
