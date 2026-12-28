// SPDX-License-Identifier: MIT
//! Drive events are invalidations, never instructions to mutate either tree.
//! Each received page is folded into a bounded set of dirty directories. The
//! cursor and the accumulated work are one durable SQLite write. Only a
//! successful reconciliation may clear the work and advance the second cursor.
use super::{CHANGED, Journal, MAX_DEPTH, Pair, Remote, check_path, hidden, sql};
use crate::Result;
use crate::i18n::tr;
pub(super) use crate::source::EVENT_UNAVAILABLE as UNAVAILABLE;
use rusqlite::params;
use sproto::actions::{
    list::FileType,
    native::{EventKind, NativeEvent},
};
use std::collections::BTreeSet;

const MAX_PAGES: usize = 8;
const MAX_DIRS: usize = 4096;
const MAX_BYTES: usize = 512 * 1024;
const CORRUPT: &str = "事件检查点异常，已暂停同步。";

pub(super) struct Changes {
    pub(super) full: bool,
    pub(super) dirs: BTreeSet<String>,
    pub(super) enabled: bool,
    key: String,
    received: u64,
    generation: i64,
    pending: bool,
}

fn valid_dir(dir: &str) -> bool {
    dir.is_empty()
        || (dir.split('/').count() <= MAX_DEPTH
            && dir
                .split('/')
                .all(|part| super::leaf(part).is_ok() && !hidden(part)))
}

impl Changes {
    fn load(j: &Journal) -> Result<Self> {
        // Native cursor values are unsigned 64-bit. SQLite INTEGER is signed.
        sql(j.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS event_checkpoints(
                key TEXT PRIMARY KEY,
                committed TEXT NOT NULL DEFAULT '0',
                received TEXT NOT NULL DEFAULT '0',
                full INTEGER NOT NULL DEFAULT 0,
                dirs TEXT NOT NULL DEFAULT '[]',
                generation INTEGER NOT NULL DEFAULT 0);",
        ))?;
        sql(j.db.execute(
            "INSERT OR IGNORE INTO event_checkpoints(key) VALUES(?)",
            [&j.key],
        ))?;
        let (committed, received, full, dirs, generation) = sql(j.db.query_row(
            "SELECT committed,received,full,dirs,generation FROM event_checkpoints WHERE key=?",
            [&j.key],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        ))?;
        let committed = committed.parse::<u64>().map_err(|_| tr(CORRUPT))?;
        let received = received.parse::<u64>().map_err(|_| tr(CORRUPT))?;
        let dirs: BTreeSet<String> = serde_json::from_str(&dirs).map_err(|_| tr(CORRUPT))?;
        if (received < committed && !full) || dirs.iter().any(|d| !valid_dir(d)) {
            return Err(tr(CORRUPT).into());
        }
        Ok(Self {
            full: full || received == 0,
            pending: full || !dirs.is_empty() || committed != received,
            dirs,
            enabled: received != 0,
            key: j.key.clone(),
            received,
            generation,
        })
    }

    fn save_page(&mut self, j: &Journal) -> Result<()> {
        if self.full {
            self.dirs.clear();
        }
        let dirs = serde_json::to_string(&self.dirs).map_err(|_| tr(CORRUPT))?;
        let changed = sql(j.db.execute(
            "UPDATE event_checkpoints SET received=?,full=?,dirs=?,generation=generation+1
             WHERE key=? AND generation=?",
            params![
                self.received.to_string(),
                self.full,
                dirs,
                self.key,
                self.generation
            ],
        ))?;
        if changed != 1 {
            return Err(CHANGED.into());
        }
        self.generation += 1;
        self.pending = true;
        Ok(())
    }

    pub(super) fn commit(self, j: &Journal) -> Result<()> {
        if j.key != self.key {
            return Err(CHANGED.into());
        }
        if !self.pending {
            return Ok(());
        }
        let changed = sql(j.db.execute(
            "UPDATE event_checkpoints SET committed=received,full=0,dirs='[]',generation=generation+1
             WHERE key=? AND generation=?",
            params![self.key, self.generation],
        ))?;
        if changed != 1 {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    fn invalidate(&mut self, pair: &Pair, path: &str, bytes: &mut usize) {
        if self.full {
            return;
        }
        let Some(relative) = path
            .strip_prefix(pair.path.trim_end_matches('/'))
            .and_then(|s| s.strip_prefix('/'))
        else {
            // Cross-scope move. Never follow its out-of-scope endpoint.
            self.full = true;
            return;
        };
        if check_path(path).is_err() || path.chars().any(char::is_control) {
            self.full = true;
            return;
        }
        if relative.split('/').any(hidden) {
            return;
        }
        let parent = relative.rsplit_once('/').map_or("", |(dir, _)| dir);
        if !valid_dir(parent) || parent.len() > MAX_BYTES {
            self.full = true;
        } else if self.dirs.insert(parent.to_owned()) {
            *bytes += parent.len();
            self.full = self.dirs.len() > MAX_DIRS || *bytes > MAX_BYTES;
        }
    }

    fn record(&mut self, pair: &Pair, event: &NativeEvent, bytes: &mut usize) -> Result<()> {
        let moved = match &event.kind {
            EventKind::Move { destination, .. } => Some(destination.as_str()),
            _ => None,
        };
        if event.path == pair.path
            || moved == Some(&pair.path)
            || (pair.path != "/" && event.file_id == pair.remote_root)
        {
            if event.path != pair.path
                || event.removed
                || event.file_type != FileType::Dir
                || !matches!(event.kind, EventKind::Modify)
                || (pair.path != "/" && event.file_id != pair.remote_root)
            {
                return Err(CHANGED.into());
            }
            if !self.full {
                self.dirs.insert(String::new());
            }
            return Ok(());
        }
        if event.file_type == FileType::Dir
            && (event.removed || !matches!(event.kind, EventKind::Modify))
        {
            self.full = true;
        }
        self.invalidate(pair, &event.path, bytes);
        if let Some(path) = moved {
            self.invalidate(pair, path, bytes);
        }
        Ok(())
    }
}

pub(super) fn poll(j: &Journal, pair: &Pair, remote: &impl Remote) -> Result<Changes> {
    let mut changes = Changes::load(j)?;
    let mut bytes = changes.dirs.iter().map(String::len).sum();
    for page in 1..=MAX_PAGES {
        let cursor = changes.received;
        let batch = match remote.events(&pair.path, &pair.remote_root, cursor) {
            Ok(b)
                if b.next.0 >= cursor
                    && !b.recovery_required
                    && !b.rescan_later
                    && !b.merge_mode
                    && b.events.iter().all(|e| e.version.sync_id <= b.next.0) =>
            {
                b
            }
            Err(e) if e != UNAVAILABLE => return Err(e),
            _ => {
                // Never replay deltas against a reset server or reuse a cursor
                // that the peer can no longer interpret.
                changes.received = 0;
                changes.enabled = false;
                changes.full = true;
                changes.save_page(j)?;
                break;
            }
        };
        for event in &batch.events {
            changes.record(pair, event, &mut bytes)?;
        }
        let advanced = batch.next.0 != cursor;
        changes.received = batch.next.0;
        changes.enabled = changes.received != 0;
        // A page budget protects the other tasks. A fresh listing supersedes
        // this prefix, so resume after the last known good page on the next poll.
        if page == MAX_PAGES && advanced {
            changes.full = true;
        }
        if advanced || !batch.events.is_empty() {
            changes.save_page(j)?;
        }
        if !advanced {
            break;
        }
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::super::Node;
    use super::*;
    use sproto::actions::native::{EventBatch, EventCursor, NativeVersion};
    use std::{cell::RefCell, path::Path};

    struct Feed(RefCell<std::vec::IntoIter<(u64, Result<EventBatch>)>>);
    impl Remote for Feed {
        fn events(&self, path: &str, id: &str, cursor: u64) -> Result<EventBatch> {
            assert_eq!((path, id), ("/docs", "50"));
            let (expected, batch) = self.0.borrow_mut().next().expect("unexpected pull");
            assert_eq!(cursor, expected);
            batch
        }
        fn list(&self, _: &str) -> Result<Vec<Node>> {
            unreachable!()
        }
        fn get(&self, _: &str, _: &Node, _: &Path) -> Result<String> {
            unreachable!()
        }
        fn put(
            &self,
            _: &str,
            _: Option<&Node>,
            _: &Path,
            _: Option<&str>,
            _: Option<sproto::actions::transfer::DownloadBasis>,
        ) -> Result<Node> {
            unreachable!()
        }
        fn mkdir(&self, _: &str, _: Option<&str>) -> Result<Node> {
            unreachable!()
        }
    }
    fn event(path: &str) -> NativeEvent {
        NativeEvent {
            path: path.into(),
            committer: None,
            kind: EventKind::Modify,
            file_id: "71".into(),
            parent_id: "50".into(),
            version: NativeVersion {
                sync_id: 1,
                max_id: 1,
            },
            file_type: FileType::File,
            size: 0,
            hash: String::new(),
            mtime: 1,
            removed: false,
        }
    }
    fn page(to: u64, events: Vec<NativeEvent>) -> EventBatch {
        EventBatch {
            events,
            next: EventCursor(to),
            recovery_required: false,
            rescan_later: false,
            merge_mode: false,
        }
    }
    fn request(j: &Journal, p: &Pair, pages: Vec<(u64, Result<EventBatch>)>) -> Result<Changes> {
        let f = Feed(RefCell::new(pages.into_iter()));
        let result = poll(j, p, &f);
        assert_eq!(f.0.borrow().len(), 0);
        result
    }
    fn start() -> (tempfile::TempDir, Pair, Journal) {
        let tmp = tempfile::tempdir().unwrap();
        let p = Pair {
            local: tmp.path().join("mirror"),
            path: "/docs".into(),
            single: false,
            scope: "test".into(),
            device: "disk".into(),
            remote_root: "50".into(),
        };
        let j = Journal::open(tmp.path(), &p, false).unwrap();
        let first = request(
            &j,
            &p,
            vec![(0, Ok(page(1, vec![]))), (1, Ok(page(1, vec![])))],
        )
        .unwrap();
        assert!(first.full && first.enabled);
        first.commit(&j).unwrap();
        (tmp, p, j)
    }

    #[test]
    fn durable_pages_resume_after_disconnect_and_replay_until_committed() {
        let (tmp, p, j) = start();
        let mut change = event("/docs/a/file");
        change.kind = EventKind::Move {
            destination: "/docs/b/file".into(),
            parent_id: "80".into(),
        };
        let pages = vec![
            (1, Ok(page(2, vec![change, event("/docs/a/other")]))),
            (2, Err("offline".into())),
        ];
        assert!(request(&j, &p, pages).is_err());
        drop(j);
        let j = Journal::open(tmp.path(), &p, false).unwrap();
        let before = request(&j, &p, vec![(2, Ok(page(2, vec![])))]).unwrap();
        assert!(!before.full && before.enabled);
        assert_eq!(before.dirs, BTreeSet::from(["a".into(), "b".into()]));
        let next = request(
            &j,
            &p,
            vec![
                (2, Ok(page(u64::MAX, vec![event("/docs/c")]))),
                (u64::MAX, Ok(page(u64::MAX, vec![]))),
            ],
        )
        .unwrap();
        assert!(before.commit(&j).is_err());
        assert_eq!(
            next.dirs,
            BTreeSet::from(["".into(), "a".into(), "b".into()])
        );
        next.commit(&j).unwrap();
        let quiet = request(&j, &p, vec![(u64::MAX, Ok(page(u64::MAX, vec![])))]).unwrap();
        assert!(!quiet.full && quiet.enabled && quiet.dirs.is_empty());
    }

    #[test]
    fn stationary_page_marks_visible_paths_once_and_never_follows_an_escape() {
        let (_tmp, p, j) = start();
        let events = vec![
            event("/docs/.private/x"),
            event("/docs/d/x"),
            event("/docs/d/y"),
        ];
        let same = request(&j, &p, vec![(1, Ok(page(1, events)))]).unwrap();
        assert_eq!(same.dirs, BTreeSet::from(["d".into()]));
        same.commit(&j).unwrap();
        for path in [
            "/docs-2/file",
            "/docs/../outside",
            "/docs/a//b",
            "/docs/f\n",
        ] {
            let changes = request(&j, &p, vec![(1, Ok(page(1, vec![event(path)])))]).unwrap();
            assert!(changes.full && changes.dirs.is_empty());
            changes.commit(&j).unwrap();
        }
    }

    #[test]
    fn lost_root_stops_and_directory_removal_requires_full_reconciliation() {
        let (_tmp, p, j) = start();
        let mut lost = event("/docs");
        lost.file_type = FileType::Dir;
        assert!(request(&j, &p, vec![(1, Ok(page(2, vec![lost])))]).is_err());
        let mut gone = event("/docs/a/folder");
        gone.file_type = FileType::Dir;
        gone.kind = EventKind::Remove;
        gone.removed = true;
        assert!(
            request(&j, &p, vec![(1, Ok(page(1, vec![gone])))])
                .unwrap()
                .full
        );
    }

    #[test]
    fn reset_recovery_and_unavailable_require_new_bootstrap() {
        let mut recovery = page(2, vec![]);
        recovery.merge_mode = true;
        for invalid in [Ok(recovery), Ok(page(0, vec![])), Err(UNAVAILABLE.into())] {
            let (_tmp, p, j) = start();
            let reset = request(&j, &p, vec![(1, invalid)]).unwrap();
            assert!(reset.full && !reset.enabled);
            reset.commit(&j).unwrap();
            let again = request(
                &j,
                &p,
                vec![(0, Ok(page(4, vec![]))), (4, Ok(page(4, vec![])))],
            )
            .unwrap();
            assert!(again.full && again.enabled);
        }
    }

    #[test]
    fn bounded_catchup_resumes_and_directory_budget_switches_to_full() {
        let (_tmp, p, j) = start();
        let limit = MAX_PAGES as u64;
        let pages = (1..=limit).map(|n| (n, Ok(page(n + 1, vec![])))).collect();
        let changes = request(&j, &p, pages).unwrap();
        assert!(changes.full && changes.enabled);
        changes.commit(&j).unwrap();
        let events = (0..=MAX_DIRS)
            .map(|n| event(&format!("/docs/{n}/f")))
            .collect();
        let changes = request(&j, &p, vec![(limit + 1, Ok(page(limit + 1, events)))]).unwrap();
        assert!(changes.full && changes.dirs.is_empty());
    }
}
