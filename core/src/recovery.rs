// SPDX-License-Identifier: MIT
//! Recover only drafts the daemon discovered at startup or sealed after a
//! failed write. A path in metadata is never a local filesystem instruction.
use super::*;
use std::{
    fs::{self, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

#[derive(Deserialize)]
struct Record {
    scope: String,
    path: String,
    created: i64,
    database: Option<String>,
    phase: Option<String>,
    base: Option<Original>,
}

#[derive(Deserialize)]
struct Original {
    id: String,
    version: String,
}

pub(super) fn database(source: &Source) -> String {
    format!("{:x}", Sha256::digest(source.restore_id().as_bytes()))
}

fn regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

fn record(data: &Path) -> Option<Record> {
    const LIMIT: u64 = 128 * 1024;
    let dir = data.parent()?;
    if !fs::symlink_metadata(dir).ok()?.is_dir()
        || !fs::symlink_metadata(dir.parent()?).ok()?.is_dir()
    {
        return None;
    }
    let file = regular(&dir.join("info.json")).ok()?;
    if file.metadata().ok()?.len() > LIMIT {
        return None;
    }
    let info: Record = serde_json::from_reader(file.take(LIMIT + 1)).ok()?;
    check_path(&info.path).ok()?;
    (info.path != "/" && info.created > 0 && !info.path.chars().any(char::is_control))
        .then_some(info)
}

impl Record {
    fn space<'a>(&self, prefs: &'a Settings) -> Option<&'a Space> {
        prefs
            .spaces
            .iter()
            .find(|s| prefs.scope_for(&s.id) == self.scope)
    }
}

impl Engine {
    // After a rejected rename some editors fall back to truncating the
    // target. A failed save must never grant that second write.
    pub(super) fn unresolved(&self, scope: &str, remote: &str) -> bool {
        self.recoveries.iter().filter(|p| p.is_file()).any(|p| {
            record(p).is_none_or(|r| {
                r.scope == scope
                    && links::overlaps(
                        Path::new(&remote.to_lowercase()),
                        Path::new(&r.path.to_lowercase()),
                    )
            })
        })
    }
    // Unknown metadata can never authorize a write. A read-only mapping
    // cannot publish an edit, even when it shares the same remote prefix.
    pub(super) fn pending_by_link(&self) -> Vec<usize> {
        let mut counts = vec![0; self.settings.links.len()];
        for pending in self.recoveries.iter().filter(|p| p.is_file()) {
            let info = record(pending);
            let known = info
                .as_ref()
                .and_then(|r| r.space(&self.settings).map(|s| (s, Path::new(&r.path))));
            for (link, count) in self.settings.links.iter().zip(&mut counts) {
                if link.lazy()
                    && known.is_none_or(|(space, path)| {
                        space.id == link.space
                            && links::overlaps(
                                Path::new(&path.to_string_lossy().to_lowercase()),
                                Path::new(&link.path.to_lowercase()),
                            )
                    })
                {
                    *count += 1;
                }
            }
        }
        counts
    }
}

const STALE: &str = "草稿已变化，请刷新后重试";
const REVIEW: &str = "远端文件已变化，请重新核对";

pub(super) struct Verified {
    generation: u64,
    space: String,
    node: source::Node,
}

struct Draft {
    id: String,
    data: PathBuf,
    size: u64,
    modified: i64,
    info: Option<Record>,
}

fn stamp(m: &fs::Metadata) -> (u64, u64, u64, i64, i64) {
    (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec())
}

impl Draft {
    // IDs are opaque, tied to the original directory, file and metadata.
    // Never join an ID or remote path received from a client onto the data root.
    fn read(data: &Path) -> Option<Self> {
        let dir = data.parent()?;
        if !fs::symlink_metadata(dir.parent()?).ok()?.is_dir() {
            return None;
        }
        let folder = fs::symlink_metadata(dir).ok()?;
        let meta = data.symlink_metadata().ok()?;
        if !folder.is_dir() || !meta.is_file() || meta.nlink() != 1 {
            return None;
        }
        let side = dir.join("info.json").symlink_metadata().ok();
        let identity = (stamp(&folder), stamp(&meta), side.as_ref().map(stamp));
        let id = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity).ok()?));
        Some(Self {
            id,
            data: data.into(),
            size: meta.len(),
            modified: meta.mtime(),
            info: record(data),
        })
    }
    fn current(&self) -> Result<()> {
        if Self::read(&self.data).is_some_and(|d| d.id == self.id) {
            Ok(())
        } else {
            Err(tr(STALE).into())
        }
    }

    fn open(&self) -> Result<File> {
        let file = local(regular(&self.data))?;
        fs2::FileExt::try_lock_exclusive(&file).map_err(|_| tr("文件仍在使用，请关闭后重试"))?;
        self.current()?;
        if stamp(&local(file.metadata())?) != stamp(&local(self.data.symlink_metadata())?) {
            return Err(tr(STALE).into());
        }
        Ok(file)
    }

    fn space<'a>(&self, prefs: &'a Settings, source: &Source) -> Option<&'a Space> {
        let info = self.info.as_ref()?;
        if !matches!(source, Source::Drive(_))
            || info
                .database
                .as_ref()
                .is_some_and(|d| d != &database(source))
        {
            return None;
        }
        info.space(prefs)
    }
    fn row(&self, prefs: &Settings, source: &Source) -> Value {
        let info = self.info.as_ref();
        let phase = match info.and_then(|r| r.phase.as_deref()) {
            Some("editing") => "interrupted",
            Some("conflict") => "conflict",
            _ if info.is_none() => "unknown",
            _ => "unconfirmed",
        };
        json!({"id":self.id,"size":self.size,"created":info.map_or(self.modified,|r|r.created),
            "space":info.and_then(|r|r.space(prefs)).map(|space|&space.id),
            "path":info.map(|r|&r.path),"phase":phase,"comparable":self.space(prefs,source).is_some()})
    }

    fn remote(&self, source: &Source, space: &str) -> Result<Option<source::Node>> {
        let info = self.info.as_ref().ok_or(tr(STALE))?;
        let (parent, name) = info.path.rsplit_once('/').ok_or(tr(STALE))?;
        let entries = source.inventory(space, if parent.is_empty() { "/" } else { parent })?;
        let mut matched = entries.into_iter().filter(|m| m.name() == name);
        match (matched.next(), matched.next()) {
            (Some(source::Member::Entry(node)), None) if !node.dir && !node.id.is_empty() => {
                Ok(Some(node))
            }
            (None, None) => Ok(None),
            _ => Err(tr(REVIEW).into()),
        }
    }

    fn confirm(&self, source: &Source, space: &str, expected: &source::Node) -> Result<()> {
        let next = self.remote(source, space)?.ok_or(tr(REVIEW))?;
        if next.id != expected.id || next.version != expected.version || next.size != expected.size
        {
            return Err(tr(REVIEW).into());
        }
        self.current()
    }

    fn archive(&self, root: &Path) -> Result<()> {
        let history = root.join("history");
        cache::private(&history)?;
        let parent = local(File::open(root.join("pending")))?;
        let dest = local(File::open(&history))?;
        let dir = self.data.parent().ok_or(tr(STALE))?;
        self.current()?;
        // Keep the whole private directory and make the transition atomic.
        // Even a crash between export and archival leaves the draft intact.
        pairing::rename_checked(
            dir,
            &history.join(format!("recovered-{}", self.id)),
            libc::RENAME_NOREPLACE,
        )?;
        local(dest.sync_all())?;
        local(parent.sync_all())?;
        local(local(File::open(root))?.sync_all())
    }
}

impl App {
    pub(super) fn recovery(&mut self, action: &str, kw: &Value) -> Result<Value> {
        let (paths, settings, source, generation) = {
            let e = self.lock()?;
            (
                e.recoveries.clone(),
                e.settings.clone(),
                e.source.clone(),
                e.generation,
            )
        };
        let mut drafts = paths.iter().filter_map(|path| Draft::read(path));
        if action == "recovery_list" {
            let mut rows: Vec<_> = drafts.map(|d| d.row(&settings, &source)).collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r["created"].as_i64()));
            return Ok(Value::Array(rows));
        }
        let id = field(kw, "id")?;
        let draft = drafts.find(|d| d.id == id).ok_or(tr(STALE))?;
        let mut file = draft.open()?;
        let proof = if matches!(action, "recovery_resolve" | "recovery_compare") {
            self.verified_drafts.remove(id)
        } else {
            None
        };
        match action {
            "recovery_compare" => {
                let space = &draft
                    .space(&settings, &source)
                    .ok_or(tr("请先连接草稿所属的空间"))?
                    .id;
                let info = draft.info.as_ref().ok_or(tr(STALE))?;
                let Some(node) = draft.remote(&source, space)? else {
                    return Ok(json!({"result":"missing"}));
                };
                if info.base.as_ref().is_some_and(|b| b.id != node.id) {
                    return Ok(json!({"result":"replaced"}));
                }
                let same = if u64::try_from(node.size).ok() != Some(draft.size) {
                    false
                } else {
                    // Only the explicitly selected file can be fetched. Compare
                    // verified bytes, not timestamp, size or cache metadata.
                    let staging = self.lock()?.cache.stage_readback(draft.size)?;
                    let remote = source.download(
                        space,
                        &info.path,
                        &node,
                        &staging.path().join("remote"),
                    )?;
                    let mut hash = Sha256::new();
                    if local(io::copy(&mut file, &mut hash))? != draft.size {
                        return Err(tr(STALE).into());
                    }
                    draft.confirm(&source, space, &node)?;
                    format!("{:x}", hash.finalize()) == remote
                };
                let outcome = if same {
                    self.verified_drafts.insert(
                        id.into(),
                        Verified {
                            generation,
                            space: space.to_owned(),
                            node,
                        },
                    );
                    "same"
                } else if info
                    .base
                    .as_ref()
                    .is_some_and(|b| b.version != node.version)
                {
                    "changed"
                } else {
                    "different"
                };
                return Ok(json!({"result":outcome}));
            }
            "recovery_resolve" => {
                let verified = proof
                    .filter(|v| {
                        v.generation == generation
                            && draft
                                .space(&settings, &source)
                                .is_some_and(|s| s.id == v.space)
                    })
                    .ok_or(tr(REVIEW))?;
                draft.confirm(&source, &verified.space, &verified.node)?;
            }
            "recovery_export" | "recovery_keep" => {
                self.write_export(kw, |out| {
                    if local(io::copy(&mut file, out))? != draft.size {
                        return Err(tr(STALE).into());
                    }
                    draft.current()
                })?;
                if action == "recovery_export" {
                    return Ok(json!({}));
                }
            }
            _ => return Err(tr("不支持的操作").into()),
        }
        draft.archive(&self.root)?;
        self.verified_drafts.remove(id);
        self.lock()?.recoveries.remove(&draft.data);
        // A failed remount does not undo a durable export or archive.
        let resumed = self.resume_deferred().is_ok();
        Ok(json!({"resumed":resumed}))
    }
}
