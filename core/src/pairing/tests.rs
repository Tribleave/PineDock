// SPDX-License-Identifier: MIT
//! Exercise the production planner, local I/O, journal and coordinator against
//! a deterministic versioned peer. The real wire codec has separate TCP tests.
use super::*;
use sproto::actions::native::EventBatch;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    os::unix::fs::symlink,
};
mod automatic;
mod reviewed;

#[derive(Default)]
struct Peer {
    feed: RefCell<VecDeque<(u64, Result<EventBatch>)>>,
    lists: RefCell<Vec<String>>,
    entries: RefCell<BTreeMap<String, (Node, Vec<u8>)>>,
    seq: Cell<u64>,
    writes: Cell<usize>,
    moves: Cell<usize>,
    reads: Cell<usize>,
    lose_receipt: Cell<bool>,
    corrupt: Cell<bool>,
}
impl Peer {
    fn add(&self, path: &str, body: Option<&[u8]>) -> Node {
        let version = self.seq.get() + 1;
        self.seq.set(version);
        let mut all = self.entries.borrow_mut();
        let n = Node {
            native: None,
            id: all
                .get(path)
                .map(|v| v.0.id.clone())
                .unwrap_or_else(|| version.to_string()),
            dir: body.is_none(),
            version: version.to_string(),
            mtime: 42,
            size: body.map_or(0, |b| b.len() as i64),
            name: path.rsplit('/').next().unwrap().into(),
        };
        all.insert(path.into(), (n.clone(), body.unwrap_or_default().to_vec()));
        n
    }
    fn relocate(&self, from: &str, to: &str) -> Node {
        let mut all = self.entries.borrow_mut();
        let names = all
            .keys()
            .filter(|p| Path::new(p).starts_with(from))
            .cloned()
            .collect::<Vec<_>>();
        assert!(!names.is_empty());
        for path in names {
            let new = format!("{to}{}", &path[from.len()..]);
            let (mut n, bytes) = all.remove(&path).unwrap();
            if path == from {
                self.seq.set(self.seq.get() + 1);
                n.version = self.seq.get().to_string();
                n.name = to.rsplit('/').next().unwrap().to_string();
            }
            assert!(all.insert(new, (n, bytes)).is_none());
        }
        all[to].0.clone()
    }
    fn set(&self, path: &str, s: &str) {
        self.add(path, Some(s.as_bytes()));
    }
    fn read(&self, path: &str) -> String {
        String::from_utf8(self.entries.borrow()[path].1.clone()).unwrap()
    }
    fn check_parent(&self, path: &str, parent: Option<&str>) {
        let dir = path.rsplit_once('/').unwrap().0;
        if dir.is_empty() {
            assert_eq!(parent, None)
        } else {
            assert_eq!(parent, Some(self.entries.borrow()[dir].0.id.as_str()))
        }
    }
}
impl Remote for Peer {
    fn events(&self, _: &str, _: &str, cursor: u64) -> Result<EventBatch> {
        let Some((expected, page)) = self.feed.borrow_mut().pop_front() else {
            return Err(events::UNAVAILABLE.into());
        };
        assert_eq!(cursor, expected);
        page
    }
    fn list(&self, path: &str) -> Result<Vec<Node>> {
        self.lists.borrow_mut().push(path.to_owned());
        let prefix = format!("{}/", path.trim_end_matches('/'));
        Ok(self
            .entries
            .borrow()
            .iter()
            .filter(|(p, _)| p.strip_prefix(&prefix).is_some_and(|s| !s.contains('/')))
            .map(|(_, v)| v.0.clone())
            .collect())
    }
    fn get(&self, path: &str, n: &Node, dest: &Path) -> Result<String> {
        self.reads.set(self.reads.get() + 1);
        let all = self.entries.borrow();
        let (row, body) = all.get(path).ok_or(CHANGED)?;
        if row.version != n.version || row.id != n.id {
            return Err(CHANGED.into());
        }
        assert!(!dest.exists());
        local(fs::write(dest, body))?;
        if self.corrupt.get() {
            return Ok("broken".into());
        }
        Ok(format!("{:x}", Sha256::digest(body)))
    }
    fn put(
        &self,
        path: &str,
        old: Option<&Node>,
        src: &Path,
        parent: Option<&str>,
        _basis: Option<DownloadBasis>,
    ) -> Result<Node> {
        self.check_parent(path, parent);
        let current = self.entries.borrow().get(path).map(|e| e.0.version.clone());
        if current != old.map(|n| n.version.clone()) {
            return Err(CHANGED.into());
        }
        self.writes.set(self.writes.get() + 1);
        let n = self.add(path, Some(&local(fs::read(src))?));
        if self.lose_receipt.replace(false) {
            return Err("回执丢失".into());
        }
        Ok(n)
    }
    fn rename(&self, target: RenameTarget<'_>) -> Result<Node> {
        self.check_parent(target.from, target.source_parent);
        self.check_parent(target.to, target.destination_parent);
        let all = self.entries.borrow();
        let old = &all.get(target.from).ok_or(CHANGED)?.0;
        if old.id != target.file_id
            || old.version != target.revision
            || old.dir != target.directory
            || all.contains_key(target.to)
        {
            return Err(CHANGED.into());
        }
        drop(all);
        self.moves.set(self.moves.get() + 1);
        let n = self.relocate(target.from, target.to);
        if self.lose_receipt.replace(false) {
            return Err("回执丢失".into());
        }
        Ok(n)
    }
    fn mkdir(&self, path: &str, parent: Option<&str>) -> Result<Node> {
        self.check_parent(path, parent);
        assert!(!self.entries.borrow().contains_key(path));
        Ok(self.add(path, None))
    }
}
struct Lab {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    root: PathBuf,
    peer: Peer,
    controller: Coordinator,
}
impl Lab {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("data");
        let dir = tmp.path().join("选定目录");
        for p in [&root, &dir] {
            fs::create_dir(p).unwrap();
        }
        Self {
            _tmp: tmp,
            dir,
            root,
            peer: Peer::default(),
            controller: Coordinator::default(),
        }
    }
    fn call(&mut self, action: &str, kw: Value) -> Result<Value> {
        self.controller.handle(
            action,
            &kw,
            "space-a",
            &self.peer,
            (&self.root, &self.root.with_file_name("mount")),
        )
    }
    fn plan(&mut self) -> Value {
        self.call("sync_plan", json!({"path":"/","local":self.dir}))
            .unwrap()
    }
    fn apply(&mut self, p: &Value, auto: bool) -> Result<Value> {
        self.call("sync_apply", json!({"id":p["id"],"auto":auto}))
    }
    fn tick(&mut self) -> Result<Value> {
        self.call("sync_tick", json!({}))
    }
    fn start(&mut self) {
        let plan = self.plan();
        self.apply(&plan, true).unwrap();
    }
    fn history(&self, name: &str) -> Vec<String> {
        fs::read_dir(self.dir.join(".pinedock-history"))
            .unwrap()
            .filter_map(|d| fs::read_to_string(d.unwrap().path().join(name)).ok())
            .collect()
    }
    fn write(&self, name: &str, body: &str) {
        fs::write(self.dir.join(name), body).unwrap()
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap()
    }
}

#[test]
fn preview_then_explicit_upload_is_single_use_and_never_replaces() {
    let mut l = Lab::new();
    l.peer.add("/docs", None);
    l.write("文件.txt", "汉字");
    let kw = json!({"path":"/docs","local":l.dir.join("文件.txt")});
    let plan = l.call("upload_plan", kw.clone()).unwrap();
    assert_eq!(plan["upload"], 1);
    assert_eq!(l.peer.writes.get(), 0);
    assert_eq!(l.apply(&plan, false).unwrap()["uploaded"], 1);
    assert_eq!(l.peer.read("/docs/文件.txt"), "汉字");
    assert!(l.apply(&plan, false).is_err());
    l.write("文件.txt", "different");
    let plan = l.call("upload_plan", kw).unwrap();
    assert_eq!(plan["conflicts"], 1);
    let result = l.apply(&plan, false).unwrap();
    assert_eq!(result["uploaded"], 0);
    assert_eq!(l.peer.writes.get(), 1);
    assert!(l.controller.state().is_null());
}

#[test]
fn recursive_two_way_including_empty_folders_and_new_files_after_restart() {
    let mut l = Lab::new();
    fs::create_dir_all(l.dir.join("local/空目录")).unwrap();
    l.write("local/a", "A");
    l.peer.add("/cloud", None);
    l.peer.set("/cloud/b", "B");
    l.peer.set("/empty", "");
    let p = l.plan();
    assert_eq!(p["upload"], 3);
    assert_eq!(p["download"], 3);
    assert!(!l.dir.join("cloud").exists());
    let result = l.apply(&p, true).unwrap();
    assert_eq!(result["uploaded"], 3);
    assert_eq!(result["downloaded"], 3);
    assert_eq!(l.peer.read("/local/a"), "A");
    assert_eq!(l.read("cloud/b"), "B");
    assert_eq!(l.read("empty"), "");
    assert_eq!(l.tick().unwrap()["uploaded"], 0);
    l.controller = Coordinator::default();
    assert!(l.tick().is_err());
    l.peer.set("/local/a", "remote edit");
    l.write("cloud/b", "local edit");
    let p = l.plan();
    assert_eq!(
        (p["upload"].as_u64(), p["download"].as_u64()),
        (Some(1), Some(1))
    );
    l.apply(&p, true).unwrap();
    assert_eq!(l.read("local/a"), "remote edit");
    assert_eq!(l.peer.read("/cloud/b"), "local edit");
    assert_eq!(l.history("cloud/b"), vec!["B"]);
    assert_eq!(l.history("local/a"), vec!["A"]);
    assert_eq!(l.tick().unwrap()["conflicts"], 0);
    assert!(
        !l.peer
            .entries
            .borrow()
            .keys()
            .any(|s| s.contains("history"))
    );
    l.controller.stop();
    assert!(l.tick().is_err());
}

#[test]
fn two_edits_and_deletions_preserve_both_sides_without_resurrection() {
    let mut l = Lab::new();
    for file in ["a", "b", "c", "d"] {
        l.write(file, "1");
    }
    l.start();
    l.write("a", "2");
    l.peer.set("/a", "3");
    fs::remove_file(l.dir.join("b")).unwrap();
    l.peer.entries.borrow_mut().remove("/c");
    l.write("d", "same change");
    l.peer.set("/d", "same change");
    for _ in 0..2 {
        let result = l.tick().unwrap();
        assert_eq!(result["conflicts"], 3);
        assert_eq!(result["uploaded"], 0);
        assert_eq!(result["downloaded"], 0);
        assert_eq!(l.read("a"), "2");
        assert_eq!(l.peer.read("/a"), "3");
        assert!(!l.dir.join("b").exists());
        assert_eq!(l.peer.read("/b"), "1");
        assert_eq!(l.read("c"), "1");
        assert!(!l.peer.entries.borrow().contains_key("/c"));
    }
}

#[test]
fn first_pair_distinguishes_names_from_content_and_never_follows_links() {
    let mut l = Lab::new();
    l.write("a", "one");
    l.peer.set("/a", "two");
    l.write("b", "same");
    l.peer.set("/b", "same");
    l.write(".env", "private");
    l.peer.set("/.env", "secret");
    symlink(l.root.join("pairs.sqlite3"), l.dir.join("alias")).unwrap();
    l.peer.set("/alias", "will not replace symlink");
    fs::create_dir(l.dir.join("clash")).unwrap();
    l.write("clash/child", "private");
    l.peer.set("/clash", "file");
    let p = l.plan();
    assert_eq!(p["conflicts"], 3);
    assert_eq!(p["unchanged"], 1);
    let v = l.apply(&p, true).unwrap();
    assert_eq!(v["uploaded"], 0);
    assert_eq!(v["downloaded"], 0);
    assert_eq!(l.read(".env"), "private");
    assert_eq!(l.peer.read("/.env"), "secret");
    assert!(l.dir.join("alias").is_symlink());
    assert!(!l.peer.entries.borrow().contains_key("/clash/child"));
}

#[test]
fn review_cannot_be_applied_after_local_or_remote_changes_or_an_account_switch() {
    let mut l = Lab::new();
    l.write("x", "same length");
    let p = l.plan();
    l.write("x", "same lengtH");
    assert!(l.apply(&p, false).is_err());
    let p = l.plan();
    l.peer.set("/y", "new");
    assert!(l.apply(&p, false).is_err());
    let p = l.plan();
    let kw = json!({"id":p["id"],"auto":true});
    assert!(
        l.controller
            .handle("sync_apply", &kw, "space-b", &l.peer, (&l.root, &l.root))
            .is_err()
    );
    assert_eq!(l.peer.writes.get(), 0);
    assert!(!l.dir.join("y").exists());
}

#[test]
fn unconfirmed_write_stops_auto_no_replay_then_reconciles_same_bytes() {
    let mut l = Lab::new();
    l.start();
    l.write("x", "hello");
    l.peer.lose_receipt.set(true);
    assert!(l.tick().is_err());
    assert!(l.tick().is_err());
    assert_eq!(l.peer.writes.get(), 1);
    let p = l.plan();
    assert_eq!(p["unchanged"], 1);
    assert_eq!(p["upload"], 0);
    l.apply(&p, false).unwrap();
    assert_eq!(l.peer.writes.get(), 1);
}

#[test]
fn failed_verification_on_either_side_keeps_the_previous_content() {
    for remote_edit in [true, false] {
        let mut l = Lab::new();
        l.write("x", "first");
        l.start();
        if remote_edit {
            l.peer.set("/x", "second");
        } else {
            l.write("x", "second");
        }
        l.peer.corrupt.set(true);
        assert!(l.tick().is_err());
        assert_eq!(
            l.peer.read("/x"),
            if remote_edit { "second" } else { "first" }
        );
        assert_eq!(l.read("x"), if remote_edit { "first" } else { "second" });
        assert!(l.controller.state().is_null());
    }
}

#[test]
fn both_reviewed_roots_must_still_be_the_same_directories() {
    let mut l = Lab::new();
    l.peer.add("/photos", None);
    let p = l
        .call("sync_plan", json!({"local":l.dir,"path":"/photos"}))
        .unwrap();
    l.apply(&p, true).unwrap();
    l.peer.entries.borrow_mut().remove("/photos");
    l.peer.add("/photos", None);
    assert!(l.tick().is_err());
    let p = l.plan();
    l.apply(&p, true).unwrap();
    fs::rename(&l.dir, l.dir.with_file_name("old")).unwrap();
    fs::create_dir(&l.dir).unwrap();
    l.write("new", "do not send");
    assert!(l.tick().is_err());
    assert_eq!(l.peer.writes.get(), 0);
    for dir in [
        l.root.clone(),
        l.root.with_file_name("mount"),
        l.dir.parent().unwrap().into(),
    ] {
        assert!(
            l.call("sync_plan", json!({"local":dir,"path":"/"}))
                .is_err()
        );
    }
}

#[test]
fn demo_has_no_mutating_commands_even_via_direct_app_calls() {
    let mut l = Lab::new();
    let mut app =
        crate::App::new(l.root.clone(), l.root.with_file_name("mountpoint"), true).unwrap();
    let state = app.call("state", Value::Null).unwrap();
    assert_eq!(state["writable"], false);
    assert!(state["sync"].is_null());
    for op in ["sync_plan", "upload_plan", "sync_tick", "sync_apply"] {
        assert!(app.call(op, json!({"local":l.dir,"path":"/"})).is_err());
    }
    assert!(l.call("sync_tick", json!({})).is_err());
}

#[test]
fn large_directory_repeated_cycles_do_not_resend_or_redownload() {
    let mut l = Lab::new();
    for i in 0..2785 {
        l.peer.set(&format!("/{i}.cpp"), "int main(){}");
    }
    let p = l.plan();
    assert_eq!(p["download"], 2785);
    assert_eq!(p["items"].as_array().unwrap().len(), 100);
    assert_eq!(l.peer.reads.get(), 0);
    l.apply(&p, true).unwrap();
    for _ in 0..4 {
        let result = l.tick().unwrap();
        assert_eq!(
            result,
            json!({"uploaded":0,"downloaded":0,"conflicts":0,"auto":true,"issues":[],"moved":[],"savedBytes":0,"deltaUploads":0,"deltaDownloads":0})
        );
    }
    assert_eq!(l.peer.reads.get(), 2785);
    assert_eq!(l.peer.writes.get(), 0);
}

#[test]
fn a_late_conflict_is_visible_and_an_expired_plan_cannot_write() {
    let mut l = Lab::new();
    for n in 0..120 {
        l.peer.set(&format!("/{n}.txt"), "cloud");
    }
    l.peer.set("/zz.txt", "cloud");
    l.write("zz.txt", "local");
    let p = l.plan();
    assert_eq!(p["conflicts"], 1);
    assert_eq!(p["download"], 120);
    assert_eq!(p["items"][0]["path"], "zz.txt");
    l.controller.pending.as_mut().unwrap().created -= Duration::from_secs(901);
    assert!(l.apply(&p, true).is_err());
    assert_eq!(fs::read_dir(l.dir).unwrap().count(), 1);
    assert_eq!(l.peer.writes.get(), 0);
}

#[test]
fn history_redirection_cannot_replace_the_destination() {
    for upload in [true, false] {
        let mut l = Lab::new();
        l.write("x", "old");
        l.start();
        let elsewhere = l.root.with_file_name("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, l.dir.join(".pinedock-history")).unwrap();
        if upload {
            l.write("x", "new")
        } else {
            l.peer.set("/x", "new")
        }
        assert!(l.tick().is_err());
        assert_eq!(fs::read_dir(elsewhere).unwrap().count(), 0);
        assert_eq!(l.read("x"), if upload { "new" } else { "old" });
        assert_eq!(l.peer.read("/x"), if upload { "old" } else { "new" });
    }
}

#[test]
fn first_conflict_survives_missing_peer_and_restart_without_rereading_unchanged_content() {
    let mut l = Lab::new();
    l.write("report", "local");
    l.peer.set("/report", "cloud");
    l.start();
    let reads = l.peer.reads.get();
    assert_eq!(l.tick().unwrap()["conflicts"], 1);
    assert_eq!(l.peer.reads.get(), reads);
    l.peer.entries.borrow_mut().remove("/report");
    assert_eq!(l.tick().unwrap()["conflicts"], 1);
    l.controller = Coordinator::default();
    let p = l.plan();
    assert_eq!(p["conflicts"], 1);
    assert_eq!(p["upload"], 0);
    l.apply(&p, true).unwrap();
    assert_eq!(l.peer.writes.get(), 0);
    l.peer.set("/report", "local");
    assert_eq!(l.tick().unwrap()["conflicts"], 0);
    l.write("report", "edited");
    assert_eq!(l.tick().unwrap()["uploaded"], 1);
    assert_eq!(l.peer.read("/report"), "edited");
}

#[test]
fn replaced_local_directory_blocks_every_child_even_when_paths_match() {
    let mut l = Lab::new();
    fs::create_dir(l.dir.join("docs")).unwrap();
    l.write("docs/a", "original");
    l.start();
    fs::rename(l.dir.join("docs"), l.dir.with_file_name("moved")).unwrap();
    fs::create_dir(l.dir.join("docs")).unwrap();
    l.write("docs/a", "unrelated");
    l.write("docs/private", "do not send");
    let r = l.tick().unwrap();
    assert_eq!(r["conflicts"], 1);
    assert_eq!(r["uploaded"], 0);
    assert_eq!(l.peer.read("/docs/a"), "original");
    assert!(!l.peer.entries.borrow().contains_key("/docs/private"));
    l.controller = Coordinator::default();
    assert_eq!(l.plan()["upload"], 0);
}

#[test]
fn replacing_a_conflicting_file_with_a_folder_does_not_publish_children() {
    let mut l = Lab::new();
    fs::create_dir(l.dir.join("docs")).unwrap();
    l.write("docs/a", "private");
    l.peer.set("/docs", "other");
    l.start();
    l.peer.entries.borrow_mut().remove("/docs");
    l.peer.add("/docs", None);
    assert_eq!(l.tick().unwrap()["conflicts"], 1);
    assert_eq!(l.peer.writes.get(), 0);
}

#[test]
fn remote_identity_change_blocks_later_edits_even_if_bytes_matched() {
    let mut l = Lab::new();
    l.write("x", "original");
    l.start();
    l.peer.entries.borrow_mut().remove("/x");
    l.peer.set("/x", "original");
    assert_eq!(l.tick().unwrap()["conflicts"], 1);
    l.write("x", "unrelated");
    assert_eq!(l.tick().unwrap()["conflicts"], 1);
    assert_eq!(l.peer.read("/x"), "original");
}

#[test]
fn lost_receipt_followed_by_disappearance_does_not_allow_another_create() {
    let mut l = Lab::new();
    l.start();
    l.write("x", "original");
    l.peer.lose_receipt.set(true);
    assert!(l.tick().is_err());
    l.peer.entries.borrow_mut().remove("/x");
    l.controller = Coordinator::default();
    let p = l.plan();
    assert_eq!(p["conflicts"], 1);
    l.apply(&p, true).unwrap();
    assert_eq!(l.tick().unwrap()["uploaded"], 0);
    assert_eq!(l.peer.writes.get(), 1);
}

#[test]
fn losing_the_journal_does_not_make_automatic_sync_repeat_initial_pairing() {
    let mut l = Lab::new();
    l.start();
    fs::rename(l.root.join("pairs.sqlite3"), l.root.join("old.db")).unwrap();
    l.write("x", "do not send");
    assert!(l.tick().is_err());
    assert!(l.controller.state().is_null());
    assert_eq!(l.peer.writes.get(), 0);
}

/// Run explicitly to measure warm scans on the developer's filesystem.
/// The larger fixture stores 128 MiB on disk and another copy in the peer.
#[test]
#[ignore = "manual idle scan benchmark"]
fn idle_scan_benchmark() {
    for (files, size, ext) in [(2785, 12, "cpp"), (128, 1024 * 1024, "bin")] {
        let mut l = Lab::new();
        let mut body = if size == 12 {
            b"int main(){}".to_vec()
        } else {
            vec![0x5a; size]
        };
        for index in 0..files {
            if size > 12 {
                body[0] = index as u8;
            }
            let name = format!("{index}.{ext}");
            l.peer.add(&format!("/{name}"), Some(&body));
            fs::write(l.dir.join(name), &body).unwrap();
        }
        std::thread::sleep(Duration::from_millis(25));
        l.start();
        assert_eq!(l.peer.reads.get(), files);
        for round in 1..=4 {
            let before = l.controller.tasks[0].scan.hash_count();
            let start = Instant::now();
            let r = l.tick().unwrap();
            let elapsed = start.elapsed();
            let hashes = l.controller.tasks[0].scan.hash_count() - before;
            assert_eq!(r["conflicts"], 0);
            assert_eq!(r["downloaded"], 0);
            assert_eq!(r["uploaded"], 0);
            assert_eq!(l.peer.reads.get(), files);
            assert_eq!(l.peer.writes.get(), 0);
            println!(
                "files={files} round={round} hashes={hashes} bytes={} elapsed={elapsed:?}",
                hashes * size
            );
        }
    }
}

#[test]
fn old_database_is_upgraded_without_copying_or_losing_the_last_common_baseline() {
    let mut l = Lab::new();
    l.write("note", "old");
    l.peer.set("/note", "old");
    l.start();
    l.controller.stop();
    let db = Connection::open(l.root.join("pairs.sqlite3")).unwrap();
    db.execute_batch("DROP TABLE file_state").unwrap();
    let reads = l.peer.reads.get();
    let writes = l.peer.writes.get();
    l.peer
        .entries
        .borrow_mut()
        .get_mut("/note")
        .unwrap()
        .0
        .native = Some((u64::MAX - 3, u64::MAX - 1));
    let p = l.plan();
    assert_eq!(p["unchanged"], 1);
    l.apply(&p, false).unwrap();
    let (ino, sync, max): (String, String, String) = db
        .query_row(
            "SELECT inode,sync_id,max_id FROM file_state WHERE path='note'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(ino.parse::<u64>().unwrap() > 0);
    assert_eq!(
        (sync, max),
        ((u64::MAX - 3).to_string(), (u64::MAX - 1).to_string())
    );
    assert_eq!(l.peer.reads.get(), reads);
    assert_eq!(l.peer.writes.get(), writes);
    l.write("note", "local");
    l.peer.set("/note", "another");
    let p = l.plan();
    assert_eq!(p["conflicts"], 1);
    assert_eq!(p["upload"], 0);
    assert_eq!(p["download"], 0);
}
