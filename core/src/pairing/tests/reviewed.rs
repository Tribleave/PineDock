// SPDX-License-Identifier: MIT
use super::*;

impl Lab {
    pub(super) fn review(&mut self) -> Value {
        self.call("sync_review", json!({"id":self.controller.tasks[0].id}))
            .unwrap()
    }
    pub(super) fn approve(&mut self, p: &Value, indices: Value) -> Result<Value> {
        self.call(
            "sync_apply",
            json!({"id":p["id"],"auto":p["task"].is_string(),"reviews":indices}),
        )
    }
}

#[test]
fn both_rename_directions_cross_parents_without_uploading_again() {
    let mut l = Lab::new();
    fs::create_dir(l.dir.join("folder")).unwrap();
    l.write("left", "same");
    l.write("right", "same");
    l.start();
    let writes = l.peer.writes.get();
    fs::rename(l.dir.join("left"), l.dir.join("folder/new")).unwrap();
    l.peer.relocate("/right", "/folder/elsewhere");
    let result = l.tick().unwrap();
    assert_eq!(result["conflicts"], 2);
    assert_eq!(result["uploaded"], 0);
    assert_eq!(result["downloaded"], 0);
    assert_eq!(l.peer.writes.get(), writes);
    assert_eq!(l.peer.moves.get(), 0);
    let p = l.review();
    assert_eq!(p["reviewCount"], 2);
    assert_eq!(p["reviews"][0]["action"], "rename_remote");
    assert_eq!(p["reviews"][1]["action"], "rename_local");
    let done = l.approve(&p, json!([1])).unwrap();
    assert_eq!(done["moved"].as_array().unwrap().len(), 1);
    assert_eq!(l.read("folder/elsewhere"), "same");
    assert!(!l.dir.join("right").exists());
    assert_eq!(l.peer.read("/left"), "same");
    assert_eq!(l.controller.tasks.len(), 1);
    let p = l.review();
    assert_eq!(p["reviews"][0]["to"], "folder/new");
    l.approve(&p, json!([0])).unwrap();
    assert_eq!(l.peer.read("/folder/new"), "same");
    assert_eq!(l.peer.moves.get(), 1);
    assert_eq!(l.peer.writes.get(), writes);
    l.controller = Coordinator::default();
    let p = l.plan();
    assert_eq!(p["items"], json!([]));
    assert_eq!(p["unchanged"], 3);
    l.apply(&p, true).unwrap();
    l.write("folder/new", "edited");
    l.tick().unwrap();
    assert_eq!(l.peer.read("/folder/new"), "edited");
}

#[test]
fn deletions_are_opt_in_reversible_and_remote_recycling_has_a_second_copy() {
    let mut l = Lab::new();
    l.write("a", "local gone");
    l.write("b", "remote gone");
    l.start();
    fs::remove_file(l.dir.join("a")).unwrap();
    l.peer.entries.borrow_mut().remove("/b");
    for _ in 0..3 {
        assert_eq!(l.tick().unwrap()["conflicts"], 2);
        assert_eq!(l.peer.read("/a"), "local gone");
        assert_eq!(l.read("b"), "remote gone");
    }
    let p = l.review();
    assert_eq!(p["reviews"][0]["action"], "recycle_remote");
    assert_eq!(p["reviews"][1]["action"], "recycle_local");
    let first = p["reviews"][0]["to"].as_str().unwrap();
    let second = p["reviews"][1]["to"].as_str().unwrap();
    let result = l.approve(&p, json!([0, 1])).unwrap();
    assert_eq!(result["conflicts"], 0);
    assert_eq!(result["moved"], p["reviews"]);
    assert!(first.starts_with(".pinedock-recycle-") && first.ends_with("-a"));
    assert!(!l.dir.join("b").exists());
    assert!(!l.peer.entries.borrow().contains_key("/a"));
    assert_eq!(l.peer.read(&format!("/{first}")), "local gone");
    assert_eq!(l.read(second), "remote gone");
    assert_eq!(l.history("a"), ["local gone"]);
    assert_eq!(l.peer.moves.get(), 1);
    assert_eq!(l.tick().unwrap()["conflicts"], 0);
    l.controller = Coordinator::default();
    assert_eq!(l.plan()["items"], json!([]));
}

#[test]
fn expired_invalid_and_duplicate_indices_cannot_select_an_unreviewed_move() {
    let mut l = Lab::new();
    l.write("old", "saved");
    l.start();
    fs::rename(l.dir.join("old"), l.dir.join("new")).unwrap();
    for invalid in [
        json!([0, 0]),
        json!([1]),
        json!([-1]),
        json!(true),
        json!(["0"]),
        json!([null]),
    ] {
        let p = l.review();
        assert!(l.approve(&p, invalid).is_err());
        assert!(l.approve(&p, json!([0])).is_err());
    }
    let p = l.review();
    l.write("new", "changed");
    assert!(l.approve(&p, json!([0])).is_err());
    let p = l.review();
    assert_eq!(p["reviewCount"], 0);
    assert_eq!(p["upload"], 0);
    assert_eq!(l.peer.moves.get(), 0);
    assert_eq!(l.peer.read("/old"), "saved");
}

#[test]
fn hidden_members_and_unreviewed_changes_stop_directory_recycling() {
    for on_nas in [true, false] {
        let mut l = Lab::new();
        fs::create_dir(l.dir.join("docs")).unwrap();
        l.write("docs/x", "contents");
        l.start();
        if on_nas {
            fs::remove_dir_all(l.dir.join("docs")).unwrap();
        } else {
            l.peer.entries.borrow_mut().clear();
        }
        let p = l.review();
        assert_eq!(p["reviews"][0]["count"], 2);
        if on_nas {
            l.peer.set("/docs/.secret", "private");
        } else {
            l.write("docs/.secret", "private");
        }
        assert!(l.approve(&p, json!([0])).is_err());
        assert_eq!(l.peer.moves.get(), 0);
        if on_nas {
            assert_eq!(l.peer.read("/docs/.secret"), "private");
        } else {
            assert_eq!(l.read("docs/.secret"), "private");
        }
    }
}

#[test]
fn ambiguous_after_commit_recovers_by_identity_without_a_second_rename() {
    for recycle in [false, true] {
        let mut l = Lab::new();
        l.write("file", "a");
        l.start();
        if recycle {
            fs::remove_file(l.dir.join("file")).unwrap();
        } else {
            fs::rename(l.dir.join("file"), l.dir.join("after")).unwrap();
        }
        let p = l.review();
        l.peer.lose_receipt.set(true);
        assert!(l.approve(&p, json!([0])).is_err());
        assert_eq!(l.peer.moves.get(), 1);
        assert!(!l.controller.tasks[0].active());
        l.controller = Coordinator::default();
        let p = l.plan();
        assert_eq!(p["upload"], 0);
        assert_eq!(p["download"], 0);
        assert_eq!(p["reviewCount"], 0);
        let done = l.apply(&p, true).unwrap();
        assert_eq!(done["moved"].as_array().unwrap().len(), 1);
        assert_eq!(l.tick().unwrap()["conflicts"], 0);
        assert_eq!(l.peer.moves.get(), 1);
    }
}

#[test]
fn folder_with_2785_files_is_a_single_review_and_one_native_rename() {
    let mut l = Lab::new();
    fs::create_dir(l.dir.join("source")).unwrap();
    for i in 0..2785 {
        let file = format!("source/{i:04}.cpp");
        let content = format!("// Case {i}");
        l.write(&file, &content);
        l.peer.set(&format!("/{file}"), &content);
    }
    l.peer.add("/source", None);
    let now = Instant::now();
    l.start();
    l.controller.stop();
    fs::rename(l.dir.join("source"), l.dir.join("renamed")).unwrap();
    let reads = l.peer.reads.get();
    l.peer.lists.borrow_mut().clear();
    let p = l.plan();
    assert_eq!(p["reviewCount"], 1);
    assert_eq!(p["reviews"][0]["count"], 2786);
    assert_eq!(p["reviews"][0]["action"], "rename_remote");
    assert_eq!(p["conflicts"], 1);
    assert_eq!(p["upload"], 0);
    assert_eq!(p["download"], 0);
    let output = l.approve(&p, json!([0])).unwrap();
    assert_eq!(output["conflicts"], 0);
    assert_eq!(l.peer.writes.get(), 0);
    assert_eq!(l.peer.moves.get(), 1);
    assert_eq!(l.peer.reads.get(), reads);
    eprintln!(
        "2785-file directory review plus apply: {} list calls, 1 move, 0 file body transfers",
        l.peer.lists.borrow().len()
    );
    assert!(l.peer.lists.borrow().len() <= 8);
    for _ in 0..4 {
        let p = l.plan();
        assert_eq!(p["items"], json!([]));
        assert_eq!(p["unchanged"], 2786);
        assert_eq!(p["reviewCount"], 0);
    }
    assert_eq!(l.peer.reads.get(), reads);
    assert_eq!(l.peer.read("/renamed/0003.cpp"), "// Case 3");
    assert_eq!(l.read("renamed/0003.cpp"), "// Case 3");
    eprintln!("full scenario including 4 rescans: {:?}", now.elapsed());
}

#[test]
fn moved_directory_with_new_contents_is_not_mistaken_for_a_new_upload() {
    let mut l = Lab::new();
    fs::create_dir(l.dir.join("source")).unwrap();
    l.write("source/f", "base");
    l.start();
    fs::rename(l.dir.join("source"), l.dir.join("new")).unwrap();
    l.write("new/private", "skip");
    let p = l.review();
    assert_eq!(p["reviewCount"], 0);
    assert_eq!(p["conflicts"], 1);
    assert_eq!(p["upload"], 0);
    assert_eq!(p["download"], 0);
    l.apply(&p, true).unwrap();
    assert!(!l.peer.entries.borrow().contains_key("/new"));
}

#[test]
fn local_directory_follows_a_remote_rename_and_preserves_the_baseline() {
    let mut l = Lab::new();
    l.peer.add("/source", None);
    l.peer.add("/source/deep", None);
    l.peer.set("/source/deep/leaf", "important");
    l.start();
    l.peer.relocate("/source", "/a");
    let p = l.review();
    assert_eq!(p["reviews"][0]["action"], "rename_local");
    assert_eq!(p["reviewCount"], 1);
    l.approve(&p, json!([0])).unwrap();
    assert_eq!(l.read("a/deep/leaf"), "important");
    assert!(!l.dir.join("source").exists());
    l.peer.set("/a/deep/leaf", "new");
    let result = l.tick().unwrap();
    assert_eq!(result["downloaded"], 1);
    assert_eq!(l.read("a/deep/leaf"), "new");
}

#[test]
fn renamed_with_a_remote_edit_is_never_accepted_based_on_name_or_mtime() {
    let mut l = Lab::new();
    l.write("report", "a");
    l.start();
    l.peer.relocate("/report", "/after");
    l.peer.set("/after", "b");
    let p = l.review();
    if p["reviewCount"] != 0 {
        assert!(l.approve(&p, json!([0])).is_err());
    }
    assert_eq!(l.read("report"), "a");
    assert!(!l.dir.join("after").exists());
    assert_eq!(l.peer.read("/after"), "b");
    assert_eq!(l.peer.moves.get(), 0);
}

#[test]
fn concurrent_changes_after_an_uncertain_move_freeze_both_names() {
    let mut l = Lab::new();
    l.write("before", "ok");
    l.start();
    fs::rename(l.dir.join("before"), l.dir.join("new")).unwrap();
    let p = l.review();
    l.peer.lose_receipt.set(true);
    assert!(l.approve(&p, json!([0])).is_err());
    l.peer.set("/new", "changed");
    l.controller = Coordinator::default();
    let p = l.plan();
    assert_eq!(p["reviewCount"], 0);
    assert_eq!(p["upload"], 0);
    assert_eq!(p["download"], 0);
    assert_eq!(p["conflicts"], 1);
    l.apply(&p, true).unwrap();
    assert_eq!(l.tick().unwrap()["conflicts"], 1);
    assert_eq!(l.peer.moves.get(), 1);
    assert_eq!(l.read("new"), "ok");
    assert_eq!(l.peer.read("/new"), "changed");
}

#[test]
fn already_converged_rename_rekeys_only_the_baseline() {
    let mut l = Lab::new();
    l.write("old", "s");
    l.start();
    fs::rename(l.dir.join("old"), l.dir.join("new")).unwrap();
    l.peer.relocate("/old", "/new");
    let p = l.review();
    assert_eq!(p["reviewCount"], 0);
    assert_eq!(p["conflicts"], 0);
    assert_eq!(p["unchanged"], 1);
    l.apply(&p, true).unwrap();
    assert_eq!(l.peer.moves.get(), 0);
    l.write("new", "changed");
    assert_eq!(l.tick().unwrap()["uploaded"], 1);
    assert_eq!(l.peer.read("/new"), "changed");
}

#[test]
fn split_directory_move_holds_a_child_outside_the_subtree() {
    let mut l = Lab::new();
    fs::create_dir(l.dir.join("src")).unwrap();
    l.write("src/a", "original");
    l.start();
    fs::rename(l.dir.join("src/a"), l.dir.join("elsewhere")).unwrap();
    fs::remove_dir(l.dir.join("src")).unwrap();
    let p = l.review();
    assert_eq!(p["reviewCount"], 0);
    assert_eq!(p["upload"], 0);
    assert_eq!(p["conflicts"], 1);
    l.apply(&p, true).unwrap();
    assert!(!l.peer.entries.borrow().contains_key("/elsewhere"));
    assert_eq!(l.peer.read("/src/a"), "original");
}

#[test]
fn a_third_name_after_lost_receipt_stays_frozen_on_either_side() {
    for local in [false, true] {
        let mut l = Lab::new();
        l.write("before", "one");
        l.start();
        fs::rename(l.dir.join("before"), l.dir.join("after")).unwrap();
        let p = l.review();
        l.peer.lose_receipt.set(true);
        assert!(l.approve(&p, json!([0])).is_err());
        if local {
            fs::rename(l.dir.join("after"), l.dir.join("third")).unwrap();
        } else {
            l.peer.relocate("/after", "/third");
        }
        l.controller = Coordinator::default();
        let p = l.plan();
        assert_eq!(p["reviewCount"], 0);
        assert_eq!(p["upload"], 0);
        assert_eq!(p["download"], 0);
        assert_eq!(p["conflicts"], 1);
        l.apply(&p, true).unwrap();
        assert_eq!(l.tick().unwrap()["conflicts"], 1);
        assert_eq!(l.peer.moves.get(), 1);
        assert_eq!(l.peer.writes.get(), 1);
        assert_eq!(l.dir.join("third").exists(), local);
        assert_eq!(l.peer.entries.borrow().contains_key("/third"), !local);
    }
}
