// SPDX-License-Identifier: MIT
use super::*;
use crate::i18n::tr;

const EXTRA: &str = "目录含有未核对的文件、隐藏项目或链接，已停止移动。";
const UNCERTAIN: &str = "移动结果未确认，已冻结新旧路径。请重新核对两端，不会自动重发。";

impl Plan {
    // Use the same fresh listing to prove both presence and absence when
    // the endpoints share a parent. Never mix two pages from distinct scans.
    fn cloud_endpoints(
        &self,
        remote: &impl Remote,
        c: &Change,
        expected: Option<&str>,
    ) -> Result<Option<Node>> {
        let (src, dst) = (parent(&c.path), parent(&c.to));
        let from_name = name(&c.path).to_lowercase();
        let to_name = name(&c.to).to_lowercase();
        let mut found = None;
        for dir in BTreeSet::from([src, dst]) {
            for member in remote.members(&join(&self.pair.path, dir))? {
                let key = member.name().to_lowercase();
                let old = dir == src && key == from_name;
                let new = dir == dst && key == to_name;
                if !old && !new {
                    continue;
                }
                if old && new || found.is_some() {
                    return Err(CHANGED.into());
                }
                let path = if old { c.path.as_str() } else { c.to.as_str() };
                if expected != Some(path) || member.name() != name(path) {
                    return Err(CHANGED.into());
                }
                let Member::Entry(n) = member else {
                    return Err(tr(EXTRA).into());
                };
                found = Some(n);
            }
        }
        if expected.is_some() != found.is_some() {
            return Err(CHANGED.into());
        }
        Ok(found)
    }

    /// Each participating directory is read once per verification, including
    /// excluded names. A hidden child or a symlink stops the entire move.
    fn live_cloud(
        &self,
        remote: &impl Remote,
        path: &str,
        top: Node,
    ) -> Result<BTreeMap<String, Node>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![path.to_owned()];
        out.insert(path.to_owned(), top);
        while let Some(dir) = stack.pop() {
            if !out[&dir].dir {
                continue;
            }
            let absolute = join(&self.pair.path, &dir);
            for member in remote.members(&absolute)? {
                let Member::Entry(n) = member else {
                    return Err(tr(EXTRA).into());
                };
                leaf(&n.name)?;
                if hidden(&n.name) {
                    return Err(tr(EXTRA).into());
                }
                let p = relative(&dir, &n.name);
                if p.split('/').count() > MAX_DEPTH + 1 {
                    return Err(TOO_DEEP.into());
                }
                if n.dir {
                    stack.push(p.clone());
                }
                if out.insert(p, n).is_some() {
                    return Err(CHANGED.into());
                }
            }
        }
        Ok(out)
    }

    fn check_parents(&self, remote: &impl Remote, c: &Change) -> Result<()> {
        if Tree::open(self.pair.dir())?.identity()? != self.pair.device
            || anchor(remote, &self.pair.path)? != self.pair.remote_root
        {
            return Err(CHANGED.into());
        }
        let mut seen = BTreeSet::new();
        for path in [&c.path, &c.to] {
            for dir in Path::new(path)
                .ancestors()
                .skip(1)
                .filter_map(Path::to_str)
                .filter(|p| !p.is_empty())
            {
                if !seen.insert(dir) {
                    continue;
                }
                let old = self.previous.get(dir).ok_or(CHANGED)?;
                if !old.dir
                    || Some(self.tree.directory_id(dir)?) != old.inode
                    || anchor(remote, &join(&self.pair.path, dir))? != old.id
                {
                    return Err(CHANGED.into());
                }
            }
        }
        Ok(())
    }

    pub(super) fn verify_move(
        &self,
        c: &Change,
        after: bool,
        remote: &impl Remote,
        work: &Path,
    ) -> Result<Vec<(String, Base)>> {
        c.validate()?;
        self.check_parents(remote, c)?;
        if c.count == 0
            || branch(&self.previous, &c.path).count() != c.count
            || self
                .previous
                .get(&c.path)
                .is_none_or(|b| b.dir != c.directory)
        {
            return Err(CHANGED.into());
        }
        let local = c.at(false, after);
        let cloud = c.at(true, after);
        for path in [&c.path, &c.to] {
            if local != Some(path.as_str()) {
                self.tree.require_absent(path)?;
            }
        }
        let top = self.cloud_endpoints(remote, c, cloud)?;
        let live = cloud
            .zip(top)
            .map(|(p, top)| self.live_cloud(remote, p, top))
            .transpose()?
            .unwrap_or_default();
        if cloud.is_some() && live.len() != c.count {
            return Err(tr(EXTRA).into());
        }

        let mut members: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for (path, _) in branch(&self.previous, &c.path).skip(1) {
            members
                .entry(parent(path))
                .or_default()
                .insert(name(path).to_owned());
        }
        let mut next = Vec::new();
        for (path, base) in branch(&self.previous, &c.path) {
            let suffix = &path[c.path.len()..];
            let mut local_id = None;
            if let Some(dir) = local {
                let p = format!("{dir}{suffix}");
                let value = self.tree.inspect(&p)?;
                if !same_local(base, &value) {
                    return Err(CHANGED.into());
                }
                local_id = value.inode();
                if base.dir
                    && self.tree.members(&p)? != members.remove(path.as_str()).unwrap_or_default()
                {
                    return Err(tr(EXTRA).into());
                }
            }
            if let Some(dir) = cloud {
                let p = format!("{dir}{suffix}");
                let n = live.get(&p).ok_or(CHANGED)?;
                if n.id != base.id
                    || n.dir != base.dir
                    || n.version.is_empty()
                    || (!after
                        && self
                            .cloud
                            .get(&p)
                            .is_none_or(|v| v.version != n.version || v.id != n.id))
                {
                    return Err(CHANGED.into());
                }
                if !base.dir && n.version != base.version {
                    let temporary = local_temp(work)?;
                    let staged = temporary.path().join("content");
                    if remote.get(&join(&self.pair.path, &p), n, &staged)? != base.hash
                        || disk::digest(&staged, None)?.hash() != Some(&base.hash)
                    {
                        return Err(tr("移动时文件内容已改变，保留两端原件。").into());
                    }
                }
                if after && !c.action.recycle() {
                    let ino = local_id.ok_or(CHANGED)?;
                    let entry = if n.dir {
                        Base::directory(n, ino)
                    } else {
                        Base::new(n, &base.hash, Some(ino))
                    };
                    next.push((p, entry));
                }
            }
        }
        Ok(next)
    }

    fn perform_move(&self, remote: &impl Remote, c: &Change) -> Result<()> {
        if c.action.remote() {
            let current = self.cloud.get(&c.path).ok_or(CHANGED)?;
            let n = remote.rename(RenameTarget {
                from: &join(&self.pair.path, &c.path),
                to: &join(&self.pair.path, &c.to),
                file_id: &current.id,
                revision: &current.version,
                directory: current.dir,
                source_parent: self.parent_id(&c.path)?,
                destination_parent: self.parent_id(&c.to)?,
            })?;
            if n.name != name(&c.to)
                || n.id != current.id
                || n.dir != current.dir
                || n.version == current.version
            {
                return Err(tr(UNCERTAIN).into());
            }
        } else {
            self.tree
                .move_checked(&c.path, &c.to, self.disk.get(&c.path).ok_or(CHANGED)?)?;
        }
        Ok(())
    }

    pub(in crate::pairing) fn run_moves(
        &mut self,
        remote: &impl Remote,
        root: &Path,
    ) -> Result<Vec<Change>> {
        let mut done = Vec::new();
        for c in std::mem::take(&mut self.changes.converged) {
            let entries = self.verify_move(&c, true, remote, root)?;
            self.journal.as_mut().ok_or(CHANGED)?.finish_move(
                &c,
                &self.previous,
                &entries,
                false,
            )?;
        }
        let recovered = std::mem::take(&mut self.changes.recovered);
        let approved = std::mem::take(&mut self.changes.approved);
        for (c, recover) in recovered
            .into_iter()
            .map(|c| (c, true))
            .chain(approved.into_iter().map(|c| (c, false)))
        {
            if !recover {
                self.verify_move(&c, false, remote, root)?;
                if c.action == Kind::RecycleRemote {
                    // A second, verified local copy precedes any NAS recycling.
                    for (path, base) in branch(&self.previous, &c.path).filter(|(_, b)| !b.dir) {
                        let n = self.cloud.get(path).ok_or(CHANGED)?;
                        self.tree.backup_remote(
                            path,
                            base,
                            remote,
                            &join(&self.pair.path, path),
                            n,
                        )?;
                    }
                    self.verify_move(&c, false, remote, root)?;
                }
                self.journal.as_ref().ok_or(CHANGED)?.begin_move(&c)?;
                self.perform_move(remote, &c)
                    .map_err(|e| format!("「{}」{UNCERTAIN} {e}", c.path))?;
            }
            let entries = self
                .verify_move(&c, true, remote, root)
                .map_err(|e| format!("「{}」{UNCERTAIN} {e}", c.path))?;
            self.journal.as_mut().ok_or(CHANGED)?.finish_move(
                &c,
                &self.previous,
                &entries,
                true,
            )?;
            done.push(c);
        }
        Ok(done)
    }
}

fn local_temp(root: &Path) -> Result<tempfile::TempDir> {
    local(tempfile::tempdir_in(root))
}
