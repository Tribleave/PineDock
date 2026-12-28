// SPDX-License-Identifier: MIT
use super::*;
use sproto::actions::{
    list::FileType,
    native::{EventCursor, EventKind, NativeEvent, NativeVersion},
};

impl Lab {
    fn advance(&mut self, now: Instant) -> Result<Option<Value>> {
        self.controller
            .advance("space-a", &self.peer, &self.root, now)
    }
    fn page(&self, from: u64, to: u64, paths: &[&str]) {
        let events = paths
            .iter()
            .map(|p| NativeEvent {
                committer: None,
                kind: EventKind::Modify,
                path: p.to_string(),
                file_id: "999999".into(),
                parent_id: "1".into(),
                version: NativeVersion {
                    sync_id: to,
                    max_id: to,
                },
                file_type: FileType::File,
                size: 0,
                hash: "deliberately unrelated to the real contents".into(),
                mtime: 1,
                removed: false,
            })
            .collect();
        self.peer.feed.borrow_mut().push_back((
            from,
            Ok(EventBatch {
                next: EventCursor(to),
                events,
                recovery_required: false,
                rescan_later: false,
                merge_mode: false,
            }),
        ));
    }
    fn warm(&mut self) {
        self.start();
        self.page(0, 12, &[]);
        self.page(12, 12, &[]);
        self.advance(Instant::now() + Duration::from_secs(3))
            .unwrap()
            .unwrap();
        let status = self.controller.status();
        assert_eq!(status["tasks"][0]["incremental"], true);
        self.peer.lists.borrow_mut().clear();
    }
    fn poll(&mut self) -> Result<Option<Value>> {
        let now = Instant::now();
        self.controller.tasks[0].poll_at = now;
        self.advance(now)
    }
}

#[test]
fn attention_is_once_per_new_issue_even_if_the_total_stays_the_same() {
    let mut l = Lab::new();
    l.write("old", "left");
    l.peer.set("/old", "right");
    l.start();
    assert_eq!(l.controller.attention(), (true, 0, 1));
    assert_eq!(l.controller.attention(), (false, 0, 1));
    l.tick().unwrap();
    assert_eq!(l.controller.attention(), (false, 0, 1));
    l.write("old", "right");
    l.write("new", "left");
    l.peer.set("/new", "right");
    l.tick().unwrap();
    assert_eq!(l.controller.attention(), (true, 0, 1));
    l.write("new", "right");
    l.tick().unwrap();
    assert_eq!(l.controller.attention(), (false, 0, 0));
    fs::rename(&l.dir, l.dir.with_file_name("detached")).unwrap();
    assert!(l.tick().is_err());
    assert_eq!(l.controller.attention(), (true, 1, 0));
    assert_eq!(l.controller.attention(), (false, 1, 0));
}

#[test]
fn idle_event_poll_does_not_scan_and_one_change_skips_unrelated_subtrees() {
    let mut l = Lab::new();
    for d in ["src", "src/code", "src/vendor", "photos"] {
        l.peer.add(&format!("/{d}"), None);
    }
    l.peer.set("/src/code/main.cpp", "old");
    l.write("conflict", "left");
    l.peer.set("/conflict", "right");
    l.warm();
    let before = l.controller.tasks[0].scan.hash_count();
    l.page(12, 12, &[]);
    assert!(l.poll().unwrap().is_none());
    assert!(l.peer.lists.borrow().is_empty());
    assert_eq!(before, l.controller.tasks[0].scan.hash_count());
    l.peer.set("/src/code/main.cpp", "edited");
    l.page(12, 13, &["/src/code/main.cpp", "/src/code/main.cpp"]);
    l.page(13, 13, &[]);
    let v = l.poll().unwrap().unwrap();
    assert_eq!(v["downloaded"], 1);
    assert_eq!(l.read("src/code/main.cpp"), "edited");
    assert_eq!(l.peer.lists.borrow().as_slice(), ["/", "/src", "/src/code"]);
    assert_eq!(l.peer.writes.get(), 0);
    assert_eq!(l.controller.status()["tasks"][0]["conflicts"], 1);
    assert!(l.peer.feed.borrow().is_empty());
}

#[test]
fn inotify_coalesces_saves_and_handles_atomic_replacement_and_new_subdirectories() {
    let mut l = Lab::new();
    for d in ["src", "other"] {
        l.peer.add(&format!("/{d}"), None);
    }
    l.peer.set("/src/x", "old");
    l.warm();
    assert_eq!(l.controller.status()["tasks"][0]["watching"], true);
    let t = Instant::now();
    l.write("src/x", "a");
    assert!(l.advance(t).unwrap().is_none());
    l.write("src/.temp", "b");
    fs::rename(l.dir.join("src/.temp"), l.dir.join("src/x")).unwrap();
    assert!(l.advance(t + Duration::from_secs(1)).unwrap().is_none());
    assert!(l.advance(t + Duration::from_secs(2)).unwrap().is_none());
    let r = l.advance(t + Duration::from_secs(4)).unwrap().unwrap();
    assert_eq!(r["uploaded"], 1);
    assert_eq!(l.peer.read("/src/x"), "b");
    assert_eq!(l.peer.lists.borrow().as_slice(), ["/", "/src"]);
    assert_eq!(l.peer.writes.get(), 1);
    l.write(".ignored", "skip");
    assert!(l.advance(t + Duration::from_secs(5)).unwrap().is_none());
    fs::create_dir_all(l.dir.join("src/deep/new")).unwrap();
    l.write("src/deep/new/z", "added");
    assert!(l.advance(t + Duration::from_secs(6)).unwrap().is_none());
    l.advance(t + Duration::from_secs(9)).unwrap().unwrap();
    assert_eq!(l.peer.read("/src/deep/new/z"), "added");
    l.write("src/deep/new/z", "changed");
    assert!(l.advance(t + Duration::from_secs(10)).unwrap().is_none());
    l.advance(t + Duration::from_secs(13)).unwrap().unwrap();
    assert_eq!(l.peer.read("/src/deep/new/z"), "changed");
    assert!(!l.peer.entries.borrow().contains_key("/.ignored"));
}

#[test]
fn partial_failure_keeps_received_cursor_uncommitted_and_survives_a_restart() {
    let mut l = Lab::new();
    l.peer.add("/src", None);
    l.peer.set("/src/x", "v1");
    l.warm();
    l.peer.set("/src/x", "v2");
    l.page(12, 13, &["/src/x"]);
    l.page(13, 13, &[]);
    l.peer.corrupt.set(true);
    assert!(l.poll().is_err());
    let db = Connection::open(l.root.join("pairs.sqlite3")).unwrap();
    let checkpoint = || {
        db.query_row(
            "SELECT committed,received FROM event_checkpoints",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(checkpoint(), ("12".into(), "13".into()));
    assert_eq!(l.read("src/x"), "v1");
    assert_eq!(l.controller.status()["tasks"][0]["active"], false);
    l.controller = Coordinator::default();
    l.peer.corrupt.set(false);
    l.start();
    l.page(13, 13, &[]);
    l.poll().unwrap();
    assert_eq!(checkpoint(), ("13".into(), "13".into()));
    assert_eq!(l.read("src/x"), "v2");
    assert!(l.peer.feed.borrow().is_empty());
}

#[test]
fn new_remote_directory_requires_inventory_and_unsupported_feed_falls_back() {
    let mut l = Lab::new();
    l.warm();
    l.peer.add("/fresh", None);
    l.peer.set("/fresh/x", "one");
    l.page(12, 13, &["/fresh"]);
    l.page(13, 13, &[]);
    assert_eq!(l.poll().unwrap().unwrap()["downloaded"], 2);
    assert_eq!(l.read("fresh/x"), "one");
    l.peer.set("/fresh/x", "two");
    // The peer has no further event support. A full scan must still see it.
    // Creating the directory generated a real local watch event. The poll
    // must respect the quiet period before it can process another batch.
    assert!(l.poll().unwrap().is_none());
    let r = l
        .advance(Instant::now() + Duration::from_secs(3))
        .unwrap()
        .unwrap();
    assert_eq!(r["downloaded"], 1);
    assert_eq!(l.read("fresh/x"), "two");
    assert_eq!(l.controller.status()["tasks"][0]["incremental"], false);
}

#[test]
fn disjoint_tasks_are_fair_isolated_and_individually_stoppable() {
    let mut l = Lab::new();
    for name in ["a", "b", "c"] {
        fs::create_dir(l.dir.join(name)).unwrap();
        l.peer.add(&format!("/{name}"), None);
    }
    let mut ids = vec![];
    for name in ["a", "b", "c"] {
        let plan = l
            .call(
                "sync_plan",
                json!({"path":format!("/{name}"),"local":l.dir.join(name)}),
            )
            .unwrap();
        ids.push(l.apply(&plan, true).unwrap()["id"].clone());
    }
    assert_eq!(l.controller.status()["tasks"].as_array().unwrap().len(), 3);
    let other = l.dir.with_file_name("elsewhere");
    fs::create_dir(&other).unwrap();
    l.peer.add("/a/nested", None);
    fs::create_dir(l.dir.join("b/nested")).unwrap();
    l.peer.add("/new", None);
    for kw in [
        json!({"path":"/a/nested","local":other}),
        json!({"path":"/","local":other}),
        json!({"path":"/new","local":l.dir.join("b/nested")}),
        json!({"path":"/new","local":l.dir}),
    ] {
        assert!(l.call("sync_plan", kw).is_err());
    }
    assert!(l.call("sync_stop", json!({"id":7})).is_err());
    assert!(l.call("sync_stop", json!({"id":"nonexistent"})).is_err());
    l.call("sync_stop", json!({"id":ids[1]})).unwrap();
    l.peer.entries.borrow_mut().remove("/a");
    l.peer.set("/c/test", "safe");
    let t = Instant::now() + Duration::from_secs(4);
    assert!(l.advance(t).is_err());
    assert_eq!(l.advance(t).unwrap().unwrap()["downloaded"], 1);
    assert_eq!(l.read("c/test"), "safe");
    let s = l.controller.status();
    assert_eq!(s["tasks"][0]["active"], false);
    assert_eq!(s["tasks"][1]["id"], ids[2]);
    assert_eq!(s["sync"]["id"], ids[2]);
    l.call("sync_stop", json!({})).unwrap();
    assert!(
        l.controller.status()["tasks"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn detach_invalidates_an_unapproved_plan_and_keeps_the_approved_job() {
    let mut l = Lab::new();
    l.start();
    l.write("manual", "test");
    let plan = l
        .call(
            "upload_plan",
            json!({"path":"/","local":l.dir.join("manual")}),
        )
        .unwrap();
    l.controller.detach();
    assert!(l.apply(&plan, false).is_err());
    assert_eq!(l.peer.writes.get(), 0);
    assert_eq!(l.controller.status()["tasks"][0]["active"], true);
}

#[test]
fn periodic_repair_discovers_an_unreported_remote_edit() {
    let mut l = Lab::new();
    l.peer.set("/x", "old");
    l.warm();
    l.peer.set("/x", "missing event");
    l.page(12, 12, &[]);
    assert!(l.poll().unwrap().is_none());
    assert_eq!(l.read("x"), "old");
    l.page(12, 12, &[]);
    let v = l
        .advance(Instant::now() + Duration::from_secs(901))
        .unwrap()
        .unwrap();
    assert_eq!(v["downloaded"], 1);
    assert_eq!(l.read("x"), "missing event");
}

#[test]
fn large_idle_directory_uses_only_event_requests_after_bootstrap() {
    let mut l = Lab::new();
    for i in 0..2785 {
        let name = format!("{i}.cpp");
        l.write(&name, "int main(){}");
        l.peer.set(&format!("/{name}"), "int main(){}");
    }
    l.warm();
    let hashes = l.controller.tasks[0].scan.hash_count();
    let reads = l.peer.reads.get();
    let writes = l.peer.writes.get();
    for _ in 0..4 {
        l.page(12, 12, &[]);
        assert!(l.poll().unwrap().is_none());
    }
    assert!(l.peer.feed.borrow().is_empty());
    assert!(l.peer.lists.borrow().is_empty());
    assert_eq!(hashes, l.controller.tasks[0].scan.hash_count());
    assert_eq!(reads, l.peer.reads.get());
    assert_eq!(writes, l.peer.writes.get());
}

#[test]
fn inotify_observes_link_creation_and_ignores_unfinished_regular_writes() {
    let mut l = Lab::new();
    fs::write(l.root.join("link-source"), "available").unwrap();
    l.warm();
    let now = Instant::now();
    fs::hard_link(l.root.join("link-source"), l.dir.join("entry")).unwrap();
    assert!(l.advance(now).unwrap().is_none());
    let result = l.advance(now + Duration::from_secs(3)).unwrap().unwrap();
    assert_eq!(result["uploaded"], 1);
    assert_eq!(l.peer.read("/entry"), "available");
    let mut open = File::create(l.dir.join("unfinished")).unwrap();
    use std::io::Write;
    open.write_all(b"first").unwrap();
    assert!(l.advance(now + Duration::from_secs(4)).unwrap().is_none());
    assert!(l.advance(now + Duration::from_secs(7)).unwrap().is_none());
    assert!(!l.peer.entries.borrow().contains_key("/unfinished"));
    open.write_all(b"last").unwrap();
    drop(open);
    assert!(l.advance(now + Duration::from_secs(8)).unwrap().is_none());
    assert_eq!(
        l.advance(now + Duration::from_secs(11)).unwrap().unwrap()["uploaded"],
        1
    );
    assert_eq!(l.peer.read("/unfinished"), "firstlast");
}

#[test]
fn no_op_scans_keep_the_last_transfer_visible_and_do_not_signal_another_refresh() {
    let mut l = Lab::new();
    l.write("test", "ready");
    l.warm();
    let status = l.controller.status();
    assert_eq!(status["tasks"][0]["uploaded"], 1);
    let revision = status["tasks"][0]["revision"].clone();
    for _ in 0..4 {
        let v = l.tick().unwrap();
        assert_eq!(v["uploaded"], 0);
        let task = &l.controller.status()["tasks"][0];
        assert_eq!(task["uploaded"], 1);
        assert_eq!(task["revision"], revision);
    }
}

#[test]
fn a_move_with_only_the_destination_event_does_not_upload_a_duplicate() {
    let mut l = Lab::new();
    for d in ["a", "b", "unrelated"] {
        l.peer.add(&format!("/{d}"), None);
    }
    l.peer.set("/a/x", "body");
    l.warm();
    l.peer.relocate("/a/x", "/b/y");
    l.page(12, 13, &["/b/y"]);
    l.page(13, 13, &[]);
    let summary = l.poll().unwrap().unwrap();
    assert_eq!(summary["downloaded"], 0);
    assert_eq!(summary["uploaded"], 0);
    assert_eq!(summary["conflicts"], 1);
    assert!(!l.dir.join("b/y").exists());
    assert_eq!(l.read("a/x"), "body");
    let p = l.review();
    assert_eq!(p["reviewCount"], 1);
    assert_eq!(p["reviews"][0]["to"], "b/y");
    l.approve(&p, json!([0])).unwrap();
    assert_eq!(l.read("b/y"), "body");
    assert!(!l.dir.join("a/x").exists());
}
