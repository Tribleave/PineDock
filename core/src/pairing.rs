// SPDX-License-Identifier: MIT
//! Folder reconciliation for explicitly selected paths. A preview never sends
//! a mutation. An approved plan is single-use and bound to both snapshots.
//! Missing entries can only be moved aside by a separately checked selection.
use super::{
    Result, Source, check_path, field, local,
    source::{Member, Node},
};
use crate::i18n::tr;
use disk::{Local, ScanCache, Tree};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sproto::{
    actions::{native::NativeVersion, transfer::DownloadBasis},
    read_session::{DeltaStats, RenameTarget},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod disk;
pub(crate) use disk::rename_checked;
mod events;
mod jobs;
mod moves;
pub(crate) use moves::trash_name;
mod scan;
mod watch;
use jobs::{Job, Region};
#[cfg(test)]
mod tests;

const CHANGED: &str = "目录、账号或文件已发生变化，请重新预览。";
const TOO_DEEP: &str = "目录嵌套过深，请选择更小的同步范围。";
const MAX_DEPTH: usize = 128;
const EXPIRED: &str = "预览已失效，请重新选择文件或同步目录。";

fn leaf(s: &str) -> Result<()> {
    if matches!(s, "" | "." | "..") || s.contains('/') || s.chars().any(char::is_control) {
        return Err(tr("名称无效，已停止。").into());
    }
    Ok(())
}
fn hidden(s: &str) -> bool {
    s.starts_with('.')
        || matches!(
            s,
            "@eaDir" | "#recycle" | "#snapshot" | "SynologyWorkingDirectory"
        )
}
fn relative(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.into()
    } else {
        format!("{dir}/{name}")
    }
}
fn join(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        root.into()
    } else {
        format!("{}/{rel}", root.trim_end_matches('/'))
    }
}
fn hash(input: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(input).map_err(|_| tr("无法识别路径或文件信息。"))?)
    ))
}

// An upload must use an immutable staging file and conditionally create or
// update the exact remote identity. There is deliberately no delete operation.
trait Remote {
    fn events(
        &self,
        _path: &str,
        _expected_root: &str,
        _cursor: u64,
    ) -> Result<sproto::actions::native::EventBatch> {
        Err(events::UNAVAILABLE.into())
    }
    fn list(&self, path: &str) -> Result<Vec<Node>>;
    fn members(&self, path: &str) -> Result<Vec<Member>> {
        Ok(self.list(path)?.into_iter().map(Member::Entry).collect())
    }
    fn rename(&self, _target: RenameTarget<'_>) -> Result<Node> {
        Err(tr("当前连接不支持移动。").into())
    }
    fn get(&self, path: &str, node: &Node, dest: &Path) -> Result<String>;
    fn get_update(
        &self,
        path: &str,
        node: &Node,
        dest: &Path,
        _basis: Option<DownloadBasis>,
    ) -> Result<String> {
        self.get(path, node, dest)
    }
    fn delta_stats(&self) -> DeltaStats {
        DeltaStats::default()
    }
    fn put(
        &self,
        path: &str,
        expected: Option<&Node>,
        file: &Path,
        parent: Option<&str>,
        basis: Option<DownloadBasis>,
    ) -> Result<Node>;
    fn mkdir(&self, path: &str, parent: Option<&str>) -> Result<Node>;
}

#[derive(Clone)]
pub(super) struct Session {
    pub name: String,
    pub source: Source,
    pub space: String,
    pub scope: String,
}
impl Remote for Session {
    fn events(
        &self,
        path: &str,
        expected_root: &str,
        cursor: u64,
    ) -> Result<sproto::actions::native::EventBatch> {
        self.source.events(&self.space, path, expected_root, cursor)
    }
    fn list(&self, path: &str) -> Result<Vec<Node>> {
        self.source.listing(&self.space, path)
    }
    fn members(&self, path: &str) -> Result<Vec<Member>> {
        self.source.members(&self.space, path)
    }
    fn rename(&self, target: RenameTarget<'_>) -> Result<Node> {
        self.source.rename(&self.space, target)
    }
    fn get(&self, path: &str, node: &Node, dest: &Path) -> Result<String> {
        self.source.download(&self.space, path, node, dest)
    }
    fn get_update(
        &self,
        path: &str,
        node: &Node,
        dest: &Path,
        basis: Option<DownloadBasis>,
    ) -> Result<String> {
        self.source
            .download_update(&self.space, path, node, dest, basis)
    }
    fn delta_stats(&self) -> DeltaStats {
        self.source.delta_stats(&self.space)
    }
    fn put(
        &self,
        path: &str,
        expected: Option<&Node>,
        file: &Path,
        parent: Option<&str>,
        basis: Option<DownloadBasis>,
    ) -> Result<Node> {
        self.source
            .upload(
                &self.space,
                path,
                expected,
                file,
                parent,
                crate::source::Upload::Paired(basis),
            )
            .map(|(node, _)| node)
    }
    fn mkdir(&self, path: &str, parent: Option<&str>) -> Result<Node> {
        self.source.mkdir(&self.space, path, parent)
    }
}

#[derive(Clone, Serialize)]
struct Pair {
    local: PathBuf,
    path: String,
    single: bool,
    scope: String,
    device: String,
    remote_root: String,
}
impl Pair {
    fn overlaps(&self, p: &Pair) -> bool {
        let a = Path::new(&self.path);
        let b = Path::new(&p.path);
        self.local.starts_with(&p.local)
            || p.local.starts_with(&self.local)
            || self.device == p.device
            || (self.scope == p.scope
                && (a.starts_with(b) || b.starts_with(a) || self.remote_root == p.remote_root))
    }

    fn dir(&self) -> &Path {
        if self.single {
            self.local.parent().expect("file has parent")
        } else {
            &self.local
        }
    }
    fn name(&self) -> Option<&str> {
        self.single
            .then(|| self.local.file_name().unwrap().to_str().unwrap())
    }
    fn new(
        kw: &Value,
        single: bool,
        scope: &str,
        remote: &impl Remote,
        root: &Path,
        mount: &Path,
    ) -> Result<Self> {
        let path = field(kw, "path")?;
        check_path(path)?;
        let local = PathBuf::from(field(kw, "local")?);
        if !local.is_absolute()
            || local.file_name().is_none()
            || local.canonicalize().as_deref().ok() != Some(&local)
        {
            return Err(tr("请选择已存在的本机绝对路径，不能使用根目录或符号链接。").into());
        }
        if [root, mount]
            .iter()
            .any(|p| local.starts_with(p) || p.starts_with(&local))
            || local
                .components()
                .any(|s| s.as_os_str() == ".pinedock-history")
        {
            return Err(tr("不能使用 PineDock 的缓存、历史、挂载目录或其父目录。").into());
        }
        if single {
            if !local.is_file() {
                return Err(tr("请选择普通文件。").into());
            }
            leaf(
                local
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(tr("文件名无效。"))?,
            )?;
        } else if !local.is_dir() {
            return Err(tr("请选择本地目录。").into());
        }
        let mut pair = Self {
            local,
            path: path.into(),
            single,
            scope: scope.into(),
            device: String::new(),
            remote_root: anchor(remote, path)?,
        };
        pair.device = Tree::open(pair.dir())?.identity()?;
        Ok(pair)
    }
    fn key(&self) -> Result<String> {
        hash(&(&self.scope, &self.path, &self.local))
    }
}

fn anchor(remote: &impl Remote, path: &str) -> Result<String> {
    if path == "/" {
        return Ok("/".into());
    }
    let (parent, name) = path.rsplit_once('/').ok_or(tr(CHANGED))?;
    let rows = remote.list(if parent.is_empty() { "/" } else { parent })?;
    let mut matching = rows.iter().filter(|n| n.name == name);
    let node = matching.next().ok_or(tr(CHANGED))?;
    if !node.dir || node.id.is_empty() || matching.next().is_some() {
        return Err(tr(CHANGED).into());
    }
    Ok(node.id.clone())
}

fn scan_remote(
    remote: &impl Remote,
    pair: &Pair,
    region: &Region,
) -> Result<BTreeMap<String, Node>> {
    if anchor(remote, &pair.path)? != pair.remote_root {
        return Err(tr(CHANGED).into());
    }
    let mut out = BTreeMap::new();
    let mut pending = vec![(String::new(), 0)];
    let mut ids = HashSet::new();
    while let Some((prefix, depth)) = pending.pop() {
        region.check()?;
        for n in remote.list(&join(&pair.path, &prefix))? {
            if let Some(progress) = &region.progress {
                progress.remote()?;
            }
            if pair.name().is_some_and(|name| name != n.name) || (!pair.single && hidden(&n.name)) {
                continue;
            }
            leaf(&n.name)?;
            if n.id.is_empty() || n.version.is_empty() || n.size < 0 || !ids.insert(n.id.clone()) {
                return Err(tr("远端标识无效或重复，已停止。").into());
            }
            let rel = relative(&prefix, &n.name);
            if !region.includes(&prefix, &rel) {
                continue;
            }
            if n.dir && !pair.single && region.descends(&rel) {
                if depth >= MAX_DEPTH {
                    return Err(tr(TOO_DEEP).into());
                }
                pending.push((rel.clone(), depth + 1));
            }
            if out.insert(rel, n).is_some() {
                return Err(tr("远端存在重名项目，已停止。").into());
            }
        }
    }
    Ok(out)
}

// A disposable hint into the previous, verified backup. The current
// baseline remains authoritative even if all history is removed.
#[derive(Clone, Serialize, serde::Deserialize)]
struct Archive {
    run: String,
    hash: String,
    native: (u64, u64),
}

#[derive(Clone, Serialize)]
struct Base {
    id: String,
    version: String,
    hash: String,
    dir: bool,
    inode: Option<u64>,
    native: Option<(u64, u64)>,
    archive: Option<Archive>,
}
impl Base {
    fn basis(&self, file: File) -> Option<DownloadBasis> {
        let (sync_id, max_id) = self.native?;
        Some(DownloadBasis {
            file,
            file_id: self.id.clone(),
            version: NativeVersion { sync_id, max_id },
            sha256: self.hash.clone(),
        })
    }
    fn new(node: &Node, hash: &str, inode: Option<u64>) -> Self {
        Self {
            inode,
            native: node.native,
            archive: None,
            id: node.id.clone(),
            version: node.version.clone(),
            hash: hash.into(),
            dir: node.dir,
        }
    }
    // 0.4.0 left the digest of a directory empty. Bind it on the
    // next reviewed run. Its device is already part of Pair.device.
    fn directory(node: &Node, inode: u64) -> Self {
        Self::new(node, &format!("dir:{inode}"), Some(inode))
    }
}
fn sql<T>(r: rusqlite::Result<T>) -> Result<T> {
    r.map_err(|_| tr("无法读取或保存同步记录，请检查数据目录。").into())
}
struct Journal {
    db: Connection,
    key: String,
}
// Holds are separate from the last known good baseline. A missing peer
// cannot turn an unresolved conflict into a new, uploadable local file.
#[derive(Serialize)]
struct Hold {
    pending: bool,
    signature: String,
}
fn signature(local: Option<&Local>, node: Option<&Node>) -> Result<String> {
    hash(&(local, node.map(|n| (&n.id, &n.version, n.size, n.dir))))
}
impl Journal {
    fn open(root: &Path, pair: &Pair, automatic: bool) -> Result<Self> {
        let path = root.join("pairs.sqlite3");
        if path.is_symlink() {
            return Err(tr("同步记录不能是符号链接。").into());
        }
        if automatic && !path.is_file() {
            return Err(tr("同步记录丢失，已暂停。请核对两端后重新预览。").into());
        }
        let db = sql(Connection::open(path))?;
        sql(db.execute_batch(
            "CREATE TABLE IF NOT EXISTS bindings(
            key TEXT PRIMARY KEY,device TEXT NOT NULL,remote TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS files(
            key TEXT NOT NULL,path TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,
            digest TEXT NOT NULL,dir INTEGER NOT NULL,PRIMARY KEY(key,path));
            CREATE TABLE IF NOT EXISTS file_state(
            key TEXT NOT NULL,path TEXT NOT NULL,id TEXT NOT NULL,version TEXT NOT NULL,
            inode TEXT,sync_id TEXT,max_id TEXT,archive TEXT,PRIMARY KEY(key,path));
            CREATE INDEX IF NOT EXISTS files_by_id ON files(key,id);
            CREATE INDEX IF NOT EXISTS files_by_inode ON file_state(key,inode);
            CREATE TABLE IF NOT EXISTS moves(
            key TEXT NOT NULL,path TEXT NOT NULL,plan TEXT NOT NULL,PRIMARY KEY(key,path));
            CREATE TABLE IF NOT EXISTS holds(
            key TEXT NOT NULL,path TEXT NOT NULL,pending INTEGER NOT NULL,
            signature TEXT NOT NULL,PRIMARY KEY(key,path));",
        ))?;
        let key = pair.key()?;
        let binding = sql(db
            .query_row(
                "SELECT device,remote FROM bindings WHERE key=?1",
                [&key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional())?;
        if automatic && binding.is_none() {
            return Err(tr("同步配对记录丢失，已暂停。请核对两端后重新预览。").into());
        }
        if let Some((device, remote)) = binding
            && (device != pair.device || remote != pair.remote_root)
        {
            return Err(tr("同步目录已被替换，请核实后选择新的本地目录。").into());
        }
        Ok(Self { db, key })
    }
    // Seek by the indexed (key, path) columns for an event-driven pass.
    // Full inventories use a single sequential query per table instead.
    fn select<T>(
        &self,
        query: &'static str,
        paths: Option<&BTreeSet<&String>>,
        decode: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<BTreeMap<String, T>> {
        if let Some(paths) = paths {
            let tx = sql(self.db.unchecked_transaction())?;
            let mut out = BTreeMap::new();
            let mut st = sql(tx.prepare(&format!("{query} AND path=?2")))?;
            for path in paths {
                if let Some(value) = sql(st.query_row(params![self.key, path], &decode).optional())?
                {
                    out.insert((*path).clone(), value);
                }
            }
            drop(st);
            sql(tx.commit())?;
            Ok(out)
        } else {
            let mut st = sql(self.db.prepare(query))?;
            sql(sql(st.query_map([&self.key], |r| Ok((r.get(0)?, decode(r)?))))?.collect())
        }
    }
    fn read(&self, paths: Option<&BTreeSet<&String>>) -> Result<BTreeMap<String, Base>> {
        self.select(
            "SELECT path,id,version,digest,dir,inode,sync_id,max_id,archive FROM files
                LEFT JOIN file_state USING (key,path,id,version) WHERE key=?1",
            paths,
            |r| {
                let number = |idx: usize| -> rusqlite::Result<Option<u64>> {
                    Ok(r.get::<_, Option<String>>(idx)?
                        .and_then(|s| s.parse().ok()))
                };
                Ok(Base {
                    inode: number(5)?,
                    native: number(6)?.zip(number(7)?),
                    archive: r
                        .get::<_, Option<String>>(8)?
                        .and_then(|v| serde_json::from_str(&v).ok()),
                    id: r.get(1)?,
                    version: r.get(2)?,
                    hash: r.get(3)?,
                    dir: r.get(4)?,
                })
            },
        )
    }
    fn holds(&self, paths: Option<&BTreeSet<&String>>) -> Result<BTreeMap<String, Hold>> {
        self.select(
            "SELECT path,pending,signature FROM holds WHERE key=?1",
            paths,
            |r| {
                Ok(Hold {
                    pending: r.get(1)?,
                    signature: r.get(2)?,
                })
            },
        )
    }
    fn bind(
        &mut self,
        pair: &Pair,
        settled: &[(String, Base)],
        conflicts: &[(String, String)],
    ) -> Result<()> {
        let tx = sql(self.db.transaction())?;
        sql(tx.execute(
            "INSERT OR IGNORE INTO bindings VALUES (?,?,?)",
            params![self.key, pair.device, pair.remote_root],
        ))?;
        for (path, base) in settled {
            Self::save(&tx, &self.key, path, base)?;
        }
        for (path, signature) in conflicts {
            sql(tx.execute("INSERT INTO holds VALUES(?,?,0,?) ON CONFLICT(key,path)
                DO UPDATE SET signature=excluded.signature WHERE pending=0 AND signature!=excluded.signature",
                params![self.key,path,signature]))?;
        }
        sql(tx.commit())
    }
    // Durably mark an attempted mutation *before* the transport runs. A
    // process crash or lost receipt can never leave this pair free to resend.
    fn intent(&self, path: &str, digest: &str) -> Result<()> {
        sql(self.db.execute(
            "INSERT INTO holds VALUES(?,?,1,?)",
            params![self.key, path, digest],
        ))?;
        Ok(())
    }
    fn complete(&mut self, path: &str, base: &Base) -> Result<()> {
        let tx = sql(self.db.transaction())?;
        Self::save(&tx, &self.key, path, base)?;
        sql(tx.commit())
    }
    fn save(db: &Connection, key: &str, path: &str, base: &Base) -> Result<()> {
        sql(db.execute(
            "INSERT OR REPLACE INTO files VALUES(?,?,?,?,?,?)",
            params![key, path, base.id, base.version, base.hash, base.dir],
        ))?;
        sql(db.execute(
            "INSERT OR REPLACE INTO file_state
             (key,path,id,version,inode,sync_id,max_id,archive) VALUES (?,?,?,?,?,?,?,?)",
            params![
                key,
                path,
                base.id,
                base.version,
                base.inode.map(|v| v.to_string()),
                base.native.map(|v| v.0.to_string()),
                base.native.map(|v| v.1.to_string()),
                base.archive
                    .as_ref()
                    .and_then(|a| serde_json::to_string(a).ok())
            ],
        ))?;
        sql(db.execute(
            "DELETE FROM holds WHERE key=? AND path=?",
            params![key, path],
        ))?;
        Ok(())
    }
}

#[derive(Serialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Upload,
    Download,
    MkdirRemote,
    MkdirLocal,
    Conflict,
}
#[derive(Serialize)]
struct Item {
    path: String,
    action: Action,
    reason: &'static str,
}
struct Plan {
    pair: Pair,
    tree: Tree,
    disk: BTreeMap<String, Local>,
    cloud: BTreeMap<String, Node>,
    previous: BTreeMap<String, Base>,
    settled: Vec<(String, Base)>,
    conflicts: Vec<(String, String)>,
    items: Vec<Item>,
    unchanged: usize,
    fingerprint: String,
    journal: Option<Journal>,
    changes: moves::Changes,
}

fn same_bytes(
    remote: &impl Remote,
    root: &Path,
    path: &str,
    n: &Node,
    file: &Local,
) -> Result<bool> {
    let Local::File { size, hash, .. } = file else {
        return Ok(false);
    };
    if *size != n.size as u64 {
        return Ok(false);
    }
    let tmp = local(tempfile::tempdir_in(root))?;
    let staged = tmp.path().join("received");
    let got = remote.get(path, n, &staged)?;
    if disk::digest(&staged, None)?.hash() != Some(&got) {
        return Err(tr("下载校验未通过。").into());
    }
    Ok(&got == hash)
}

impl Plan {
    fn build(
        pair: Pair,
        remote: &impl Remote,
        root: &Path,
        cache: Option<&mut ScanCache>,
        region: &mut Region,
    ) -> Result<Self> {
        let tree = Tree::open(pair.dir())?;
        if tree.identity()? != pair.device {
            return Err(tr(CHANGED).into());
        }
        let journal = if pair.single {
            None
        } else {
            Some(Journal::open(root, &pair, cache.is_some())?)
        };
        let automatic = cache.is_some();
        let mut scratch = ScanCache::default();
        let cache = cache.unwrap_or(&mut scratch);
        let (disk, cloud, previous) = loop {
            if !region.full
                && let Some(j) = &journal
                && j.has_moves()?
            {
                *region = Region::all();
            }
            let disk = tree.scan_region(pair.name(), cache, region)?;
            let cloud = scan_remote(remote, &pair, region)?;
            let paths = (!region.full).then(|| disk.keys().chain(cloud.keys()).collect());
            let previous = match &journal {
                Some(j) => j.read(paths.as_ref())?,
                None => BTreeMap::new(),
            };
            // Discovering a previously unknown directory requires an inventory
            // of its children. Expand before running even one mutation.
            if !region.full
                && (disk
                    .iter()
                    .any(|(p, v)| matches!(v, Local::Directory(_)) && !previous.contains_key(p))
                    || cloud
                        .iter()
                        .any(|(p, v)| v.dir && !previous.contains_key(p))
                    || match &journal {
                        Some(j) => j.possible_move(&disk, &cloud, &previous)?,
                        None => false,
                    })
            {
                *region = Region::all();
                continue;
            }
            break (disk, cloud, previous);
        };
        let fingerprint = if automatic {
            String::new()
        } else {
            hash(&(&pair, &disk, &cloud, &previous))?
        };
        let mut plan = Self {
            pair,
            tree,
            disk,
            cloud,
            previous,
            items: vec![],
            settled: vec![],
            conflicts: vec![],
            unchanged: 0,
            fingerprint,
            journal,
            changes: moves::Changes::default(),
        };
        plan.classify(remote, root, region)?;
        Ok(plan)
    }
    fn classify(&mut self, remote: &impl Remote, root: &Path, region: &Region) -> Result<()> {
        region.check()?;
        let full = region.full;
        use Action::*;
        let mut blocked = HashSet::<String>::new();
        let selected = (!full).then(|| self.disk.keys().chain(self.cloud.keys()).collect());
        let holds = self
            .journal
            .as_ref()
            .map(|j| j.holds(selected.as_ref()))
            .transpose()?
            .unwrap_or_default();
        let excluded = self.discover_moves(&holds, remote, root)?;
        let paths: BTreeSet<_> = self.disk.keys().chain(self.cloud.keys()).collect();
        for rel in paths {
            if let Some(progress) = &region.progress {
                progress.compared()?;
            }
            if excluded.contains_or_below(rel) {
                continue;
            }
            if Path::new(rel)
                .ancestors()
                .skip(1)
                .any(|p| p.to_str().is_some_and(|s| blocked.contains(s)))
            {
                continue;
            }
            let here = self.disk.get(rel);
            let there = self.cloud.get(rel);
            let base = self.previous.get(rel);
            let hold = holds.get(rel);
            let mut settled = None;
            let decision = match (here, there) {
                (_, Some(_)) if self.pair.single => {
                    Some((Conflict, tr("同名项目已存在，单文件上传不会覆盖")))
                }
                (Some(Local::Skip), _) => {
                    Some((Conflict, tr("跳过符号链接、特殊文件或其他文件系统")))
                }
                (Some(_), None) | (None, Some(_)) if hold.is_some() => {
                    Some((Conflict, tr("上次冲突或传输结果未确认，一端缺失，保留现状")))
                }
                (Some(_), None) | (None, Some(_)) if base.is_some() => {
                    Some((Conflict, tr("一端已移除，保留另一端")))
                }
                (Some(Local::Directory(_)), None) => Some((MkdirRemote, tr("本地新增目录"))),
                (Some(_), None) => Some((Upload, tr("本地新增文件"))),
                (None, Some(n)) if n.dir => Some((MkdirLocal, tr("远端新增目录"))),
                (None, Some(_)) => Some((Download, tr("远端新增文件"))),
                (Some(Local::Directory(ino)), Some(n)) if n.dir => {
                    let bound = Base::directory(n, *ino);
                    if base.is_some_and(|b| {
                        !b.dir || b.id != n.id || (!b.hash.is_empty() && b.hash != bound.hash)
                    }) {
                        Some((Conflict, tr("本地或远端目录已被替换，跳过整棵子目录")))
                    } else if hold.is_some_and(|h| h.pending) {
                        Some((Conflict, tr("上次建目录结果未确认，请手动核对目录身份")))
                    } else if base.is_none() && hold.is_some() {
                        Some((Conflict, tr("上次目录类型冲突，请核对后使用新的配对目录")))
                    } else {
                        if base.is_none_or(|b| b.hash.is_empty() || b.inode.is_none())
                            || hold.is_some()
                        {
                            settled = Some(bound);
                        }
                        None
                    }
                }
                (Some(file @ Local::File { hash, .. }), Some(n)) if !n.dir => {
                    let mut matched = false;
                    let choice = match base {
                        Some(b) if b.dir => Some((Conflict, tr("上次同步时为目录"))),
                        Some(b) if b.id != n.id => {
                            Some((Conflict, tr("远端同名文件已被替换，请核对文件身份")))
                        }
                        _ if hold.is_some() => {
                            let h = &holds[rel];
                            if h.pending && h.signature != *hash {
                                Some((Conflict, tr("上次上传结果未确认，本地内容又有变化")))
                            } else if !h.pending && h.signature == signature(here, there)? {
                                Some((Conflict, tr("两端内容仍不同，等待手动处理")))
                            } else if same_bytes(
                                remote,
                                root,
                                &join(&self.pair.path, rel),
                                n,
                                file,
                            )? {
                                matched = true;
                                None
                            } else if h.pending {
                                Some((Conflict, tr("上次上传结果未确认，未重新发送")))
                            } else {
                                Some((Conflict, tr("两端内容仍不同，等待手动处理")))
                            }
                        }
                        Some(b) if b.id == n.id && b.version == n.version => {
                            if *hash == b.hash {
                                matched = b.inode != file.inode() || b.native != n.native;
                                None
                            } else {
                                Some((Upload, tr("仅本地内容有变化")))
                            }
                        }
                        Some(b) if b.id == n.id && *hash == b.hash => {
                            Some((Download, tr("仅远端版本有变化")))
                        }
                        _ => {
                            if same_bytes(remote, root, &join(&self.pair.path, rel), n, file)? {
                                matched = true;
                                None
                            } else {
                                Some((
                                    Conflict,
                                    if base.is_some() {
                                        tr("两端都已修改或文件被替换")
                                    } else {
                                        tr("首次同名但内容不同")
                                    },
                                ))
                            }
                        }
                    };
                    if matched {
                        settled = Some(Base::new(n, hash, file.inode()));
                    }
                    choice
                }
                _ => Some((Conflict, tr("文件与目录类型不同"))),
            };
            if let Some((action, reason)) = decision {
                if action == Conflict {
                    blocked.insert(rel.clone());
                    if !self.pair.single && !hold.is_some_and(|h| h.pending) {
                        self.conflicts.push((rel.clone(), signature(here, there)?));
                    }
                }
                self.items.push(Item {
                    path: rel.clone(),
                    action,
                    reason,
                });
            } else {
                if let Some(b) = settled {
                    self.settled.push((rel.clone(), b));
                }
                self.unchanged += 1;
            }
        }
        Ok(())
    }
    fn preview(&self, id: &str) -> Value {
        let counts = |a, b| {
            self.items
                .iter()
                .filter(|i| i.action == a || i.action == b)
                .count()
        };
        let visible: Vec<_> = self
            .items
            .iter()
            .filter(|i| i.action == Action::Conflict)
            .chain(self.items.iter().filter(|i| i.action != Action::Conflict))
            .take(100)
            .collect();
        json!({"id":id,"local":self.pair.local,"path":self.pair.path,
            "upload":counts(Action::Upload,Action::MkdirRemote),
            "download":counts(Action::Download,Action::MkdirLocal),
            "conflicts":counts(Action::Conflict,Action::Conflict),"unchanged":self.unchanged,
            "items":visible, "reviews":self.changes.visible(),"reviewCount":self.changes.reviews.len()})
    }
}

impl Plan {
    fn recheck(&self, remote: &impl Remote, cache: &mut ScanCache) -> Result<()> {
        self.recheck_intents()?;
        let tree = Tree::open(self.pair.dir())?;
        if tree.identity()? != self.pair.device {
            return Err(tr(CHANGED).into());
        }
        let disk = tree.scan(self.pair.name(), cache)?;
        let cloud = scan_remote(remote, &self.pair, &Region::all())?;
        let previous = match &self.journal {
            Some(j) => j.read(None)?,
            None => BTreeMap::new(),
        };
        if hash(&(&self.pair, &disk, &cloud, &previous))? != self.fingerprint {
            return Err(tr(CHANGED).into());
        }
        Ok(())
    }

    fn parent_id(&self, rel: &str) -> Result<Option<&str>> {
        if let Some((prefix, _)) = rel.rsplit_once('/') {
            let n = self
                .cloud
                .get(prefix)
                .filter(|n| n.dir)
                .ok_or(tr(CHANGED))?;
            Ok(Some(&n.id))
        } else if self.pair.path != "/" {
            Ok(Some(&self.pair.remote_root))
        } else {
            Ok(None)
        }
    }

    fn step(&mut self, rel: &str, action: Action, remote: &impl Remote, work: &Path) -> Result<()> {
        use Action::*;
        if let Some((prefix, _)) = rel.rsplit_once('/') {
            let Some(Local::Directory(expected)) = self.disk.get(prefix) else {
                return Err(tr(CHANGED).into());
            };
            if self.tree.directory_id(prefix)? != *expected {
                return Err(tr(CHANGED).into());
            }
        }
        let path = join(&self.pair.path, rel);
        let there = self.cloud.get(rel);
        let here = self.disk.get(rel);
        let had_both = here.is_some() && there.is_some();
        let mut baseline = match action {
            Upload => {
                let file = here.ok_or(tr(CHANGED))?;
                let tmp = self.tree.snapshot(rel, file, work)?;
                let basis = if let Some(n) = there {
                    let prev = self.previous.get(rel).ok_or(tr(CHANGED))?;
                    let old = self.tree.backup_remote(rel, prev, remote, &path, n)?;
                    prev.basis(old)
                } else {
                    None
                };
                if let Some(j) = &self.journal {
                    j.intent(rel, file.hash().ok_or(tr(CHANGED))?)?;
                }
                let n = remote.put(&path, there, tmp.path(), self.parent_id(rel)?, basis)?;
                if n.dir
                    || n.name != rel.rsplit('/').next().unwrap()
                    || n.id.is_empty()
                    || n.version.is_empty()
                    || there.is_some_and(|old| old.id != n.id)
                    || n.size as u64 != local(tmp.as_file().metadata())?.len()
                {
                    return Err(tr("远端写入结果未确认，已停止。请刷新后核对。").into());
                }
                Base::new(&n, file.hash().ok_or(tr(CHANGED))?, file.inode())
            }
            Download => {
                let n = there.ok_or(tr(CHANGED))?;
                let (got, ino) =
                    self.tree
                        .receive(rel, here, remote, &path, n, self.previous.get(rel))?;
                Base::new(n, &got, Some(ino))
            }
            MkdirLocal => {
                self.tree.mkdir(rel)?;
                let ino = self.tree.directory_id(rel)?;
                self.disk.insert(rel.into(), Local::Directory(ino));
                Base::directory(there.ok_or(tr(CHANGED))?, ino)
            }
            MkdirRemote => {
                // Bind children to the identity in the verified receipt, even
                // if another client replaces the directory immediately after.
                let Some(Local::Directory(ino)) = here else {
                    return Err(tr(CHANGED).into());
                };
                if self.tree.directory_id(rel)? != *ino {
                    return Err(tr(CHANGED).into());
                }
                if let Some(j) = &self.journal {
                    j.intent(rel, &format!("dir:{ino}"))?;
                }
                let n = remote.mkdir(&path, self.parent_id(rel)?)?;
                if !n.dir || n.id.is_empty() || path.rsplit('/').next() != Some(&n.name) {
                    return Err(tr(CHANGED).into());
                }
                let base = Base::directory(&n, *ino);
                self.cloud.insert(rel.into(), n);
                base
            }
            Conflict => return Err(tr(CHANGED).into()),
        };
        if !baseline.dir
            && had_both
            && let Some(old) = self.previous.get(rel).filter(|old| old.id == baseline.id)
        {
            baseline.archive = self.tree.archive(old);
        }
        if let Some(j) = &mut self.journal {
            j.complete(rel, &baseline)?;
        }
        Ok(())
    }

    fn run(&mut self, remote: &impl Remote, root: &Path, auto: bool) -> Result<Value> {
        if let Some(j) = &mut self.journal {
            j.bind(&self.pair, &self.settled, &self.conflicts)?;
        }
        let before = remote.delta_stats();
        let moved = self.run_moves(remote, root)?;
        let (mut uploaded, mut downloaded, mut conflicts) = (0, 0, 0);
        let mut issues = vec![];
        for item in std::mem::take(&mut self.items) {
            if item.action == Action::Conflict {
                conflicts += 1;
                if issues.len() < 100 {
                    issues.push(format!("{} · {}", item.path, item.reason));
                }
                continue;
            }
            // Ordered paths ensure directory creation precedes child actions.
            if let Err(e) = self.step(&item.path, item.action, remote, root) {
                return Err(trf!(
                    "已完成上传 {uploaded} 项、下载 {downloaded} 项。处理「{}」时停止。{e} 请先核对两端，不会自动重发。",
                    item.path,
                    downloaded = downloaded,
                    e = e,
                    uploaded = uploaded
                ));
            }
            if matches!(item.action, Action::Upload | Action::MkdirRemote) {
                uploaded += 1;
            } else {
                downloaded += 1;
            }
        }
        let after = remote.delta_stats();
        Ok(
            json!({"uploaded":uploaded,"downloaded":downloaded,"conflicts":conflicts,"issues":issues,"auto":auto,
            "moved":moved,
            "deltaUploads":after.uploads.saturating_sub(before.uploads),
            "deltaDownloads":after.downloads.saturating_sub(before.downloads),
            "savedBytes":after.saved.saturating_sub(before.saved)}),
        )
    }
}

struct Review {
    id: String,
    task: Option<String>,
    created: Instant,
    plan: Plan,
}

#[derive(Default)]
pub(super) struct Coordinator {
    pending: Option<Review>,
    scan: Option<scan::Scan>,
    tasks: Vec<Job>,
    // One shared transport, with immutable view bindings per approved scope.
    origins: BTreeMap<String, Session>,
    affected: Option<String>,
    sequence: u64,
    turn: usize,
}
impl Coordinator {
    pub fn affected(&self) -> Option<&str> {
        self.affected.as_deref()
    }

    pub fn state(&self) -> Value {
        self.tasks
            .iter()
            .find(|j| j.active())
            .map(|j| json!({"id":j.id,"path":j.pair.path,"local":j.pair.local}))
            .unwrap_or(Value::Null)
    }
    pub fn status(&self) -> Value {
        let tasks: Vec<_> = self
            .tasks
            .iter()
            .map(|job| {
                let mut status = job.status();
                if let Some(origin) = self.origins.get(&job.pair.scope) {
                    status["space"] = json!(origin.space);
                    status["spaceName"] = json!(origin.name);
                }
                status
            })
            .collect();
        json!({"sync":self.state(),"tasks":tasks,"background":false})
    }
    pub fn attention(&mut self) -> (bool, usize, usize) {
        let (mut changed, mut paused, mut issues) = (false, 0, 0);
        for job in &mut self.tasks {
            let (new, stopped, count) = job.attention();
            changed |= new;
            paused += usize::from(stopped);
            issues += count;
        }
        (changed, paused, issues)
    }
    pub fn uses(&self, dir: &Path) -> bool {
        self.tasks.iter().any(|job| job.pair.local == dir)
    }
    pub fn needs_review(&self) -> bool {
        self.tasks.iter().any(|job| job.needs_review())
    }
    pub fn busy_for_upgrade(&self) -> bool {
        self.pending.is_some() || self.scan.is_some() || self.has_jobs()
    }
    pub fn has_jobs(&self) -> bool {
        !self.tasks.is_empty()
    }
    pub fn detach(&mut self) {
        self.scan = None;
        self.pending = None;
    }
    pub fn stop(&mut self) {
        self.detach();
        self.tasks.clear();
        self.origins.clear();
        self.affected = None;
        self.turn = 0;
    }
    fn remove(&mut self, kw: &Value) -> Result<Value> {
        if kw.get("id").is_some() {
            let id = field(kw, "id")?;
            let i = self
                .tasks
                .iter()
                .position(|j| j.id == id)
                .ok_or(tr("没有这个同步任务。"))?;
            self.tasks.remove(i);
        } else {
            self.stop();
        }
        Ok(json!({}))
    }
    fn scope(session: &Session) -> Result<String> {
        if !session.source.writable(&session.space) || session.source.restore_id().is_empty() {
            return Err(tr("当前空间不支持写入。请连接可写的 Drive 空间。").into());
        }
        hash(&(&session.scope, session.source.restore_id()))
    }
    pub fn command(
        &mut self,
        action: &str,
        kw: &Value,
        session: &Session,
        root: &Path,
        mount: &Path,
    ) -> Result<Value> {
        self.affected = None;
        if action == "sync_stop" {
            return self.remove(kw);
        }
        if matches!(action, "sync_progress" | "sync_cancel") {
            return self.progress(kw, action == "sync_cancel");
        }
        let bound = match action {
            "sync_review" | "sync_prepare_review" | "sync_tick" => {
                let id = kw.get("id").and_then(Value::as_str);
                self.tasks
                    .iter()
                    .find(|job| {
                        (action != "sync_tick" || job.active())
                            && id.map_or(action == "sync_tick", |v| v == job.id)
                    })
                    .and_then(|job| self.origins.get(&job.pair.scope))
            }
            "sync_apply" => self
                .pending
                .as_ref()
                .and_then(|r| self.origins.get(&r.plan.pair.scope)),
            _ => None,
        };
        let origin = bound.unwrap_or(session).clone();
        if matches!(action, "sync_prepare" | "sync_prepare_review") {
            return self.prepare(kw, origin, root, mount, action == "sync_prepare_review");
        }
        let scope = Self::scope(&origin)?;
        self.affected = Some(origin.scope.clone());
        self.origins.insert(scope.clone(), origin.clone());
        let mut response = self.handle(action, kw, &scope, &origin, (root, mount))?;
        response["space"] = json!(origin.space);
        response["spaceName"] = json!(origin.name);
        Ok(response)
    }

    // The browser may now be showing a completely different, even read-only,
    // view. Resolve each scheduled job using its own original session.
    pub fn pulse(&mut self, root: &Path) -> Result<Option<Value>> {
        self.affected = None;
        let now = Instant::now();
        let Some(index) = self.ready(now) else {
            return Ok(None);
        };
        let job = &mut self.tasks[index];
        let Some(origin) = self.origins.get(&job.pair.scope) else {
            job.pause(tr(CHANGED));
            return Err(tr(CHANGED).into());
        };
        self.affected = Some(origin.scope.clone());
        let scope = Self::scope(origin)?;
        job.tick(&scope, origin, root, now, false)
    }
    fn ready(&mut self, now: Instant) -> Option<usize> {
        for _ in 0..self.tasks.len() {
            let index = self.turn % self.tasks.len();
            self.turn = index + 1;
            let job = &mut self.tasks[index];
            if let Some(origin) = self.origins.get(&job.pair.scope) {
                job.notify(origin.source.revision(&origin.space), now);
            }
            if job.due(now) {
                return Some(index);
            }
        }
        None
    }
    #[cfg(test)]
    fn advance(
        &mut self,
        scope: &str,
        remote: &impl Remote,
        root: &Path,
        now: Instant,
    ) -> Result<Option<Value>> {
        let Some(index) = self.ready(now) else {
            return Ok(None);
        };
        self.tasks[index].tick(scope, remote, root, now, false)
    }
    fn stage_plan(&mut self, plan: Plan, task: Option<String>) -> Result<Value> {
        self.sequence = self.sequence.wrapping_add(1);
        let id = hash(&(
            &plan.fingerprint,
            self.sequence,
            std::time::SystemTime::now(),
        ))?;
        let mut result = plan.preview(&id);
        if let Some(task) = &task {
            result["task"] = json!(task);
        }
        self.pending = Some(Review {
            id,
            task,
            created: Instant::now(),
            plan,
        });
        Ok(result)
    }
    fn handle(
        &mut self,
        action: &str,
        kw: &Value,
        scope: &str,
        remote: &impl Remote,
        dirs: (&Path, &Path),
    ) -> Result<Value> {
        let (root, mount) = dirs;
        match action {
            "upload_plan" | "sync_plan" | "sync_review" => {
                self.detach();
                let (pair, task) = if action == "sync_review" {
                    let id = field(kw, "id")?;
                    let job = self
                        .tasks
                        .iter()
                        .find(|j| j.id == id && j.pair.scope == scope)
                        .ok_or(tr(EXPIRED))?;
                    (job.pair.clone(), Some(job.id.clone()))
                } else {
                    (
                        Pair::new(kw, action == "upload_plan", scope, remote, root, mount)?,
                        None,
                    )
                };
                if !pair.single
                    && self
                        .tasks
                        .iter()
                        .any(|j| task.as_ref() != Some(&j.id) && j.active() && j.overlaps(&pair))
                {
                    return Err(tr(
                        "与已有任务的本地或远端目录重叠，请选择独立目录或先移除对应任务。",
                    )
                    .into());
                }
                let plan = Plan::build(pair, remote, root, None, &mut Region::all())?;
                self.stage_plan(plan, task)
            }
            "sync_apply" => {
                let mut review = self.pending.take().ok_or(tr(EXPIRED))?;
                if review.id != field(kw, "id")?
                    || review.created.elapsed() > Duration::from_secs(900)
                    || scope != review.plan.pair.scope
                {
                    return Err(tr(EXPIRED).into());
                }
                let auto = kw["auto"].as_bool().ok_or(tr("请选择单次或自动同步。"))?;
                if auto && review.plan.pair.single {
                    return Err(tr("单次上传不能开启自动同步。").into());
                }
                if let Some(task) = &review.task
                    && (!auto
                        || !self
                            .tasks
                            .iter()
                            .any(|j| &j.id == task && j.pair.scope == scope))
                {
                    return Err(tr(EXPIRED).into());
                }
                review.plan.select_moves(kw)?;
                let mut checked = ScanCache::default();
                review.plan.recheck(remote, &mut checked)?;
                if auto {
                    // Replace the exact reviewed task only. Other jobs keep
                    // their watches, cursors and pending changes.
                    if let Some(task) = &review.task {
                        let index = self
                            .tasks
                            .iter()
                            .position(|j| &j.id == task)
                            .ok_or(tr(EXPIRED))?;
                        let (mut job, mut result) =
                            match Job::start(review.id, &mut review.plan, checked, remote, root) {
                                Ok(started) => started,
                                Err(e) => {
                                    self.tasks[index].pause(&e);
                                    return Err(e);
                                }
                            };
                        job.continue_alerts(&self.tasks[index]);
                        result["id"] = json!(job.id);
                        self.tasks[index] = job;
                        return Ok(result);
                    }
                    let (job, mut result) =
                        Job::start(review.id, &mut review.plan, checked, remote, root)?;
                    result["id"] = json!(job.id);
                    self.tasks.retain(|j| {
                        j.active()
                            || j.pair.scope != job.pair.scope
                            || j.pair.local != job.pair.local
                            || j.pair.path != job.pair.path
                    });
                    self.tasks.push(job);
                    Ok(result)
                } else {
                    review.plan.run(remote, root, false)
                }
            }
            "sync_stop" => self.remove(kw),
            "sync_tick" => {
                let id = kw.get("id").map(|_| field(kw, "id")).transpose()?;
                let job = self
                    .tasks
                    .iter_mut()
                    .find(|j| j.active() && id.is_none_or(|id| j.id == id))
                    .ok_or(tr("没有运行中的同步任务。"))?;
                job.tick(scope, remote, root, Instant::now(), true)?
                    .ok_or_else(|| tr(CHANGED).into())
            }
            _ => Err(tr("不支持此操作。").into()),
        }
    }
}
