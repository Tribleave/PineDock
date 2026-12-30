use super::*;
use crossterm::event::{KeyCode::*, KeyEvent};
use ratatui::backend::TestBackend;
use serde_json::Value;

fn screen(b: &mut Browser, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| ui::draw(f, b)).unwrap();
    let buffer = term.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| buffer[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn key(b: &mut Browser, k: KeyCode) -> Option<Job> {
    b.key(KeyEvent::new(k, KeyModifiers::NONE))
}

fn browser() -> Browser {
    let mut b = Browser::default();
    let result=b.job("",json!({})).execute(|action,_|Ok(match action {
        "state"=>json!({"demo":true,"spaces":[{"id":"first","name":"个人空间"}],"space":"first","stats":{"used":12,"limit":5000000}}),
        "list"=>json!({"entries":[
            {"name":"folder","dir":true,"path":"/folder","rev":"d"},
            {"name":"中文.txt","path":"/中文.txt","rev":"r","size":88,"mtime":1000},
            {"name":"later","path":"/later","rev":"r2","size":100}
        ]}),
        _=>panic!("unexpected action")
    }));
    b.complete(result);
    b
}

#[test]
fn saved_server_without_offline_index_opens_login_once() {
    let mut b = Browser::default();
    let job = b.job("", json!({}));
    let result = job.execute(|action, _| match action {
        "list" => Err("missing index".to_owned()),
        "state" => Ok(
            json!({"hasSaved":true, "online":false, "demo":false, "needsConnection":true,
            "last":{"host":"test.invalid","port":6690,"username":"example"}}),
        ),
        _ => panic!("unexpected action {action}"),
    });
    b.complete(result);
    assert!(matches!(b.dialog, Some(model::Dialog::Form(_))));
    assert!(!b.error);
    assert!(screen(&mut b, 105, 34).contains("test.invalid"));
    key(&mut b, Esc);
    assert!(b.dialog.is_none());
}

#[test]
fn temporary_failure_waits_for_network_without_password_form() {
    let mut b = Browser::default();
    let start = b.job("", json!({})).execute(|action, _| match action {
        "list" => Err("no index".into()),
        "state" => Ok(
            json!({"hasSaved":true,"needsConnection":true,"online":false,"demo":false,
            "remembered":true,"restoreIssue":"network","loginNotice":"Waiting"}),
        ),
        _ => panic!("unexpected {action}"),
    });
    b.complete(start);
    assert!(b.dialog.is_none() && !b.error && b.message.contains("Waiting"));
    let retry = key(&mut b, Char('r')).unwrap();
    assert_eq!(retry.action, "retry_restore");
    let job = b
        .automatic_job(std::time::Instant::now() + std::time::Duration::from_secs(3))
        .unwrap();
    assert_eq!(job.action, "check_restore");
    b.complete(job.execute(|action, _| match action {
        "list" => Ok(json!({"entries":[{"name":"test","path":"/test"}]})),
        "state" => Ok(json!({"online":true,"demo":false})),
        _ => panic!("unexpected {action}"),
    }));
    assert!(b.dialog.is_none() && b.state["online"] == true);
    assert_eq!(b.entries.len(), 1);
}

#[test]
fn hidden_login_both_secrets_are_masked() {
    let mut b = browser();
    key(&mut b, Char('c'));
    b.paste("demo.invalid");
    key(&mut b, Tab);
    key(&mut b, Tab);
    b.paste("username");
    key(&mut b, Tab);
    b.paste("never-print-this\nmore");
    for (w, h) in [(26, 9), (60, 17), (100, 32), (130, 50)] {
        let shown = screen(&mut b, w, h);
        assert!(!shown.contains("never"));
        assert!(shown.contains("••"));
    }
    key(&mut b, Enter);
    let job = key(&mut b, Enter).unwrap();
    assert_eq!(job.action, "connect");
    assert_eq!(job.kw["port"], 6690);
    assert!(job.kw.get("otp").is_none());
    assert_eq!(job.kw["password"], "never-print-this");
    b.complete(job.execute(|action, kw| {
        if action == "connection_check" {
            assert!(kw.get("password").is_none());
            return Ok(json!({}));
        }
        assert_eq!(action, "authorize");
        assert!(kw.get("otp").is_none());
        Ok(json!({"otpRequired":true}))
    }));
    b.paste("912448");
    let shown = screen(&mut b, 60, 17);
    assert!(!shown.contains("912448") && shown.contains("••"));
    let job = key(&mut b, Enter).unwrap();
    b.complete(job.execute(|action, kw| {
        assert_eq!(action, "authorize");
        assert_eq!(kw, json!({"otp":"912448"}));
        Ok(json!({"otpRequired":true,"invalidOtp":true}))
    }));
    assert!(b.error);
    assert_eq!(key(&mut b, Esc).unwrap().action, "cancel_login");
    b.complete(Err("登录未完成".into()));
    assert!(b.error);
    assert!(b.dialog.is_none());
}

#[test]
fn filter_and_clear_unicode() {
    let mut b = browser();
    key(&mut b, Char('/'));
    b.paste("中文龙");
    key(&mut b, Left);
    key(&mut b, Delete);
    key(&mut b, Enter);
    assert_eq!(b.visible, [1]);
    let preview = key(&mut b, Enter).unwrap();
    assert_eq!(preview.action, "preview");
    assert_eq!(preview.kw, json!({"path":"/中文.txt","rev":"r"}));
    key(&mut b, Esc);
    assert_eq!(b.visible.len(), 3);
}

#[test]
fn terminal_width_and_article_scroll() {
    let mut b = browser();
    for (w, h) in [
        (8, 2),
        (26, 9),
        (30, 10),
        (40, 17),
        (80, 24),
        (100, 18),
        (110, 22),
        (120, 36),
    ] {
        let text = screen(&mut b, w, h);
        assert!(text.contains("PineDock"));
        key(&mut b, Char('?'));
        key(&mut b, End);
        screen(&mut b, w, h);
        key(&mut b, Esc);
    }
    assert!(!model::clean("\x1b[2J\n\u{202e}image").contains('\x1b'));
    assert!(model::clean("\x07\n\u{202e}image").ends_with("���image"));
}

#[test]
fn keep_file_cursor_on_reorder_and_confirm_removal() {
    let mut b = browser();
    key(&mut b, Down);
    let job = key(&mut b, Char('p')).unwrap();
    let mut calls = vec![];
    let result=job.execute(|name,_|{
        calls.push(name.to_string());
        Ok(match name {
            "list"=>json!({"entries":[{"path":"/中文.txt","name":"中文.txt","rev":"r","pinned":true,"cached":true}]}),
            _=>json!({})
        })
    });
    b.complete(result);
    assert_eq!(calls, ["pin", "list", "state"]);
    assert_eq!(b.current().unwrap()["path"], "/中文.txt");
    assert!(key(&mut b, Char('e')).is_none());
    assert!(b.error);
    b.entries[0]["stale"] = Value::Bool(true);
    key(&mut b, Char('e'));
    assert!(key(&mut b, Esc).is_none());
    key(&mut b, Char('e'));
    let confirm = key(&mut b, Char('y')).unwrap();
    assert_eq!(confirm.action, "evict");
    assert_eq!(confirm.kw["rev"], "r");
}

#[test]
fn refuse_relative_export_and_invalid_limit() {
    let mut b = browser();
    key(&mut b, Down);
    key(&mut b, Char('x'));
    b.key(KeyEvent::new(Char('u'), KeyModifiers::CONTROL));
    b.paste("relative.txt");
    assert!(key(&mut b, Enter).is_none());
    assert!(b.error);
    key(&mut b, Esc);
    key(&mut b, Char('l'));
    b.key(KeyEvent::new(Char('u'), KeyModifiers::CONTROL));
    b.paste("0");
    assert!(key(&mut b, Enter).is_none());
    assert!(b.error);
}

fn with_demo(run: impl FnOnce(&mut App, &mut Browser)) {
    let dir = std::env::temp_dir().join(format!(
        "pinedock-tui-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    {
        // The screen assertions below intentionally check the Chinese UI.
        // Configure it before starting any worker, independent of host locale.
        std::fs::create_dir(dir.join("data")).unwrap();
        std::fs::write(
            dir.join("data/preferences.json"),
            serde_json::to_vec(&json!({
                "language":"zh-CN","spaces":[],"space":"","sample_v1":false,"limit":2147483648_u64
            }))
            .unwrap(),
        )
        .unwrap();
        let mut app = App::new(dir.join("data"), dir.join("mount"), true).unwrap();
        let mut b = Browser::default();
        let initial = b.job("", json!({}));
        execute(&mut app, &mut b, initial);
        assert!(!b.visible.is_empty(), "{}", b.message);
        run(&mut app, &mut b);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn execute(app: &mut App, b: &mut Browser, job: Job) -> Vec<String> {
    let mut calls = vec![];
    b.complete(job.execute(|a, kw| {
        calls.push(a.to_owned());
        app.call(a, kw)
    }));
    assert!(!b.error, "{}", b.message);
    calls
}

fn search(b: &mut Browser, query: &str) {
    key(b, Char('/'));
    b.paste(query);
    key(b, Enter);
}

#[test]
fn preview_pin_and_unpin_preserve_filtered_selection_without_relisting() {
    with_demo(|app, b| {
        search(b, "山径");
        let preview = key(b, Enter).unwrap();
        assert_eq!(execute(app, b, preview), ["preview"]);
        let shown = screen(b, 100, 24);
        assert!(shown.contains("07:40"), "{shown}");
        key(b, Esc);
        let selected = b.visible.clone();
        for action in ["unpin", "pin"] {
            let job = key(b, Char('p')).unwrap();
            assert_eq!(execute(app, b, job), [action]);
            assert_eq!(b.query, "山径");
            assert_eq!(b.visible, selected);
            assert_eq!(b.current().unwrap()["pinned"], action == "pin");
            assert_eq!(
                b.state["stats"],
                app.call("state", json!({})).unwrap()["stats"]
            );
        }
        let pins = key(b, Char('2')).unwrap();
        execute(app, b, pins);
        search(b, "山径");
        let unpin = key(b, Char('p')).unwrap();
        assert_eq!(execute(app, b, unpin), ["unpin"]);
        assert_eq!(b.query, "山径");
        assert!(b.current().is_none());
        assert!(!b.entries.is_empty());
        key(b, Esc);
        let cache = key(b, Char('3')).unwrap();
        execute(app, b, cache);
        search(b, "山径");
        assert_eq!(b.current().unwrap()["cached"], true);
        key(b, Char('e'));
        let evict = key(b, Char('y')).unwrap();
        assert_eq!(execute(app, b, evict), ["evict"]);
        assert!(b.current().is_none());
        key(b, Esc);
        assert!(b.current().is_some());
    });
}

#[test]
fn low_quota_preview_is_transient_and_unpin_reloads_after_eviction() {
    with_demo(|app, b| {
        let limit = b.job("limit", json!({"limit":1}));
        execute(app, b, limit);
        search(b, "照片索引");
        let preview = key(b, Enter).unwrap();
        assert_eq!(execute(app, b, preview), ["preview"]);
        assert_eq!(b.current().unwrap()["cached"], false);
        assert_eq!(b.query, "照片索引");
        key(b, Esc);
        let pin = key(b, Char('p')).unwrap();
        assert_eq!(execute(app, b, pin), ["pin"]);
        assert_eq!(b.current().unwrap()["pinned"], true);
        let cache = key(b, Char('3')).unwrap();
        execute(app, b, cache);
        search(b, "照片索引");
        let unpin = key(b, Char('p')).unwrap();
        assert_eq!(execute(app, b, unpin), ["unpin", "cached", "state"]);
        assert!(b.current().is_none());
        assert_eq!(b.state["stats"]["limit"], 1);
    });
}

#[test]
fn mismatched_patch_or_eviction_epoch_reloads_the_directory() {
    let item = json!({"path":"/中文.txt","name":"中文.txt","rev":"r","cached":true,"pinned":true});
    for (field, value) in [
        ("rev", json!("other")),
        ("path", json!("/other")),
        ("name", json!("other")),
        ("cached", Value::Null),
        ("refresh", json!(true)),
        ("evictionEpoch", json!(9)),
    ] {
        let mut b = browser();
        b.state["evictionEpoch"] = json!(8);
        key(&mut b, Down);
        let job = key(&mut b, Char('p')).unwrap();
        let mut result = json!({"item":item,"stats":{"used":88},"evictionEpoch":8});
        if matches!(field, "refresh" | "evictionEpoch") {
            result[field] = value;
        } else {
            result["item"][field] = value;
        }
        let mut calls = vec![];
        b.complete(job.execute(|name, kw| {
            calls.push(name.to_owned());
            Ok(match name {
                "pin" => result.take(),
                "list" => {
                    assert_eq!(kw["refresh"], false);
                    json!({"entries":[item]})
                }
                "state" => json!({"evictionEpoch":9,"stats":{"used":88}}),
                _ => unreachable!(),
            })
        }));
        assert_eq!(calls, ["pin", "list", "state"], "{field}");
        assert_eq!(b.current().unwrap(), &item);
        assert_eq!(b.state["evictionEpoch"], 9);
    }
}

#[test]
fn mounted_updates_check_epoch_and_explicit_refresh_reloads_remote() {
    let mut b = browser();
    b.state["mounted"] = json!(true);
    b.state["evictionEpoch"] = json!(2);
    key(&mut b, Down);
    let item = json!({"path":"/中文.txt","name":"中文.txt","rev":"r","cached":true,"pinned":true});
    let mut calls = vec![];
    let job = key(&mut b, Char('p')).unwrap();
    b.complete(job.execute(|name, _| {
        calls.push(name.to_owned());
        Ok(match name {
            "pin" => json!({"item":item,"stats":{"used":88},"evictionEpoch":2}),
            "state" => json!({"evictionEpoch":3,"stats":{"used":99}}),
            "list" => json!({"entries":[item]}),
            _ => unreachable!(),
        })
    }));
    assert_eq!(calls, ["pin", "state", "list", "state"]);
    assert_eq!(b.state["stats"]["used"], 99);
    let refresh = key(&mut b, Char('r')).unwrap();
    b.complete(refresh.execute(|name, kw| {
        if name == "list" {
            assert_eq!(kw["refresh"], true);
        }
        Ok(json!({}))
    }));
}

#[test]
fn evict_stale_removes_only_the_matching_revision() {
    let mut b = browser();
    let cache = key(&mut b, Char('3')).unwrap();
    b.complete(cache.execute(|name, _| {
        Ok(if name == "cached" {
            json!({"entries":[
                {"name":"same","path":"/same","rev":"new","cached":true},
                {"name":"same","path":"/same","rev":"old","cached":true,"stale":true},
                {"name":"same2","path":"/same2","rev":"next","cached":true}
            ]})
        } else {
            json!({})
        })
    }));
    search(&mut b, "same");
    key(&mut b, Down);
    key(&mut b, Char('e'));
    let job = key(&mut b, Char('y')).unwrap();
    b.complete(job.execute(|name, _| {
        assert_eq!(name, "evict");
        Ok(json!({"item":{"path":"/same","rev":"old","removed":true},"stats":{"used":42}}))
    }));
    assert_eq!(b.visible, [0, 1]);
    assert_eq!(b.current().unwrap()["rev"], "next");
    assert_eq!(b.entries[0]["rev"], "new");
}

#[test]
fn sidebar_marks_retained_untracked_bytes() {
    let mut b = browser();
    assert!(!screen(&mut b, 110, 22).replace(' ', "").contains("未登记"));
    b.state["stats"]["untracked"] = json!(2048);
    let rendered = screen(&mut b, 110, 22).replace(' ', "");
    assert!(rendered.contains("未登记2KiB已保留"), "{rendered}");
}

#[test]
fn preview_that_evicts_another_row_reloads_the_whole_listing() {
    with_demo(|app, b| {
        search(b, "照片索引");
        let size = b.current().unwrap()["size"].as_u64().unwrap();
        let used = b.state["stats"]["used"].as_u64().unwrap();
        // This file fits alone, but it needs space from the unpinned demo note.
        let limit = b.job("limit", json!({"limit":used+size-1}));
        execute(app, b, limit);
        let note = |b: &Browser| {
            b.entries
                .iter()
                .find(|e| e["name"] == "林间声音笔记.txt")
                .unwrap()["cached"]
                .as_bool()
                .unwrap()
        };
        assert!(note(b));
        let preview = key(b, Enter).unwrap();
        assert_eq!(execute(app, b, preview), ["preview", "list", "state"]);
        assert_eq!(b.current().unwrap()["cached"], true);
        assert_eq!(b.query, "照片索引");
        assert!(!note(b));
    });
}

#[test]
fn failed_listing_cannot_mark_old_rows_current_at_a_new_epoch() {
    let mut b = browser();
    key(&mut b, Down);
    let item = json!({"path":"/中文.txt","name":"中文.txt","rev":"r","cached":true,"pinned":true});
    let result = json!({"item":item,"evictionEpoch":9,"stats":{"used":88}});
    for failed in [true, false] {
        let mut calls = vec![];
        let job = key(&mut b, Char('p')).unwrap();
        b.complete(job.execute(|action, _| {
            calls.push(action.to_owned());
            match action {
                "pin" => Ok(result.clone()),
                "list" if failed => Err("临时目录错误".into()),
                "list" => Ok(json!({"entries":[item]})),
                "state" => Ok(json!({"evictionEpoch":9,"stats":{"used":88}})),
                _ => unreachable!(),
            }
        }));
        assert_eq!(calls, ["pin", "list", "state"]);
        assert_eq!(b.error, failed);
    }
    assert_eq!(b.current().unwrap(), &item);
}

fn writable_browser() -> Browser {
    let mut b = browser();
    b.state["demo"] = json!(false);
    b.state["online"] = json!(true);
    b.state["writable"] = json!(true);
    b
}

fn review(b: &mut Browser, sync: bool, conflict_only: bool) {
    let action = if sync { "sync_plan" } else { "upload_plan" };
    key(b, Char(if sync { 'y' } else { 'u' }));
    b.paste("/临时 文件");
    let request = key(b, Enter).unwrap();
    let mut calls = vec![];
    let mut items = vec![];
    if !conflict_only {
        items.push(json!({"path":"new.txt","action":"upload","reason":"仅本机存在"}));
    }
    if sync || conflict_only {
        items.push(json!({"path":"same.txt","action":"conflict","reason":"两端不一致\u{1b}[2J"}));
    }
    b.complete(request.execute(|name,kw|{
        calls.push(name.to_owned());
        assert_eq!(kw,json!({"path":"/","local":"/临时 文件"}));
        Ok(json!({"id":"example-id","path":"/","local":"/临时 文件",
            "upload":u8::from(!conflict_only),"download":0,"conflicts":u8::from(sync||conflict_only),
            "unchanged":0,"items":items}))
    }));
    assert_eq!(calls, [action]);
    assert!(!b.error, "{}", b.message);
}

fn apply(b: &mut Browser, automatic: bool) {
    if automatic {
        assert!(key(b, Char('t')).is_none());
        assert!(matches!(b.dialog, Some(model::Dialog::Confirm(..))));
    }
    let apply = key(b, Char('y')).unwrap();
    assert_eq!(apply.action, "sync_apply");
    assert_eq!(apply.kw, json!({"id":"example-id","auto":automatic}));
    let mut state = b.state.clone();
    if automatic {
        state["sync"] = json!({"local":"/临时 文件","path":"/","id":"task-a"});
        state["tasks"] = json!([{"local":"/临时 文件","path":"/一个目录","id":"task-a","active":true,"watching":true,"incremental":true,"revision":1,"error":"","conflicts":0,"issues":[]}]);
    }
    let mut calls = vec![];
    b.complete(apply.execute(|name, kw| {
        calls.push(name.to_owned());
        Ok(match name {
            "sync_apply" => {
                json!({"uploaded":1,"downloaded":0,"conflicts":0,"issues":[],"auto":automatic})
            }
            "list" => {
                assert_eq!(kw["refresh"], true);
                json!({"entries":[]})
            }
            "state" => state.clone(),
            _ => unreachable!(),
        })
    }));
    assert_eq!(calls, ["sync_apply", "list", "state"]);
    assert!(!b.error, "{}", b.message);
}

#[test]
fn transfer_keys_enforce_writable_context_and_retain_cache_clear() {
    with_demo(|_, b| {
        for code in ['u', 'y'] {
            assert!(key(b, Char(code)).is_none());
            assert!(b.dialog.is_none() && b.error);
        }
        key(b, Char('U'));
        assert_eq!(key(b, Char('y')).unwrap().action, "release");
    });
    let mut b = writable_browser();
    b.view = model::View::Cached;
    key(&mut b, Char('u'));
    assert!(b.error && b.dialog.is_none());
    b.view = model::View::Files;
    key(&mut b, Char('y'));
    b.paste("relative/path");
    assert!(key(&mut b, Enter).is_none());
    assert!(b.error && b.dialog.is_some());
}

#[test]
fn review_defaults_to_no_writes_and_renders_conflicts() {
    let mut b = writable_browser();
    review(&mut b, true, false);
    for (w, h) in [(26, 9), (54, 16), (115, 38)] {
        let shown = screen(&mut b, w, h);
        assert!(!shown.contains('\u{1b}'));
        if w > 100 {
            assert!(shown.contains("same.txt"));
            assert!(shown.find("same.txt") < shown.find("new.txt"));
            assert!(shown.replace(' ', "").contains("不传播删除"));
        }
    }
    assert!(key(&mut b, Enter).is_none());
    assert!(key(&mut b, Esc).is_none());
    assert!(b.dialog.is_none());
    review(&mut b, true, false);
    apply(&mut b, false);
    assert!(!b.automatic());
    review(&mut b, false, true);
    assert!(key(&mut b, Char('y')).is_none());
    key(&mut b, Esc);
    review(&mut b, false, false);
    assert!(key(&mut b, Char('t')).is_none());
    apply(&mut b, false);
}

#[test]
fn automatic_sync_requires_confirmation_and_status_reads_are_idle_only() {
    use std::time::Instant;
    let mut b = writable_browser();
    review(&mut b, true, false);
    key(&mut b, Char('t'));
    key(&mut b, Esc);
    assert!(!b.automatic());
    review(&mut b, true, false);
    apply(&mut b, true);
    let now = Instant::now();
    let due = now + Duration::from_secs(5);
    assert!(b.automatic_job(now + Duration::from_secs(3)).is_none());
    key(&mut b, Char('y'));
    assert!(!b.error && b.dialog.is_some());
    assert!(b.automatic_job(due).is_none());
    key(&mut b, Esc);
    key(&mut b, Char('u'));
    assert!(b.dialog.is_some());
    assert!(b.automatic_job(due).is_none());
    key(&mut b, Esc);
    b.busy = Some("请求");
    assert!(b.automatic_job(due).is_none());
    b.busy = None;
    let poll = b.automatic_job(due).unwrap();
    assert_eq!(poll.action, "sync_status");
    assert!(b.automatic_job(due).is_none());
    let tasks = b.state["tasks"].clone();
    b.message = "上次操作".into();
    b.complete(poll.execute(|name, kw| {
        assert_eq!(name, "sync_status");
        assert_eq!(kw, json!({}));
        Ok(json!({"tasks":tasks,"background":false}))
    }));
    assert_eq!(b.message, "上次操作");
    assert!(b.automatic());
    let stop = key(&mut b, Char('Y')).unwrap();
    assert_eq!(stop.action, "sync_stop");
    assert_eq!(stop.kw, json!({}));
    b.complete(stop.execute(|name, _| {
        Ok(match name {
            "sync_stop" => json!({}),
            "state" => json!({"sync":null,"tasks":[]}),
            _ => unreachable!(),
        })
    }));
    assert!(!b.automatic());
    assert!(b.automatic_job(due + Duration::from_secs(900)).is_none());
}

#[test]
fn failed_task_reports_partial_changes_without_stopping_other_tasks() {
    let mut b = writable_browser();
    review(&mut b, true, false);
    apply(&mut b, true);
    let mut state = b.state.clone();
    state["tasks"][0]["active"] = json!(false);
    state["tasks"][0]["error"] = json!("传输中断");
    state["tasks"][0]["revision"] = json!(2);
    state["tasks"].as_array_mut().unwrap().push(json!({"local":"/本机二","path":"/远端二","id":"task-b","active":true,"revision":9,"conflicts":1,"issues":["foo.txt · 同名冲突\u{1b}[2J"]}));
    state["background"] = json!(true);
    let due = std::time::Instant::now() + Duration::from_secs(5);
    let poll = b.automatic_job(due).unwrap();
    b.complete(poll.execute(|name, kw| match name {
        "sync_status" | "state" => Ok(state.clone()),
        "list" => {
            assert_eq!(kw["refresh"], true);
            Ok(json!({"entries":[{"name":"partial"}]}))
        }
        _ => unreachable!(),
    }));
    assert!(b.error && b.message.contains("已停止"));
    assert_eq!(b.current().unwrap()["name"], "partial");
    assert!(b.automatic());
    key(&mut b, Char('t'));
    assert!(
        screen(&mut b, 112, 32)
            .replace(' ', "")
            .contains("传输中断")
    );
    key(&mut b, Right);
    for (w, h) in [(26, 9), (88, 21), (124, 46)] {
        let shown = screen(&mut b, w, h);
        assert!(!shown.contains('\u{1b}'));
        if w > 60 {
            assert!(shown.contains("foo.txt"));
            assert!(shown.replace(' ', "").contains("后台"));
        }
    }
    key(&mut b, Char('x'));
    let stop = key(&mut b, Char('y')).unwrap();
    assert_eq!(stop.action, "sync_stop");
    assert_eq!(stop.kw, json!({"id":"task-b"}));
}

#[test]
fn stop_during_status_read_waits_for_inflight_request() {
    let mut b = writable_browser();
    review(&mut b, true, false);
    apply(&mut b, true);
    let due = std::time::Instant::now() + Duration::from_secs(5);
    let poll = b.automatic_job(due).unwrap();
    b.busy = Some(poll.label());
    b.stop_after_current();
    assert!(b.automatic_job(due).is_none());
    let mut tasks = b.state["tasks"].clone();
    tasks[0]["revision"] = json!(2);
    tasks[0]["conflicts"] = json!(1);
    b.complete(poll.execute(|name, _| {
        assert_eq!(name, "sync_status");
        Ok(json!({"tasks":tasks,"background":false}))
    }));
    assert!(b.dialog.is_none());
    assert!(b.message.contains("查看详情"));
    let stop = b.automatic_job(due).unwrap();
    assert_eq!(stop.action, "sync_stop");
}

#[test]
fn malformed_or_wrong_target_plans_never_show_approval() {
    let mut b = writable_browser();
    for value in [
        json!({}),
        json!({"id":"bad","path":"/different","local":"/sample","items":[],"upload":1,"download":0,"unchanged":0,"conflicts":0}),
    ] {
        key(&mut b, Char('u'));
        b.paste("/sample");
        let request = key(&mut b, Enter).unwrap();
        b.complete(request.execute(|name, _| {
            assert_eq!(name, "upload_plan");
            Ok(value.clone())
        }));
        assert!(b.error);
        assert!(b.dialog.is_none());
    }
}

#[test]
fn failed_space_switch_checks_whether_core_stopped_tasks() {
    use std::time::Instant;
    let mut b = writable_browser();
    review(&mut b, true, false);
    apply(&mut b, true);
    b.path = "/original".into();
    let job = b.job("space", json!({"id":"other"}));
    b.complete(job.execute(|a, _| match a {
        "space" => Err("空间不可用".into()),
        "state" => Ok(json!({"online":true,"writable":true,"sync":null})),
        _ => unreachable!(),
    }));
    assert!(b.error);
    assert_eq!(b.path, "/original");
    assert!(!b.automatic());
    assert!(
        b.automatic_job(Instant::now() + Duration::from_secs(301))
            .is_none()
    );
}

#[test]
fn review_task_shows_recovery_name_and_sends_only_the_selected_index() {
    let mut b = writable_browser();
    b.state["tasks"] = json!([{"local":"/tmp/in","path":"/trips","id":"travel","active":true,
        "watching":true,"incremental":true,"revision":4,"conflicts":2,"issues":["a","b"]}]);
    key(&mut b, Char('t'));
    let query = key(&mut b, Char('r')).unwrap();
    assert_eq!(query.action, "sync_review");
    let moves = json!([
        {"path":"a","to":"new-a","action":"rename_local","count":1,"directory":false},
        {"path":"b","to":".pinedock-recycle-abc-b","action":"recycle_remote","count":9,"directory":true}
    ]);
    b.complete(query.execute(|op,kw|{
        assert_eq!(op,"sync_review");
        assert_eq!(kw,json!({"id":"travel"}));
        Ok(json!({"task":"travel","local":"/tmp/in","path":"/trips","id":"preview",
            "items":[],"reviews":moves,"reviewCount":2,"conflicts":2,"upload":0,"download":0,"unchanged":4}))
    }));
    for (w, h) in [(26, 9), (60, 22), (120, 42)] {
        let output = screen(&mut b, w, h);
        if w > 50 {
            assert!(output.contains("new-a"));
        }
    }
    assert!(key(&mut b, Right).is_none());
    assert!(screen(&mut b, 114, 38).contains(".pinedock-recycle-abc-b"));
    key(&mut b, Char(' '));
    assert!(screen(&mut b, 114, 38).contains("[x]"));
    assert!(key(&mut b, Char('y')).is_none());
    assert!(
        screen(&mut b, 112, 32)
            .replace(' ', "")
            .contains("回收NAS原件")
    );
    let apply = key(&mut b, Char('y')).unwrap();
    assert_eq!(apply.action, "sync_apply");
    assert_eq!(apply.kw, json!({"id":"preview","auto":true,"reviews":[1]}));
    let state = b.state.clone();
    b.complete(apply.execute(|op, _| {
        Ok(match op {
            "sync_apply" => json!({"moved":[moves[1]],"conflicts":1,"uploaded":0,"downloaded":0,
            "savedBytes":1048576,"issues":["a"],"auto":true}),
            "state" => state.clone(),
            "list" => json!({"entries":[]}),
            _ => panic!("Unexpected command"),
        })
    }));
    let output = screen(&mut b, 120, 42);
    assert!(output.contains(".pinedock-recycle-abc-b"));
    assert!(output.replace(' ', "").contains("回收项"));
    assert!(output.contains("MiB"));
}

#[test]
fn wrong_task_or_unrecognized_move_cannot_be_approved_in_terminal() {
    for (id, action) in [("other", "rename_local"), ("right", "unknown")] {
        let mut b = writable_browser();
        b.state["tasks"] = json!([{"id":"right","path":"/docs","local":"/tmp/in","active":true}]);
        key(&mut b, Char('t'));
        let q = key(&mut b, Char('r')).unwrap();
        let output=q.execute(|_,_|Ok(json!({"task":id,"id":"test","path":"/docs","local":"/tmp/in","unchanged":0,
          "items":[],"conflicts":1,"upload":0,"download":0,"reviews":[{"path":"a","to":"b","count":1,"directory":false,"action":action}]})));
        assert!(output.is_err());
    }
}

#[test]
fn notification_preferences_can_be_tested_without_saving_or_accessing_the_nas() {
    let mut b = browser();
    b.state["notifications"] = json!({"alerts":true,"summary":false,"updates":false});
    assert!(
        screen(&mut b, 110, 27)
            .replace(' ', "")
            .contains("n通知与更新")
    );
    key(&mut b, Char('n'));
    for (w, h) in [(26, 9), (42, 14), (90, 38)] {
        assert!(screen(&mut b, w, h).replace(' ', "").contains("通知与更新"));
    }
    key(&mut b, Char('3'));
    key(&mut b, Esc);
    assert_eq!(b.state["notifications"]["updates"], false);
    key(&mut b, Char('n'));
    key(&mut b, Char('2'));
    let test = key(&mut b, Char('t')).unwrap();
    assert_eq!(test.action, "notification_test");
    let previous = b.state.clone();
    b.complete(test.execute(|a, _| match a {
        "notification_test" => Ok(json!({})),
        "state" => Ok(previous.clone()),
        _ => panic!("unexpected {a}"),
    }));
    assert!(b.dialog.is_some());
    let check = key(&mut b, Char('u')).unwrap();
    assert_eq!(check.action, "check_update");
    assert_eq!(check.kw, json!({}));
    let save = key(&mut b, Enter).unwrap();
    assert_eq!(save.action, "notification_settings");
    assert_eq!(
        save.kw,
        json!({"alerts":true,"summary":true,"updates":false})
    );
}

#[test]
fn configured_sync_uses_saved_scope_and_current_task_without_picker() {
    let mut b = writable_browser();
    b.state["hasSaved"] = json!(true);
    b.state["perFolder"] = json!(true);
    b.state["links"] = json!([
        {"space":"first","path":"/","name":"Cloud","mode":"mount"},
        {"space":"first","path":"/folder","name":"Team","mode":"sync"}
    ]);
    b.state["locations"] = json!([
        {"index":0,"local":"/local/Cloud","mounted":true},
        {"index":1,"local":"/local/Team","mounted":false}
    ]);
    b.path = "/folder/nested".into();
    let job = key(&mut b, Char('y')).unwrap();
    assert_eq!(job.action, "sync_prepare");
    assert_eq!(job.kw, json!({"folder":1}));
    b.complete(job.execute(|_, _| Ok(json!({"scan":"ticket"}))));
    let progress = b
        .automatic_job(std::time::Instant::now() + std::time::Duration::from_secs(2))
        .unwrap();
    assert_eq!(progress.action, "sync_progress");
    let result=progress.execute(|a,_| match a {
        "state"=>Ok(b.state.clone()),
        "sync_progress"=>Ok(json!({"scan":"ticket","plan":{"id":"plan","space":"other","path":"/folder","local":"/local/Team","items":[],"conflicts":0,"upload":0,"download":0,"unchanged":0}})),
        _=>panic!()
    });
    assert!(result.is_err());
    b.state["tasks"] =
        json!([{"space":"first","path":"/folder","local":"/local/Team","id":"saved"}]);
    let review = key(&mut b, Char('y')).unwrap();
    assert_eq!(review.action, "sync_prepare_review");
    assert_eq!(review.kw, json!({"id":"saved"}));
    b.complete(review.execute(|_, _| Ok(json!({"scan":"second"}))));
    assert!(b.scan_label().is_some());
    let stop = key(&mut b, Esc).unwrap();
    assert_eq!(stop.action, "sync_cancel");
    assert_eq!(stop.kw, json!({"scan":"second"}));
    b.complete(stop.execute(|_, _| Ok(json!({"cancelled":true}))));
    assert!(b.scan_label().is_none());
    key(&mut b, Char('M'));
    for (w, h) in [(26, 9), (40, 12), (82, 24), (120, 36)] {
        assert!(screen(&mut b, w, h).contains("Team"));
    }
    key(&mut b, Up);
    let job = key(&mut b, Char('m')).unwrap();
    assert_eq!(job.action, "unmount");
    assert_eq!(job.kw, json!({"folder":0}));
}

#[test]
fn terminal_consumes_a_directory_hint_once_and_preserves_filter() {
    let mut b = writable_browser();
    b.state["perFolder"] = json!(true);
    let result = b
        .job("channels", json!({"channels":5}))
        .execute(|a, _| match a {
            "state" => Ok(b.state.clone()),
            "channels" => Ok(json!({})),
            _ => panic!(),
        });
    b.complete(result);
    key(&mut b, Char('/'));
    b.paste("new");
    key(&mut b, Enter);
    let now = Instant::now() + Duration::from_secs(3);
    let hint = json!({"space":"first","revision":2,"watching":true});
    let job = b.automatic_job(now).unwrap();
    let reply = job.execute(|a, kw| match a {
        "folder_changes" => Ok(hint.clone()),
        "list" => {
            assert_eq!(kw["refresh"], true);
            Ok(json!({"entries":[{"name":"new","path":"/new","rev":"1"}]}))
        }
        "state" => Ok(b.state.clone()),
        _ => panic!(),
    });
    b.complete(reply);
    assert_eq!(b.query, "new");
    assert_eq!(b.current().unwrap()["path"], "/new");
    let next = b.automatic_job(now + Duration::from_secs(3)).unwrap();
    b.complete(next.execute(|a, _| {
        assert_eq!(a, "folder_changes");
        Ok(hint.clone())
    }));
    assert_eq!(b.current().unwrap()["path"], "/new");
}

#[test]
fn browse_first_uses_only_selected_spaces_and_starts_no_mounts() {
    let mut b = browser();
    b.dialog = Some(model::Dialog::Enroll {
        spaces: vec![
            json!({"id":"9","personal":true,"selected":true,"writable":true}),
            json!({"id":"10","name":"Studio","selected":false,"writable":true}),
        ],
        index: 0,
        saved: Vec::new(),
    });
    let job = key(&mut b, Char('b')).unwrap();
    assert_eq!(job.action, "choose_spaces");
    assert_eq!(job.kw["readOnly"], true);
    assert_eq!(job.kw["ids"], json!(["9"]));
    assert_eq!(
        job.kw["folders"],
        json!([{"space":"9","name":"Personal","mode":"browse","path":"/"}])
    );
}

#[test]
fn recovery_verifies_the_selected_draft_and_never_relists_the_remote_folder() {
    let mut b = browser();
    let state = b.state.clone();
    let list = key(&mut b, Char('D')).unwrap();
    b.complete(list.execute(|action, _| match action {
        "state" => Ok(state.clone()),
        "recovery_list" => Ok(json!([
            {"id":"a", "space":"first", "path":"/a.txt", "comparable":false},
            {"id":"b", "space":"first", "path":"/other.txt", "comparable":true}
        ])),
        _ => panic!("unexpected {action}"),
    }));
    assert!(screen(&mut b, 105, 34).contains("/a.txt"));
    assert!(key(&mut b, Char('v')).is_none());
    key(&mut b, Down);
    for k in ['b', 'x'] {
        key(&mut b, Char(k));
        assert!(screen(&mut b, 105, 34).contains("~/other.txt"));
        key(&mut b, Esc);
        assert!(screen(&mut b, 105, 34).contains("/other.txt"));
    }
    for result in ["different", "same", "stale", "same"] {
        let job = key(&mut b, Char('v')).unwrap();
        b.complete(job.execute(|action, kw| match action {
            "state" => Ok(state.clone()),
            "recovery_compare" => {
                assert_eq!(kw, json!({"id":"b"}));
                if result == "stale" {
                    Err("lost connection".into())
                } else {
                    Ok(json!({"result":result}))
                }
            }
            _ => panic!("unexpected {action}"),
        }));
        if result != "same" {
            assert!(key(&mut b, Char('a')).is_none());
        }
    }
    let job = key(&mut b, Char('a')).unwrap();
    b.complete(job.execute(|action, kw| match action {
        "state" => Ok(state.clone()),
        "recovery_resolve" => {
            assert_eq!(kw, json!({"id":"b"}));
            Ok(json!({"resumed":true}))
        }
        "recovery_list" => Ok(json!([])),
        _ => panic!("unexpected {action}"),
    }));
    assert!(b.dialog.is_none());
    assert!(b.recovery.is_empty());
}
