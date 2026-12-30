use crate::{
    folders::{self, Draft},
    transfers,
};
use pinedock_core::i18n::tr;
use pinedock_core::trf;
use std::time::{Duration, Instant};

const STATUS_INTERVAL: Duration = Duration::from_secs(4);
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
fn waiting(s: &Value) -> bool {
    !yes(&s["online"])
        && (yes(&s["restoring"]) || matches!(text(&s["restoreIssue"]), "network" | "keyring"))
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
    revisions: Vec<(String, u64)>,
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
    Plan,
    Keep,
    Rows(Vec<Value>),
    Patch(usize),
}

pub struct Reply {
    operation_error: Option<String>,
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
            "upload_plan" => tr("正在检查上传目标"),
            "sync_plan" | "sync_prepare" | "sync_prepare_review" | "sync_progress" => {
                tr("正在比较本机与云端目录")
            }
            "sync_review" => tr("正在核对同步任务"),
            "sync_apply" => tr("正在执行传输计划"),
            "check_restore" | "retry_restore" => tr("正在恢复连接"),
            "sync_status" => tr("正在查询同步状态"),
            "sync_stop" => tr("正在关闭自动同步"),
            "notification_settings" => tr("正在保存通知偏好"),
            "notification_test" => tr("正在发送测试通知"),
            "check_update" => tr("正在检查 GitHub 正式版"),
            "connect" | "verify_otp" => tr("正在连接群晖 Drive"),
            "export" | "recovery_export" | "recovery_keep" => tr("正在另存副本"),
            "recovery_compare" => tr("核对远端"),
            "recovery_list" | "recovery_resolve" => tr("待恢复的修改"),
            "pin" => tr("正在固定文件"),
            "preview" => tr("正在读取预览"),
            "mount" => tr("正在挂载"),
            "unmount" => tr("正在卸载"),
            _ => tr("正在读取"),
        }
    }

    pub fn execute(
        mut self,
        mut call: impl FnMut(&str, Value) -> Result<Value, String>,
    ) -> Result<Reply, String> {
        if self.action.starts_with("recovery_") {
            // Never refresh an unrelated directory to display local drafts.
            let mut result = call(self.action, self.kw)?;
            if matches!(self.action, "recovery_keep" | "recovery_resolve") {
                result["drafts"] = call("recovery_list", json!({}))?;
            }
            return Ok(Reply {
                action: self.action,
                state: Some(call("state", json!({}))?),
                result,
                listing: Ok(Listing::Keep),
                path: self.path,
                view: self.view,
                operation_error: None,
            });
        }
        if matches!(self.action, "check_restore" | "retry_restore") {
            if self.action == "retry_restore" {
                // An automatic reconnect may have just won the race.
                let _ = call("retry_restore", json!({}));
            }
            let state = call("state", json!({}))?;
            if !yes(&state["online"]) {
                return Ok(Reply {
                    action: self.action,
                    state: Some(state),
                    result: Value::Null,
                    listing: Ok(Listing::Keep),
                    path: self.path,
                    view: self.view,
                    operation_error: None,
                });
            }
            self.action = "";
            self.refresh = true;
        }
        if matches!(self.action, "connect" | "verify_otp") {
            let mut kw = self.kw;
            if self.action == "connect" {
                call(
                    "connection_check",
                    json!({"host":kw["host"],"port":kw["port"],"server_name":kw["server_name"]}),
                )?;
                kw = json!({"username":kw["username"],"password":kw["password"].take()});
            }
            let result = call("authorize", kw)?;
            return Ok(Reply {
                action: "authorize",
                result,
                state: None,
                listing: Ok(Listing::Keep),
                path: self.path,
                view: self.view,
                operation_error: None,
            });
        }
        let mut prepared = None;
        if matches!(
            self.action,
            "sync_prepare" | "sync_prepare_review" | "sync_progress" | "sync_cancel"
        ) {
            let mut response = call(
                self.action,
                if self.action == "sync_progress" {
                    json!({"scan":self.kw["scan"]})
                } else {
                    self.kw.clone()
                },
            )?;
            if self.action != "sync_cancel"
                && (text(&response["scan"]).is_empty()
                    || (self.action == "sync_progress" && self.kw["scan"] != response["scan"]))
            {
                return Err(tr("同步任务编号无效。").into());
            }
            if self.action == "sync_progress" && response["plan"].is_object() {
                self.kw = self.kw["target"].take();
                self.action = if self.kw["folder"].is_u64() {
                    "sync_plan"
                } else {
                    "sync_review"
                };
                prepared = Some(response["plan"].take());
            } else {
                if matches!(self.action, "sync_prepare" | "sync_prepare_review") {
                    response["target"] = self.kw;
                }
                return Ok(Reply {
                    action: self.action,
                    result: response,
                    state: None,
                    listing: Ok(Listing::Keep),
                    path: self.path,
                    view: self.view,
                    operation_error: None,
                });
            }
        }
        let preview_path = if self.action == "preview" {
            Some(clean(text(&self.kw["path"])))
        } else {
            None
        };
        let signal = self.action == "folder_changes";
        let requested = if self.action == "sync_plan" && self.kw["folder"].is_u64() {
            // A configured pair can belong to a different space than the current view.
            let i = self.kw["folder"].as_u64().unwrap() as usize;
            let state = call("state", json!({}))?;
            let link = &state["links"][i];
            if link["mode"] != "sync" || state["locations"][i]["index"] != i {
                return Err(tr("挂载目录设置无效。").into());
            }
            Some((
                state["locations"][i]["local"].clone(),
                link["path"].clone(),
                link["space"].clone(),
            ))
        } else {
            matches!(self.action, "sync_plan" | "upload_plan")
                .then(|| (self.kw["local"].clone(), json!(self.path), Value::Null))
        };
        let prior_signal = if signal { self.kw.clone() } else { Value::Null };
        let task = (self.action == "sync_review").then(|| self.kw["id"].clone());
        let transfer = self.action == "sync_apply";
        let mut operation_error = None;
        let mut result = if let Some(plan) = prepared {
            plan
        } else if self.action.is_empty() || self.action == "activity" {
            Value::Null
        } else {
            match call(self.action, if signal { json!({}) } else { self.kw }) {
                Ok(data) => data,
                Err(e) if transfer => {
                    // A partial run may already have transferred files.
                    operation_error = Some(e);
                    Value::Null
                }
                Err(e) if matches!(self.action, "choose_spaces" | "space" | "offline" | "demo") => {
                    // A rejected switch can still have stopped the previous pairs.
                    let Ok(state) = call("state", json!({})) else {
                        return Err(e);
                    };
                    return Ok(Reply {
                        action: self.action,
                        operation_error: Some(e),
                        result: Value::Null,
                        state: Some(state),
                        listing: Ok(Listing::Keep),
                        path: self.path,
                        view: self.view,
                    });
                }
                Err(e) => return Err(e),
            }
        };
        if signal
            && (result["space"] != prior_signal["space"]
                || (result["revision"] == prior_signal["revision"]
                    && num(&prior_signal["age"]) < if yes(&result["watching"]) { 120 } else { 20 }))
        {
            return Ok(Reply {
                action: self.action,
                result,
                state: None,
                listing: Ok(Listing::Keep),
                path: self.path,
                view: self.view,
                operation_error: None,
            });
        }
        let status = self.action == "sync_status";
        if status
            && !rows(&result["tasks"]).iter().any(|task| {
                let previous = self.revisions.iter().find(|(id, _)| task["id"] == *id);
                let Some((_, before)) = previous else {
                    return true;
                };
                let current = num(&task["revision"]);
                current != *before
                    && (current != before.wrapping_add(1)
                        || num(&task["uploaded"]) > 0
                        || num(&task["downloaded"]) > 0
                        || num(&task["moved"]) > 0
                        || !text(&task["error"]).is_empty())
            })
        {
            // Idle status reads should not trigger a new NAS directory request.
            return Ok(Reply {
                action: self.action,
                result,
                state: None,
                listing: Ok(Listing::Keep),
                path: self.path,
                view: self.view,
                operation_error: None,
            });
        }
        if matches!(
            self.action,
            "sync_stop"
                | "activity"
                | "channels"
                | "language"
                | "links_save"
                | "cancel_login"
                | "notification_settings"
                | "remember_session"
                | "notification_test"
                | "check_update"
        ) {
            return Ok(Reply {
                action: self.action,
                result,
                state: Some(call("state", json!({}))?),
                listing: Ok(Listing::Keep),
                path: self.path,
                view: self.view,
                operation_error: None,
            });
        }
        if requested.is_some() || task.is_some() {
            if text(&result["id"]).is_empty()
                || requested.is_some_and(|(local, path, space)| {
                    result["local"] != local
                        || result["path"] != path
                        || (!space.is_null() && space != result["space"])
                        || result.get("task").is_some()
                })
                || task.is_some_and(|id| text(&id).is_empty() || result["task"] != id)
                || (self.action == "upload_plan" && !rows(&result["reviews"]).is_empty())
                || transfers::choices(&result).is_none()
                || !std::path::Path::new(text(&result["local"])).is_absolute()
                || !result["items"].is_array()
                || ["upload", "download", "conflicts", "unchanged"]
                    .iter()
                    .any(|k| !result[*k].is_u64())
            {
                return Err(tr("计划不完整或目标已变化，请重新生成。").into());
            }
            return Ok(Reply {
                action: self.action,
                result,
                state: None,
                listing: Ok(Listing::Plan),
                path: self.path,
                view: self.view,
                operation_error: None,
            });
        }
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
                    operation_error: None,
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
            call(
                "list",
                json!({"path":self.path,"refresh":self.refresh || transfer || status || signal}),
            )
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
            operation_error,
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
    Upload,
    Sync,
    Login,
    Otp,
    Channels,
    Link(usize),
    Location(bool),
    Filter,
    Limit,
    Export,
    SaveDraft(bool),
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

pub struct Review {
    pub id: String,
    pub sync: bool,
    pub task: bool,
    pub moves: Vec<transfers::MoveChoice>,
    pub cursor: usize,
}

impl Review {
    pub fn move_header(&self) -> Option<String> {
        let item = self.moves.get(self.cursor)?;
        let selected = self.moves.iter().filter(|m| m.selected).count();
        Some(trf!(
            "改名与回收  {}/{}  ·  已选 {} 组\n[{}] {}\n\n",
            self.cursor + 1,
            self.moves.len(),
            selected,
            if item.selected { "x" } else { " " },
            item.label
        ))
    }
}

pub enum Dialog {
    Notifications([bool; 3]),
    Form(Form),
    Confirm(String, Job),
    Choose(usize),
    Enroll {
        spaces: Vec<Value>,
        index: usize,
        saved: Vec<Value>,
    },
    Folders,
    Recovery,
    Links(usize),
    Tasks {
        id: String,
        scroll: usize,
    },
    Article {
        title: String,
        body: String,
        review: Option<Review>,
        scroll: usize,
    },
}

struct Scan {
    id: String,
    target: Value,
    next: Instant,
    polling: bool,
    cancel: bool,
    label: String,
}

pub struct Browser {
    scan: Option<Scan>,
    next_status: Option<Instant>,
    next_signal: Option<Instant>,
    last_list: Instant,
    revision: u64,
    pub draft: Draft,
    pub recovery: Vec<Value>,
    pub draft_index: usize,
    mount_after_login: bool,
    stop_pending: bool,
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
            scan: None,
            next_status: None,
            next_signal: None,
            last_list: Instant::now(),
            revision: 0,
            draft: Draft::default(),
            recovery: vec![],
            draft_index: 0,
            mount_after_login: false,
            stop_pending: false,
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
    pub fn writable(&self) -> bool {
        yes(&self.state["online"]) && yes(&self.state["writable"]) && !yes(&self.state["demo"])
    }

    fn sync_folder(&self, i: usize) -> Job {
        let row = &self.state["links"][i];
        if let Some(task) = rows(&self.state["tasks"]).iter().find(|t| {
            row["space"] == t["space"]
                && row["path"] == t["path"]
                && t["local"] == self.state["locations"][i]["local"]
        }) {
            return self.job("sync_prepare_review", json!({"id":task["id"]}));
        }
        self.job("sync_prepare", json!({"folder":i}))
    }

    fn manage(&mut self) {
        self.draft = Draft::active(&self.state, &self.path);
        if !self.draft.links.is_empty() {
            self.dialog = Some(Dialog::Folders);
        }
    }

    pub fn automatic(&self) -> bool {
        rows(&self.state["tasks"])
            .iter()
            .any(|task| yes(&task["active"]))
    }

    pub fn stop_after_current(&mut self) {
        if self.automatic() && self.busy.is_some() {
            self.stop_pending = true;
            self.busy = Some(tr("当前操作结束后停止自动同步"));
        }
    }

    // Scheduling lives in the engine. Read task status only when idle, and
    // never interrupt an unapproved plan or form.
    pub fn scan_label(&self) -> Option<&str> {
        self.scan.as_ref().map(|s| s.label.as_str())
    }

    pub fn cancel_scan(&mut self) {
        if let Some(scan) = &mut self.scan {
            scan.cancel = true;
        }
    }

    pub fn automatic_job(&mut self, now: Instant) -> Option<Job> {
        if self.busy.is_some() {
            return None;
        }
        if std::mem::take(&mut self.stop_pending) && self.automatic() {
            return Some(self.job("sync_stop", json!({})));
        }
        if self.dialog.is_none() {
            if let Some(scan) = &mut self.scan {
                if scan.cancel {
                    let id = scan.id.clone();
                    self.scan = None;
                    return Some(self.job("sync_cancel", json!({"scan":id})));
                }
                if scan.next <= now {
                    scan.polling = true;
                    let args = json!({"scan":scan.id,"target":scan.target});
                    return Some(self.job("sync_progress", args));
                }
            }
            if std::mem::take(&mut self.mount_after_login) {
                return Some(self.job("mount", json!({})));
            }
            if waiting(&self.state) && self.next_signal.is_some_and(|due| due <= now) {
                self.next_signal = Some(now + Duration::from_secs(2));
                return Some(self.job("check_restore", json!({})));
            }
            if self.view == View::Files && self.next_signal.is_some_and(|due| due <= now) {
                self.next_signal = Some(now + Duration::from_secs(2));
                return Some(self.job("folder_changes",json!({"revision":self.revision,
                    "space":self.state["space"], "age":now.saturating_duration_since(self.last_list).as_secs()})));
            }
        }
        if !matches!(self.dialog, None | Some(Dialog::Tasks { .. }))
            || !self.automatic()
            || self.next_status? > now
        {
            return None;
        }
        self.next_status = Some(now + STATUS_INTERVAL);
        let mut job = self.job("sync_status", json!({}));
        job.revisions = rows(&self.state["tasks"])
            .iter()
            .map(|task| (text(&task["id"]).to_owned(), num(&task["revision"])))
            .collect();
        Some(job)
    }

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
            revisions: vec![],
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
            review: None,
            scroll: 0,
        });
    }

    pub fn complete(&mut self, reply: Result<Reply, String>) {
        if reply.is_err() && self.scan.as_ref().is_some_and(|s| s.polling) {
            self.scan = None;
        }
        self.busy = None;
        let mut r = match reply {
            Ok(r) => r,
            Err(e) => {
                self.fail(e);
                return;
            }
        };
        if r.action == "sync_cancel" {
            self.scan = None;
            self.message = tr("扫描已取消").into();
            return;
        }
        if matches!(
            r.action,
            "sync_prepare" | "sync_prepare_review" | "sync_progress"
        ) {
            let mut scan = self
                .scan
                .take()
                .filter(|s| r.action == "sync_progress" && r.result["scan"] == s.id)
                .unwrap_or_else(|| Scan {
                    id: text(&r.result["scan"]).to_owned(),
                    target: r.result["target"].take(),
                    cancel: false,
                    polling: false,
                    next: Instant::now(),
                    label: String::new(),
                });
            scan.polling = false;
            scan.label = trf!(
                "Esc 取消扫描 · 本机 {} · NAS {} · 已核对 {}",
                num(&r.result["localCount"]),
                num(&r.result["remoteCount"]),
                num(&r.result["compared"])
            );
            scan.next = Instant::now() + Duration::from_millis(450);
            self.scan = Some(scan);
            self.message.clear();
            return;
        }
        if matches!(
            r.action,
            "sync_plan"
                | "sync_review"
                | "upload_plan"
                | "links_save"
                | "space"
                | "demo"
                | "offline"
                | "choose_spaces"
                | "sync_stop"
        ) && self.scan.take().is_some_and(|s| s.cancel)
            && matches!(r.action, "sync_plan" | "sync_review")
        {
            self.message = tr("扫描已取消").into();
            return;
        }
        let startup = self.state.is_null();
        let reset = r.operation_error.is_none()
            && matches!(r.action, "choose_spaces" | "demo" | "space" | "offline");
        let signal = r.action == "folder_changes";
        if signal && matches!(r.listing, Ok(Listing::Keep)) {
            return;
        }
        let status = r.action == "sync_status";
        if status {
            let current = r.state.as_ref().unwrap_or(&r.result);
            if let Some(message) = transfers::changes(&self.state, current) {
                self.error = message.1;
                self.message = message.0;
            }
            if r.state.is_none() {
                for key in ["tasks", "background", "sync"] {
                    self.state[key] = r.result[key].take();
                }
            }
        } else if !signal {
            self.message.clear();
            self.error = false;
        }
        let moved = reset || self.path != r.path || self.view != r.view;
        if let Some(state) = r.state {
            if matches!(r.listing, Ok(Listing::Keep))
                && state["evictionEpoch"] != self.state["evictionEpoch"]
            {
                self.listing_current = false;
            }
            self.state = state;
        } else if matches!(r.listing, Ok(Listing::Patch(_))) {
            self.state["stats"] = r.result["stats"].take();
        }
        if reset {
            self.mount_after_login = false;
            self.revision = 0;
        }
        if waiting(&self.state) {
            self.next_signal = (yes(&self.state["restoring"])
                || self.state["restoreIssue"] == "network")
                .then(|| Instant::now() + Duration::from_secs(2));
        } else if !yes(&self.state["online"])
            || yes(&self.state["demo"])
            || !yes(&self.state["perFolder"])
        {
            self.next_signal = None;
        } else if self.next_signal.is_none() || reset {
            self.next_signal = Some(Instant::now() + Duration::from_secs(2));
        }
        if !self.automatic() {
            self.next_status = None;
        } else if self.next_status.is_none() {
            self.next_status = Some(Instant::now() + STATUS_INTERVAL);
        }
        let mut warn = None;
        let incoming = match r.listing {
            Ok(Listing::Keep) => None,
            Ok(Listing::Plan) => {
                let task = r.action == "sync_review";
                let configured = r.action == "sync_plan"
                    && yes(&self.state["perFolder"])
                    && rows(&self.state["links"]).iter().enumerate().any(|(i, l)| {
                        l["mode"] == "sync"
                            && l["space"] == r.result["space"]
                            && l["path"] == r.result["path"]
                            && self.state["locations"][i]["local"] == r.result["local"]
                    });
                if moved
                    || (self.view != View::Files && !task && !configured)
                    || (!self.writable() && !task && !configured)
                    || (task
                        && !rows(&self.state["tasks"]).iter().any(|entry| {
                            entry["id"] == r.result["task"]
                                && entry["local"] == r.result["local"]
                                && entry["path"] == r.result["path"]
                        }))
                {
                    self.fail(tr("目录或连接已变化，请重新生成计划。"));
                    return;
                }
                let sync = r.action == "sync_plan" || task;
                self.dialog = Some(Dialog::Article {
                    title: if task {
                        tr("核对同步变更")
                    } else if sync {
                        tr("双向同步计划")
                    } else {
                        tr("上传计划")
                    }
                    .into(),
                    body: transfers::plan(&r.result, sync, &self.state),
                    scroll: 0,
                    review: (sync || num(&r.result["upload"]) > 0).then(|| Review {
                        id: text(&r.result["id"]).to_owned(),
                        moves: transfers::choices(&r.result).unwrap_or_default(),
                        cursor: 0,
                        task,
                        sync,
                    }),
                });
                return;
            }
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
                    warn = Some(tr("文件列表已变化，请按 r 刷新。").to_owned());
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
            if r.view == View::Files {
                self.last_list = Instant::now();
                if signal {
                    self.revision = num(&r.result["revision"]);
                }
            }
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
        if let Some(error) = r.operation_error {
            self.fail(error);
            return;
        }
        if status || signal {
            if let Some(e) = warn {
                self.fail(e);
            }
            return;
        }
        if r.action.starts_with("recovery_") {
            match r.action {
                "recovery_list" => {
                    self.recovery = rows(&r.result).to_vec();
                    self.draft_index = 0;
                    if self.recovery.is_empty() {
                        self.message = tr("没有待恢复的改动").into();
                    }
                }
                "recovery_compare" => {
                    if let Some(item) = self.recovery.get_mut(self.draft_index) {
                        item["result"] = r.result["result"].take();
                    }
                }
                "recovery_export" => self.message = tr("已另存副本").into(),
                _ => {
                    self.recovery = rows(&r.result["drafts"]).to_vec();
                    self.draft_index = self.draft_index.min(self.recovery.len().saturating_sub(1));
                    self.message = if r.result["resumed"] == false {
                        tr("已恢复登录，部分目录未挂载")
                    } else {
                        tr("草稿已归档")
                    }
                    .into();
                }
            }
            self.dialog = (!self.recovery.is_empty()).then_some(Dialog::Recovery);
            return;
        }
        self.message = match r.action {
            "authorize" if yes(&r.result["otpRequired"]) => {
                self.open_form(Purpose::Otp);
                if yes(&r.result["invalidOtp"]) {
                    self.error = true;
                    tr("验证码不正确").into()
                } else {
                    String::new()
                }
            }
            "authorize" => {
                let mut spaces = rows(&r.result["spaces"]).to_vec();
                if spaces.len() == 1 {
                    spaces[0]["selected"] = json!(true);
                }
                self.dialog = Some(Dialog::Enroll {
                    spaces,
                    index: 0,
                    saved: rows(&r.result["savedFolders"]).to_vec(),
                });
                clean(text(&r.result["warning"]))
            }
            "links_save" => {
                self.dialog = None;
                self.draft = Draft::default();
                tr("已保存挂载目录").into()
            }
            "channels" => tr("常规连接数已保存，下次连接生效").into(),
            "language" => tr("语言已更新").into(),
            "notification_settings" => tr("已保存通知与更新设置").into(),
            "remember_session" if yes(&self.state["remembered"]) => {
                tr("登录会话保存在系统密钥环").into()
            }
            "remember_session" => tr("已取消保持登录").into(),
            "notification_test" => tr("已交给桌面通知服务").into(),
            "check_update" => {
                self.error = yes(&r.result["failed"]);
                clean(text(&r.result["message"]))
            }
            "sync_stop" => {
                if matches!(self.dialog, Some(Dialog::Tasks { .. })) {
                    self.dialog = None;
                }
                tr("任务已移除，保留两端文件").into()
            }
            "sync_apply" => {
                let mut summary = transfers::summary(&r.result);
                let detail = rows(&r.result["issues"])
                    .iter()
                    .map(|v| clean(text(v)))
                    .collect::<Vec<_>>()
                    .join("\n");
                let moved = transfers::moved(&r.result);
                if !moved.is_empty() {
                    let recovery = if rows(&r.result["moved"])
                        .iter()
                        .any(|m| text(&m["action"]).starts_with("recycle_"))
                    {
                        tr("\n\n在原目录显示隐藏文件即可查看回收项。")
                    } else {
                        ""
                    };
                    self.article(
                        tr("移动与回收结果"),
                        format!("{summary}\n\n{moved}{recovery}\n{detail}"),
                    );
                } else if yes(&r.result["auto"]) {
                    if !detail.is_empty() {
                        summary.push_str(tr("  ·  t 查看详情"));
                    }
                } else if !detail.is_empty() {
                    self.article(tr("传输结果"), format!("{summary}\n\n{detail}"));
                }
                summary
            }
            "pin" => tr("已固定到本机").into(),
            "unpin" => tr("已取消固定").into(),
            "evict" => tr("已移除本地副本").into(),
            "limit" => tr("已更新缓存总上限").into(),
            "release" => trf!("已清理 {}", bytes(num(&r.result["bytes"]))),
            "mount" if yes(&self.state["perFolder"]) => tr("已挂载").into(),
            "mount" => trf!("已挂载 {}", clean(text(&self.state["mountpoint"]))),
            "unmount" => tr("已卸载").into(),
            "export" => tr("已另存副本").into(),
            "choose_spaces" => {
                self.dialog = None;
                self.mount_after_login =
                    self.draft.enrolling && rows(&self.state["links"]).iter().any(folders::mount);
                self.draft = Draft::default();
                tr("已成功连接").into()
            }
            "preview" => {
                let mut body = match text(&r.result["kind"]) {
                    "text" => text(&r.result["text"]).replace('\t', "    "),
                    "image" => tr("图片文件。按 Esc 返回，再按 x 另存副本后查看。").into(),
                    _ => tr("此格式暂不支持终端预览。按 Esc 返回，再按 x 另存副本。").into(),
                };
                if yes(&r.result["truncated"]) {
                    body.push_str(tr("\n\n… 内容已截断，另存副本后可查看完整文件。"));
                }
                if body.is_empty() {
                    body.push_str(tr("空文件"));
                }
                let path = text(&r.result["path"]);
                let name = path.rsplit('/').next().unwrap_or(path);
                self.article(trf!("文件预览   /   {name}", name = name), body);
                String::new()
            }
            "activity" => {
                let mut body = trf!(
                    "挂载目录  {}\n{}\n{}\n近期操作\n",
                    clean(text(&self.state["mountpoint"])),
                    clean(text(&self.state["mountReason"])),
                    transfers::activity(&self.state)
                );
                for e in rows(&self.state["activity"]) {
                    body.push_str(&format!(
                        "{}   {}\n",
                        text(&e["time"]),
                        clean(text(&e["message"]))
                    ));
                }
                self.article(tr("活动记录"), body);
                String::new()
            }
            _ => String::new(),
        };
        if waiting(&self.state) {
            self.message = if yes(&self.state["restoring"]) {
                tr("正在恢复连接").to_owned()
            } else {
                format!(
                    "{}  ·  r  {}",
                    clean(text(&self.state["loginNotice"])),
                    tr("立即重连")
                )
            };
            if yes(&self.state["needsConnection"]) || yes(&self.state["restoring"]) {
                warn = None;
            }
        } else if (startup || matches!(r.action, "check_restore" | "retry_restore"))
            && (self.state["hasSaved"] == false
                || yes(&self.state["needsConnection"])
                || self.state["restoreIssue"].is_string())
            && self.state["demo"] == false
            && self.state["online"] == false
        {
            self.open_form(Purpose::Login);
            // A missing offline root is expected after a cache reset.
            if yes(&self.state["needsConnection"]) {
                warn = None;
            }
        }
        if let Some(e) = warn {
            self.fail(e);
        }
    }

    fn open_form(&mut self, purpose: Purpose) {
        let last = &self.state["last"];
        let fields = match purpose {
            Purpose::Sync => vec![Field::new(tr("本机目录"), "")],
            Purpose::Upload => vec![Field::new(tr("本机文件"), "")],
            Purpose::Filter => vec![Field::new(tr("文件名"), &self.query)],
            Purpose::SaveDraft(_) => {
                let name = self
                    .recovery
                    .get(self.draft_index)
                    .map(|row| text(&row["path"]))
                    .and_then(|p| std::path::Path::new(p).file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("draft");
                vec![Field::new(tr("目标路径"), format!("~/{}", clean(name)))]
            }
            Purpose::Export => {
                let name = self
                    .current()
                    .map(|e| clean(text(&e["name"])))
                    .unwrap_or_default();
                vec![Field::new(tr("目标路径"), format!("~/{name}"))]
            }
            Purpose::Limit => vec![Field::new(
                tr("上限 MiB"),
                num(&self.state["stats"]["limit"])
                    .div_ceil(1048576)
                    .to_string(),
            )],
            Purpose::Channels => vec![Field::new(
                tr("连接数"),
                self.state["channels"]
                    .as_u64()
                    .unwrap_or_else(|| pinedock_core::channels_default() as u64)
                    .to_string(),
            )],
            Purpose::Location(add) => {
                let existing = &self.draft.links[self.draft.index];
                let path = if add {
                    if existing["space"] == self.state["space"] && !self.draft.enrolling {
                        self.path.as_str()
                    } else {
                        "/"
                    }
                } else {
                    text(&existing["path"])
                };
                let dest = if add {
                    path.rsplit('/').next().unwrap_or("")
                } else {
                    existing["local"]
                        .as_str()
                        .unwrap_or_else(|| text(&existing["name"]))
                };
                vec![
                    Field::new(tr("远端目录"), path),
                    Field::new(tr("本地位置"), dest),
                ]
            }
            Purpose::Link(i) => {
                let existing = rows(&self.state["links"]).get(i);
                let path = existing.map_or(self.path.as_str(), |s| text(&s["path"]));
                let name = existing.map_or_else(
                    || path.rsplit('/').next().unwrap_or(""),
                    |s| text(&s["name"]),
                );
                vec![
                    Field::new(tr("远端目录"), path),
                    Field::new(tr("本地目录名"), name),
                ]
            }
            Purpose::Otp => vec![Field::secret(tr("验证码"))],
            Purpose::Login => vec![
                Field::new(tr("主机 / IP"), text(&last["host"])),
                Field::new(
                    tr("端口"),
                    last["port"].as_u64().unwrap_or(6690).to_string(),
                ),
                Field::new(tr("用户名"), text(&last["username"])),
                Field::secret(tr("密码")),
                Field::new(tr("TLS 域名"), text(&last["server_name"])),
            ],
        };
        self.dialog = Some(Dialog::Form(Form::new(purpose, fields)));
    }

    fn submit(&mut self, f: &Form) -> Result<Option<Job>, String> {
        let v = |i: usize| f.fields[i].value.as_str();
        Ok(match f.purpose {
            Purpose::Upload | Purpose::Sync => {
                let action = if f.purpose == Purpose::Upload {
                    "upload_plan"
                } else {
                    "sync_plan"
                };
                Some(self.job(
                    action,
                    json!({"local":transfers::absolute(v(0))?,"path":self.path}),
                ))
            }
            Purpose::Filter => {
                self.query = v(0).to_string();
                self.selected = 0;
                self.top = 0;
                self.filter();
                None
            }
            Purpose::Channels => {
                let channels = v(0)
                    .parse::<usize>()
                    .ok()
                    .filter(|n| {
                        (pinedock_core::MIN_CHANNELS..=pinedock_core::MAX_CHANNELS).contains(n)
                    })
                    .ok_or(tr("常规连接数应在 3 到 16 之间。"))?;
                Some(self.job("channels", json!({"channels":channels})))
            }
            Purpose::Location(add) => {
                self.draft.save_location(add, v(0), v(1))?;
                self.dialog = Some(Dialog::Folders);
                None
            }
            Purpose::Link(i) => {
                let mut links = rows(&self.state["links"]).to_vec();
                let space = links.get(i).map_or(&self.state["space"], |l| &l["space"]);
                let link = json!({"space":space,"path":v(0),"name":v(1)});
                if i == links.len() {
                    links.push(link)
                } else {
                    links[i] = link;
                }
                Some(self.job("links_save", json!({"links":links})))
            }
            Purpose::Otp => {
                let otp = v(0).trim();
                if otp.is_empty() {
                    return Err(tr("请输入动态验证码。").into());
                }
                Some(self.reset("verify_otp", json!({"otp":otp})))
            }
            Purpose::Login => {
                let port = v(1)
                    .parse::<u16>()
                    .ok()
                    .filter(|&p| p > 0)
                    .ok_or(tr("端口应为 1 至 65535。"))?;
                if v(0).trim().is_empty() || v(2).trim().is_empty() || v(3).is_empty() {
                    return Err(tr("请填写主机、用户名和密码。").into());
                }
                Some(self.reset("connect",json!({"host":v(0).trim(),"port":port,"username":v(2).trim(),"password":v(3),"server_name":v(4).trim()})))
            }
            Purpose::Limit => {
                let limit = v(0)
                    .parse::<u64>()
                    .ok()
                    .filter(|&n| (1..=1 << 40).contains(&n))
                    .ok_or(tr("请输入有效的正整数。"))?;
                Some(self.job("limit", json!({"limit":limit*1048576})))
            }
            Purpose::SaveDraft(keep) => {
                let row = self
                    .recovery
                    .get(self.draft_index)
                    .ok_or(tr("请选择文件。"))?;
                let dest = transfers::absolute(v(0))?;
                Some(self.job(
                    if keep {
                        "recovery_keep"
                    } else {
                        "recovery_export"
                    },
                    json!({"id":row["id"],"dest":dest}),
                ))
            }
            Purpose::Export => {
                let mut kw = file_args(self.current().ok_or(tr("请选择文件。"))?);
                let dest = transfers::absolute(v(0))?;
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
        if code == Esc && self.dialog.is_none() && self.scan.is_some() {
            self.cancel_scan();
            return self.automatic_job(Instant::now());
        }
        if let Some(mut dialog) = self.dialog.take() {
            if code == Esc {
                match dialog {
                    Dialog::Form(Form {
                        purpose: Purpose::Otp,
                        ..
                    })
                    | Dialog::Enroll { .. } => return Some(self.job("cancel_login", json!({}))),
                    Dialog::Form(Form {
                        purpose: Purpose::Location(_),
                        ..
                    }) => self.dialog = Some(Dialog::Folders),
                    Dialog::Form(Form {
                        purpose: Purpose::SaveDraft(_),
                        ..
                    }) => self.dialog = Some(Dialog::Recovery),
                    Dialog::Folders if self.draft.enrolling => {
                        let draft = std::mem::take(&mut self.draft);
                        self.dialog = Some(Dialog::Enroll {
                            spaces: draft.spaces,
                            index: 0,
                            saved: draft.links,
                        });
                    }
                    Dialog::Folders => self.draft = Draft::default(),
                    _ => {}
                }
                return None;
            }
            match &mut dialog {
                Dialog::Enroll {
                    spaces,
                    index,
                    saved,
                } => match code {
                    Char(' ') => {
                        if let Some(s) = spaces.get_mut(*index) {
                            s["selected"] = json!(!yes(&s["selected"]));
                        }
                    }
                    Char('q') => return Some(self.job("cancel_login", json!({}))),
                    Char('b') if saved.is_empty() => {
                        if spaces.iter().any(|s| yes(&s["selected"])) {
                            let draft = Draft::setup(spaces, &[], false);
                            let args = draft.args(&self.state);
                            self.dialog = Some(dialog);
                            return Some(self.reset("choose_spaces", args));
                        }
                        self.fail(tr("请选择空间。"));
                    }
                    Enter => {
                        if spaces.iter().any(|s| yes(&s["selected"])) {
                            self.draft = Draft::setup(
                                spaces,
                                saved,
                                text(&self.state["mountReason"]).is_empty(),
                            );
                            self.dialog = Some(Dialog::Folders);
                            return None;
                        }
                        self.fail(tr("请选择空间。"));
                    }
                    _ => {
                        *index =
                            movement(code, *index, self.page).min(spaces.len().saturating_sub(1))
                    }
                },
                Dialog::Recovery => {
                    let row = self.recovery.get(self.draft_index)?;
                    let kw = json!({"id":row["id"]});
                    match code {
                        Char('q') | Backspace => return None,
                        Char('r') => return Some(self.job("recovery_list", json!({}))),
                        Char('v') if yes(&row["comparable"]) => {
                            self.recovery[self.draft_index]["result"] = Value::Null;
                            self.dialog = Some(Dialog::Recovery);
                            return Some(self.job("recovery_compare", kw));
                        }
                        Char('a') if row["result"] == "same" => {
                            self.recovery[self.draft_index]["result"] = Value::Null;
                            self.dialog = Some(Dialog::Recovery);
                            return Some(self.job("recovery_resolve", kw));
                        }
                        Char('x' | 'b') => {
                            self.open_form(Purpose::SaveDraft(code == Char('b')));
                            return None;
                        }
                        _ => {
                            self.draft_index =
                                movement(code, self.draft_index, 1).min(self.recovery.len() - 1)
                        }
                    }
                }
                Dialog::Folders => {
                    let i = self.draft.index;
                    let link = &self.draft.links[i];
                    let live = !self.draft.enrolling && !self.draft.dirty;
                    let mounted = live && yes(&self.state["locations"][i]["mounted"]);
                    match code {
                        Char('q') => {
                            let enrolling = std::mem::take(&mut self.draft).enrolling;
                            return enrolling.then(|| self.job("cancel_login", json!({})));
                        }
                        Char('a') | Char('e') if !mounted || code == Char('a') => {
                            self.open_form(Purpose::Location(code == Char('a')));
                            return None;
                        }
                        Char(d @ '1'..='5') if !mounted => {
                            if let Err(e) = self.draft.mode(d, &self.state) {
                                self.fail(e);
                            }
                        }
                        Char('x') if !mounted => {
                            if self
                                .draft
                                .links
                                .iter()
                                .filter(|l| l["space"] == link["space"])
                                .count()
                                <= 1
                            {
                                self.fail(tr("请为每个空间选择工作模式。"));
                            } else {
                                self.draft.links.remove(i);
                                self.draft.dirty = true;
                                self.draft.index = i.min(self.draft.links.len() - 1);
                            }
                        }
                        Char('m') if live && folders::mount(link) => {
                            let action = if mounted { "unmount" } else { "mount" };
                            self.dialog = Some(Dialog::Folders);
                            return Some(self.job(action, json!({"folder":i})));
                        }
                        Char('y') if live && link["mode"] == "sync" => {
                            self.draft = Draft::default();
                            return Some(self.sync_folder(i));
                        }
                        Enter => {
                            if live {
                                self.draft = Draft::default();
                                return None;
                            }
                            let args = self.draft.args(&self.state);
                            self.dialog = Some(Dialog::Folders);
                            return Some(if self.draft.enrolling {
                                self.reset("choose_spaces", args)
                            } else {
                                self.job("links_save", args)
                            });
                        }
                        _ => {
                            self.draft.index =
                                movement(code, i, self.page).min(self.draft.links.len() - 1)
                        }
                    }
                }
                Dialog::Links(i) => {
                    let mut links = rows(&self.state["links"]).to_vec();
                    match code {
                        Char('q') => return None,
                        Char('a') | Enter if !yes(&self.state["mounted"]) => {
                            self.open_form(Purpose::Link(if code == Enter {
                                *i
                            } else {
                                links.len()
                            }));
                            return None;
                        }
                        Char('x') if !yes(&self.state["mounted"]) && links.len() > 1 => {
                            links.remove(*i);
                            return Some(self.job("links_save", json!({"links":links})));
                        }
                        _ => *i = movement(code, *i, self.page).min(links.len().saturating_sub(1)),
                    }
                }
                Dialog::Notifications(flags) => match code {
                    Char(digit @ '1'..='3') => {
                        let index = digit as usize - '1' as usize;
                        flags[index] = !flags[index];
                    }
                    Char('q') | Backspace => return None,
                    Enter => {
                        let [alerts, summary, updates] = *flags;
                        return Some(self.job(
                            "notification_settings",
                            json!({ "alerts":alerts,"summary":summary,"updates":updates }),
                        ));
                    }
                    Char('t' | 'u') if key.kind == crossterm::event::KeyEventKind::Press => {
                        self.dialog = Some(dialog);
                        let name = if code == Char('t') {
                            "notification_test"
                        } else {
                            "check_update"
                        };
                        return Some(self.job(name, json!({})));
                    }
                    _ => {}
                },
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
                Dialog::Confirm(_, pending) => {
                    if (code == Char('y') || (code == Char('Y') && pending.action != "sync_apply"))
                        && key.kind == crossterm::event::KeyEventKind::Press
                        && !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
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
                Dialog::Tasks { id, scroll } => {
                    let tasks = rows(&self.state["tasks"]);
                    let at = tasks.iter().position(|t| t["id"] == *id)?;
                    match code {
                        Char('q') | Backspace => return None,
                        Left | Right | Tab | BackTab => {
                            let step = if matches!(code, Left | BackTab) {
                                tasks.len() - 1
                            } else {
                                1
                            };
                            *id = text(&tasks[(at + step) % tasks.len()]["id"]).to_owned();
                            *scroll = 0;
                        }
                        Char('r') if !id.is_empty() && yes(&self.state["online"]) => {
                            return Some(self.job(
                                if yes(&self.state["perFolder"]) {
                                    "sync_prepare_review"
                                } else {
                                    "sync_review"
                                },
                                json!({"id":id}),
                            ));
                        }
                        Char('x') if !id.is_empty() => {
                            let pair = &tasks[at];
                            let action = if yes(&pair["active"]) {
                                tr("停止任务")
                            } else {
                                tr("移除记录")
                            };
                            let prompt = trf!(
                                "{}  ·  保留两端文件\n{}  ↔  {}",
                                action,
                                clean(text(&pair["local"])),
                                clean(text(&pair["path"]))
                            );
                            self.dialog = Some(Dialog::Confirm(
                                prompt,
                                self.job("sync_stop", json!({"id":id})),
                            ));
                            return None;
                        }
                        Char('Y') => return Some(self.job("sync_stop", json!({}))),
                        _ => *scroll = movement(code, *scroll, self.page),
                    }
                }
                Dialog::Article { scroll, review, .. } => {
                    if let Some(plan) = review
                        && !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && key.kind == crossterm::event::KeyEventKind::Press
                    {
                        let n = plan.moves.len();
                        if n > 0 && matches!(code, Left | Right | Tab | BackTab | Char(' ')) {
                            if code == Char(' ') {
                                let entry = &mut plan.moves[plan.cursor];
                                entry.selected = !entry.selected;
                            } else {
                                let step = if matches!(code, Left | BackTab) {
                                    n - 1
                                } else {
                                    1
                                };
                                plan.cursor = (plan.cursor + step) % n;
                            }
                            *scroll = 0;
                            self.dialog = Some(dialog);
                            return None;
                        }
                        let auto = plan.task || (code == Char('t') && plan.sync);
                        if code == Char('y') || (code == Char('t') && plan.sync) {
                            let selected: Vec<_> = plan
                                .moves
                                .iter()
                                .enumerate()
                                .filter(|(_, m)| m.selected)
                                .map(|(i, _)| i)
                                .collect();
                            let mut args = json!({"id":plan.id,"auto":auto});
                            let mut prompt = String::new();
                            if !selected.is_empty() {
                                args["reviews"] = json!(selected);
                                let count = plan
                                    .moves
                                    .iter()
                                    .filter(|m| m.selected)
                                    .fold(0u64, |sum, m| sum.saturating_add(m.count));
                                let warning =
                                    if plan.moves.iter().any(|m| m.selected && m.recycle_remote) {
                                        tr("含回收 NAS 原件。")
                                    } else {
                                        ""
                                    };
                                prompt = trf!(
                                    "确认移动 {} 组，共 {count} 项。{warning}未勾选的变更保留原样。\n",
                                    selected.len(),
                                    count = count,
                                    warning = warning
                                );
                            }
                            let job = self.job("sync_apply", args);
                            if auto {
                                let mode = if yes(&self.state["background"]) {
                                    tr("退出终端后后台服务继续运行。")
                                } else {
                                    tr("退出终端后停止。")
                                };
                                prompt.push_str(&trf!("现在同步，后续新增和单边修改将自动传输，改名和回收仍需核对。{mode}切换服务器或断开连接后停止全部任务。", mode=mode));
                            }
                            if !prompt.is_empty() {
                                self.dialog = Some(Dialog::Confirm(prompt, job));
                                return None;
                            }
                            return Some(job);
                        }
                    }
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
            Char('?') => self.article(tr("快捷键"), tr(HELP)),
            Char('c') => self.open_form(Purpose::Login),
            Char('C') => self.open_form(Purpose::Channels),
            Char('L') => {
                let language = match text(&self.state["language"]) {
                    "zh-CN" => "en",
                    "en" => "system",
                    _ => "zh-CN",
                };
                return Some(self.job("language", json!({"language":language})));
            }
            Char('M') if yes(&self.state["hasSaved"]) && !yes(&self.state["demo"]) => {
                if yes(&self.state["perFolder"]) {
                    self.manage()
                } else {
                    self.dialog = Some(Dialog::Links(0))
                }
            }
            Char('o') => {
                if yes(&self.state["hasSaved"]) {
                    return Some(self.reset("offline", json!({})));
                }
                self.fail(tr("还没有上次连接记录，按 c 登录。"));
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
            Char('K') => {
                let enabled = !yes(&self.state["remembered"]);
                if enabled && (!yes(&self.state["online"]) || !yes(&self.state["canRemember"])) {
                    self.fail(tr("无法使用系统密钥环"));
                } else {
                    return Some(self.job("remember_session", json!({"enabled": enabled})));
                }
            }
            Char('D') => return Some(self.job("recovery_list", json!({}))),
            Char('a') => return Some(self.job("activity", json!({}))),
            Char('t') => {
                if let Some(task) = rows(&self.state["tasks"]).first() {
                    self.dialog = Some(Dialog::Tasks {
                        id: text(&task["id"]).to_owned(),
                        scroll: 0,
                    });
                } else {
                    self.message = tr("暂无任务。在目标目录按 y 添加双向同步。").into();
                }
            }
            Char('r') if waiting(&self.state) => {
                return Some(self.job("retry_restore", json!({})));
            }
            Char('r') => {
                return Some(Job {
                    refresh: true,
                    ..self.job("", json!({}))
                });
            }
            Char('/') => self.open_form(Purpose::Filter),
            Char('l') => self.open_form(Purpose::Limit),
            Char('n') => {
                let prefs = &self.state["notifications"];
                self.dialog = Some(Dialog::Notifications([
                    prefs["alerts"].as_bool().unwrap_or(true),
                    yes(&prefs["summary"]),
                    yes(&prefs["updates"]),
                ]));
            }
            Char('u' | 'y')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if self.view != View::Files {
                    self.fail(tr("请先按 1 回到文件列表，再选择目标目录。"));
                } else if code == Char('y') && yes(&self.state["perFolder"]) {
                    if let Some(i) = rows(&self.state["links"]).iter().position(|l| {
                        l["mode"] == "sync" && folders::contains(l, &self.state, &self.path)
                    }) {
                        return Some(self.sync_folder(i));
                    }
                    self.manage();
                } else if !self.writable()
                    || (yes(&self.state["perFolder"])
                        && !rows(&self.state["links"]).iter().any(|l| {
                            folders::writes(l) && folders::contains(l, &self.state, &self.path)
                        }))
                {
                    self.fail(tr(
                        "请按 c 登录可写的 Drive 空间。演示与离线模式不能上传或同步。",
                    ));
                } else {
                    self.open_form(if code == Char('u') {
                        Purpose::Upload
                    } else {
                        Purpose::Sync
                    });
                }
            }
            Char('Y') => {
                if !rows(&self.state["tasks"]).is_empty() {
                    return Some(self.job("sync_stop", json!({})));
                }
                self.fail(tr("当前没有自动同步任务。"));
            }
            Char('U') => {
                self.dialog = Some(Dialog::Confirm(
                    tr("仅清理当前空间未固定的缓存。离线时，这些文件将无法打开。").into(),
                    self.job("release", json!({})),
                ))
            }
            Char('m') => {
                if yes(&self.state["perFolder"]) {
                    self.manage();
                } else if yes(&self.state["mounted"]) {
                    self.dialog = Some(Dialog::Confirm(
                        tr("卸载当前只读目录？").into(),
                        self.job("unmount", json!({})),
                    ));
                } else if !text(&self.state["mountReason"]).is_empty() {
                    self.article(tr("无法挂载"), text(&self.state["mountReason"]).to_owned());
                } else {
                    let msg = trf!(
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
                    self.fail(tr("请先选择一个文件。"));
                    return None;
                }
                let kw = file_args(e);
                let stale = yes(&e["stale"]);
                let pinned = yes(&e["pinned"]);
                let cached = yes(&e["cached"]);
                match code {
                    Enter | Right => return Some(self.job("preview", kw)),
                    Char('x') => self.open_form(Purpose::Export),
                    Char('p') if stale => self.fail(tr("已保留旧版本，按 x 另存副本或按 e 删除。")),
                    Char('p') => {
                        return Some(self.job(if pinned && cached { "unpin" } else { "pin" }, kw));
                    }
                    Char('e') if pinned && !stale => self.fail(tr("请先按 p 取消固定。")),
                    Char('e') if !cached => self.fail(tr("此文件还没有本地缓存。")),
                    Char('e') => {
                        let verb = if stale {
                            tr("此旧版可能只存在于本机。确认永久删除旧版？")
                        } else {
                            tr("清除此文件的本地缓存？")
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
r               刷新目录，等待网络时立即重连
Shift+D         待恢复的修改

本机副本
1 / 2 / 3       文件、已固定、本机缓存
f / v           切换已固定或缓存视图
p               固定文件，或取消固定
x               另存副本到新文件
e               清除此文件的缓存或删除旧版
Shift+U         清理当前空间未固定的缓存
l               设置所有空间的缓存总上限
n               通知与更新，t 测试通知，u 检查正式版
Shift+K         开启或取消保持登录

上传与同步
u               上传本机文件到当前 Drive 目录，跳过同名文件
y               打开当前目录对应的同步计划
计划中按 y 执行一次，按 t 后再次确认可启用自动同步。
t               查看任务，左右切换，r 核对变更，x 停止任务\n改名与回收用左右键切换，空格勾选，y 确认。回收项保留在原目录。
Shift+Y         停止全部自动同步，不会中断当前操作
前台运行时退出终端会停止自动同步。后台服务会继续同步。
切换服务器或断开连接会停止全部任务。
双向同步会跳过冲突。后续新增和单边修改自动传输，改名与回收仍需核对。

连接
c               连接 Synology Drive
s               切换空间
o               断开并打开上次连接的离线副本
Shift+C         设置共享连接数（3–16）
Shift+L         切换语言（系统、中文、英文）
Shift+M         设置文件夹。1 按需只读，2 按需双向，3 仅浏览，4 手动上传，5 全量双向
e / a / x       在文件夹设置中编辑位置、添加或移除映射
m               在文件夹设置中挂载或卸载选中目录
a               查看挂载状态、自动同步目录及冲突记录
q               退出 PineDock

输入框内 Tab 切换字段，Ctrl U 清空当前字段。";
