// SPDX-License-Identifier: MIT
//! Identity-addressed conditional uploads. Based on the MIT-licensed Drive Native
//! transfer and namespace implementations. No path-only writes, retries or
//! destructive operations. After send, ambiguity must reach the caller.
use super::{ContentVersion, FileType, NativeVersion, NodeInfo, ReadSession, validate_path};
use crate::{
    Client, Error, Result,
    actions::transfer::{DownloadBasis, Layout},
    actions::{
        list::ShareInfo,
        native::{EventBatch, EventCursor, EventKind, PersonalRoot, Watch},
        transfer::receipt,
    },
    frame,
    pstream::PObject,
};
use md4::Md4;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

mod rename;
pub use rename::RenameTarget;

/// Capability observed during login. The root must still match before and
/// after every write. In particular a node_id is not a file_id.
#[derive(Clone)]
pub struct WriteRoot {
    view: u64,
    node: u64,
    team_file: Option<String>,
}

fn numeric(s: &str) -> bool {
    s.bytes().all(|c| c.is_ascii_digit())
        && s.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == s)
}

impl WriteRoot {
    pub fn personal(root: &PersonalRoot) -> Option<Self> {
        (root.writable && root.download_allowed && root.view_id != 0 && root.node_id != 0)
            .then_some(Self {
                view: root.view_id,
                node: root.node_id,
                team_file: None,
            })
    }
    pub fn team(root: &ShareInfo) -> Option<Self> {
        let node = root.node_id?;
        (root.writable
            && root.can_download
            && root.can_sync
            && root.view_id != 0
            && node != 0
            && numeric(&root.file_id))
        .then(|| Self {
            view: root.view_id,
            node,
            team_file: Some(root.file_id.clone()),
        })
    }

    async fn check(&self, client: &Client) -> Result<()> {
        let valid = if let Some(id) = &self.team_file {
            client.list_shares().await?.iter().any(|s| {
                s.view_id == self.view
                    && s.node_id == Some(self.node)
                    && &s.file_id == id
                    && Self::team(s).is_some()
            })
        } else {
            let home = client.personal_root().await?;
            home.view_id == self.view
                && home.node_id == self.node
                && Self::personal(&home).is_some()
        };
        if valid {
            Ok(())
        } else {
            Err(Error::WriteRefused)
        }
    }

    // The personal space catalog only gives us a node ID. As in the
    // upstream folder selector, require an unambiguous live root event.
    async fn parent_id(&self, client: &Client, parent: &str) -> Result<String> {
        self.check(client).await?;
        let id = if parent != "/" {
            let (grand, name) = split(parent)?;
            let row = client
                .list_dir(self.view, grand)
                .await?
                .into_iter()
                .find(|n| n.name == name && n.file_type == FileType::Dir && !n.is_removed)
                .ok_or(Error::StaleFile)?;
            row.file_id
        } else if let Some(id) = &self.team_file {
            id.clone()
        } else {
            let batch = client
                .pull_events(&Watch {
                    view_id: self.view,
                    node_id: self.node,
                    path: "/".into(),
                    cursor: EventCursor(0),
                })
                .await?;
            if batch.recovery_required {
                return Err(Error::WriteRefused);
            }
            let mut roots = batch.events.into_iter().filter(|e| {
                e.path == "/"
                    && !e.removed
                    && e.file_type == FileType::Dir
                    && matches!(e.kind, EventKind::Modify)
            });
            let id = roots.next().ok_or(Error::WriteRefused)?.file_id;
            if roots.next().is_some() {
                return Err(Error::WriteRefused);
            }
            id
        };
        if !numeric(&id) {
            return Err(Error::WriteRefused);
        }
        Ok(id)
    }
}

fn split(path: &str) -> Result<(&str, &str)> {
    validate_path(path)?;
    let (parent, leaf) = path.rsplit_once('/').ok_or(Error::WriteRefused)?;
    if leaf.is_empty()
        || leaf.contains('\\')
        || leaf.len() > 255
        || leaf.chars().any(char::is_control)
    {
        return Err(Error::WriteRefused);
    }
    Ok((if parent.is_empty() { "/" } else { parent }, leaf))
}

struct Snapshot {
    file: tokio::fs::File,
    size: u64,
    hash: String,
    sha256: [u8; 32],
    readback: Option<PathBuf>,
}

impl Snapshot {
    async fn prepare(file: File) -> Result<Self> {
        let mut file = tokio::fs::File::from_std(file);
        file.rewind().await?;
        let stat = file.metadata().await?;
        if !stat.is_file() {
            return Err(Error::WriteRefused);
        }
        let mut md4 = Md4::new();
        let mut sha256 = Sha256::new();
        let mut size = 0;
        let mut block = vec![0; 65536];
        loop {
            let n = file.read(&mut block).await?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > stat.len() {
                return Err(Error::StaleFile);
            }
            md4.update(&block[..n]);
            sha256.update(&block[..n]);
        }
        if size != stat.len() {
            return Err(Error::StaleFile);
        }
        file.rewind().await?;
        Ok(Self {
            file,
            size,
            hash: format!("{:x}", md4.finalize()),
            sha256: sha256.finalize().into(),
            readback: None,
        })
    }
    fn digest(&self) -> String {
        self.sha256.iter().map(|b| format!("{b:02x}")).collect()
    }
    async fn matches(
        &self,
        session: &ReadSession,
        view: u64,
        remote: &ContentVersion,
        basis: Option<DownloadBasis>,
    ) -> Result<bool> {
        if self.size != remote.size || self.hash != remote.hash {
            return Ok(false);
        }
        let tmp;
        let path = match &self.readback {
            Some(target) => target.clone(),
            None => {
                tmp = tempfile::tempdir()?;
                tmp.path().join("verify")
            }
        };
        let verified = match basis.filter(|_| session.allow_basis(view)) {
            Some(base) => session.client.download_update(remote, &path, base).await?,
            None => session.client.download_checked(remote, &path).await?,
        };
        // Wire checksums are insufficient. Verify the complete readback
        // against the original immutable local snapshot, even for a patch.
        if verified.sha256 != self.digest() {
            return Ok(false);
        }
        session.observe(view, &verified);
        Ok(true)
    }
}

struct Patch {
    wire: Snapshot,
    layout: Layout,
    base_size: u64,
}

async fn prepare_patch(
    snapshot: &mut Snapshot,
    base: &DownloadBasis,
    layout: Layout,
) -> Result<Option<Patch>> {
    let old = base.file.try_clone()?;
    let base_size = old.metadata()?.len();
    let stage = snapshot.file.try_clone().await?.into_std().await;
    let (size, hash) = (snapshot.size, snapshot.sha256);
    let candidate =
        tokio::task::spawn_blocking(move || crate::delta::prepare(old, stage, size, hash))
            .await
            .map_err(|_| Error::WriteRefused)??;
    snapshot.file.rewind().await?;
    match candidate {
        None => Ok(None),
        Some(file) => Ok(Some(Patch {
            wire: Snapshot::prepare(file).await?,
            layout,
            base_size,
        })),
    }
}

struct Accepted {
    id: String,
    version: NativeVersion,
    dir_node: Option<u64>,
}

fn accept(
    reply: &PObject,
    path: &str,
    body: Option<&Snapshot>,
    base: Option<&NodeInfo>,
) -> Result<Accepted> {
    let result = if let Some(file) = body {
        let ack = receipt(reply)?;
        if ack.size != file.size
            || ack.hash != file.hash
            || base.is_some_and(|b| {
                b.file_id != ack.file_id
                    || ack.version.sync_id <= b.sync_id
                    || ack.version.max_id <= b.max_id
            })
        {
            return Err(Error::WriteUnconfirmed);
        }
        Accepted {
            id: ack.file_id,
            version: ack.version,
            dir_node: None,
        }
    } else {
        let number = |key: &str| {
            reply
                .get(key)
                .and_then(PObject::as_int)
                .ok_or(Error::WriteUnconfirmed)
        };
        let text = |key: &str| {
            reply
                .get(key)
                .and_then(PObject::as_str)
                .ok_or(Error::WriteUnconfirmed)
        };
        let node = number("node_id")?;
        if node == 0
            || text("file_type")? != "dir"
            || number("is_removed")? != 0
            || text("path")? != path
        {
            return Err(Error::WriteUnconfirmed);
        }
        Accepted {
            id: text("file_id")?.into(),
            dir_node: Some(node),
            version: NativeVersion {
                sync_id: number("sync_id")?,
                max_id: number("max_id")?,
            },
        }
    };
    if !numeric(&result.id) || result.version.sync_id == 0 || result.version.max_id == 0 {
        return Err(Error::WriteUnconfirmed);
    }
    Ok(result)
}

fn upload_request(
    client: &Client,
    parent_id: &str,
    name: &str,
    base: Option<&NodeInfo>,
    body: Option<&Snapshot>,
    patch: Option<&Patch>,
) -> Result<PObject> {
    // Drive's overwrite_client policy chooses the NAS side on conflict.
    // Zero/zero means conditional creation, never an unconditional update.
    // With id: addressing, adding view_id is rejected by Drive Server.
    let (wire, sync, max) = match base {
        Some(n) if body.is_some() && numeric(&n.file_id) && n.sync_id > 0 && n.max_id > 0 => {
            (format!("id:{}", n.file_id), n.sync_id, n.max_id)
        }
        None if numeric(parent_id) => (format!("id:{parent_id}/{name}"), 0, 0),
        _ => return Err(Error::WriteRefused),
    };
    let mut fields = pmap! {
        "path"=>wire,"sync_id"=>sync,"max_id"=>max,"conflict_policy"=>"overwrite_client",
        "is_dir"=>body.is_none(),"file_type"=>if body.is_some(){"file"}else{"dir"}
    };
    if let Some(snapshot) = body {
        let file = if let Some(p) = patch {
            if base.is_none() || p.wire.size >= snapshot.size {
                return Err(Error::WriteRefused);
            }
            let size = match p.layout {
                Layout::ContentSize => snapshot.size,
                Layout::PayloadSize => p.wire.size,
            };
            pmap! {
                "data"=>PObject::Binary{length:p.wire.size}, "size"=>size,
                "base_size"=>p.base_size, "real_size"=>snapshot.size,
                "hash"=>snapshot.hash.as_str(), "refer"=>false,"is_delta"=>true
            }
        } else {
            pmap! {
                "data"=>PObject::Binary{length:snapshot.size},"size"=>snapshot.size,
                "hash"=>snapshot.hash.as_str(),"refer"=>false,"is_delta"=>false
            }
        };
        fields
            .as_map_mut()
            .ok_or(Error::WriteRefused)?
            .insert("file".into(), file);
    }
    Ok(client.build_request("upload", fields))
}

impl ReadSession {
    /// A recursive watch is scoped to the selected directory's node, not
    /// its file ID or the view's root node. Resolve the exact reviewed identity
    /// before asking the server for hints, even when reusing a cursor.
    pub async fn events_at(
        &self,
        root: &WriteRoot,
        path: &str,
        expected_root: &str,
        cursor: u64,
    ) -> Result<EventBatch> {
        validate_path(path)?;
        let node_id = if path == "/" {
            if expected_root != "/" {
                return Err(Error::StaleFile);
            }
            root.node
        } else {
            let (parent, name) = split(path)?;
            let rows = self.list_dir(root.view, parent).await?;
            let mut matches = rows.iter().filter(|n| n.name == name);
            let dir = matches.next().ok_or(Error::StaleFile)?;
            if dir.file_type != FileType::Dir
                || dir.file_id != expected_root
                || dir.node_id == 0
                || matches.next().is_some()
            {
                return Err(Error::StaleFile);
            }
            dir.node_id
        };
        self.client
            .pull_events(&Watch {
                view_id: root.view,
                node_id,
                path: path.into(),
                cursor: EventCursor(cursor),
            })
            .await
    }

    pub fn restore_identity(&self) -> &str {
        self.client.restore_identity()
    }

    pub async fn upload_at(
        &self,
        root: &WriteRoot,
        path: &str,
        expected: Option<(&str, &str)>,
        staged: File,
        parent: Option<&str>,
    ) -> Result<NodeInfo> {
        self.upload_version_at(root, path, expected, staged, parent, None)
            .await
    }

    /// The optional basis comes from a verified backup of this very version.
    /// New files, small changes to unrelated data and unrecognised peers use
    /// the full snapshot. A failed send never falls through to another upload.
    pub async fn upload_version_at(
        &self,
        root: &WriteRoot,
        path: &str,
        expected: Option<(&str, &str)>,
        staged: File,
        parent: Option<&str>,
        basis: Option<DownloadBasis>,
    ) -> Result<NodeInfo> {
        let body = Snapshot::prepare(staged).await?;
        let basis = basis.filter(|_| expected.is_some() && body.size >= crate::delta::MIN_SIZE);
        self.commit(root, path, expected, Some(body), parent, basis)
            .await
    }
    /// Leave the verified copy in a private staging directory supplied by
    /// the mount. Only a successful commit makes it eligible for caching.
    pub async fn upload_for_mount(
        &self,
        root: &WriteRoot,
        path: &str,
        expected: Option<(&str, &str)>,
        staged: File,
        parent: Option<&str>,
        readback: &Path,
    ) -> Result<(NodeInfo, String)> {
        let mut body = Snapshot::prepare(staged).await?;
        body.readback = Some(readback.to_owned());
        let digest = body.digest();
        let node = self
            .commit(root, path, expected, Some(body), parent, None)
            .await?;
        Ok((node, digest))
    }

    pub async fn mkdir_at(
        &self,
        root: &WriteRoot,
        path: &str,
        parent: Option<&str>,
    ) -> Result<NodeInfo> {
        self.commit(root, path, None, None, parent, None).await
    }

    async fn commit(
        &self,
        root: &WriteRoot,
        path: &str,
        expected: Option<(&str, &str)>,
        mut body: Option<Snapshot>,
        reviewed_parent: Option<&str>,
        basis: Option<DownloadBasis>,
    ) -> Result<NodeInfo> {
        let (parent, name) = split(path)?;
        let view = root.view;
        let mut patch = match (body.as_mut(), basis.as_ref(), self.layout(view)) {
            (Some(snapshot), Some(base), Some(layout)) => {
                let check = Snapshot::prepare(base.file.try_clone()?).await?;
                if check.digest() != base.sha256 {
                    return Err(Error::StaleFile);
                }
                prepare_patch(snapshot, base, layout).await?
            }
            _ => None,
        };
        let _gate = self.gate(view, parent)?.lock_owned().await;
        self.cache()?.invalidate(view, parent);
        if parent != "/" && reviewed_parent.is_none() {
            return Err(Error::WriteRefused);
        }
        let parent_id = root.parent_id(&self.client, parent).await?;
        if reviewed_parent.is_some_and(|id| id != parent_id) {
            return Err(Error::StaleFile);
        }
        // A fresh, unfiltered listing is essential. A symlink is occupied too.
        let rows = self.client.list_dir(view, parent).await?;
        let current = rename::unique(&rows, name)?.cloned();
        match (expected, &current) {
            (None, None) => {}
            (Some((id, version)), Some(n))
                if n.file_type == FileType::File
                    && n.file_id == id
                    && self.revision(view, n) == version => {}
            _ => return Err(Error::StaleFile),
        }
        if let Some(base) = &basis
            && current.as_ref().is_none_or(|n| {
                n.file_id != base.file_id
                    || n.sync_id != base.version.sync_id
                    || n.max_id != base.version.max_id
                    || base.file.metadata().map(|m| m.len()).ok() != Some(n.file_size)
            })
        {
            return Err(Error::StaleFile);
        }
        if patch
            .as_ref()
            .is_some_and(|p| self.layout(view) != Some(p.layout))
        {
            patch = None;
        }
        let request = upload_request(
            &self.client,
            &parent_id,
            name,
            current.as_ref(),
            body.as_ref(),
            patch.as_ref(),
        )?;
        let mut guard = self.client.pool.acquire_transfer().await?;
        let channel = guard.channel();
        let reply = async {
            if let Some(snapshot) = patch.as_mut().map(|p| &mut p.wire).or(body.as_mut()) {
                tokio::time::timeout(
                    Duration::from_secs(1800),
                    channel.send_binary(&request, &mut snapshot.file, &snapshot.sha256),
                )
                .await
                .map_err(|_| Error::Timeout("upload send"))??;
            } else {
                tokio::time::timeout(
                    Duration::from_secs(30),
                    channel.send(frame::SCMD_REQUEST, &request),
                )
                .await
                .map_err(|_| Error::Timeout("mkdir send"))??;
            }
            tokio::time::timeout(Duration::from_secs(30), channel.recv())
                .await
                .map_err(|_| Error::Timeout("upload receipt"))?
        }
        .await;
        let ack = guard.poison_on_err(reply).map_err(|e| match e {
            Error::Server {
                code: 24579 | 36865,
                ..
            } => Error::StaleFile,
            Error::Server { code: 0x9003, .. } if current.is_some() => Error::WriteRefused,
            _ => Error::WriteUnconfirmed,
        })?;
        drop(guard);
        // Receipt alone is insufficient: identity addressing can follow a
        // moved parent. Never publish a confirmed state for a different path.
        let accepted = accept(&ack, path, body.as_ref(), current.as_ref())
            .map_err(|_| Error::WriteUnconfirmed)?;
        let checked = async {
            if root.parent_id(&self.client, parent).await? != parent_id {
                return Err(Error::WriteUnconfirmed);
            }
            let rows = self.client.list_dir(view, parent).await?;
            let n = rename::unique(&rows, name)?
                .cloned()
                .ok_or(Error::WriteUnconfirmed)?;
            if n.file_id != accepted.id
                || n.sync_id != accepted.version.sync_id
                || n.max_id != accepted.version.max_id
            {
                return Err(Error::WriteUnconfirmed);
            }
            if let Some(staged) = body {
                if n.file_type != FileType::File
                    || !staged
                        .matches(
                            self,
                            view,
                            &ContentVersion {
                                file_id: n.file_id.clone(),
                                version: accepted.version,
                                size: n.file_size,
                                hash: n.hash.clone(),
                            },
                            basis,
                        )
                        .await?
                {
                    return Err(Error::WriteUnconfirmed);
                }
            } else if n.file_type != FileType::Dir || accepted.dir_node != Some(n.node_id) {
                return Err(Error::WriteUnconfirmed);
            }
            if let Some(p) = patch
                && let Ok(mut map) = self.delta.lock()
            {
                let stats = &mut map.entry(view).or_default().stats;
                stats.uploads += 1;
                stats.saved = stats
                    .saved
                    .saturating_add(n.file_size.saturating_sub(p.wire.size));
            }
            Ok(n)
        }
        .await;
        checked.map_err(|_| Error::WriteUnconfirmed)
    }
}

#[cfg(test)]
mod tests;
