// SPDX-License-Identifier: MIT
//! Short-lived download preflights for a single authenticated read session.
//! Explicit listings always fetch the complete server response. A cached row
//! only supplies expected metadata; the server must still return matching bytes.
use crate::{
    Client, Error, Result,
    actions::{
        list::{FileType, NodeInfo},
        native::{NativeVersion, validate_path},
        transfer::{ContentVersion, Delivery, DownloadBasis, Layout, VerifiedContent},
    },
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{sync::Mutex as Gate, time::Instant};

mod write;
pub use write::{RenameTarget, WriteRoot};

const LIFETIME: Duration = Duration::from_secs(25);
const MAX_DIRS: usize = 32;
const MAX_FILES: usize = 32_768;
const MAX_TEXT: usize = 8 * 1024 * 1024;

struct Directory {
    view: u64,
    path: String,
    listed: Instant,
    files: HashMap<String, NodeInfo>,
    text: usize,
}

impl Directory {
    fn key_matches(&self, view: u64, path: &str) -> bool {
        self.view == view && self.path == path
    }
}

#[derive(Default)]
struct Snapshots(VecDeque<Directory>);

impl Snapshots {
    fn invalidate(&mut self, view: u64, path: &str) {
        self.0.retain(|d| !d.key_matches(view, path));
    }

    fn find(&mut self, view: u64, path: &str, name: &str) -> Option<NodeInfo> {
        self.0.retain(|d| d.listed.elapsed() < LIFETIME);
        self.0
            .iter()
            .find(|d| d.key_matches(view, path))?
            .files
            .get(name)
            .cloned()
    }

    // Bound both file count and variable-length fields, even for a single
    // pathological listing. Oversized directories simply use fresh preflights.
    fn remember(&mut self, view: u64, path: &str, nodes: &[NodeInfo], listed: Instant) {
        self.invalidate(view, path);
        // A slow multi-page listing can already be stale when it completes.
        if listed.elapsed() >= LIFETIME {
            return;
        }
        let files = nodes.iter().filter(|n| n.file_type == FileType::File);
        let count = files.clone().count();
        if count == 0 || count > MAX_FILES || path.len() > MAX_TEXT {
            return;
        }
        let mut text = path.len();
        for n in files.clone() {
            text += 2 * n.name.len() + n.file_id.len() + n.hash.len();
            if text > MAX_TEXT {
                return;
            }
        }
        self.0.retain(|d| d.listed.elapsed() < LIFETIME);
        while self.0.len() >= MAX_DIRS
            || self.0.iter().map(|d| d.files.len()).sum::<usize>() + count > MAX_FILES
            || self.0.iter().map(|d| d.text).sum::<usize>() + text > MAX_TEXT
        {
            self.0.pop_front();
        }
        self.0.push_back(Directory {
            view,
            path: path.to_owned(),
            listed,
            text,
            files: files.map(|n| (n.name.clone(), n.clone())).collect(),
        });
    }
}

type RefreshGates = HashMap<(u64, String), Weak<Gate<()>>>;

/// Verified payload savings, scoped to a single login and view. These
/// figures include verified backup reads and exclude metadata and failed writes.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeltaStats {
    pub downloads: u64,
    pub uploads: u64,
    pub saved: u64,
}

#[derive(Default)]
struct Capability {
    layout: Option<Layout>,
    disabled: bool,
    stats: DeltaStats,
}

pub struct DownloadTarget<'a> {
    pub id: &'a str,
    pub revision: &'a str,
    pub size: u64,
}

/// One client's session and directory metadata. No rows are shared between
/// logins. Only readers of the same directory share a refresh gate. No cache
/// lock crosses network I/O, and independent directories do not wait on it.
pub struct ReadSession {
    client: Client,
    snapshots: Mutex<Snapshots>,
    delta: Mutex<HashMap<u64, Capability>>,
    refresh: Mutex<RefreshGates>,
}

impl ReadSession {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            snapshots: Mutex::default(),
            delta: Mutex::default(),
            refresh: Mutex::default(),
        }
    }

    pub fn delta_stats(&self, view: u64) -> DeltaStats {
        self.delta
            .lock()
            .ok()
            .and_then(|m| m.get(&view).map(|c| c.stats))
            .unwrap_or_default()
    }

    fn layout(&self, view: u64) -> Option<Layout> {
        self.delta
            .lock()
            .ok()?
            .get(&view)
            .filter(|c| !c.disabled)?
            .layout
    }

    fn allow_basis(&self, view: u64) -> bool {
        self.delta
            .lock()
            .is_ok_and(|m| !m.get(&view).is_some_and(|c| c.disabled))
    }

    fn observe(&self, view: u64, content: &VerifiedContent) {
        let Ok(mut map) = self.delta.lock() else {
            return;
        };
        match content.delivery {
            Delivery::Whole => {}
            // A previous successful download cannot authorise a different
            // encoding, even in the same authenticated session and view.
            Delivery::UnknownPatch => map.entry(view).or_default().disabled = true,
            Delivery::Patch(layout) => {
                let c = map.entry(view).or_default();
                if c.layout.is_some_and(|old| old != layout) {
                    c.disabled = true;
                }
                c.layout = Some(layout);
                c.stats.downloads += 1;
                c.stats.saved = c
                    .stats
                    .saved
                    .saturating_add(content.remote.size.saturating_sub(content.wire_size));
            }
        }
    }

    fn gate(&self, view: u64, path: &str) -> Result<Arc<Gate<()>>> {
        let mut gates = self.refresh.lock().map_err(|_| Error::ConnectionClosed)?;
        let key = (view, path.to_owned());
        if let Some(gate) = gates.get(&key).and_then(Weak::upgrade) {
            return Ok(gate);
        }
        gates.retain(|_, gate| gate.strong_count() != 0);
        let gate = Arc::new(Gate::new(()));
        gates.insert(key, Arc::downgrade(&gate));
        Ok(gate)
    }

    fn cache(&self) -> Result<std::sync::MutexGuard<'_, Snapshots>> {
        self.snapshots.lock().map_err(|_| Error::ConnectionClosed)
    }

    /// Stable across reconnects to the same database, distinct after restore.
    pub fn revision(&self, view: u64, n: &NodeInfo) -> String {
        let mut h = Sha256::new();
        for s in [self.client.restore_identity(), &n.file_id, &n.hash] {
            h.update((s.len() as u64).to_be_bytes());
            h.update(s.as_bytes());
        }
        for x in [view, n.node_id, n.sync_id, n.max_id, n.file_size, n.mtime] {
            h.update(x.to_be_bytes());
        }
        format!("{:x}", h.finalize())
    }

    // The caller holds the per-directory refresh gate. A cancelled or failed
    // refresh must not leave a pre-refresh snapshot available for reuse.
    async fn fetch(&self, view: u64, path: &str) -> Result<Vec<NodeInfo>> {
        self.cache()?.invalidate(view, path);
        let listed = Instant::now();
        let mut nodes = self.client.list_dir(view, path).await?;
        nodes.retain(|n| !n.is_removed);
        self.cache()?.remember(view, path, &nodes, listed);
        Ok(nodes)
    }

    /// One fresh, complete inventory for namespace checks. Symbolic links
    /// count as occupied names, but never enter the readable file cache.
    pub async fn members_at(&self, view: u64, path: &str) -> Result<Vec<NodeInfo>> {
        validate_path(path)?;
        let _gate = self.gate(view, path)?.lock_owned().await;
        self.fetch(view, path).await
    }

    pub async fn list_dir(&self, view: u64, path: &str) -> Result<Vec<NodeInfo>> {
        let mut rows = self.members_at(view, path).await?;
        rows.retain(|n| matches!(n.file_type, FileType::File | FileType::Dir));
        Ok(rows)
    }

    /// Accept only the version the caller selected. Never fall back to another
    /// version or a path-only download, even if the original file disappeared.
    pub async fn download_checked_at(
        &self,
        view: u64,
        path: &str,
        id: &str,
        revision: &str,
        size: u64,
        dest: &Path,
    ) -> Result<VerifiedContent> {
        self.download_version_at(
            view,
            path,
            DownloadTarget { id, revision, size },
            dest,
            None,
        )
        .await
    }

    pub async fn download_version_at(
        &self,
        view: u64,
        path: &str,
        target: DownloadTarget<'_>,
        dest: &Path,
        basis: Option<DownloadBasis>,
    ) -> Result<VerifiedContent> {
        let DownloadTarget { id, revision, size } = target;
        validate_path(path)?;
        let (parent, name) = path.rsplit_once('/').ok_or(Error::StaleFile)?;
        if name.is_empty() {
            return Err(Error::StaleFile);
        }
        let parent = if parent.is_empty() { "/" } else { parent };
        let node = {
            let _gate = self.gate(view, parent)?.lock_owned().await;
            let cached = self.cache()?.find(view, parent, name);
            match cached {
                Some(n) => n,
                None => self
                    .fetch(view, parent)
                    .await?
                    .into_iter()
                    .find(|n| n.name == name && n.file_type == FileType::File)
                    .ok_or(Error::StaleFile)?,
            }
        };
        if node.file_id != id || node.file_size != size || self.revision(view, &node) != revision {
            return Err(Error::StaleFile);
        }
        let expect = ContentVersion {
            file_id: node.file_id,
            version: NativeVersion {
                sync_id: node.sync_id,
                max_id: node.max_id,
            },
            size: node.file_size,
            hash: node.hash,
        };
        let result = match basis.filter(|_| self.allow_basis(view)) {
            Some(base) => self.client.download_update(&expect, dest, base).await,
            None => self.client.download_checked(&expect, dest).await,
        };
        if let Ok(verified) = &result {
            self.observe(view, verified);
        } else {
            // The next read must refresh. Never replay a failed download.
            self.cache()?.invalidate(view, parent);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Fixture, file_node, file_node_with_content, start};
    use std::{fs, sync::Barrier};

    async fn read_three(
        server: &Fixture,
        session: &ReadSession,
        dir: &Path,
        count: usize,
        pages: usize,
    ) -> Vec<NodeInfo> {
        let listing = session.list_dir(42, "/docs").await.unwrap();
        assert_eq!(listing.len(), count);
        for idx in [0, count / 2, count - 1] {
            let n = &listing[idx];
            server.set_download(&n.file_id, b"abc".to_vec());
            let dest = dir.join(&n.name);
            session
                .download_checked_at(
                    42,
                    &format!("/docs/{}", n.name),
                    &n.file_id,
                    &session.revision(42, n),
                    3,
                    &dest,
                )
                .await
                .unwrap();
            assert_eq!(fs::read(dest).unwrap(), b"abc");
        }
        let stats = server.stats();
        assert_eq!(
            (stats.list_calls, stats.list_pages, stats.download_calls),
            (1, pages, 3)
        );

        listing
    }

    #[tokio::test]
    async fn move_inventory_includes_links_but_never_caches_them_as_files() {
        let server = start().await;
        let session = ReadSession::new(server.connect(5).await);
        let mut deleted = file_node(3, "file");
        deleted
            .as_map_mut()
            .unwrap()
            .insert("is_removed".into(), 1u64.into());
        server.set_directory(
            "/docs",
            vec![
                file_node(0, "file"),
                file_node(1, "dir"),
                file_node(2, "symlink"),
                deleted,
            ],
        );
        let members = session.members_at(42, "/docs").await.unwrap();
        assert_eq!(members.len(), 3);
        assert_eq!(members[2].file_type, FileType::Symlink);
        assert!(
            session
                .cache()
                .unwrap()
                .find(42, "/docs", "f00000")
                .is_some()
        );
        assert!(
            session
                .cache()
                .unwrap()
                .find(42, "/docs", "f00002")
                .is_none()
        );
        assert_eq!(server.stats().list_calls, 1);
        let normal = session.list_dir(42, "/docs").await.unwrap();
        assert_eq!(normal.len(), 2);
        assert!(normal.iter().all(|n| n.file_type != FileType::Symlink));
        assert_eq!(server.stats().download_calls, 0);
    }

    #[tokio::test]
    async fn ten_thousand_files_and_three_downloads_use_only_ten_list_pages() {
        let server = start().await;
        let session = ReadSession::new(server.connect(5).await);
        let dir = tempfile::tempdir().unwrap();
        let rows = (0..10_000)
            .map(|i| match i {
                0 | 5_000 | 9_999 => file_node_with_content(i, b"abc"),
                _ => file_node(i, "file"),
            })
            .collect();
        server.set_directory("/docs", rows);
        read_three(&server, &session, dir.path(), 10_000, 10).await;
    }

    #[tokio::test]
    async fn three_downloads_reuse_three_pages_and_a_new_revision_cannot_publish() {
        let server = start().await;
        let session = ReadSession::new(server.connect(5).await);
        let dir = tempfile::tempdir().unwrap();
        let mut entries = (0..2785)
            .map(|i| file_node_with_content(i, b"abc"))
            .collect::<Vec<_>>();
        server.set_directory("/docs", entries.clone());
        let listing = read_three(&server, &session, dir.path(), 2785, 3).await;

        // Change only the server's revision, leaving size, ID and hash identical.
        let n = &listing[0];
        let version = session.revision(42, n);
        let path = format!("/docs/{}", n.name);
        let dest = dir.path().join("changed");
        server.set_download_version(&n.file_id, b"abc".to_vec(), 8);
        let err = session
            .download_checked_at(42, &path, &n.file_id, &version, 3, &dest)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::StaleFile));
        assert!(!dest.exists());
        assert_eq!(server.stats().download_calls, 4);
        // Failed receipt evicts the snapshot. Next request re-lists, sees
        // the revision change, and does not even issue another transfer.
        for field in ["sync_id", "max_id"] {
            entries[0]
                .as_map_mut()
                .unwrap()
                .insert(field.into(), 8u64.into());
        }
        server.set_directory("/docs", entries);
        let err = session
            .download_checked_at(42, &path, &n.file_id, &version, 3, &dest)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::StaleFile));
        assert!(!dest.exists());
        let stats = server.stats();
        assert_eq!(
            (stats.list_calls, stats.list_pages, stats.download_calls),
            (2, 6, 4)
        );
    }

    #[tokio::test]
    async fn scope_and_explicit_refresh_keep_old_selection_out() {
        let server = start().await;
        let session = ReadSession::new(server.connect(5).await);
        server.set_directory("/", vec![file_node_with_content(1, b"abc")]);
        let node = session.list_dir(1, "/").await.unwrap().pop().unwrap();
        let rev = session.revision(1, &node);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out");
        for (view, path, id, size, version) in [
            (1, "/f00001", "101", 4, rev.as_str()),
            (1, "/f00001", "102", 3, &rev),
            (1, "/f00001", "101", 3, "wrong"),
            (2, "/f00001", "101", 3, &rev),
            (1, "/other/f00001", "101", 3, &rev),
        ] {
            assert!(matches!(
                session
                    .download_checked_at(view, path, id, version, size, &dest)
                    .await,
                Err(Error::StaleFile)
            ));
        }
        server.set_directory("/", vec![file_node_with_content(1, b"xyz")]);
        session.list_dir(1, "/").await.unwrap();
        assert!(matches!(
            session
                .download_checked_at(1, "/f00001", "101", &rev, 3, &dest)
                .await,
            Err(Error::StaleFile)
        ));
        assert_eq!(server.stats().download_calls, 0);
        assert!(!dest.exists());
    }

    #[tokio::test(start_paused = true)]
    async fn stale_rows_expire_without_being_extended_by_reads() {
        let node =
            crate::actions::list::parse_node_info(&file_node_with_content(1, b"abc")).unwrap();
        let mut snapshots = Snapshots::default();
        for view in 0..=MAX_DIRS {
            snapshots.remember(
                view as u64,
                "/",
                std::slice::from_ref(&node),
                Instant::now(),
            );
        }
        assert!(snapshots.find(0, "/", &node.name).is_none());
        tokio::time::advance(Duration::from_secs(24)).await;
        assert!(snapshots.find(1, "/", &node.name).is_some());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(snapshots.find(1, "/", &node.name).is_none());
    }

    #[test]
    fn concurrent_sync_workers_share_a_current_thread_runtime_and_one_cold_lookup() {
        // Same Runtime + block_on bridge as Drive. The synthetic TCP server is
        // driven by that runtime too, so the test exercises actual I/O progress.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let server = runtime.block_on(start());
        let session = ReadSession::new(runtime.block_on(server.connect(5)));
        let rows = (0..3)
            .map(|i| file_node_with_content(i, b"abc"))
            .collect::<Vec<_>>();
        let nodes = rows
            .iter()
            .map(|n| crate::actions::list::parse_node_info(n).unwrap())
            .collect::<Vec<_>>();
        server.set_directory("/", rows);
        let dir = tempfile::tempdir().unwrap();
        let gate = Barrier::new(nodes.len());
        std::thread::scope(|scope| {
            for n in &nodes {
                server.set_download(&n.file_id, b"abc".to_vec());
                scope.spawn(|| {
                    let path = format!("/{}", n.name);
                    let dest = dir.path().join(&n.name);
                    let rev = session.revision(9, n);
                    gate.wait();
                    runtime.block_on(async {
                        tokio::time::timeout(
                            Duration::from_secs(10),
                            session.download_checked_at(9, &path, &n.file_id, &rev, 3, &dest),
                        )
                        .await
                        .unwrap()
                        .unwrap();
                    });
                    assert_eq!(fs::read(dest).unwrap(), b"abc");
                });
            }
        });
        let stats = server.stats();
        assert_eq!(
            (stats.list_calls, stats.list_pages, stats.download_calls),
            (1, 1, 3)
        );
    }
}
