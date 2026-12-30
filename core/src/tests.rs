//! Local-only tests. The seeded NAS profile uses the same typed settings,
//! immutable cache and mounted read path as a real client, with demo bytes.
use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
use tempfile::TempDir;

fn app_at(tmp: &TempDir) -> App {
    App::new(tmp.path().join("data"), tmp.path().join("mount"), false).unwrap()
}
fn fixture() -> (TempDir, App) {
    let tmp = tempfile::tempdir().unwrap();
    let app = App::new(tmp.path().join("data"), tmp.path().join("mount"), true).unwrap();
    (tmp, app)
}
fn list(app: &mut App, path: &str) -> Vec<Value> {
    app.call("list", json!({"path":path})).unwrap()["entries"]
        .as_array()
        .unwrap()
        .clone()
}
fn find(app: &mut App, name: &str) -> Value {
    list(app, "/")
        .into_iter()
        .find(|e| e["name"] == name)
        .unwrap()
}
fn kw(e: &Value) -> Value {
    json!({"path":e["path"],"rev":e["rev"]})
}
const PLAN: &str = "山径徒步计划.md";
const SCRIPT: &str = "照片索引.py";

#[test]
fn a_draft_blocks_only_its_own_writable_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let app = app_at(&tmp);
    let dir = app.root.join("pending/edit-one");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("data"), "unsent").unwrap();
    let mut e = app.lock().unwrap();
    e.recoveries.insert(dir.join("data"));
    e.settings.spaces = serde_json::from_value(json!([
        {"id":"1","name":"Personal"},{"id":"2","name":"Team"}
    ]))
    .unwrap();
    e.settings.links = links::parse(&json!([
        {"space":"1","name":"lab","path":"/lab","mode":"lazy"},
        {"space":"1","name":"labs","path":"/labs","mode":"lazy"},
        {"space":"1","name":"personal","path":"/","mode":"mount"},
        {"space":"2","name":"team","path":"/lab","mode":"lazy"}
    ]))
    .unwrap();
    let file = dir.join("info.json");
    let meta = json!({"created":1, "path":"/lab/file.txt", "scope":e.settings.scope_for("1")});
    fs::write(&file, meta.to_string()).unwrap();
    assert_eq!(e.pending_by_link(), [1, 0, 0, 0]);
    fs::rename(&file, dir.join("old")).unwrap();
    symlink("old", &file).unwrap();
    assert_eq!(e.pending_by_link(), [1, 1, 0, 1]);
    fs::remove_file(&file).unwrap();
    fs::write(
        &file,
        json!({"created":1,"path":"/lab/../labs/test","scope":e.settings.scope_for("1")})
            .to_string(),
    )
    .unwrap();
    assert_eq!(e.pending_by_link(), [1, 1, 0, 1]);
}

#[test]
fn demo_and_previews_use_the_public_contract() {
    fn assert_send<T: Send>() {}
    assert_send::<App>();
    let (_tmp, mut app) = fixture();
    let state = app.call("state", json!({})).unwrap();
    assert!(matches!(
        state["profile"].as_str(),
        Some("演示空间" | "Example files")
    ));
    assert_eq!(state["space"], "home");
    assert_eq!(state["last"]["port"], 6690);
    assert_eq!(state["stats"]["count"], 3);
    assert_eq!(state["nativeReady"], true);
    assert_eq!(state["mounted"], false);
    let row = find(&mut app, "湖畔清晨.png");
    assert_eq!(row["cached"], false);
    let thumb = app.call("preview", kw(&row)).unwrap();
    assert!(
        thumb["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,iVBOR")
    );
    assert_eq!(find(&mut app, "湖畔清晨.png")["cached"], true);
    let plan = find(&mut app, PLAN);
    assert_eq!(plan["pinned"], true);
    let preview = app.call("preview", kw(&plan)).unwrap();
    assert_eq!(preview["text"], include_str!("../../demo/山径徒步计划.md"));
    assert!(
        list(&mut app, "/旅行影像")
            .iter()
            .all(|e| e["cached"] == false)
    );
    assert!(app.call("delete", kw(&plan)).is_err());
    assert!(app.call("list", json!({"path":"/a/../b"})).is_err());
    assert!(app.call("offline", Value::Null).is_err());
}

#[test]
fn release_and_low_quota_keep_pins_and_open_handles() {
    let (_tmp, mut app) = fixture();
    let script = find(&mut app, SCRIPT);
    let mut handle = app.shared.open_file("/照片索引.py").unwrap();
    assert_eq!(find(&mut app, SCRIPT)["cached"], true);
    assert!(
        app.call("release", json!({})).unwrap()["bytes"]
            .as_i64()
            .unwrap()
            > 0
    );
    let mut bytes = Vec::new();
    handle.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, include_bytes!("../../demo/照片索引.py"));
    app.call("limit", json!({"limit":1})).unwrap();
    app.call("preview", kw(&script)).unwrap();
    assert_eq!(find(&mut app, SCRIPT)["cached"], false);
    app.call("pin", kw(&script)).unwrap();
    assert_eq!(find(&mut app, SCRIPT)["pinned"], true);
    assert!(app.call("evict", kw(&script)).is_err());
    app.call("unpin", kw(&script)).unwrap();
    assert_eq!(find(&mut app, SCRIPT)["cached"], false);
    assert!(app.call("limit", json!({"limit":0})).is_err());
}

#[test]
fn export_never_overwrites_or_writes_into_managed_paths() {
    let (tmp, mut app) = fixture();
    let mut request = kw(&find(&mut app, PLAN));
    let dest = tmp.path().join("copy");
    request["dest"] = json!(dest);
    app.call("export", request.clone()).unwrap();
    assert_eq!(
        fs::read(&dest).unwrap(),
        include_bytes!("../../demo/山径徒步计划.md")
    );
    fs::write(&dest, b"local").unwrap();
    assert!(app.call("export", request.clone()).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"local");
    let alias = tmp.path().join("alias");
    symlink(&app.root, &alias).unwrap();
    for path in [
        alias.join("export"),
        app.mountpoint.join("export"),
        app.root.join("objects/export"),
        PathBuf::from("relative"),
    ] {
        request["dest"] = json!(path);
        assert!(app.call("export", request.clone()).is_err());
    }
}

#[test]
fn old_settings_upgrade_and_save_only_explicit_notification_flags() {
    let (tmp, app) = fixture();
    let path = app.root.join("preferences.json");
    let mut old: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("notifications");
    old.as_object_mut().unwrap().remove("releases");
    drop(app);
    fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let mut app = app_at(&tmp);
    let state = app.call("state", json!({})).unwrap();
    assert_eq!(
        state["notifications"],
        json!({"alerts":true,"summary":false,"updates":false})
    );
    assert_eq!(state["update"]["checked"], 0);
    for bad in [
        json!({"alerts":true}),
        json!({"alerts":"yes","summary":false,"updates":false}),
        json!({"alerts":true,"summary":false,"updates":false,"url":"injected"}),
    ] {
        assert!(app.call("notification_settings", bad).is_err());
    }
    let flags = json!({"alerts":false,"summary":true,"updates":false});
    app.call("notification_settings", flags.clone()).unwrap();
    drop(app);
    let state = app_at(&tmp).call("state", json!({})).unwrap();
    assert_eq!(state["notifications"], flags);
    assert_eq!(state["stats"]["limit"], old["limit"]);
    assert!(!fs::read_to_string(&path).unwrap().contains("injected"));
}

#[test]
fn owner_lock_paths_and_private_settings() {
    let (tmp, mut app) = fixture();
    assert!(App::new(app.root.clone(), app.mountpoint.clone(), false).is_err());
    assert!(App::new(app.root.clone(), app.root.join("mnt"), false).is_err());
    let file = app.root.join("preferences.json");
    let original = fs::read(&file).unwrap();
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&app.root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let err=app.call("connect",json!({"host":"https://invalid/","username":"u","password":"private","otp":"otp-secret"})).unwrap_err();
    assert!(!err.contains("private") && !err.contains("otp-secret"));
    assert_eq!(fs::read(&file).unwrap(), original);
    let state = app.call("state", Value::Null).unwrap();
    assert_eq!(state["demo"], true);
    assert!(!state.to_string().contains("private"));
    drop(app);
    drop(app_at(&tmp));
}

fn seed_offline(app: &App) {
    let mut engine = app.lock().unwrap();
    let spaces = vec![
        Space {
            id: "1".into(),
            name: "我的文件".into(),
            personal: true,
        },
        Space {
            id: "2".into(),
            name: "团队".into(),
            personal: false,
        },
    ];
    let settings = Settings {
        last: Some(Profile {
            host: "test.invalid".into(),
            port: 6690,
            username: "abc".into(),
            server_name: String::new(),
        }),
        space: "1".into(),
        spaces,
        ..engine.settings.clone()
    };
    for space in ["1", "2"] {
        let scope = Settings {
            space: space.into(),
            ..settings.clone()
        }
        .scope();
        let nodes = Source::Demo.listing(space, "/").unwrap();
        engine.cache.remember(&scope, "/", nodes).unwrap();
        if space == "1" {
            let entry = engine
                .cache
                .lookup(&scope, "/山径徒步计划.md", None)
                .unwrap();
            engine
                .cache
                .acquire(&entry, true, &Source::Demo, space, settings.limit)
                .unwrap();
        }
    }
    engine.save(settings).unwrap();
}

#[test]
fn cleared_index_reopens_setup_without_erasing_the_saved_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app_at(&tmp);
    assert_eq!(
        app.call("state", json!({})).unwrap()["needsConnection"],
        true
    );
    {
        let mut engine = app.lock().unwrap();
        let mut settings = engine.settings.clone();
        settings.last = Some(Profile {
            host: "example.invalid".into(),
            port: 6690,
            username: "tester".into(),
            server_name: String::new(),
        });
        settings.spaces = vec![Space {
            id: "1".into(),
            name: "Home".into(),
            personal: true,
        }];
        settings.space = "1".into();
        engine.save(settings).unwrap();
    }
    drop(app);
    let mut app = app_at(&tmp);
    let state = app.call("state", json!({})).unwrap();
    assert_eq!(state["hasSaved"], true);
    assert_eq!(state["last"]["host"], "example.invalid");
    assert_eq!(state["needsConnection"], true);
    assert!(app.call("list", json!({"path":"/"})).is_err());
    {
        let mut engine = app.lock().unwrap();
        let scope = engine.scope();
        engine.cache.remember(&scope, "/", Vec::new()).unwrap();
    }
    assert_eq!(
        app.call("state", json!({})).unwrap()["needsConnection"],
        false
    );
    assert!(list(&mut app, "/").is_empty());
}

#[test]
fn offline_reopen_and_account_isolation() {
    let (tmp, mut app) = fixture();
    let sample = find(&mut app, PLAN);
    seed_offline(&app);
    drop(app);
    let mut app = app_at(&tmp);
    let state = app.call("state", Value::Null).unwrap();
    assert_eq!(state["profile"], "test.invalid");
    assert_eq!(state["online"], false);
    assert_eq!(state["hasSaved"], true);
    assert_eq!(state["needsConnection"], false);
    assert!(app.call("preview", kw(&sample)).is_err());
    let plan = find(&mut app, PLAN);
    assert_ne!(plan["rev"], sample["rev"]);
    assert_eq!(app.call("preview", kw(&plan)).unwrap()["kind"], "text");
    let uncached = find(&mut app, SCRIPT);
    assert!(app.call("preview", kw(&uncached)).is_err());
    assert!(app.call("list", json!({"path":"/旅行影像"})).is_err());
    app.call("space", json!({"id":"2"})).unwrap();
    assert_eq!(find(&mut app, PLAN)["cached"], false);
    assert!(app.call("preview", kw(&plan)).is_err());
    app.call("demo", json!({})).unwrap();
    assert_eq!(find(&mut app, PLAN)["rev"], sample["rev"]);
    app.call("offline", json!({})).unwrap();
    assert_eq!(app.call("state", Value::Null).unwrap()["space"], "2");
}

#[test]
fn changed_pin_preserves_stale_copy_and_rejects_stale_actions() {
    let (_tmp, mut app) = fixture();
    let old = find(&mut app, PLAN);
    let mut rows = Source::Demo.listing("home", "/").unwrap();
    rows.iter_mut()
        .find(|node| node.name == PLAN)
        .unwrap()
        .version = "new".into();
    app.lock()
        .unwrap()
        .cache
        .remember("sample:v1", "/", rows)
        .unwrap();
    let new = find(&mut app, PLAN);
    assert_ne!(new["rev"], old["rev"]);
    assert_eq!(new["cached"], false);
    assert!(app.call("preview", kw(&new)).is_err());
    assert!(app.call("pin", kw(&old)).is_err());
    assert_eq!(app.call("preview", kw(&old)).unwrap()["kind"], "text");
    assert!(
        app.call("cached", Value::Null).unwrap()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["stale"] == true && e["rev"] == old["rev"])
    );
    app.call("evict", kw(&old)).unwrap();
    assert!(app.call("preview", kw(&old)).is_err());
}

#[test]
fn same_size_corruption_is_rejected_offline_and_refetched_online() {
    let (_tmp, mut app) = fixture();
    let plan = find(&mut app, PLAN);
    let data = include_bytes!("../../demo/山径徒步计划.md");
    for obj in fs::read_dir(app.root.join("objects")).unwrap().flatten() {
        if fs::read(obj.path()).unwrap() == data {
            fs::write(obj.path(), vec![b'x'; data.len()]).unwrap();
        }
    }
    {
        let mut engine = app.lock().unwrap();
        let e = engine.entry(&kw(&plan)).unwrap();
        assert!(
            engine
                .cache
                .acquire(&e, false, &Source::Offline, "home", MIB)
                .is_err()
        );
    }
    let text = app.call("preview", kw(&plan)).unwrap();
    assert_eq!(text["text"], include_str!("../../demo/山径徒步计划.md"));
}

#[test]
fn directory_replacement_invalidates_descendants_and_duplicate_listing_is_atomic() {
    let (_tmp, app) = fixture();
    let mut engine = app.lock().unwrap();
    let mut rows = Source::Demo.listing("home", "/").unwrap();
    let scope = engine.scope();
    engine
        .cache
        .remember(
            &scope,
            "/旅行影像",
            Source::Demo.listing("home", "/旅行影像").unwrap(),
        )
        .unwrap();
    let mut duplicates = rows.clone();
    duplicates.push(rows[0].clone());
    assert!(engine.cache.remember(&scope, "/", duplicates).is_err());
    assert!(engine.cache.indexed(&scope, "/旅行影像").unwrap());
    rows.iter_mut().find(|n| n.name == "旅行影像").unwrap().id = "replacement".into();
    engine.cache.remember(&scope, "/", rows).unwrap();
    assert!(!engine.cache.indexed(&scope, "/旅行影像").unwrap());
}

#[test]
fn lru_limit_reclaims_least_recent_unpinned_copy() {
    let (_tmp, mut app) = fixture();
    let first = find(&mut app, "林间声音笔记.txt");
    let second = find(&mut app, SCRIPT);
    app.call("preview", kw(&second)).unwrap();
    app.call("preview", kw(&first)).unwrap();
    let stats = app.call("state", Value::Null).unwrap()["stats"].clone();
    let budget = stats["used"].as_i64().unwrap() - second["size"].as_i64().unwrap();
    app.call("limit", json!({"limit":budget})).unwrap();
    assert_eq!(find(&mut app, SCRIPT)["cached"], false);
    assert_eq!(find(&mut app, "林间声音笔记.txt")["cached"], true);
    assert_eq!(
        app.call("state", Value::Null).unwrap()["stats"]["used"],
        budget
    );
}

#[test]
fn startup_preserves_unindexed_data_and_refuses_symlinked_object_directory() {
    let (tmp, app) = fixture();
    let objects = app.root.join("objects");
    drop(app);
    let orphan = objects.join("data-unindexed");
    fs::write(&orphan, b"recover me").unwrap();
    let abandoned = objects.join("part-abcdefghijklmnopqrstuvwx");
    fs::create_dir(&abandoned).unwrap();
    fs::write(abandoned.join("complete"), b"unfinished").unwrap();
    drop(app_at(&tmp));
    assert_eq!(fs::read(&orphan).unwrap(), b"recover me");
    assert!(!abandoned.exists());
    let other = tmp.path().join("old");
    fs::rename(&objects, &other).unwrap();
    symlink(&other, &objects).unwrap();
    assert!(App::new(tmp.path().join("data"), tmp.path().join("mount"), false).is_err());
}

#[test]
fn account_key_changes_for_each_login_boundary() {
    let saved = Settings {
        last: Some(Profile {
            host: "example.invalid".into(),
            port: 6690,
            username: "alice".into(),
            server_name: String::new(),
        }),
        space: "1".into(),
        ..Settings::default()
    };
    let original = saved.scope();
    for change in ["host", "port", "username", "server_name", "space"] {
        let mut other = saved.clone();
        let p = other.last.as_mut().unwrap();
        match change {
            "host" => p.host = "other.invalid".into(),
            "port" => p.port = 7777,
            "username" => p.username = "other".into(),
            "server_name" => p.server_name = "cert.invalid".into(),
            _ => other.space = "2".into(),
        }
        assert_ne!(original, other.scope());
    }
}

#[test]
fn invalid_settings_never_fall_back_to_a_new_profile() {
    let (tmp, app) = fixture();
    let path = app.root.join("preferences.json");
    drop(app);
    fs::write(&path, b"incomplete").unwrap();
    assert!(App::new(tmp.path().join("data"), tmp.path().join("mount"), false).is_err());
    assert_eq!(fs::read(path).unwrap(), b"incomplete");
}

#[test]
fn four_refreshes_of_a_large_folder_keep_the_same_single_download() {
    let (_tmp, mut app) = fixture();
    let mut nodes: Vec<_> = Source::Demo
        .listing("home", "/")
        .unwrap()
        .into_iter()
        .filter(|n| n.name == SCRIPT)
        .collect();
    for n in 0..2784 {
        nodes.push(source::Node {
            native: None,
            id: format!("item-{n}"),
            name: format!("{n:04}.cpp"),
            size: 200,
            mtime: 1,
            dir: false,
            version: "same".into(),
        });
    }
    let scope = "sample:v1";
    // Force four replacements of the metadata index before and after first use.
    for pass in 0..8 {
        let mut engine = app.lock().unwrap();
        engine.cache.remember(scope, "/", nodes.clone()).unwrap();
        let rows = engine.cache.entries(scope, Some("/")).unwrap();
        assert_eq!(rows.len(), 2785);
        let row = rows.iter().find(|r| r["name"] == SCRIPT).unwrap();
        if pass < 4 {
            assert!(rows.iter().all(|row| row["cached"] == false));
        } else {
            let old_count = engine.activity.len();
            let e = engine.entry(&kw(row)).unwrap();
            drop(engine);
            let _ = app.shared.acquire(&e, false).unwrap();
            let engine = app.lock().unwrap();
            assert_eq!(engine.activity.len(), old_count + usize::from(pass == 4));
        }
    }
    assert_eq!(
        app.call("cached", Value::Null).unwrap()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["stale"] == false)
            .count(),
        1
    );
}

#[test]
fn file_replies_reflect_actual_cache_and_announce_other_evictions() {
    let (_tmp, mut app) = fixture();
    let selected = find(&mut app, SCRIPT);
    let before = app.call("state", json!({})).unwrap();
    let pinned = before["stats"]["pinned"].as_i64().unwrap();
    app.call("limit", json!({"limit":pinned})).unwrap();
    let cold = app.call("preview", kw(&selected)).unwrap();
    assert_eq!(cold["kind"], "text");
    assert_eq!(cold["item"], selected);
    assert_eq!(cold["item"]["cached"], false);
    assert_eq!(cold["stats"]["used"], pinned);
    let pin = app.call("pin", kw(&selected)).unwrap();
    assert_eq!(pin["item"]["pinned"], true);
    assert_eq!(pin["item"]["cached"], true);
    assert_eq!(pin["stats"], app.call("state", json!({})).unwrap()["stats"]);
    let unpin = app.call("unpin", kw(&selected)).unwrap();
    assert_eq!(unpin["refresh"], true);
    assert_ne!(unpin["evictionEpoch"], pin["evictionEpoch"]);
    assert_eq!(unpin["item"]["cached"], false);
    assert_eq!(unpin["stats"]["used"], pinned);
}

#[test]
fn shared_cache_limits_and_view_bound_mounts_survive_navigation() {
    use mount::Source as _;
    let (tmp, mut app) = fixture();
    seed_offline(&app);
    app.call("offline", json!({})).unwrap();
    let links = json!([{"space":"1","name":"Personal","path":"/"},{"space":"2","name":"Science","path":"/"},{"space":"2","name":"Media","path":"/旅行影像"}]);
    for other in [
        json!({"space":"1","name":"personal","path":"/abc"}),
        json!({"space":"2","name":"Test","path":"/旅行影像"}),
        json!({"space":"2","name":"..","path":"/"}),
        json!({"space":"3","name":"Team","path":"/"}),
        json!({"space":"2","name":"Read","path":"/a/../b"}),
    ] {
        let mut bad = links.clone();
        bad.as_array_mut().unwrap().push(other);
        assert!(app.call("links_save", json!({"links":bad})).is_err());
    }
    app.call("links_save", json!({"links":links})).unwrap();
    let tree = {
        let e = app.lock().unwrap();
        links::Library::create(&app.shared, &e.settings.links, &e.settings.spaces).unwrap()
    };
    assert_eq!(tree.list("/").unwrap().len(), 3);
    for id in ["2", "1", "2"] {
        app.call("space", json!({"id":id})).unwrap();
        let mut data = String::new();
        tree.open(&format!("/Personal/{PLAN}"))
            .unwrap()
            .read_to_string(&mut data)
            .unwrap();
        assert_eq!(data, include_str!("../../demo/山径徒步计划.md"));
        assert!(tree.open(&format!("/Science/{PLAN}")).is_err());
        assert!(tree.list("/Media/../Personal").is_err());
        assert!(tree.list("/Unknown").is_err());
    }
    let stats = &app.call("state", json!({})).unwrap()["stats"];
    assert_eq!(stats["used"], 0);
    assert!(stats["total"].as_u64().unwrap() > 0);
    for n in [-1, 0, 2, 17] {
        assert!(app.call("channels", json!({"channels":n})).is_err());
    }
    for n in [3, 16, 7] {
        app.call("channels", json!({"channels":n})).unwrap();
    }
    drop(tree);
    drop(app);
    let state = app_at(&tmp).call("state", json!({})).unwrap();
    assert_eq!(state["links"], links);
    assert_eq!(state["channels"], 7);
    assert_eq!(state["activeChannels"], Value::Null);
}

#[test]
fn general_settings_are_validated_together_and_channels_never_trim_cache() {
    let (tmp, mut app) = fixture();
    let before = app.call("state", json!({})).unwrap();
    assert_eq!(
        before["channelPolicy"],
        json!({"min":3,"max":16,"default":5,"reserved":2})
    );
    // Force the object store above its soft target. Editing a connection
    // preference alone must leave even ordinary cached data untouched.
    app.lock().unwrap().settings.limit = 1;
    app.call("general_settings", json!({"channels":8})).unwrap();
    let only = app.call("state", json!({})).unwrap();
    assert_eq!(only["channels"], 8);
    assert_eq!(only["stats"]["limit"], 1);
    assert_eq!(only["evictionEpoch"], before["evictionEpoch"]);
    assert_eq!(only["stats"]["used"], before["stats"]["used"]);
    assert_eq!(only["activity"], before["activity"]);
    let prefs = || fs::read(tmp.path().join("data/preferences.json")).unwrap();
    let accepted = prefs();
    for bad in [
        json!({"channels":2,"limit":64}),
        json!({"channels":13,"limit":0}),
        json!({"channels":3.5,"limit":64}),
    ] {
        assert!(app.call("general_settings", bad).is_err());
        assert_eq!(prefs(), accepted);
    }
    app.call("general_settings", json!({"limit":1,"channels":8}))
        .unwrap();
    assert_eq!(prefs(), accepted);
    app.call("general_settings", json!({"limit":2048,"channels":5}))
        .unwrap();
    let after = app.call("state", json!({})).unwrap();
    assert_eq!(after["channels"], 5);
    assert_eq!(after["stats"]["limit"], 2048);
}

#[test]
fn recovery_export_is_local_exclusive_and_requires_the_same_closed_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data/pending/edit-abandoned");
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("data");
    fs::write(&input, b"abandoned").unwrap();
    let mut app = app_at(&tmp);
    let out = tmp.path().join("new.txt");
    let mut args = json!({"id":app.call("recovery_list",json!({})).unwrap()[0]["id"],"dest":out});
    assert!(args["id"].is_string());
    assert!(app.call("recovery_compare", args.clone()).is_err());
    assert!(app.call("recovery_resolve", args.clone()).is_err());
    let live = File::open(&input).unwrap();
    fs2::FileExt::try_lock_exclusive(&live).unwrap();
    assert!(app.call("recovery_keep", args.clone()).is_err());
    drop(live);
    fs::write(&input, b"recovered changes").unwrap();
    assert!(app.call("recovery_export", args.clone()).is_err());
    assert!(!out.exists());
    args["id"] = app.call("recovery_list", json!({})).unwrap()[0]["id"].clone();
    let external = tmp.path().join("external");
    fs::write(&external, b"untouched").unwrap();
    symlink(&external, &out).unwrap();
    assert!(app.call("recovery_keep", args.clone()).is_err());
    assert_eq!(fs::read(&external).unwrap(), b"untouched");
    fs::remove_file(&out).unwrap();
    app.call("recovery_export", args.clone()).unwrap();
    assert_eq!(fs::read(&out).unwrap(), b"recovered changes");
    assert!(app.call("recovery_keep", args.clone()).is_err());
    assert_eq!(app.call("state", json!({})).unwrap()["pendingEdits"], 1);
    let other = tmp.path().join("copy.txt");
    args["dest"] = json!(other);
    // Inject ENOSPC after a partial write using the same temporary file
    // publisher. Neither the final name nor a stray temporary file may exist.
    let before = fs::read_dir(tmp.path()).unwrap().count();
    let result = app.write_export(&args, |output| {
        use std::io::Write;
        local(output.write_all(b"partial"))?;
        local(Err(io::Error::from_raw_os_error(libc::ENOSPC)))
    });
    assert!(result.is_err() && !other.exists());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), before);
    assert_eq!(fs::read(&input).unwrap(), b"recovered changes");
    app.call("recovery_keep", args.clone()).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"recovered changes");
    assert!(!input.exists() && app.call("recovery_list", json!({})).unwrap() == json!([]));
    let saved = app
        .root
        .join("history")
        .join(format!("recovered-{}", args["id"].as_str().unwrap()));
    assert_eq!(fs::read(saved.join("data")).unwrap(), b"recovered changes");
}

#[test]
fn recovery_does_not_follow_an_exchanged_input_or_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data/pending/edit-test");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("data");
    fs::write(&file, b"local").unwrap();
    let mut app = app_at(&tmp);
    let id = app.call("recovery_list", json!({})).unwrap()[0]["id"].clone();
    let other = tmp.path().join("sensitive");
    fs::write(&other, b"no").unwrap();
    fs::remove_file(&file).unwrap();
    symlink(&other, &file).unwrap();
    let args = json!({"id":id,"dest":tmp.path().join("copy")});
    assert!(app.call("recovery_export", args.clone()).is_err());
    assert_eq!(app.call("recovery_list", json!({})).unwrap(), json!([]));
    fs::remove_file(&file).unwrap();
    fs::rename(&other, &file).unwrap();
    let moved = tmp.path().join("moved");
    fs::rename(&dir, &moved).unwrap();
    symlink(&moved, &dir).unwrap();
    assert!(app.call("recovery_keep", args).is_err());
    assert!(!tmp.path().join("copy").exists());
    assert_eq!(fs::read(moved.join("data")).unwrap(), b"no");
}
