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

#[test]
fn demo_open_without_network() {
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
        let call = |job: Job, app: &mut App| job.execute(|a, kw| app.call(a, kw));
        b.complete(call(b.job("", json!({})), &mut app));
        assert!(!b.visible.is_empty(), "{}", b.message);
        key(&mut b, Char('/'));
        b.paste("山径");
        key(&mut b, Enter);
        let preview = key(&mut b, Enter).unwrap();
        b.complete(call(preview, &mut app));
        let preview = screen(&mut b, 100, 24);
        assert!(preview.contains("07:40"), "{preview}");
        key(&mut b, Esc);
        let cache = key(&mut b, Char('v')).unwrap();
        b.complete(call(cache, &mut app));
        assert!(b.current().is_some());
    }
    std::fs::remove_dir_all(dir).unwrap();
}
