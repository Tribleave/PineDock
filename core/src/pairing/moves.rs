// SPDX-License-Identifier: MIT
//! Review a whole name change as one operation, even for large directories.
//! There is no deletion RPC. Recycling is a same-parent, reversible rename.
use super::*;
use crate::i18n::tr;
use serde::Deserialize;

mod check;
mod journal;

const LIMIT: usize = 100;
const RECYCLE: &str = ".pinedock-recycle-";
const AMBIGUOUS: &str = "改名或移除时两端状态不一致，保留原件并跳过相关路径";
const PENDING: &str = "上次移动结果未确认，已冻结新旧路径，请核对两端";

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    RenameRemote,
    RenameLocal,
    RecycleRemote,
    RecycleLocal,
}
impl Kind {
    fn remote(self) -> bool {
        matches!(self, Self::RenameRemote | Self::RecycleRemote)
    }
    fn recycle(self) -> bool {
        matches!(self, Self::RecycleLocal | Self::RecycleRemote)
    }
    fn reason(self) -> &'static str {
        match self {
            Self::RenameRemote => tr("本地已改名，等待确认移动 NAS 原件"),
            Self::RenameLocal => tr("NAS 已改名，等待确认移动本地原件"),
            Self::RecycleRemote => tr("本地已移除，等待确认将 NAS 原件移入回收区"),
            Self::RecycleLocal => tr("NAS 已移除，等待确认将本地原件移入回收区"),
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub(super) struct Change {
    action: Kind,
    path: String,
    to: String,
    count: usize,
    directory: bool,
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}
fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn branch<'a, T>(
    map: &'a BTreeMap<String, T>,
    path: &str,
) -> impl Iterator<Item = (&'a String, &'a T)> {
    let prefix = format!("{path}/");
    map.get_key_value(path).into_iter().chain(
        map.range(prefix.clone()..)
            .take_while(move |(p, _)| p.starts_with(&prefix)),
    )
}

impl Change {
    fn validate(&self) -> Result<()> {
        for path in [&self.path, &self.to] {
            for part in path.split('/') {
                leaf(part)?;
                if hidden(part)
                    && !(self.action.recycle()
                        && path == &self.to
                        && part == name(path)
                        && part.starts_with(RECYCLE))
                {
                    return Err(CHANGED.into());
                }
            }
        }
        if Path::new(&self.path).starts_with(&self.to)
            || Path::new(&self.to).starts_with(&self.path)
            || (self.action.recycle()
                && (parent(&self.path) != parent(&self.to) || !name(&self.to).starts_with(RECYCLE)))
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    /// Path on each side before or after the reviewed operation. The
    /// originating side of a removal is always expected to be absent.
    fn at(&self, remote: bool, after: bool) -> Option<&str> {
        if remote == self.action.remote() {
            Some(if after { &self.to } else { &self.path })
        } else if self.action.recycle() {
            None
        } else {
            Some(&self.to)
        }
    }
}

#[derive(Default)]
pub(super) struct Changes {
    pub(super) reviews: Vec<Change>,
    approved: Vec<Change>,
    recovered: Vec<Change>,
    converged: Vec<Change>,
    state: String,
}
impl Changes {
    pub(super) fn visible(&self) -> &[Change] {
        &self.reviews[..LIMIT.min(self.reviews.len())]
    }
}

#[derive(Default)]
pub(super) struct Excluded(BTreeSet<String>);
impl Excluded {
    pub(super) fn contains_or_below(&self, path: &str) -> bool {
        Path::new(path)
            .ancestors()
            .filter_map(Path::to_str)
            .any(|p| self.0.contains(p))
    }
    fn include(&mut self, c: &Change) {
        self.0.insert(c.path.clone());
        self.0.insert(c.to.clone());
    }
}

pub(crate) fn trash_name(path: &str) -> Result<String> {
    let date = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let nonce = hash(&(path, std::time::SystemTime::now()))?;
    let mut label = name(path).to_owned();
    while label.len() > 184 {
        label.pop();
    }
    Ok(relative(
        parent(path),
        &format!("{RECYCLE}{date}-{}-{label}", &nonce[..12]),
    ))
}

fn same_local(old: &Base, local: &Local) -> bool {
    old.inode.is_some()
        && old.inode == local.inode()
        && match local {
            Local::Directory(_) => old.dir,
            Local::File { hash, .. } => !old.dir && hash == &old.hash,
            Local::Skip => false,
        }
}

impl Plan {
    fn stable_parents(&self, path: &str, holds: &BTreeMap<String, Hold>) -> bool {
        Path::new(path)
            .ancestors()
            .skip(1)
            .filter_map(Path::to_str)
            .filter(|p| !p.is_empty())
            .all(|p| {
                let Some(base) = self.previous.get(p) else {
                    return false;
                };
                base.dir
                    && !holds.contains_key(p)
                    && self.disk.get(p).is_some_and(|v| same_local(base, v))
                    && self.cloud.get(p).is_some_and(|n| n.dir && n.id == base.id)
            })
    }

    // Metadata-only discovery. A repeated idle pass must never read a
    // candidate's contents over the network. Verify them on selection.
    fn qualifies(&self, c: &Change, holds: &BTreeMap<String, Hold>) -> bool {
        if c.validate().is_err()
            || !self.stable_parents(&c.path, holds)
            || !self.stable_parents(&c.to, holds)
            || branch(&self.previous, &c.to).next().is_some()
            || branch(holds, &c.path).next().is_some()
            || branch(holds, &c.to).next().is_some()
        {
            return false;
        }
        let local = c.at(false, false);
        let remote = c.at(true, false);
        for path in [&c.path, &c.to] {
            if branch(&self.disk, path).count()
                != if local == Some(path.as_str()) {
                    c.count
                } else {
                    0
                }
                || branch(&self.cloud, path).count()
                    != if remote == Some(path.as_str()) {
                        c.count
                    } else {
                        0
                    }
            {
                return false;
            }
        }
        for (path, b) in branch(&self.previous, &c.path) {
            let suffix = &path[c.path.len()..];
            if let Some(dir) = local
                && !self
                    .disk
                    .get(&format!("{dir}{suffix}"))
                    .is_some_and(|f| same_local(b, f))
            {
                return false;
            }
            if let Some(dir) = remote
                && !self.cloud.get(&format!("{dir}{suffix}")).is_some_and(|n| {
                    n.id == b.id
                        && n.dir == b.dir
                        && (b.dir || n.version == b.version || c.action == Kind::RenameLocal)
                })
            {
                return false;
            }
        }
        true
    }

    pub(super) fn discover_moves(
        &mut self,
        holds: &BTreeMap<String, Hold>,
        remote: &impl Remote,
        root: &Path,
    ) -> Result<Excluded> {
        let mut excluded = Excluded::default();
        let Some(journal) = &self.journal else {
            return Ok(excluded);
        };
        let pending = journal.moves()?;
        if !self.fingerprint.is_empty() {
            self.changes.state = hash(&(holds, &pending))?;
        }
        let mut local = BTreeMap::new();
        for (path, entry) in &self.disk {
            if let Local::File { ino, .. } | Local::Directory(ino) = entry {
                local
                    .entry(*ino)
                    .or_insert_with(Vec::new)
                    .push(path.as_str());
            }
        }
        let cloud: BTreeMap<_, _> = self
            .cloud
            .iter()
            .map(|(p, n)| (n.id.as_str(), p.as_str()))
            .collect();
        for c in pending {
            excluded.include(&c);
            // A user may have moved the same object a second time while the
            // first receipt was lost. A third name is not a fresh addition.
            for (_, old) in branch(&self.previous, &c.path) {
                if let Some(names) = old.inode.and_then(|i| local.get(&i)) {
                    excluded.0.extend(names.iter().map(|p| p.to_string()));
                }
                if let Some(&n) = cloud.get(old.id.as_str()) {
                    excluded.0.insert(n.to_owned());
                }
            }
            if self.verify_move(&c, true, remote, root).is_ok() {
                self.changes.recovered.push(c);
            } else {
                self.items.push(Item {
                    path: c.path,
                    action: Action::Conflict,
                    reason: tr(PENDING),
                });
            }
        }
        for (path, base) in &self.previous {
            if excluded.contains_or_below(path) {
                continue;
            }
            let here = self.disk.get(path);
            let there = self.cloud.get(path);
            let alternative = base.inode.and_then(|i| local.get(&i));
            let local_move =
                alternative.and_then(|names| names.iter().find(|&&n| n != path).copied());
            let remote_move = cloud.get(base.id.as_str()).copied().filter(|&n| n != path);
            if here.is_some() && there.is_some() && local_move.is_none() && remote_move.is_none() {
                continue;
            }
            if here.is_none() && there.is_none() && local_move.is_none() && remote_move.is_none() {
                continue;
            }
            if let (None, None, Some(a), Some(b)) = (here, there, local_move, remote_move)
                && a == b
                && !excluded.contains_or_below(a)
                && branch(&self.previous, a).next().is_none()
                && branch(holds, path).next().is_none()
                && branch(holds, a).next().is_none()
            {
                // Both users already made the same move. Only the baseline
                // needs to change. Require the same proof as receipt recovery.
                let c = Change {
                    action: Kind::RenameRemote,
                    path: path.clone(),
                    to: a.into(),
                    count: branch(&self.previous, path).count(),
                    directory: base.dir,
                };
                if self.verify_move(&c, true, remote, root).is_ok() {
                    excluded.include(&c);
                    self.unchanged += c.count;
                    self.changes.converged.push(c);
                    continue;
                }
            }
            // A removed directory may contain files that were moved out
            // first. Hold those destinations too, even if the root vanished.
            let mut split = false;
            if base.dir {
                for (child, entry) in branch(&self.previous, path).skip(1) {
                    let suffix = &child[path.len()..];
                    let expected_local = format!("{}{suffix}", local_move.unwrap_or(path));
                    let expected_remote = format!("{}{suffix}", remote_move.unwrap_or(path));
                    if let Some(names) = entry.inode.and_then(|i| local.get(&i)) {
                        for &n in names {
                            if n != expected_local {
                                excluded.0.insert(n.into());
                                split = true;
                            }
                        }
                    }
                    if let Some(&n) = cloud.get(entry.id.as_str())
                        && n != expected_remote
                    {
                        excluded.0.insert(n.into());
                        split = true;
                    }
                }
            }
            // One root represents its descendants, independent of whether
            // its destination sorts before or after the source.
            let candidate = match (here, there, local_move, remote_move) {
                (None, Some(_), Some(to), None) => Some((Kind::RenameRemote, to.to_owned())),
                (Some(_), None, None, Some(to)) => Some((Kind::RenameLocal, to.to_owned())),
                (None, Some(_), None, None) => Some((Kind::RecycleRemote, trash_name(path)?)),
                (Some(_), None, None, None) => Some((Kind::RecycleLocal, trash_name(path)?)),
                _ => None,
            };
            let mut reason = tr(AMBIGUOUS);
            if let Some((action, to)) = candidate {
                let c = Change {
                    action,
                    path: path.clone(),
                    to,
                    count: branch(&self.previous, path).count(),
                    directory: base.dir,
                };
                if !split && !excluded.contains_or_below(&c.to) && self.qualifies(&c, holds) {
                    reason = c.action.reason();
                    self.changes.reviews.push(c);
                }
            }
            excluded.0.insert(path.clone());
            if let Some(names) = alternative {
                excluded.0.extend(names.iter().map(|s| s.to_string()));
            }
            if let Some(moved) = remote_move {
                excluded.0.insert(moved.to_owned());
            }
            self.items.push(Item {
                path: path.clone(),
                action: Action::Conflict,
                reason,
            });
        }
        Ok(excluded)
    }

    pub(super) fn select_moves(&mut self, kw: &Value) -> Result<()> {
        let Some(indices) = kw.get("reviews") else {
            return Ok(());
        };
        let mut selected = BTreeSet::new();
        for index in indices.as_array().ok_or(EXPIRED)? {
            let i = index
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(EXPIRED)?;
            let c = self.changes.visible().get(i).ok_or(EXPIRED)?;
            if !selected.insert(c.path.clone()) {
                return Err(EXPIRED.into());
            }
            self.changes.approved.push(c.clone());
        }
        self.items.retain(|item| !selected.contains(&item.path));
        Ok(())
    }
}
