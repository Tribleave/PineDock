use crossterm::event::{KeyCode::*, KeyEvent, KeyModifiers};
use serde_json::{Value, json};

pub fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}') { '�' } else { c }).collect()
}

pub fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
pub fn yes(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
pub fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}
pub fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn bytes(n: u64) -> String {
    let mut size = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if size < 1024.0 || unit == "PiB" {
            return if size.fract() == 0.0 || size >= 100.0 {
                format!("{size:.0} {unit}")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.0;
    }
    unreachable!()
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Files,
    Cached,
    Pins,
}

pub struct Job {
    pub action: &'static str,
    pub kw: Value,
    pub path: String,
    pub view: View,
    pub refresh: bool,
    target: Option<Target>,
}

// Only one job is outstanding. Remember just the selected row, not a copy
// of the directory, and validate its identity before skipping a full listing.
struct Target {
    index: usize,
    path: String,
    rev: String,
    name: String,
    stale: bool,
    epoch: Option<u64>,
    mounted: bool,
}

impl Target {
    fn matches(&self, action: &str, result: &Value) -> bool {
        let item = &result["item"];
        if result.get("refresh").is_some_and(|v| v != false)
            || result["evictionEpoch"].as_u64() != self.epoch
            || item["path"] != self.path
            || item["rev"] != self.rev
        {
            return false;
        }
        if yes(&item["removed"]) {
            return action == "evict" && self.stale;
        }
        item["name"] == self.name
            && !yes(&item["dir"])
            && yes(&item["stale"]) == self.stale
            && item["cached"].is_boolean()
            && item["pinned"].is_boolean()
    }
}

enum Listing {
    Rows(Vec<Value>),
    Patch(usize),
}

pub struct Reply {
    action: &'static str,
    result: Value,
    state: Option<Value>,
    listing: Result<Listing, String>,
    path: String,
    view: View,
}

impl Job {
    pub fn label(&self) -> &'static str {
        match self.action {
            "connect" => "正在连接群晖 Drive",
            "export" => "正在另存副本",
            "pin" => "正在固定文件",
            "preview" => "正在读取预览",
            "mount" => "正在挂载",
            "unmount" => "正在卸载",
            _ => "正在读取",
        }
    }

    pub fn execute(
        self,
        mut call: impl FnMut(&str, Value) -> Result<Value, String>,
    ) -> Result<Reply, String> {
        let preview_path = if self.action == "preview" {
            Some(clean(text(&self.kw["path"])))
        } else {
            None
        };
        let mut result = if self.action.is_empty() || self.action == "activity" {
            Value::Null
        } else {
            call(self.action, self.kw)?
        };
        if let Some(path) = preview_path {
            // Terminal only displays text. Avoid keeping large base64 images in memory.
            if let Some(fields) = result.as_object_mut() {
                fields.remove("url");
                fields.insert("path".into(), Value::String(path));
            }
        }
        if !self.refresh
            && let Some(target) = self.target
            && target.matches(self.action, &result)
        {
            // Activity is read afresh when opened. A mounted filesystem can
            // change independently, including another eviction after the action.
            let state = if target.mounted || !result["stats"].is_object() {
                Some(call("state", json!({}))?)
            } else {
                None
            };
            if state
                .as_ref()
                .is_none_or(|s| s["evictionEpoch"].as_u64() == target.epoch)
            {
                return Ok(Reply {
                    action: self.action,
                    result,
                    state,
                    listing: Ok(Listing::Patch(target.index)),
                    path: self.path,
                    view: self.view,
                });
            }
        }
        let listing = if self.view == View::Files {
            call("list", json!({"path":self.path,"refresh":self.refresh}))
        } else {
            call("cached", json!({}))
        }
        .map(|mut data| {
            let mut entries = data["entries"]
                .as_array_mut()
                .map(std::mem::take)
                .unwrap_or_default();
            if self.view == View::Pins {
                entries.retain(|e| yes(&e["pinned"]));
            }
            Listing::Rows(entries)
        });
        // Listing refresh can retire pinned revisions and remove stale cache rows.
        let state = Some(call("state", json!({}))?);
        Ok(Reply {
            action: self.action,
            result,
            state,
            listing,
            path: self.path,
            view: self.view,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Login,
    Filter,
    Limit,
    Export,
}

pub struct Field {
    pub label: &'static str,
    pub value: String,
    pub secret: bool,
}
impl Field {
    fn new(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
            secret: false,
        }
    }
    fn secret(label: &'static str) -> Self {
        Self {
            label,
            value: String::new(),
            secret: true,
        }
    }
    pub fn display(&self) -> String {
        if self.secret {
            "•".repeat(self.value.chars().count())
        } else {
            clean(&self.value)
        }
    }
}

pub struct Form {
    pub purpose: Purpose,
    pub fields: Vec<Field>,
    pub active: usize,
    pub cursor: usize, // char offset, never a byte offset
}

impl Form {
    fn new(purpose: Purpose, fields: Vec<Field>) -> Self {
        let cursor = fields[0].value.chars().count();
        Self {
            purpose,
            fields,
            active: 0,
            cursor,
        }
    }
    fn switch(&mut self, reverse: bool) {
        let n = self.fields.len();
        self.active = (self.active + if reverse { n - 1 } else { 1 }) % n;
        self.cursor = self.fields[self.active].value.chars().count();
    }
    pub fn insert(&mut self, input: &str) {
        let value = &mut self.fields[self.active].value;
        let at = value
            .char_indices()
            .nth(self.cursor)
            .map_or(value.len(), |(i, _)| i);
        let pasted: String = input
            .chars()
            .filter(|c| !c.is_control())
            .take(4096usize.saturating_sub(value.chars().count()))
            .collect();
        value.insert_str(at, &pasted);
        self.cursor += pasted.chars().count();
    }
    fn edit(&mut self, key: KeyEvent) {
        let s = &mut self.fields[self.active].value;
        let mut chars: Vec<char> = s.chars().collect();
        match key.code {
            Tab | Down | Enter => self.switch(false),
            Up | BackTab => self.switch(true),
            Left => self.cursor = self.cursor.saturating_sub(1),
            Right => self.cursor = (self.cursor + 1).min(chars.len()),
            Home => self.cursor = 0,
            End => self.cursor = chars.len(),
            Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                chars.remove(self.cursor);
                *s = chars.into_iter().collect();
            }
            Delete if self.cursor < chars.len() => {
                chars.remove(self.cursor);
                *s = chars.into_iter().collect();
            }
            Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                s.clear();
                self.cursor = 0;
            }
            Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(&c.to_string())
            }
            _ => (),
        }
    }
}

pub enum Dialog {
    Form(Form),
    Confirm(String, Job),
    Choose(usize),
    Article {
        title: String,
        body: String,
        scroll: usize,
    },
}

pub struct Browser {
    pub state: Value,
    pub entries: Vec<Value>,
    listing_current: bool,
    pub visible: Vec<usize>,
    pub view: View,
    pub path: String,
    pub query: String,
    pub selected: usize,
    pub top: usize,
    pub page: usize,
    pub message: String,
    pub error: bool,
    pub busy: Option<&'static str>,
    pub dialog: Option<Dialog>,
    pub tick: usize,
    pub exit: bool,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            state: Value::Null,
            entries: vec![],
            listing_current: false,
            visible: vec![],
            view: View::Files,
            path: "/".into(),
            query: String::new(),
            selected: 0,
            top: 0,
            page: 1,
            message: String::new(),
            error: false,
            busy: None,
            dialog: None,
            tick: 0,
            exit: false,
        }
    }
}

impl Browser {
    pub fn current(&self) -> Option<&Value> {
        self.visible
            .get(self.selected)
            .and_then(|&i| self.entries.get(i))
    }

    fn filter(&mut self) {
        let q = self.query.to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || clean(text(&e["name"])).to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
    }

    fn target(&self, action: &str, kw: &Value) -> Option<Target> {
        if !self.listing_current
            || !matches!(action, "preview" | "export" | "pin" | "unpin" | "evict")
        {
            return None;
        }
        let row = self.current()?;
        let path = row["path"].as_str()?;
        let rev = row["rev"].as_str()?;
        if path.is_empty()
            || rev.is_empty()
            || kw["path"] != path
            || kw["rev"] != rev
            || yes(&row["dir"])
        {
            return None;
        }
        Some(Target {
            index: self.visible[self.selected],
            path: path.to_owned(),
            rev: rev.to_owned(),
            name: row["name"].as_str()?.to_owned(),
            stale: yes(&row["stale"]),
            epoch: self.state["evictionEpoch"].as_u64(),
            mounted: yes(&self.state["mounted"]),
        })
    }

    pub fn job(&self, action: &'static str, kw: Value) -> Job {
        Job {
            action,
            target: self.target(action, &kw),
            kw,
            view: self.view,
            path: self.path.clone(),
            refresh: false,
        }
    }

    fn reset(&self, action: &'static str, kw: Value) -> Job {
        Job {
            view: View::Files,
            path: "/".to_string(),
            ..self.job(action, kw)
        }
    }

    fn navigate(&self, view: View, path: String) -> Job {
        Job {
            view,
            path,
            ..self.job("", json!({}))
        }
    }

    pub fn fail(&mut self, msg: impl AsRef<str>) {
        self.message = clean(msg.as_ref());
        self.error = true;
    }

    fn article(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.dialog = Some(Dialog::Article {
            title: clean(&title.into()),
            body: body.into(),
            scroll: 0,
        });
    }

    pub fn complete(&mut self, reply: Result<Reply, String>) {
        self.busy = None;
        self.message.clear();
        self.error = false;
        let mut r = match reply {
            Ok(r) => r,
            Err(e) => {
                self.fail(e);
                return;
            }
        };
        let reset = matches!(r.action, "connect" | "demo" | "space" | "offline");
        let moved = reset || self.path != r.path || self.view != r.view;
        if let Some(state) = r.state {
            self.state = state;
        } else {
            self.state["stats"] = r.result["stats"].take();
        }
        let mut warn = None;
        let incoming = match r.listing {
            Ok(Listing::Rows(items)) => {
                self.listing_current = true;
                Some(items)
            }
            Ok(Listing::Patch(index)) => {
                let item = r.result["item"].take();
                if moved
                    || !self
                        .entries
                        .get(index)
                        .is_some_and(|e| e["path"] == item["path"] && e["rev"] == item["rev"])
                {
                    self.listing_current = false;
                    warn = Some("文件列表已变化，请按 r 刷新。".to_owned());
                } else if yes(&item["removed"])
                    || (self.view != View::Files && !yes(&item["cached"]))
                    || (self.view == View::Pins && !yes(&item["pinned"]))
                {
                    self.entries.remove(index);
                    self.filter();
                } else {
                    // The target's name is unchanged, so the search and cursor stay valid.
                    self.entries[index] = item;
                }
                None
            }
            Err(e) => {
                // State may include a newer eviction epoch than the old rows.
                // A later successful operation must retry the full refresh.
                self.listing_current = false;
                warn = Some(e);
                if reset { Some(vec![]) } else { None }
            }
        };
        if let Some(items) = incoming {
            let selected = self
                .current()
                .map(|e| (e["path"].clone(), e["rev"].clone()));
            let returning = !reset
                && self.view == View::Files
                && r.view == View::Files
                && self.path != r.path
                && parent(&self.path) == r.path;
            let old = std::mem::replace(&mut self.path, r.path);
            if moved {
                self.selected = 0;
                self.top = 0;
                self.query.clear();
            }
            self.view = r.view;
            self.entries = items;
            self.filter();
            if returning {
                self.selected = self
                    .visible
                    .iter()
                    .position(|&i| self.entries[i]["path"] == old)
                    .unwrap_or(0);
            } else if !moved && let Some((path, rev)) = selected {
                for (pos, &i) in self.visible.iter().enumerate() {
                    let e = &self.entries[i];
                    if e["path"] == path {
                        self.selected = pos;
                        if e["rev"] == rev {
                            break;
                        }
                    }
                }
            }
        }
        self.message = match r.action {
            "pin" => "已固定到本机".into(),
            "unpin" => "已取消固定".into(),
            "evict" => "已移除本地副本".into(),
            "limit" => "已更新缓存总上限".into(),
            "release" => format!("已清理 {}", bytes(num(&r.result["bytes"]))),
            "mount" => format!("已挂载 {}", clean(text(&self.state["mountpoint"]))),
            "unmount" => "已卸载".into(),
            "export" => "已另存副本".into(),
            "connect" => "已成功连接".into(),
            "preview" => {
                let mut body = match text(&r.result["kind"]) {
                    "text" => text(&r.result["text"]).replace('\t', "    "),
                    "image" => "图片文件。按 Esc 返回，再按 x 另存副本后查看。".into(),
                    _ => "此格式暂不支持终端预览。按 Esc 返回，再按 x 另存副本。".into(),
                };
                if yes(&r.result["truncated"]) {
                    body.push_str("\n\n… 内容已截断，另存副本后可查看完整文件。");
                }
                if body.is_empty() {
                    body.push_str("空文件");
                }
                let path = text(&r.result["path"]);
                let name = path.rsplit('/').next().unwrap_or(path);
                self.article(format!("文件预览   /   {name}"), body);
                String::new()
            }
            "activity" => {
                let mut body = format!(
                    "挂载目录  {}\n{}\n\n近期操作\n",
                    text(&self.state["mountpoint"]),
                    text(&self.state["mountReason"])
                );
                for e in rows(&self.state["activity"]) {
                    body.push_str(&format!(
                        "{}   {}\n",
                        text(&e["time"]),
                        clean(text(&e["message"]))
                    ));
                }
                self.article("活动记录", body);
                String::new()
            }
            _ => String::new(),
        };
        if let Some(e) = warn {
            self.fail(e);
        }
    }

    fn open_form(&mut self, purpose: Purpose) {
        let last = &self.state["last"];
        let fields = match purpose {
            Purpose::Filter => vec![Field::new("文件名", &self.query)],
            Purpose::Export => {
                let name = self
                    .current()
                    .map(|e| clean(text(&e["name"])))
                    .unwrap_or_default();
                vec![Field::new("目标路径", format!("~/{name}"))]
            }
            Purpose::Limit => vec![Field::new(
                "上限 MiB",
                num(&self.state["stats"]["limit"])
                    .div_ceil(1048576)
                    .to_string(),
            )],
            Purpose::Login => vec![
                Field::new("主机 / IP", text(&last["host"])),
                Field::new("端口", last["port"].as_u64().unwrap_or(6690).to_string()),
                Field::new("用户名", text(&last["username"])),
                Field::secret("密码"),
                Field::secret("动态码"),
                Field::new("TLS 域名", text(&last["server_name"])),
            ],
        };
        self.dialog = Some(Dialog::Form(Form::new(purpose, fields)));
    }

    fn submit(&mut self, f: &Form) -> Result<Option<Job>, String> {
        let v = |i: usize| f.fields[i].value.as_str();
        Ok(match f.purpose {
            Purpose::Filter => {
                self.query = v(0).to_string();
                self.selected = 0;
                self.top = 0;
                self.filter();
                None
            }
            Purpose::Login => {
                let port = v(1)
                    .parse::<u16>()
                    .ok()
                    .filter(|&p| p > 0)
                    .ok_or("端口应为 1 至 65535。")?;
                if v(0).trim().is_empty() || v(2).trim().is_empty() || v(3).is_empty() {
                    return Err("请填写主机、用户名和密码。".into());
                }
                Some(self.reset("connect",json!({"host":v(0).trim(),"port":port,"username":v(2).trim(),"password":v(3),"otp":v(4).trim(),"server_name":v(5).trim()})))
            }
            Purpose::Limit => {
                let limit = v(0)
                    .parse::<u64>()
                    .ok()
                    .filter(|&n| (1..=1 << 40).contains(&n))
                    .ok_or("请输入有效的正整数。")?;
                Some(self.job("limit", json!({"limit":limit*1048576})))
            }
            Purpose::Export => {
                let mut kw = file_args(self.current().ok_or("请选择文件。")?);
                let dest = if let Some(name) = v(0).strip_prefix("~/") {
                    format!(
                        "{}/{}",
                        std::env::var("HOME").map_err(|_| "无法获取主目录。")?,
                        name
                    )
                } else if v(0).starts_with('/') {
                    v(0).to_string()
                } else {
                    return Err("请输入绝对路径，可用 ~/ 表示主目录。".into());
                };
                kw["dest"] = Value::String(dest);
                Some(self.job("export", kw))
            }
        })
    }
    pub fn paste(&mut self, s: &str) {
        if let Some(Dialog::Form(f)) = &mut self.dialog {
            f.insert(s.lines().next().unwrap_or(""));
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<Job> {
        let code = key.code;
        self.message.clear();
        self.error = false;
        if let Some(mut dialog) = self.dialog.take() {
            if code == Esc {
                return None;
            }
            match &mut dialog {
                Dialog::Form(f) => {
                    if code == Enter
                        && (f.active + 1 == f.fields.len()
                            || key.modifiers.contains(KeyModifiers::CONTROL))
                    {
                        match self.submit(f) {
                            Ok(job) => return job,
                            Err(e) => self.fail(e),
                        }
                    } else {
                        f.edit(key);
                    }
                }
                Dialog::Confirm(_, _) => {
                    if matches!(code, Char('y' | 'Y'))
                        && let Dialog::Confirm(_, job) = dialog
                    {
                        return Some(job);
                    }
                    return None;
                }
                Dialog::Choose(i) => {
                    let spaces = rows(&self.state["spaces"]);
                    if matches!(code, Char('q') | Backspace) {
                        return None;
                    }
                    if code == Enter {
                        return spaces
                            .get(*i)
                            .map(|s| self.reset("space", json!({"id":s["id"]})));
                    }
                    *i = movement(code, *i, self.page).min(spaces.len().saturating_sub(1));
                }
                Dialog::Article { scroll, .. } => {
                    if matches!(code, Char('q' | '?') | Backspace) {
                        return None;
                    }
                    *scroll = movement(code, *scroll, self.page);
                }
            }
            self.dialog = Some(dialog);
            return None;
        }

        match code {
            Char('q') => self.exit = true,
            Char('?') => self.article("快捷键", HELP),
            Char('c') => self.open_form(Purpose::Login),
            Char('d') => return Some(self.reset("demo", json!({}))),
            Char('o') => {
                if yes(&self.state["hasSaved"]) {
                    return Some(self.reset("offline", json!({})));
                }
                self.fail("还没有上次连接记录，按 c 登录。");
            }
            Char('s') => {
                let spaces = rows(&self.state["spaces"]);
                if !spaces.is_empty() {
                    self.dialog = Some(Dialog::Choose(
                        spaces
                            .iter()
                            .position(|s| s["id"] == self.state["space"])
                            .unwrap_or(0),
                    ));
                }
            }
            Char('a') => return Some(self.job("activity", json!({}))),
            Char('r') => {
                return Some(Job {
                    refresh: true,
                    ..self.job("", json!({}))
                });
            }
            Char('/') => self.open_form(Purpose::Filter),
            Char('l') => self.open_form(Purpose::Limit),
            Char('u') => {
                self.dialog = Some(Dialog::Confirm(
                    "仅清理当前空间未固定的缓存。离线时，这些文件将无法打开。".into(),
                    self.job("release", json!({})),
                ))
            }
            Char('m') => {
                if yes(&self.state["mounted"]) {
                    self.dialog = Some(Dialog::Confirm(
                        "卸载当前只读目录？".into(),
                        self.job("unmount", json!({})),
                    ));
                } else if !text(&self.state["mountReason"]).is_empty() {
                    self.article("无法挂载", text(&self.state["mountReason"]).to_owned());
                } else {
                    let msg = format!(
                        "只读挂载到 {}，首次读取文件时下载内容。",
                        clean(text(&self.state["mountpoint"]))
                    );
                    self.dialog = Some(Dialog::Confirm(msg, self.job("mount", json!({}))));
                }
            }
            Char('v' | 'f' | '1' | '2' | '3') => {
                let view = match code {
                    Char('2') => View::Pins,
                    Char('3') => View::Cached,
                    Char('v') if self.view != View::Cached => View::Cached,
                    Char('f') if self.view != View::Pins => View::Pins,
                    _ => View::Files,
                };
                return Some(self.navigate(view, self.path.clone()));
            }
            Left | Backspace | Esc => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.selected = 0;
                    self.filter();
                } else if self.view != View::Files {
                    return Some(self.navigate(View::Files, self.path.clone()));
                } else if self.path != "/" {
                    return Some(self.navigate(View::Files, parent(&self.path).into()));
                }
            }
            Enter | Right | Char('p' | 'x' | 'e') => {
                let e = self.current()?;
                if yes(&e["dir"]) {
                    if matches!(code, Enter | Right) {
                        return Some(self.navigate(View::Files, text(&e["path"]).into()));
                    }
                    self.fail("请先选择一个文件。");
                    return None;
                }
                let kw = file_args(e);
                let stale = yes(&e["stale"]);
                let pinned = yes(&e["pinned"]);
                let cached = yes(&e["cached"]);
                match code {
                    Enter | Right => return Some(self.job("preview", kw)),
                    Char('x') => self.open_form(Purpose::Export),
                    Char('p') if stale => self.fail("已保留旧版本，按 x 另存副本或按 e 删除。"),
                    Char('p') => {
                        return Some(self.job(if pinned && cached { "unpin" } else { "pin" }, kw));
                    }
                    Char('e') if pinned && !stale => self.fail("请先按 p 取消固定。"),
                    Char('e') if !cached => self.fail("此文件还没有本地缓存。"),
                    Char('e') => {
                        let verb = if stale {
                            "此旧版可能只存在于本机。确认永久删除旧版？"
                        } else {
                            "清除此文件的本地缓存？"
                        };
                        let msg = format!("{verb}\n{}", clean(text(&e["path"])));
                        self.dialog = Some(Dialog::Confirm(msg, self.job("evict", kw)));
                    }
                    _ => (),
                }
            }
            _ => {
                self.selected = movement(code, self.selected, self.page)
                    .min(self.visible.len().saturating_sub(1))
            }
        }
        None
    }
}

fn file_args(e: &Value) -> Value {
    json!({"path":e["path"],"rev":e["rev"]})
}
fn parent(s: &str) -> &str {
    s.rsplit_once('/')
        .map(|p| p.0)
        .filter(|p| !p.is_empty())
        .unwrap_or("/")
}
fn movement(code: crossterm::event::KeyCode, current: usize, page: usize) -> usize {
    match code {
        Up | Char('k') => current.saturating_sub(1),
        Down | Char('j') => current.saturating_add(1),
        PageDown => current.saturating_add(page),
        PageUp => current.saturating_sub(page),
        Home | Char('g') => 0,
        End | Char('G') => usize::MAX,
        _ => current,
    }
}

const HELP: &str = "浏览
↑ ↓ 或 k j      选择文件     PgUp / PgDn 翻页
Enter / →       进入目录或预览文件
Esc / ←         清除筛选、返回上级或退出对话框
/               按文件名筛选当前列表
g / G           到首行或末行
r               刷新目录

本机副本
1 / 2 / 3       文件、已固定、本机缓存
f / v           切换已固定或缓存视图
p               固定文件，或取消固定
x               另存副本到新文件
e               清除此文件的缓存或删除旧版
u               清理当前空间未固定的缓存
l               设置所有空间的缓存总上限

连接
c               连接 Synology Drive
s               切换空间
o               断开并打开上次连接的离线副本
d               打开演示空间
m               挂载或卸载只读目录
a               查看挂载状态与活动记录
q               退出 PineDock

输入框内 Tab 切换字段，Ctrl U 清空当前字段。";
