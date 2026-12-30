// SPDX-License-Identifier: MIT
//! One namespace gate per mount covers both the kernel callbacks and the
//! desktop menu. No operation here sends a Drive remove request.
use super::*;

const RECYCLE: &str = ".pinedock-recycle-";

pub(super) fn protected(path: &str) -> bool {
    path.split('/')
        .any(|part| part.to_ascii_lowercase().starts_with(RECYCLE))
}

fn child(dir: &str, name: &str) -> Fs<String> {
    if name.is_empty() || name.contains('/') || scratch(name) || protected(name) {
        return Err(EINVAL);
    }
    let path = format!("{}/{}", dir.trim_end_matches('/'), name);
    safe_path(&path)?;
    Ok(path)
}

impl Editor {
    // A directory listing identifies what the user selected. Never use a
    // fresh lookup alone to decide *which* object should disappear.
    pub(super) fn displayed(&self, remote: &str, rev: Option<&str>) -> Fs<Node> {
        self.shared
            .lock()
            .map_err(|_| EIO)?
            .cache
            .live_node(&self.scope, remote, rev)
            .map_err(|_| ESTALE)
    }

    pub(crate) fn item_change(&self, kw: &Value) -> Fs<()> {
        let remote = kw["path"].as_str().ok_or(EINVAL)?;
        check_path(remote).map_err(|_| EINVAL)?;
        let path = remote
            .strip_prefix(self.link.path.trim_end_matches('/'))
            .filter(|p| p.starts_with('/') || p.is_empty())
            .ok_or(EROFS)?;
        let path = if path.is_empty() { "/" } else { path };
        let op = kw["op"].as_str().ok_or(EINVAL)?;
        let name = || kw["name"].as_str().ok_or(EINVAL);
        if self.link.space != kw["space"] || protected(&self.link.path) {
            return Err(EROFS);
        }
        // The mapped root itself is never renamed or recycled.
        if path == "/" {
            if op != "mkdir" {
                return Err(EPERM);
            }
            return self.mkdir(&child("/", name()?)?);
        }
        safe_path(path)?;
        let rev = kw["rev"].as_str().filter(|v| !v.is_empty()).ok_or(ESTALE)?;
        let expected = self.displayed(remote, Some(rev))?;
        let (dir, leaf) = split(path)?;
        if protected(dir) || protected(leaf) != (op == "restore") || scratch(leaf) {
            return Err(EPERM);
        }
        match op {
            "recycle" => self.recycle(path, &expected),
            "rename" | "restore" => self.move_checked(
                path,
                &child(dir, name()?)?,
                libc::RENAME_NOREPLACE,
                Some(&expected),
                false,
            ),
            "mkdir" if expected.dir => self.make_dir(&child(path, name()?)?, Some(&expected.id)),
            _ => Err(EINVAL),
        }
    }

    pub(crate) fn unlink(&self, path: &str, directory: bool) -> Fs<()> {
        if let Some(rel) = self.trash.relative(path) {
            self.source()?;
            return self.trash.unlink(rel);
        }
        let remote = self.remote(path)?;
        if protected(&remote) {
            return Err(EPERM);
        }
        if !directory && (scratch(split(path)?.1) || self.staged(path)?) {
            return self.discard_scratch(path);
        }
        if self.busy(path)? {
            return Err(EBUSY);
        }
        let expected = self.displayed(&remote, None)?;
        if expected.dir != directory {
            return Err(if directory { ENOTDIR } else { EISDIR });
        }
        if directory {
            let source = self.source()?;
            // rmdir is never a recursive delete. UI folder recycling instead
            // moves the directory itself, without enumerating descendants.
            if !self.members(&source, &remote)?.is_empty() {
                return Err(libc::ENOTEMPTY);
            }
        }
        self.recycle(path, &expected)
    }

    fn recycle(&self, path: &str, expected: &Node) -> Fs<()> {
        let (dir, name) = split(path)?;
        if protected(path) || scratch(name) {
            return Err(EPERM);
        }
        let recovery = crate::pairing::trash_name(name).map_err(|_| EIO)?;
        let to = format!("{}/{}", dir.trim_end_matches('/'), recovery);
        self.move_checked(path, &to, libc::RENAME_NOREPLACE, Some(expected), true)
    }

    pub(crate) fn mkdir(&self, path: &str) -> Fs<()> {
        if let Some(rel) = self.trash.relative(path) {
            return self.trash.mkdir(rel);
        }
        self.make_dir(path, None)
    }

    fn make_dir(&self, path: &str, parent_id: Option<&str>) -> Fs<()> {
        let remote = self.remote(path)?;
        let source = self.source()?;
        if self.busy(path)? {
            return Err(EEXIST);
        }
        let (dir, name) = split(&remote)?;
        if scratch(name) || protected(&remote) {
            return Err(EPERM);
        }
        let parent = self.parent(&source, dir)?;
        if parent_id.is_some() && parent.as_deref() != parent_id {
            return Err(ESTALE);
        }
        if Self::unique(&self.members(&source, dir)?, name)?.is_some() {
            return Err(EEXIST);
        }
        let result = source.mkdir(&self.link.space, &remote, parent.as_deref());
        self.invalidate();
        result.map(|_| ()).map_err(|_| EIO)
    }
    fn discard_scratch(&self, path: &str) -> Fs<()> {
        // Only discard a local-only scratch name. No Drive remove operation.
        let mut files = lock(&self.files)?;
        let entry = files.get(path).ok_or(EPERM)?;
        if entry.id.is_some() {
            return Err(EBUSY);
        }
        let slot = entry.draft.clone();
        let mut draft = lock(&slot)?;
        if draft.siblings.is_none() {
            return Err(EPERM);
        }
        files.remove(path);
        drop(files);
        if draft.failed.is_none()
            && let Some(stage) = draft.stage.take()
        {
            stage.remove();
        }
        Ok(())
    }
    fn publish_scratch(
        &self,
        from: &str,
        to: &str,
        remote: String,
        target: Option<Node>,
        parent: Option<String>,
    ) -> Fs<()> {
        let mut files = lock(&self.files)?;
        let entry = files.get(from).ok_or(ENOENT)?;
        let slot = entry.draft.clone();
        let mut draft = lock(&slot)?;
        let siblings = draft.siblings.as_ref().ok_or(EBUSY)?;
        let (dir, name) = split(&remote)?;
        if split(&draft.remote)?.0 != dir || parent != draft.parent {
            return Err(libc::EXDEV);
        }
        let present = target.as_ref().map(|n| (n.id.clone(), n.version.clone()));
        if target.as_ref().is_some_and(|n| n.dir) || siblings.get(name) != present.as_ref() {
            return Err(ESTALE);
        }
        if let Some(errno) = draft.failed {
            return Err(errno);
        }
        draft
            .stage
            .as_ref()
            .ok_or(EIO)?
            .retarget(&remote, target.as_ref())?;
        draft.siblings = None;
        draft.remote = remote;
        draft.base = target;
        let entry = files.remove(from).ok_or(ENOENT)?;
        let closed = entry.id.is_none();
        files.insert(to.into(), entry);
        drop(files);
        let result = self.finish(&mut draft);
        drop(draft);
        if closed || result.is_err() {
            let mut files = lock(&self.files)?;
            if let Some(entry) = files.remove(to) {
                if !closed {
                    files.insert(from.into(), entry);
                } else if result.is_ok()
                    && let Some(stage) = lock(&slot)?.stage.take()
                {
                    stage.remove();
                }
            }
        }
        result
    }
    pub(crate) fn rename(&self, from: &str, to: &str, flags: u32) -> Fs<()> {
        if self.trash.relative(from).is_some() || self.trash.relative(to).is_some() {
            return self.trash_move(from, to, flags);
        }
        let staged = self.staged(from)?;
        let result = self.move_checked(from, to, flags, None, false);
        if staged
            && flags == 0
            && let Err(errno) = result
        {
            // A save can fail before publish_scratch (e.g. a parent lookup
            // went offline). Do not let the application's cleanup unlink
            // throw away the user's edits. Never retry an ambiguous upload.
            self.keep_failed_save(from, to, errno)?;
            // Linux may automatically repeat rename on ESTALE. The source
            // is now a recovery record, so a replay would report ENOENT
            // instead of the original save failure.
            if errno == ESTALE {
                return Err(EIO);
            }
        }
        result
    }

    fn keep_failed_save(&self, from: &str, to: &str, errno: i32) -> Fs<()> {
        let mut files = lock(&self.files)?;
        let Some(writer) = files.get(from) else {
            return Ok(());
        };
        let slot = writer.draft.clone();
        let mut draft = lock(&slot)?;
        if draft.failed.is_some() || draft.siblings.is_none() {
            return Ok(());
        }
        if let Ok(remote) = self.remote(to)
            && let Ok((dir, name)) = split(&remote)
            && split(&draft.remote)?.0 == dir
            && let Some(stage) = &draft.stage
        {
            let before = draft.siblings.as_ref().and_then(|rows| rows.get(name));
            let _ = stage.update(|m| {
                m["path"] = json!(remote);
                m["base"] = json!(before.map(|(id, version)| json!({"id":id,"version":version})));
            });
        }
        draft.failed = Some(errno);
        self.report(&draft);
        if writer.id.is_none() {
            files.remove(from);
        }
        Ok(())
    }

    pub(super) fn move_checked(
        &self,
        from: &str,
        to: &str,
        flags: u32,
        expected: Option<&Node>,
        recycling: bool,
    ) -> Fs<()> {
        if flags & !libc::RENAME_NOREPLACE != 0 {
            return Err(EINVAL);
        }
        let old = self.remote(from)?;
        let new = self.remote(to)?;
        let source = self.source()?;
        if from == to {
            return Ok(());
        }
        if self.busy(to)? {
            return Err(EBUSY);
        }
        let (src, old_name) = split(&old)?;
        let (dst, new_name) = split(&new)?;
        if protected(src) || protected(dst) || protected(new_name) != recycling || scratch(new_name)
        {
            return Err(EPERM);
        }
        self.check_unresolved(&old)?;
        self.check_unresolved(&new)?;
        let dp = self.parent(&source, dst)?;
        let target = Self::unique(&self.members(&source, dst)?, new_name)?;
        if target.is_some() && flags != 0 {
            return Err(EEXIST);
        }
        if scratch(old_name) || self.staged(from)? {
            return self.publish_scratch(from, to, new, target, dp);
        }
        if target.is_some() {
            return Err(EEXIST);
        }
        if self.busy(from)? {
            return Err(EBUSY);
        }
        let sp = self.parent(&source, src)?;
        let node = Self::unique(&self.members(&source, src)?, old_name)?.ok_or(ENOENT)?;
        if expected.is_some_and(|before| {
            before.id != node.id || before.version != node.version || before.dir != node.dir
        }) {
            self.invalidate();
            return Err(ESTALE);
        }
        self.check_seen(&old, Some(&node))?;
        self.check_seen(&new, None)?;
        let result = source.rename(
            &self.link.space,
            sproto::read_session::RenameTarget {
                from: &old,
                to: &new,
                file_id: &node.id,
                revision: &node.version,
                directory: node.dir,
                source_parent: sp.as_deref(),
                destination_parent: dp.as_deref(),
            },
        );
        self.invalidate();
        let after = result.map_err(|_| EIO)?;
        lock(&self.seen)?.retain(|s, _| !Path::new(s).starts_with(&old));
        if let Ok(mut engine) = self.shared.lock() {
            engine.log(&trf!("已移动 {} → {}", old, new));
        }
        if protected(old_name) {
            self.forget_trash(from, &node);
        }
        if !after.dir {
            self.remember(&new, &after)?;
        }
        Ok(())
    }
}
