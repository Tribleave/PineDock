use crate::model::{Browser, Dialog, Purpose, View, bytes, clean, num, rows, text, yes};
use chrono::{DateTime, Local};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const BASE: Color = Color::Rgb(12, 21, 35);
const PANEL: Color = Color::Rgb(18, 32, 50);
const RULE: Color = Color::Rgb(44, 66, 87);
const ACTIVE: Color = Color::Rgb(30, 66, 83);
const MINT: Color = Color::Rgb(108, 232, 200);
const SKY: Color = Color::Rgb(136, 201, 253);
const INK: Color = Color::Rgb(229, 239, 250);
const DIM: Color = Color::Rgb(152, 176, 200);
const AMBER: Color = Color::Rgb(255, 203, 128);

fn fg(c: Color) -> Style {
    Style::default().fg(c)
}
fn strong(c: Color) -> Style {
    fg(c).add_modifier(Modifier::BOLD)
}
fn label(s: &str, c: Color) -> Span<'static> {
    Span::styled(s.to_owned(), fg(c))
}
fn badge(s: &str, c: Color) -> Span<'static> {
    Span::styled(s.to_owned(), strong(BASE).bg(c))
}
fn hint(key: &str, name: &str) -> Vec<Span<'static>> {
    vec![
        Span::styled(format!(" {key} "), strong(MINT)),
        label(&format!("{name}  "), INK),
    ]
}

fn take_width(s: &str, width: usize, tail: bool) -> String {
    let mut used = 0;
    let fits = |c: &char| {
        used += c.width().unwrap_or(0);
        used <= width
    };
    if tail {
        s.chars()
            .rev()
            .take_while(fits)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    } else {
        s.chars().take_while(fits).collect()
    }
}
fn fit(s: &str, width: u16, tail: bool) -> String {
    if width == 0 {
        return String::new();
    }
    let width = width as usize;
    if s.width() <= width {
        return s.to_owned();
    }
    let part = take_width(s, width - 1, tail);
    if tail {
        format!("…{part}")
    } else {
        format!("{part}…")
    }
}

fn paint(f: &mut Frame, r: Rect, c: Color) {
    f.render_widget(Block::default().bg(c), r);
}
fn put(f: &mut Frame, x: u16, y: u16, w: u16, s: &str, style: Style) {
    if w > 0 {
        f.render_widget(
            Paragraph::new(fit(s, w, false)).style(style),
            Rect::new(x, y, w, 1),
        );
    }
}
fn line(f: &mut Frame, x: u16, y: u16, w: u16, spans: Vec<Span<'static>>) {
    f.render_widget(Paragraph::new(Line::from(spans)), Rect::new(x, y, w, 1));
}
fn date(v: &serde_json::Value) -> String {
    v.as_i64()
        .and_then(|t| DateTime::from_timestamp(t, 0))
        .map(|d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "—".into())
}

pub fn too_small(area: Rect) -> bool {
    area.width < 26 || area.height < 9
}

pub fn draw(f: &mut Frame, b: &mut Browser) {
    let area = f.area();
    let (w, h) = (area.width, area.height);
    paint(f, area, BASE);
    if too_small(area) {
        f.render_widget(
            Paragraph::new("PineDock\n请放大窗口\nEsc 返回  q 退出").style(strong(MINT)),
            area,
        );
        return;
    }
    let (mode, color) = if b.state.is_null() {
        ("启动", SKY)
    } else if yes(&b.state["demo"]) {
        ("演示", SKY)
    } else if yes(&b.state["online"]) {
        ("在线", MINT)
    } else {
        ("离线", AMBER)
    };
    let title_height = if h >= 18 { 3 } else { 1 };
    let y = title_height / 2;
    paint(f, Rect::new(0, 0, w, title_height), PANEL);
    let mut title = vec![
        Span::styled("  ▲ ", strong(MINT)),
        Span::styled("PineDock  ", strong(INK)),
        badge(&format!(" {mode} "), color),
    ];
    let background = yes(&b.state["background"]);
    if background && w >= 48 {
        title.push(label(" 后台", SKY));
    }
    if w >= 60 && !b.state.is_null() {
        title.push(label("   ", DIM));
        let spaces = rows(&b.state["spaces"]);
        let space = spaces
            .iter()
            .find(|s| s["id"] == b.state["space"])
            .map(|s| text(&s["name"]))
            .unwrap_or("");
        let profile = if yes(&b.state["demo"]) {
            clean(space)
        } else {
            format!("{}  /  {}", clean(text(&b.state["profile"])), clean(space))
        };
        title.push(label(
            &fit(&profile, w - if background { 51 } else { 46 }, false),
            DIM,
        ));
    }
    line(f, 0, y, w, title);
    if w >= 48 {
        let mounted = yes(&b.state["mounted"]);
        let tasks = rows(&b.state["tasks"]);
        let needs_check = tasks
            .iter()
            .any(|t| !yes(&t["active"]) || num(&t["conflicts"]) > 0);
        let hint = if needs_check {
            "t 同步任务需检查".into()
        } else if !tasks.is_empty() {
            format!("t 同步任务  {}", tasks.len())
        } else if mounted {
            "● 已挂载   m 卸载".into()
        } else {
            "m 只读挂载".into()
        };
        put(
            f,
            w - 19,
            y,
            18,
            &hint,
            fg(if needs_check {
                AMBER
            } else if mounted || b.automatic() {
                MINT
            } else {
                DIM
            }),
        );
    }
    let top = title_height;
    let bottom = h - 2;
    let sidebar = w >= 104 && h >= 21;
    let mut x = 2;
    let mut first = top;
    if sidebar {
        draw_sidebar(f, b, top, bottom);
        x = 29;
        first += 1;
    } else {
        let mut tabs = vec![];
        for (v, k, name) in [
            (View::Files, "1", "文件"),
            (View::Pins, "2", "固定"),
            (View::Cached, "3", "缓存"),
        ] {
            let s = format!(" {k} {name} ");
            tabs.push(if b.view == v {
                badge(&s, MINT)
            } else {
                label(&s, DIM)
            });
        }
        line(f, 1, first, w - 2, tabs);
        if w >= 54 {
            let stats = &b.state["stats"];
            let usage = format!(
                "{} / {}",
                bytes(num(&stats["used"])),
                bytes(num(&stats["limit"]))
            );
            put(
                f,
                w - 2 - usage.len() as u16,
                first,
                usage.len() as u16,
                &usage,
                fg(DIM),
            );
        }
        first += if h >= 18 { 2 } else { 1 };
    }

    let wide = h >= 17;
    let last = bottom - if wide { 2 } else { 0 };
    let width = w - x - 2;
    let heading = match b.view {
        View::Files => {
            if b.path == "/" {
                "全部文件".into()
            } else {
                clean(&b.path)
            }
        }
        View::Cached => "本机缓存".into(),
        View::Pins => "已固定".into(),
    };
    let count = format!(
        "{} / {}",
        if b.visible.is_empty() {
            0
        } else {
            b.selected + 1
        },
        b.visible.len()
    );
    let head_width = width.saturating_sub(count.len() as u16 + 2);
    let title = if b.query.is_empty() {
        heading
    } else {
        format!("{}    /  {}", heading, clean(&b.query))
    };
    put(
        f,
        x,
        first,
        head_width,
        &fit(&title, head_width, true),
        strong(INK),
    );
    put(
        f,
        x + width - count.len() as u16,
        first,
        count.len() as u16,
        &count,
        fg(MINT),
    );
    let status_x = width - 8;
    let dates = width >= 71;
    let sizes = width >= 44;
    let date_x = if dates { status_x - 20 } else { status_x };
    let size_x = if sizes { date_x - 13 } else { date_x };
    let mut list_y = first + 1;
    if h >= 12 {
        if wide {
            list_y += 1;
        }
        paint(f, Rect::new(x, list_y, width, 1), PANEL);
        put(f, x + 4, list_y, size_x - 4, "名称", fg(DIM));
        if sizes {
            put(f, x + size_x, list_y, 12, "大小", fg(DIM));
        }
        if dates {
            put(f, x + date_x, list_y, 18, "修改时间", fg(DIM));
        }
        put(f, x + status_x, list_y, 8, "状态", fg(DIM));
        list_y += 1;
    }
    b.page = usize::from(last.saturating_sub(list_y)).max(1);
    b.top = b
        .top
        .min(b.selected)
        .max((b.selected + 1).saturating_sub(b.page))
        .min(b.visible.len().saturating_sub(b.page));
    if b.visible.is_empty() && b.busy.is_none() {
        let msg = if !b.query.is_empty() {
            "无匹配项  Esc 清除筛选"
        } else if b.view == View::Pins {
            "暂无固定文件  按 1 返回，选择文件后按 p 固定"
        } else {
            "暂无内容"
        };
        put(f, x, list_y + (last - list_y) / 2, width, msg, fg(DIM));
    }
    for (i, &index) in b.visible.iter().skip(b.top).take(b.page).enumerate() {
        let e = &b.entries[index];
        let current = i + b.top == b.selected;
        let y = list_y + i as u16;
        let dir = yes(&e["dir"]);
        let cached = yes(&e["cached"]);
        let status = if dir {
            ("目录", SKY)
        } else if yes(&e["stale"]) {
            ("旧版", AMBER)
        } else if yes(&e["pinned"]) {
            if cached {
                ("已固定", MINT)
            } else {
                ("需修复", AMBER)
            }
        } else if cached {
            ("已缓存", SKY)
        } else if yes(&b.state["online"]) {
            ("云端", DIM)
        } else {
            ("未缓存", DIM)
        };
        if current {
            paint(f, Rect::new(x, y, width, 1), ACTIVE);
            put(f, x, y, 1, "▌", strong(MINT));
        }
        let color = if dir { SKY } else { INK };
        let name = clean(text(if b.view == View::Files {
            &e["name"]
        } else {
            &e["path"]
        }));
        put(f, x + 2, y, 2, if dir { "▸" } else { "·" }, fg(color));
        put(
            f,
            x + 4,
            y,
            size_x - 5,
            &fit(&name, size_x - 5, b.view != View::Files),
            if current { strong(color) } else { fg(color) },
        );
        if sizes && !dir {
            put(
                f,
                x + size_x,
                y,
                12,
                &bytes(num(&e["size"])),
                fg(if current { INK } else { DIM }),
            );
        }
        if dates {
            put(f, x + date_x, y, 18, &date(&e["mtime"]), fg(DIM));
        }
        put(f, x + status_x, y, 8, status.0, fg(status.1));
    }
    if wide {
        put(f, x, last, width, &"─".repeat(width.into()), fg(RULE));
        if let Some(e) = b.current() {
            let mut detail = clean(text(&e["path"]));
            if yes(&e["stale"]) {
                detail = format!(
                    "旧版  {}  ·  {}",
                    fit(&clean(text(&e["version"])), 15, false),
                    detail
                );
            }
            if !sizes && !yes(&e["dir"]) {
                detail.push_str(&format!("  ·  {}", bytes(num(&e["size"]))));
            }
            put(f, x, last + 1, width, &fit(&detail, width, true), fg(DIM));
        }
    }
    if let Some(busy) = b.busy {
        let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        put(
            f,
            x,
            bottom,
            width,
            &format!("{}  {busy}…", spinner[b.tick % spinner.len()]),
            strong(MINT),
        );
    } else if !b.message.is_empty() {
        put(
            f,
            x,
            bottom,
            width,
            &b.message,
            fg(if b.error { AMBER } else { MINT }),
        );
    }
    paint(f, Rect::new(0, h - 1, w, 1), PANEL);
    let mut shortcuts = vec![];
    let mut remaining = w.saturating_sub(17) as usize;
    for (key, name) in [
        ("↵", "打开"),
        ("c", "登录"),
        ("/", "筛选"),
        ("u", "上传"),
        ("y", "同步"),
        ("t", "任务"),
        ("p", "固定"),
        ("x", "另存"),
        ("r", "刷新"),
        ("s", "空间"),
        ("a", "活动"),
        ("l", "上限"),
    ] {
        if matches!(key, "u" | "y") && (!b.writable() || b.view != View::Files)
            || key == "t" && rows(&b.state["tasks"]).is_empty()
        {
            continue;
        }
        let size = key.width() + name.width() + 4;
        if remaining < size {
            break;
        }
        shortcuts.extend(hint(key, name));
        remaining -= size;
    }
    line(f, 1, h - 1, w - 2, shortcuts);
    line(
        f,
        w - 17,
        h - 1,
        17,
        [hint("?", "帮助"), hint("q", "退出")].concat(),
    );
    if b.dialog.is_some() {
        dialog(f, b);
    }
}

fn draw_sidebar(f: &mut Frame, b: &Browser, top: u16, bottom: u16) {
    paint(f, Rect::new(0, top, 26, bottom + 1 - top), PANEL);
    put(f, 3, top + 1, 20, "文件库", strong(DIM));
    for (i, (v, k, name)) in [
        (View::Files, "1", "全部文件"),
        (View::Pins, "2", "已固定"),
        (View::Cached, "3", "本机缓存"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = top + 3 + i as u16;
        if v == b.view {
            paint(f, Rect::new(1, y, 24, 1), ACTIVE);
        }
        line(
            f,
            3,
            y,
            21,
            vec![
                label(&format!("{k}   "), MINT),
                Span::styled(name, if v == b.view { strong(MINT) } else { fg(INK) }),
            ],
        );
    }
    if bottom - top >= 18 {
        put(f, 3, top + 7, 19, "连接与管理", strong(DIM));
        for (i, s) in [
            "c   登录 NAS",
            "s   切换空间",
            "a   活动记录",
            "l   缓存上限",
            "n   通知与更新",
        ]
        .iter()
        .enumerate()
        {
            put(f, 3, top + 9 + i as u16, 21, s, fg(INK));
        }
    }
    let stats = &b.state["stats"];
    let (used, limit) = (num(&stats["used"]), num(&stats["limit"]));
    let fill = (used as f64 / limit.max(1) as f64 * 20.0).ceil().min(20.0) as usize;
    put(f, 3, bottom - 4, 20, "当前空间 / 总上限", fg(DIM));
    line(
        f,
        3,
        bottom - 3,
        20,
        vec![
            label(&"━".repeat(fill), if used > limit { AMBER } else { MINT }),
            label(&"━".repeat(20 - fill), RULE),
        ],
    );
    put(
        f,
        3,
        bottom - 2,
        21,
        &format!("{} / {}", bytes(used), bytes(limit)),
        strong(INK),
    );
    put(
        f,
        3,
        bottom - 1,
        21,
        &format!("已固定 {}", bytes(num(&stats["pinned"]))),
        fg(DIM),
    );
    let untracked = num(&stats["untracked"]);
    if untracked > 0 {
        put(
            f,
            3,
            bottom,
            22,
            &format!("未登记 {} 已保留", bytes(untracked)),
            fg(AMBER),
        );
    }
}

fn wrapped(s: &str, w: u16) -> Vec<String> {
    let mut out = Vec::new();
    for l in s.split('\n') {
        let mut line = String::new();
        let mut width = 0;
        for c in clean(l.trim_end_matches('\r')).chars() {
            let n = c.width().unwrap_or(0);
            if width + n > w as usize {
                out.push(std::mem::take(&mut line));
                width = 0;
            }
            line.push(c);
            width += n;
        }
        out.push(line);
    }
    out
}

fn dialog(f: &mut Frame, b: &mut Browser) {
    let area = f.area();
    let Some(dialog) = &mut b.dialog else { return };
    let article = matches!(dialog, Dialog::Article { .. } | Dialog::Tasks { .. });
    let w = (area.width - 2).min(if article { 100 } else { 68 });
    let desired = match dialog {
        Dialog::Article { .. } | Dialog::Tasks { .. } => area.height.saturating_sub(2),
        Dialog::Choose(_) => rows(&b.state["spaces"]).len().min(20) as u16 + 6,
        Dialog::Notifications(_) => 15,
        Dialog::Confirm(..) => 11,
        Dialog::Form(form) => {
            if form.purpose == Purpose::Login {
                17
            } else {
                10
            }
        }
    };
    let h = desired.min(area.height);
    let r = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    f.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(fg(SKY))
            .bg(PANEL),
        r,
    );
    let x = r.x + 2;
    let y = r.y + 1;
    let width = w - 4;
    let base = r.y + h - 2;
    let cap = usize::from(h - 5);
    b.page = cap;
    match dialog {
        Dialog::Notifications(flags) => {
            let info = &b.state["update"];
            let title = format!("通知与更新   {}", text(&info["current"]));
            put(f, x, y, width, &title, strong(MINT));
            let big = h >= 13;
            let options = if width >= 46 {
                [
                    "任务暂停或新冲突时提醒",
                    "合并上传、下载和移动数量",
                    "每日检查 GitHub 正式版，仅提醒",
                ]
            } else {
                ["同步异常", "传输摘要", "每日查新"]
            };
            for (i, name) in options.into_iter().enumerate() {
                let enabled = flags[i];
                let line = format!("{}  [{}]  {name}", i + 1, if enabled { "✓" } else { " " });
                put(
                    f,
                    x,
                    y + 1 + u16::from(big) + i as u16,
                    width,
                    &line,
                    fg(if enabled { MINT } else { INK }),
                );
            }
            let message = b.busy.unwrap_or_else(|| {
                if b.message.is_empty() {
                    text(&info["message"])
                } else {
                    &b.message
                }
            });
            let row = y + if big { 6 } else { 4 };
            put(
                f,
                x,
                row,
                width,
                &clean(message),
                fg(if b.error || yes(&info["failed"]) {
                    AMBER
                } else {
                    SKY
                }),
            );
            if big {
                put(
                    f,
                    x,
                    row + 1,
                    width,
                    "https://github.com/Tribleave/PineDock/releases",
                    fg(DIM),
                );
            }
            let tools = if width >= 36 {
                "t 测试通知   u 手动检查更新"
            } else {
                "t 测试  u 查新"
            };
            put(f, x, base - 1, width, tools, fg(INK));
            let keys = if width >= 40 {
                "1–3 切换开关   Enter 保存   Esc 取消"
            } else {
                "Enter保存 Esc取消"
            };
            put(f, x, base, width, keys, fg(DIM));
        }
        Dialog::Article {
            title,
            body,
            scroll,
            review,
        } => {
            let prefix = review
                .as_ref()
                .and_then(|p| p.move_header())
                .unwrap_or_default();
            let mut lines = wrapped(&prefix, width);
            if prefix.is_empty() {
                lines.clear();
            }
            let highlighted = lines.len();
            lines.extend(wrapped(body, width));
            *scroll = (*scroll).min(lines.len().saturating_sub(cap));
            put(f, x, y, width, title, strong(MINT));
            for (i, l) in lines.iter().skip(*scroll).take(cap).enumerate() {
                let style = if *scroll + i < highlighted {
                    if review
                        .as_ref()
                        .is_some_and(|p| p.moves.get(p.cursor).is_some_and(|m| m.selected))
                    {
                        strong(MINT)
                    } else {
                        strong(SKY)
                    }
                } else if title == "快捷键" && !l.contains("  ") {
                    strong(SKY)
                } else {
                    fg(INK)
                };
                put(f, x, y + 2 + i as u16, width, l, style);
            }
            let info = match review {
                Some(plan) if !plan.moves.is_empty() && width < 44 => {
                    "←→选 空格勾 y执行".to_owned()
                }
                Some(plan) if !plan.moves.is_empty() && plan.task => {
                    "←→ 切换   空格 勾选   y 确认并继续   Esc 取消".to_owned()
                }
                Some(plan) if !plan.moves.is_empty() => {
                    "←→ 切换   空格 勾选   y 执行   t 自动   Esc 取消".to_owned()
                }
                Some(plan) if plan.task => "y 确认并继续自动同步   Esc 取消".to_owned(),
                Some(plan) if plan.sync && width >= 40 => {
                    "y 执行一次   t 自动同步   Esc 取消   ↑↓ 滚动".to_string()
                }
                Some(plan) if plan.sync => "y执行 t自动 Esc取消".to_string(),
                Some(_) => "y 确认上传  Esc 取消".to_string(),
                None => format!(
                    "↑↓ 滚动   Esc 返回    {} / {}",
                    (*scroll + cap).min(lines.len()),
                    lines.len()
                ),
            };
            put(
                f,
                x,
                base,
                width,
                &info,
                fg(if review.is_some() { MINT } else { DIM }),
            );
        }
        Dialog::Tasks { id, scroll } => {
            let tasks = rows(&b.state["tasks"]);
            let Some(index) = tasks.iter().position(|t| t["id"] == *id) else {
                put(f, x, y, width, "任务已结束，Esc 返回", fg(DIM));
                return;
            };
            let task = &tasks[index];
            let mode = if yes(&b.state["background"]) {
                "后台"
            } else {
                "前台"
            };
            let title = format!("同步任务  {}/{}   {mode}", index + 1, tasks.len());
            let warning = !yes(&task["active"]) || num(&task["conflicts"]) > 0;
            put(
                f,
                x,
                y,
                width,
                &title,
                strong(if warning { AMBER } else { MINT }),
            );
            let lines = wrapped(&crate::transfers::task_body(task), width);
            *scroll = (*scroll).min(lines.len().saturating_sub(cap));
            for (i, l) in lines.iter().skip(*scroll).take(cap).enumerate() {
                put(
                    f,
                    x,
                    y + 2 + i as u16,
                    width,
                    l,
                    if *scroll + i < 2 {
                        strong(SKY)
                    } else {
                        fg(INK)
                    },
                );
            }
            let info = if width >= 52 {
                "←→ 切换   ↑↓ 滚动   r 核对   x 停止或移除   Esc 返回"
            } else {
                "←→切换 r核对 x移除"
            };
            put(f, x, base, width, info, fg(DIM));
        }
        Dialog::Choose(index) => {
            put(f, x, y, width, "选择空间", strong(MINT));
            let start = (*index + 1).saturating_sub(cap);
            for (i, s) in rows(&b.state["spaces"])
                .iter()
                .skip(start)
                .take(cap)
                .enumerate()
            {
                let active = start + i == *index;
                let label = format!(
                    "{}  {}",
                    if s["id"] == b.state["space"] {
                        "●"
                    } else {
                        " "
                    },
                    clean(text(&s["name"]))
                );
                if active {
                    paint(f, Rect::new(x, y + 2 + i as u16, width, 1), ACTIVE);
                }
                put(
                    f,
                    x,
                    y + 2 + i as u16,
                    width,
                    &label,
                    if active { strong(MINT) } else { fg(INK) },
                );
            }
            put(f, x, base, width, "↑↓ 选择  ↵ 切换  Esc 返回", fg(DIM));
        }
        Dialog::Confirm(msg, _) => {
            put(f, x, y, width, "确认操作", strong(AMBER));
            for (i, l) in wrapped(msg, width).iter().take(cap).enumerate() {
                put(f, x, y + 2 + i as u16, width, l, fg(INK));
            }
            line(
                f,
                x,
                base,
                width,
                [hint("y", "确认"), hint("Esc", "取消")].concat(),
            );
        }
        Dialog::Form(form) => {
            let (title, desc) = match form.purpose {
                Purpose::Login => (
                    "连接 Synology Drive",
                    "直连主机，动态码与 TLS 域名可选。密码与动态码不会保存。",
                ),
                Purpose::Sync => (
                    "双向同步当前目录",
                    "输入本地目录绝对路径。先比较两端，确认后才同步。",
                ),
                Purpose::Upload => (
                    "上传到当前目录",
                    "输入本地文件绝对路径。先检查同名文件，确认后才上传。",
                ),
                Purpose::Limit => ("缓存总上限", "所有空间共用上限。已固定的文件不会自动清理。"),
                Purpose::Export => ("另存副本", "填写新文件的绝对路径。已有文件不会被覆盖。"),
                Purpose::Filter => ("筛选当前列表", "输入文件名的一部分，按 Esc 取消。"),
            };
            put(f, x, y, width, title, strong(MINT));
            if h >= 10 {
                put(f, x, y + 1, width, desc, fg(DIM));
            }
            let transfer = matches!(form.purpose, Purpose::Upload | Purpose::Sync);
            if transfer {
                let target = format!("Drive   {}", clean(&b.path));
                put(
                    f,
                    x,
                    y + if h >= 10 { 2 } else { 1 },
                    width,
                    &fit(&target, width, true),
                    fg(SKY),
                );
            }
            let first = y + if h >= 10 { 3 } else { 2 };
            let step = if h >= 17 { 2u16 } else { 1u16 };
            let visible = usize::from((base - 1 - first).div_ceil(step)).max(1);
            let start = (form.active + 1).saturating_sub(visible);
            let field_x = x + if width >= 32 { 13 } else { 9 };
            let room = x + width - field_x;
            for (i, field) in form.fields.iter().skip(start).take(visible).enumerate() {
                let cy = first + i as u16 * step;
                let active = i + start == form.active;
                put(
                    f,
                    x,
                    cy,
                    field_x - x - 1,
                    field.label,
                    if active { strong(MINT) } else { fg(DIM) },
                );
                paint(
                    f,
                    Rect::new(field_x, cy, room, 1),
                    if active { ACTIVE } else { BASE },
                );
                let content = field.display();
                if active {
                    let before: String = content.chars().take(form.cursor).collect();
                    let prefix = fit(&before, room - 2, true);
                    let after: String = content.chars().skip(form.cursor).collect();
                    put(
                        f,
                        field_x + 1,
                        cy,
                        room - 1,
                        &format!("{prefix}{after}"),
                        fg(INK),
                    );
                    f.set_cursor_position((field_x + 1 + prefix.width() as u16, cy));
                } else {
                    put(
                        f,
                        field_x + 1,
                        cy,
                        room - 1,
                        &fit(&content, room - 1, true),
                        fg(INK),
                    );
                }
            }
            if b.error {
                put(f, x, base - 1, width, &b.message, fg(AMBER));
            }
            let enter = if transfer {
                "预览计划"
            } else if form.active + 1 == form.fields.len() {
                "提交"
            } else {
                "下一项"
            };
            line(
                f,
                x,
                base,
                width,
                [
                    hint("↵", enter),
                    hint("Esc", "取消"),
                    hint("Tab", "切换"),
                    hint("Ctrl U", "清空"),
                ]
                .concat(),
            );
        }
    }
}
