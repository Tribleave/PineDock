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
fn hidden_login_both_secrets_are_masked() {
    let mut b = browser();
    key(&mut b, Char('c'));
    b.paste("demo.invalid");
    key(&mut b, Tab);
    key(&mut b, Tab);
    b.paste("username");
    key(&mut b, Tab);
    b.paste("never-print-this\nmore");
    key(&mut b, Tab);
    b.paste("912448");
    for (w, h) in [(26, 9), (60, 17), (100, 32), (130, 50)] {
        let shown = screen(&mut b, w, h);
        assert!(!shown.contains("never"));
        assert!(!shown.contains("912448"));
        assert!(shown.contains("••"));
    }
    key(&mut b, Enter);
    let job = key(&mut b, Enter).unwrap();
    assert_eq!(job.action, "connect");
    assert_eq!(job.kw["port"], 6690);
    assert_eq!(job.kw["otp"], "912448");
    assert_eq!(job.kw["password"], "never-print-this");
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
