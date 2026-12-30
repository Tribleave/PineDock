// SPDX-License-Identifier: MIT
//! Shared synchronous command surface for desktop, terminal and FUSE.
use crate::i18n::tr;
#[macro_use]
pub mod i18n;
pub mod autostart;
mod cache;
mod connection;
mod document;
mod links;
mod mount;
mod notifications;
mod pairing;
mod recovery;
mod resume;
pub mod service;
/// Shared 64 px, unpremultiplied RGBA app artwork for notifications and the tray.
pub const ICON_RGBA: &[u8; 64 * 64 * 4] =
    include_bytes!(concat!(env!("OUT_DIR"), "/notification.rgba"));
mod shared;
mod source;
mod watch;
use shared::Shared;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use cache::{Cache, Entry};
use mount::Mount;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use source::{Drive, Profile, Source, Space};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

type Result<T> = std::result::Result<T, String>;
const MIB: i64 = 1024 * 1024;
const TTL: Duration = Duration::from_secs(30);

fn local<T>(r: io::Result<T>) -> Result<T> {
    r.map_err(|e| trf!("本地读写失败，请检查路径、权限和剩余空间。({})", e.kind()))
}

fn check_path(path: &str) -> Result<()> {
    if path == "/"
        || (path.starts_with('/')
            && !path.contains('\0')
            && path[1..].split('/').all(|s| !matches!(s, "" | "." | "..")))
    {
        Ok(())
    } else {
        Err(tr("需要规范的 Drive 绝对路径。").into())
    }
}

fn field<'a>(kw: &'a Value, name: &str) -> Result<&'a str> {
    kw.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| tr("操作参数不完整。").into())
}
fn number(v: &Value) -> Result<i64> {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .ok_or_else(|| tr("数值无效。").into())
}

// Persist a strictly typed allowlist. Passwords, OTPs, session tokens and
// protocol responses are never part of either settings or activity records.
#[derive(Clone, Serialize, Deserialize)]
struct Settings {
    #[serde(default)]
    language: i18n::Language,
    #[serde(default)]
    notifications: notifications::Preferences,
    #[serde(default)]
    releases: notifications::History,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remember: Option<resume::Bookmark>,
    last: Option<Profile>,
    #[serde(default)]
    reference: Option<String>,
    #[serde(default = "read_only_default")]
    read_only: bool,
    #[serde(default = "channels_default")]
    channels: usize,
    #[serde(default)]
    links: Vec<links::Link>,
    spaces: Vec<Space>,
    space: String,
    sample_v1: bool,
    limit: i64,
}
fn read_only_default() -> bool {
    true
}
pub const MIN_CHANNELS: usize = sproto::client::MaxChannels::METADATA_RESERVE + 1;
pub const MAX_CHANNELS: usize = 16;
pub fn channels_default() -> usize {
    sproto::client::MaxChannels::default().0
}
fn checked_channels(value: &Value) -> Result<usize> {
    usize::try_from(number(value)?)
        .ok()
        .filter(|n| (MIN_CHANNELS..=MAX_CHANNELS).contains(n))
        .ok_or_else(|| tr("常规连接数应在 3 到 16 之间。").into())
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            notifications: notifications::Preferences::default(),
            releases: notifications::History::default(),
            remember: None,
            last: None,
            language: i18n::Language::default(),
            reference: None,
            read_only: true,
            channels: channels_default(),
            links: Vec::new(),
            spaces: vec![],
            space: String::new(),
            sample_v1: false,
            limit: 2048 * MIB,
        }
    }
}

impl Settings {
    fn load(root: &Path) -> Result<Self> {
        let path = root.join("preferences.json");
        if path.is_symlink() {
            return Err(tr("设置文件不能是符号链接。").into());
        }
        if !local(path.try_exists())? {
            return Ok(Self::default());
        }
        let prefs: Self = serde_json::from_reader(local(File::open(path))?)
            .map_err(|_| tr("无法解析偏好设置。"))?;
        if !(MIN_CHANNELS..=MAX_CHANNELS).contains(&prefs.channels)
            || !(1..=1i64 << 60).contains(&prefs.limit)
            || (prefs.last.is_some() && !prefs.spaces.iter().any(|s| s.id == prefs.space))
        {
            return Err(tr("已保存的空间或缓存配置无效。").into());
        }
        if !prefs.links.is_empty() {
            links::validate(&prefs.links, &prefs.spaces)?;
        }
        Ok(prefs)
    }
    fn scoped(&self) -> bool {
        links::scoped(&self.links)
    }
    fn allows(&self, space: &str, path: Option<&str>) -> bool {
        !self.read_only
            && (!self.scoped()
                || self.links.iter().any(|l| {
                    l.space == space
                        && l.writes()
                        && path.is_none_or(|p| Path::new(p).starts_with(&l.path))
                }))
    }
    fn scope(&self) -> String {
        self.scope_for(&self.space)
    }
    fn scope_for(&self, space: &str) -> String {
        let data = json!([self.last, space]);
        format!("{:x}", Sha256::digest(data.to_string().as_bytes()))
    }
}

pub(crate) struct Engine {
    root: PathBuf,
    cache: Cache,
    source: Source,
    settings: Settings,
    fresh: HashMap<String, (Instant, u64)>,
    pending: HashSet<String>,
    generation: u64,
    revisions: HashMap<String, u64>,
    activity: VecDeque<Value>,
    recoveries: HashSet<PathBuf>,
}

impl Engine {
    fn save(&mut self, pending: Settings) -> Result<()> {
        let mut tmp = local(NamedTempFile::new_in(&self.root))?;
        serde_json::to_writer_pretty(&mut tmp, &pending).map_err(|_| tr("无法保存偏好设置。"))?;
        local(tmp.as_file().sync_all())?;
        local(
            tmp.persist(self.root.join("preferences.json"))
                .map_err(|e| e.error),
        )?;
        self.settings = pending;
        Ok(())
    }
    fn log(&mut self, message: &str) {
        self.activity.push_front(
            json!({"time":chrono::Local::now().format("%H:%M:%S").to_string(),"message":message}),
        );
        self.activity.truncate(120);
    }
    fn demo(&self) -> bool {
        matches!(self.source, Source::Demo)
    }
    fn space(&self) -> &str {
        if self.demo() {
            "home"
        } else {
            &self.settings.space
        }
    }
    fn scope(&self) -> String {
        if self.demo() {
            "sample:v1".into()
        } else {
            self.settings.scope()
        }
    }
    fn version(&self, scope: &str) -> (u64, u64) {
        (
            self.generation,
            self.revisions.get(scope).copied().unwrap_or_default(),
        )
    }

    // Committing a change in one team must not interrupt reads in a different
    // team. Directory keys are a fixed-length account/view digest plus a path.
    fn invalidate(&mut self, scope: &str) {
        let revision = self.revisions.entry(scope.to_owned()).or_default();
        *revision = revision.wrapping_add(1);
        self.pending.retain(|key| !key.starts_with(scope));
        self.fresh.retain(|key, _| !key.starts_with(scope));
    }

    fn reset_session(&mut self) {
        self.revisions.clear();
        self.generation = self.generation.wrapping_add(1);
        self.pending.clear();
        self.fresh.clear();
    }

    fn select(&mut self, source: Source) -> Result<()> {
        if matches!(source, Source::Offline) && self.settings.last.is_none() {
            return Err(tr("还没有保存的 NAS 连接。").into());
        }
        self.source = source;
        self.activity.clear();
        self.reset_session();
        match self.source {
            Source::Demo => {
                self.log(tr("已打开本地演示空间"));
                if !self.settings.sample_v1 {
                    let scope = self.scope();
                    self.cache
                        .remember(&scope, "/", Source::Demo.listing("home", "/")?)?;
                    self.fresh
                        .insert(format!("{}/", self.scope()), (Instant::now(), 0));
                    for path in ["/山径徒步计划.md", "/拍摄器材清单.csv", "/林间声音笔记.txt"]
                    {
                        let e = self.cache.lookup(&self.scope(), path, None)?;
                        self.cache.acquire(
                            &e,
                            !path.ends_with(".txt"),
                            &Source::Demo,
                            "home",
                            self.settings.limit,
                        )?;
                    }
                    self.save(Settings {
                        sample_v1: true,
                        ..self.settings.clone()
                    })?;
                }
            }
            Source::Drive(_) => {
                self.log(
                    if self.source.writable(self.space())
                        && self.settings.allows(self.space(), None)
                    {
                        tr("已连接 Drive，可预览上传和双向同步计划")
                    } else {
                        tr("已连接 Drive，当前空间为只读")
                    },
                );
                self.fresh
                    .insert(format!("{}/", self.scope()), (Instant::now(), 0));
            }
            Source::Offline => self.log(tr("已切换到离线副本")),
        }
        Ok(())
    }
    fn entry(&self, kw: &Value) -> Result<Entry> {
        self.cache
            .lookup(&self.scope(), field(kw, "path")?, Some(field(kw, "rev")?))
    }
    fn state(&self) -> Result<Value> {
        let last = self.settings.last.clone().unwrap_or_else(|| Profile {
            host: String::new(),
            port: 6690,
            username: String::new(),
            server_name: String::new(),
        });
        let pending = self.recoveries.iter().filter(|p| p.is_file()).count();
        let history = self.root.join("history");
        // A saved server is still useful for prefilling login after the
        // cache was cleared. An indexed, empty root is a valid offline view.
        let needs_connection = matches!(self.source, Source::Offline)
            && (self.settings.last.is_none() || !self.cache.indexed(&self.scope(), "/")?);
        let spaces = if self.demo() {
            json!([{"id":"home","name":tr("个人空间")}])
        } else {
            Value::Array(self.settings.spaces.iter().map(|space|json!({"name":if space.personal{tr("我的文件")}else{&space.name},"id":space.id,"personal":space.personal,"writable":self.source.writable(&space.id)})).collect())
        };
        Ok(json!({
            "language":self.settings.language, "systemLanguage":i18n::system(),
            "needsConnection":needs_connection,
            "pendingEdits":pending,
            "recoveryFolder": (pending>0).then(||self.root.join("pending")),
            "historyFolder": (!history.is_symlink() && history.is_dir()).then_some(history),
            "readOnly":self.settings.read_only,"channels":self.settings.channels,
            "channelPolicy":{"min":MIN_CHANNELS,"max":MAX_CHANNELS,"default":channels_default(),
               "reserved":sproto::client::MaxChannels::METADATA_RESERVE},
            "activeChannels":if let Source::Drive(d)=&self.source{Some(d.channels)}else{None},
            "canImport":connection::can_import(), "reference":self.settings.reference,
            "links":if self.demo(){json!([])}else{json!(self.settings.links)},
            "profile":if self.demo(){tr("演示空间")}else{last.host.as_str()},
            "demo":self.demo(),"online":!matches!(self.source,Source::Offline),
            "spaces":spaces,"space":self.space(),"stats":self.cache.stats(&self.scope(),self.settings.limit)?,
            "evictionEpoch":self.cache.eviction_epoch(),"activity":self.activity,"last":last,"hasSaved":self.settings.last.is_some(),"nativeReady":true
        }))
    }

    // Validate both proposed changes before replacing preferences. In particular,
    // editing only the network budget must never run a cache eviction pass.
    fn save_budgets(&mut self, channels: Option<&Value>, limit: Option<&Value>) -> Result<()> {
        let channels = channels
            .map(checked_channels)
            .transpose()?
            .unwrap_or(self.settings.channels);
        let limit = limit
            .map(number)
            .transpose()?
            .unwrap_or(self.settings.limit);
        if !(1..=1i64 << 60).contains(&limit) {
            return Err(tr("缓存容量无效。").into());
        }
        let cache_changed = limit != self.settings.limit;
        if !cache_changed && channels == self.settings.channels {
            return Ok(());
        }
        self.save(Settings {
            channels,
            limit,
            ..self.settings.clone()
        })?;
        if cache_changed {
            self.cache.trim(limit, None)?;
            self.log(tr("已更新缓存上限"));
        }
        Ok(())
    }

    fn command(&mut self, action: &str, kw: Value) -> Result<Value> {
        match action {
            "state" => return self.state(),
            "cached" => return Ok(json!({"entries":self.cache.entries(&self.scope(),None)?})),
            "demo" => self.select(Source::Demo)?,
            "offline" => self.select(Source::Offline)?,
            "language" => {
                let language: i18n::Language = serde_json::from_value(kw["language"].clone())
                    .map_err(|_| "Unsupported language")?;
                self.save(Settings {
                    language,
                    ..self.settings.clone()
                })?;
                i18n::apply(language);
            }
            "channels" => self.save_budgets(Some(&kw["channels"]), None)?,
            "general_settings" => self.save_budgets(kw.get("channels"), kw.get("limit"))?,
            "links_save" => {
                if self.demo() || self.settings.last.is_none() {
                    return Err(tr("请先连接服务器。").into());
                }
                let links = links::parse(&kw["links"])?;
                let scoped = links::scoped(&links);
                if scoped {
                    links::validate_modes(&links, &self.settings.spaces, |id| {
                        self.source.writable(id)
                    })?;
                } else if self.settings.scoped() {
                    return Err(tr("请为每个空间选择工作模式。").into());
                } else {
                    links::validate(&links, &self.settings.spaces)?;
                }
                self.save(Settings {
                    read_only: if scoped {
                        !links.iter().any(links::Link::writes)
                    } else {
                        self.settings.read_only
                    },
                    links,
                    ..self.settings.clone()
                })?;
            }
            "space" => {
                let id = field(&kw, "id")?;
                if self.demo() {
                    if id != "home" {
                        return Err(tr("找不到此空间。").into());
                    }
                } else {
                    if !self.settings.spaces.iter().any(|s| s.id == id) {
                        return Err(tr("找不到此空间。").into());
                    }
                    self.save(Settings {
                        space: id.into(),
                        ..self.settings.clone()
                    })?;
                }
            }
            "limit" => self.save_budgets(None, Some(&kw["limit"]))?,
            "release" => {
                let freed = self.cache.trim(self.settings.limit, Some(&self.scope()))?;
                self.log(tr("已清理当前空间的未固定缓存"));
                return Ok(json!({"bytes":freed}));
            }
            _ => return Err(tr("不支持此操作。").into()),
        }
        Ok(json!({}))
    }
}

/// Resolve existing ancestors even before the user creates a mountpoint.
/// Refusing parent traversal keeps overlap checks valid for missing paths.
fn location(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path.components().any(|p| p == Component::ParentDir)
    {
        return Err(tr("请指定独立的绝对目录路径。").into());
    }
    for base in path.ancestors() {
        if local(base.try_exists())? {
            let suffix = path.strip_prefix(base).map_err(|_| tr("目录无效。"))?;
            let canonical = local(base.canonicalize())?;
            return Ok(if suffix.as_os_str().is_empty() {
                canonical
            } else {
                canonical.join(suffix)
            });
        }
    }
    Err(tr("目录无效。").into())
}

pub struct App {
    setup: connection::Setup,
    resume: resume::Restore,
    verified_drafts: HashMap<String, recovery::Verified>,
    reader: document::Reader,
    notices: notifications::Center,
    pairing: pairing::Coordinator,
    mount: links::Mounts,
    engine: Arc<Mutex<Engine>>,
    shared: Arc<Shared>,
    mountpoint: PathBuf,
    root: PathBuf,
}

impl App {
    pub fn new(root: PathBuf, mountpoint: PathBuf, demo: bool) -> Result<Self> {
        if root.is_symlink() || mountpoint.is_symlink() {
            return Err(tr("缓存与挂载目录不能是符号链接。").into());
        }
        let root = location(&root)?;
        let mountpoint = location(&mountpoint)?;
        if root.starts_with(&mountpoint) || mountpoint.starts_with(&root) {
            return Err(tr("缓存与挂载目录必须相互独立。").into());
        }
        let mut cache = Cache::new(&root)?;
        let settings = Settings::load(&root)?;
        i18n::apply(settings.language);
        cache.trim(settings.limit, None)?;
        let source = if demo { Source::Demo } else { Source::Offline };
        let mut engine = Engine {
            root: root.clone(),
            cache,
            source: Source::Offline,
            settings,
            fresh: HashMap::new(),
            pending: HashSet::new(),
            generation: 0,
            revisions: HashMap::new(),
            activity: VecDeque::new(),
            recoveries: shared::writeback::leftovers(&root),
        };
        if demo || engine.settings.last.is_some() {
            engine.select(source)?;
        }
        if !engine.recoveries.is_empty() {
            engine.log(&trf!(
                "未提交的改动保存在 {}",
                root.join("pending").display()
            ));
        }
        let engine = Arc::new(Mutex::new(engine));
        let mut app = Self {
            resume: resume::Restore::default(),
            verified_drafts: HashMap::new(),
            setup: connection::Setup::default(),
            reader: document::Reader::default(),
            notices: notifications::Center::default(),
            pairing: pairing::Coordinator::default(),
            mount: links::Mounts::default(),
            shared: Arc::new(Shared::new(engine.clone())),
            engine,
            mountpoint,
            root,
        };
        if !demo {
            app.begin_restore()?;
        }
        Ok(app)
    }
    fn lock(&self) -> Result<MutexGuard<'_, Engine>> {
        self.engine
            .lock()
            .map_err(|_| tr("本地服务异常，请重新启动。").into())
    }

    // Resolve user paths and copy outside the lock used by FUSE callbacks.
    // An alias to the active mount must not deadlock the calling thread.
    fn write_export(&self, kw: &Value, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
        let dest = field(kw, "dest")?;
        let path = if let Some(tail) = dest.strip_prefix("~/") {
            PathBuf::from(std::env::var_os("HOME").ok_or(tr("找不到用户目录。"))?).join(tail)
        } else {
            PathBuf::from(dest)
        };
        let reserved = |p: &Path| -> Result<bool> {
            let e = self.lock()?;
            if !e.demo() && e.settings.scoped() {
                return Ok(e.settings.links.iter().any(|l| {
                    (l.mount() || l.sync()) && p.starts_with(l.destination(&self.mountpoint))
                }));
            }
            Ok(p.starts_with(&self.mountpoint))
        };
        if !path.is_absolute() || path.file_name().is_none() || reserved(&path)? {
            return Err(tr("请指定挂载目录外的完整本地文件路径。").into());
        }
        let parent = local(path.parent().ok_or(tr("导出路径无效。"))?.canonicalize())?;
        if parent.starts_with(&self.root) || reserved(&parent)? {
            return Err(tr("请选择缓存和挂载目录之外的保存位置。").into());
        }
        let target = parent.join(path.file_name().ok_or(tr("导出路径无效。"))?);
        let exists = tr("此文件已存在，请换一个文件名。");
        if target.is_symlink() || local(target.try_exists())? {
            return Err(exists.into());
        }
        let mut tmp = local(NamedTempFile::new_in(&parent))?;
        write(tmp.as_file_mut())?;
        local(tmp.as_file().sync_all())?;
        tmp.persist_noclobber(target)
            .map_err(|e| match e.error.kind() {
                io::ErrorKind::AlreadyExists => exists,
                _ => tr("无法发布导出副本，请检查目标文件系统和剩余空间。"),
            })?;
        local(local(File::open(parent))?.sync_all())?;
        Ok(())
    }

    fn export(&self, kw: &Value, e: &Entry) -> Result<Value> {
        self.write_export(kw, |out| {
            let mut file = self.shared.acquire(e, false)?;
            let copied = local(io::copy(&mut file, out))?;
            if copied != e.node.size as u64 {
                return Err(tr("文件大小已变化，未导出。").into());
            }
            Ok(())
        })?;
        self.lock()?.log(&trf!("已另存副本 {}", e.node.name));
        Ok(json!({}))
    }

    fn preview(&mut self, e: &Entry) -> Result<Value> {
        let ext = Path::new(&e.path)
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let binary = json!({"kind":"binary","truncated":false});
        if e.node.size > 16 * MIB {
            return Ok(binary);
        }
        let image = match ext.as_str() {
            "png" | "webp" | "gif" => Some(ext.as_str()),
            "jpg" | "jpeg" => Some("jpeg"),
            "" | "txt" | "md" | "csv" | "tsv" | "json" | "toml" | "xml" | "log" | "c" | "py"
            | "cpp" | "sh" | "rs" | "html" | "js" | "go" | "css" | "yaml" | "yml" | "conf"
            | "ini" | "svg" | "tex" | "java" | "h" => None,
            _ => return Ok(binary),
        };
        let file = self.shared.acquire(e, false)?;
        let mut bytes = Vec::new();
        if let Some(kind) = image {
            local(file.take(16 * MIB as u64).read_to_end(&mut bytes))?;
            let url = format!("data:image/{kind};base64,{}", STANDARD.encode(bytes));
            return Ok(json!({"kind":"image","url":url,"truncated":false}));
        }
        const LIMIT: usize = 128 * 1024;
        local(file.take(LIMIT as u64 + 1).read_to_end(&mut bytes))?;
        if bytes.contains(&0) {
            return Ok(binary);
        }
        let truncated = bytes.len() > LIMIT;
        bytes.truncate(LIMIT);
        let text =
            String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes));
        Ok(json!({"kind":"text","text":text,"truncated":truncated}))
    }

    // Return the authoritative new state for just this row. Both UIs can
    // update in place unless a budget eviction may have changed other rows.
    fn file_action(&mut self, action: &str, kw: &Value) -> Result<Value> {
        let (e, before) = {
            let engine = self.lock()?;
            (engine.entry(kw)?, engine.cache.eviction_epoch())
        };
        let mut result = match action {
            "pdf_open" => {
                if !e.path.to_ascii_lowercase().ends_with(".pdf") {
                    return Err(tr("PDF 文件无效或已损坏。").into());
                }
                self.reader.open(self.shared.acquire(&e, false)?)?
            }
            "preview" => self.preview(&e)?,
            "export" => self.export(kw, &e)?,
            "pin" => {
                self.shared.acquire(&e, true)?;
                self.lock()?.log(&trf!("已固定 {}", e.node.name));
                json!({})
            }
            "unpin" | "evict" => {
                let mut engine = self.lock()?;
                let current = engine.entry(kw)?;
                let label = if action == "unpin" {
                    let limit = engine.settings.limit;
                    engine.cache.unpin(&current, limit)?;
                    tr("已取消固定")
                } else {
                    engine.cache.evict(&current)?;
                    tr("已从本机移除")
                };
                engine.log(&format!("{label} {}", current.node.name));
                json!({})
            }
            _ => return Err(tr("不支持此操作。").into()),
        };
        let engine = self.lock()?;
        if let Ok(row) = engine.entry(kw) {
            result["item"] = json!(row);
        } else if action == "evict" && e.stale {
            result["item"] = json!({"path":e.path,"rev":e.rev,"removed":true});
        } else {
            result["refresh"] = json!(true);
        }
        if before != engine.cache.eviction_epoch() {
            result["refresh"] = json!(true);
        }
        result["evictionEpoch"] = json!(engine.cache.eviction_epoch());
        result["stats"] = engine.cache.stats(&engine.scope(), engine.settings.limit)?;
        Ok(result)
    }

    // In a per-folder profile a sync plan can only refer to a saved row.
    // Resolve the local destination here, including for the first review.
    fn transfer(&mut self, action: &str, mut kw: Value) -> Result<Value> {
        // Account capabilities and the current folder policy are different.
        // A changed policy invalidates previews; no writes outside saved rows.
        if matches!(
            action,
            "sync_apply" | "sync_tick" | "sync_review" | "sync_prepare_review"
        ) {
            let e = self.lock()?;
            if e.settings.scoped() && e.settings.read_only {
                return Err(tr("当前连接为只读。").into());
            }
        }
        let mut selected = None;
        let mut scoped = false;
        if matches!(action, "sync_plan" | "sync_prepare" | "upload_plan") {
            let cfg = self.lock()?.settings.clone();
            scoped = cfg.scoped();
            if !scoped && action == "sync_prepare" {
                return Err(tr("请选择已配置的双向同步文件夹。").into());
            }
            if scoped && matches!(action, "sync_plan" | "sync_prepare") {
                let link = kw["folder"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(|i| cfg.links.get(i))
                    .filter(|l| l.sync())
                    .ok_or(tr("请选择已配置的双向同步文件夹。"))?;
                let dir = link.destination(&self.mountpoint);
                if !cfg.allows(&link.space, Some(&link.path))
                    || !self.lock()?.source.writable(&link.space)
                {
                    return Err(tr("当前连接为只读。").into());
                }
                if link.local.is_none() && !dir.exists() {
                    use std::os::unix::fs::DirBuilderExt;
                    if location(&dir)? != dir {
                        return Err(tr("本地目录不可用。").into());
                    }
                    local(
                        std::fs::DirBuilder::new()
                            .mode(0o700)
                            .recursive(true)
                            .create(&dir),
                    )?;
                }
                kw = json!({"local":dir,"path":link.path});
                selected = Some(link.space.clone());
            }
            if scoped {
                let local = Path::new(field(&kw, "local")?);
                if cfg
                    .links
                    .iter()
                    .any(|l| l.mount() && links::overlaps(local, &l.destination(&self.mountpoint)))
                {
                    return Err(tr("不能使用 PineDock 的缓存、历史、挂载目录或其父目录。").into());
                }
                if action == "upload_plan" && !cfg.allows(&cfg.space, Some(field(&kw, "path")?)) {
                    return Err(tr("当前文件夹为只读。").into());
                }
            }
        }
        let session = self.session(selected.as_deref())?;
        // The legacy FUSE root occupies the entire mountpoint. In a scoped
        // profile only individual children are mounts, checked above.
        let excluded = if scoped { &self.root } else { &self.mountpoint };
        let result = self
            .pairing
            .command(action, &kw, &session, &self.root, excluded)?;
        if action == "sync_apply" && kw["auto"] == true && self.lock()?.settings.scoped() {
            session.source.observe();
        }
        Ok(result)
    }

    fn session(&self, selected: Option<&str>) -> Result<pairing::Session> {
        let engine = self.lock()?;
        let space = selected.unwrap_or_else(|| engine.space());
        Ok(pairing::Session {
            name: engine
                .settings
                .spaces
                .iter()
                .find(|s| s.id == space)
                .map(|s| {
                    if s.personal {
                        tr("我的文件").to_owned()
                    } else {
                        s.name.clone()
                    }
                })
                .unwrap_or_default(),
            source: engine.source.clone(),
            scope: if engine.demo() {
                engine.scope()
            } else {
                engine.settings.scope_for(space)
            },
            space: space.to_owned(),
        })
    }

    /// Disconnect an interactive client without cancelling approved jobs.
    pub fn detach(&mut self) {
        self.reader.clear();
        self.setup = connection::Setup::default();
        self.pairing.detach();
    }

    /// Advance at most one automatic job. No polling thread touches SQLite
    /// concurrently with interactive commands.
    pub fn pulse(&mut self) -> Result<()> {
        self.finish_restore();
        self.setup.expire();
        if let Ok(mut engine) = self.engine.lock() {
            self.notices.pulse(&mut engine);
        }
        let advanced = self.pairing.pulse(&self.root);
        if !matches!(advanced, Ok(None)) {
            let prefs = self.lock()?.settings.notifications;
            self.notices.sync(
                prefs,
                self.pairing.attention(),
                advanced.as_ref().ok().and_then(Option::as_ref),
            );
        }
        match advanced {
            Ok(None) => Ok(()),
            Ok(Some(v)) => {
                if v["uploaded"] != 0
                    || v["downloaded"] != 0
                    || v["moved"].as_array().is_some_and(|a| !a.is_empty())
                {
                    let mut engine = self.lock()?;
                    if let Some(scope) = self.pairing.affected() {
                        engine.invalidate(scope);
                    }
                    engine.log(&trf!(
                        "自动同步已上传 {} 项，下载 {} 项，跳过 {} 项",
                        v["uploaded"],
                        v["downloaded"],
                        v["conflicts"]
                    ));
                }
                Ok(())
            }
            Err(e) => {
                let mut engine = self.lock()?;
                if let Some(scope) = self.pairing.affected() {
                    engine.invalidate(scope);
                }
                engine.log(tr("一个同步任务已暂停，请查看任务详情。"));
                Err(e)
            }
        }
    }

    pub fn call(&mut self, action: &str, kw: Value) -> Result<Value> {
        // An explicit offline/login choice wins over a completed background
        // attempt, including a result queued during the last UI event.
        if action == "cancel_restore" {
            self.resume.cancel_pending();
            return Ok(json!({}));
        }
        if matches!(
            action,
            "connection_check" | "authorize" | "connect" | "demo" | "offline"
        ) || (action == "remember_session" && kw["enabled"] == false)
        {
            self.resume.cancel_pending();
        } else {
            self.finish_restore();
        }
        if self.resume.busy()
            && !matches!(
                action,
                "state"
                    | "sync_status"
                    | "language"
                    | "drive_profiles"
                    | "update_status"
                    | "recovery_list"
                    | "recovery_export"
                    | "remember_session"
            )
        {
            return Err(tr("正在恢复连接").into());
        }
        let selecting = matches!(action, "choose_spaces" | "connect");
        let enable = selecting && kw["remember"] == true;
        let previous = if selecting {
            self.lock()?.settings.remember.clone()
        } else {
            None
        };
        let result = self.dispatch(action, kw).map_err(i18n::error)?;
        if selecting {
            self.selected_login(previous, enable);
        }
        if matches!(action, "mount" | "unmount" | "links_save") {
            self.checkpoint_mounts()?;
        }
        Ok(result)
    }
    fn dispatch(&mut self, action: &str, mut kw: Value) -> Result<Value> {
        if matches!(
            action,
            "connect" | "connection_check" | "authorize" | "choose_spaces" | "demo" | "offline"
        ) && self.mount.running()
        {
            return Err(tr("请先卸载当前空间，再切换连接。").into());
        }
        match action {
            "recovery_list" | "recovery_compare" | "recovery_export" | "recovery_keep"
            | "recovery_resolve" => self.recovery(action, &kw),
            "retry_restore" => {
                self.retry_restore()?;
                Ok(json!({}))
            }
            "remember_session" => {
                self.remember_session(kw["enabled"].as_bool().ok_or(tr("操作参数不完整。"))?)?;
                Ok(json!({}))
            }
            "folder_changes" => {
                let engine = self.lock()?;
                let watching = engine.source.observe();
                Ok(
                    json!({"space":engine.space(),"revision":engine.source.revision(engine.space()),"watching":watching,
                    "pendingEdits": engine.recoveries.iter().filter(|p| p.is_file()).count()}),
                )
            }
            "drive_profiles" => connection::profiles(),
            "setup_folders" => self.setup.folders(&kw),
            "folders" => {
                let (id, path) = (field(&kw, "space")?, field(&kw, "path")?);
                if !self.lock()?.settings.spaces.iter().any(|s| s.id == id) {
                    return Err(tr("找不到此空间。").into());
                }
                let mut rows = self.shared.bind(id).listing(path, false)?;
                rows.retain(|r| r["dir"] == true);
                Ok(json!({"entries":rows}))
            }
            "item_change" => {
                let folder = {
                    let e = self.lock()?;
                    let i = kw["folder"]
                        .as_u64()
                        .and_then(|i| usize::try_from(i).ok())
                        .ok_or(tr("本地目录不可用。"))?;
                    e.settings
                        .links
                        .get(i)
                        .filter(|l| l.lazy() && l.space == e.space() && kw["space"] == l.space)
                        .ok_or(tr("当前文件夹为只读。"))?
                        .destination(&self.mountpoint)
                };
                self.mount.item_change(&folder, &kw)?;
                Ok(json!({}))
            }
            "links_save" => {
                let links = links::parse(&kw["links"])?;
                let cfg = self.lock()?.settings.clone();
                if !cfg.scoped() && self.mount.running() {
                    return Err(tr("请先卸载当前目录。").into());
                }
                if !cfg.scoped() && self.pairing.has_jobs() {
                    return Err(tr("请先停止并移除相关同步任务。").into());
                }
                for row in cfg.links.iter().filter(|row| !links.contains(row)) {
                    let path = row.destination(&self.mountpoint);
                    if row.mount() && self.mount.at(&path) {
                        return Err(tr("请先卸载当前目录。").into());
                    }
                    if row.sync() && self.pairing.uses(&path) {
                        return Err(tr("请先停止并移除相关同步任务。").into());
                    }
                }
                links::validate_edit(&links, &self.root, &self.mountpoint, Some(&self.mount))?;
                if links::scoped(&links) {
                    let spaces = self.lock()?.settings.spaces.clone();
                    for link in links
                        .iter()
                        .filter(|l| l.path != "/" && !cfg.links.contains(l))
                    {
                        if !spaces.iter().any(|s| s.id == link.space) {
                            return Err(tr("找不到此空间。").into());
                        }
                        self.shared
                            .bind(&link.space)
                            .ensure_index(&link.path, true)?;
                    }
                }
                let result = self.lock()?.command(action, kw)?;
                self.pairing.detach();
                Ok(result)
            }
            "connection_check" => self.setup.check(&kw),
            "cancel_login" => {
                self.setup = connection::Setup::default();
                Ok(json!({}))
            }
            "authorize" => {
                let previous = self.lock()?.settings.clone();
                self.setup.authorize(&mut kw, &previous)
            }
            "choose_spaces" | "connect" | "demo" | "offline" => {
                {
                    let mut engine = self
                        .engine
                        .lock()
                        .map_err(|_| tr("本地服务异常，请重新启动。"))?;
                    match action {
                        "choose_spaces" => self.setup.select(&kw, &mut engine, &self.mountpoint)?,
                        "connect" => self.setup.connect(&mut kw, &mut engine)?,
                        _ => {
                            engine.command(action, kw)?;
                        }
                    }
                }
                self.resume.cancel();
                self.setup = connection::Setup::default();
                self.reader.clear();
                self.pairing.stop();
                self.notices.stop();
                Ok(json!({}))
            }
            "space" => {
                let mut engine = self.lock()?;
                if self.mount.running() && engine.settings.links.is_empty() && !engine.demo() {
                    return Err(tr("请先卸载旧版单目录挂载。").into());
                }
                let result = engine.command(action, kw)?;
                drop(engine);
                self.reader.clear();
                self.pairing.detach();
                Ok(result)
            }
            "notification_settings" => {
                let mut engine = self
                    .engine
                    .lock()
                    .map_err(|_| tr("本地服务异常，请重新启动。"))?;
                self.notices.configure(&mut engine, kw)
            }
            "notification_test" => notifications::Center::test(),
            "check_update" | "update_status" => {
                if action == "check_update" {
                    self.notices.start_check();
                }
                Ok(self.notices.status(&self.lock()?.settings.releases))
            }
            "upload_plan"
            | "sync_plan"
            | "sync_review"
            | "sync_apply"
            | "sync_tick"
            | "sync_stop"
            | "sync_prepare"
            | "sync_prepare_review"
            | "sync_progress"
            | "sync_cancel" => {
                let result = self.transfer(action, kw);
                if matches!(action, "sync_apply" | "sync_tick" | "sync_stop") {
                    let prefs = self.lock()?.settings.notifications;
                    self.notices
                        .sync(prefs, self.pairing.attention(), result.as_ref().ok());
                }
                if matches!(action, "sync_apply" | "sync_tick") {
                    let mut engine = self.lock()?;
                    // A lost reply can follow a successful commit. Even a failed
                    // transfer must invalidate outstanding directory requests.
                    if let Some(scope) = self.pairing.affected() {
                        engine.invalidate(scope);
                    }
                    match &result {
                        Ok(v) => engine.log(&trf!(
                            "上传 {} 项，下载 {} 项，移动 {} 项，跳过 {} 项",
                            v["uploaded"],
                            v["downloaded"],
                            v["moved"].as_array().map_or(0, Vec::len),
                            v["conflicts"]
                        )),
                        Err(_) => engine.log(tr("传输已停止。请核对两端和同步记录。")),
                    }
                }
                result
            }
            "sync_status" => Ok(self.pairing.status()),
            "state" => {
                let mut value = {
                    let engine = self.lock()?;
                    let mut value = engine.state()?;
                    value["notifications"] = json!(engine.settings.notifications);
                    value["update"] = self.notices.status(&engine.settings.releases);
                    value["writable"] = json!(
                        engine.source.writable(engine.space())
                            && engine.settings.allows(engine.space(), None)
                    );
                    let scoped = !engine.demo() && engine.settings.scoped();
                    value["perFolder"] = json!(scoped);
                    value["canRemember"] = json!(resume::available() && !engine.demo());
                    value["remembered"] =
                        json!(engine.settings.remember.is_some() && !engine.demo());
                    value["restoring"] = json!(self.resume.busy());
                    value["restoreIssue"] = json!(self.resume.issue);
                    value["retryIn"] = json!(self.resume.retry_in());
                    value["loginNotice"] = json!(self.resume.notice.map(i18n::tr));
                    let (watching, received) = engine.source.observation_status();
                    value["folderWatch"] = json!({"watching":watching,"received":received});
                    if !engine.demo() {
                        let pending = engine.pending_by_link();
                        value["locations"]=Value::Array(engine.settings.links.iter().enumerate().map(|(index,l)|{
                            let local=l.destination(&self.mountpoint);
                            let mounted=if scoped {l.mount()&&self.mount.at(&local)}else{self.mount.at(&self.mountpoint)};
                            json!({"index":index,"local":if scoped && !l.mount() && !l.sync(){None}else{Some(local)},"mounted":mounted,"pendingEdits":pending[index]})
                        }).collect());
                    }
                    let mut status = self.pairing.status();
                    for key in ["sync", "tasks", "background"] {
                        value[key] = status[key].take();
                    }
                    value
                };
                value["mounted"] = json!(self.mount.running());
                value["mountReason"] = json!(self.mount.reason());
                value["mountpoint"] = json!(self.mountpoint.to_string_lossy());
                Ok(value)
            }
            "list" => {
                {
                    let engine = self.lock()?;
                    if !engine.demo() && engine.settings.last.is_none() && kw["path"] == "/" {
                        return Ok(json!({"entries":[]}));
                    }
                }
                let entries = self.shared.listing(
                    field(&kw, "path")?,
                    kw["refresh"].as_bool().unwrap_or(false),
                )?;
                let e = self.lock()?;
                let rev = e.cache.directory_rev(&e.scope(), field(&kw, "path")?)?;
                Ok(json!({"entries":entries,"directoryRev":rev}))
            }
            "pdf_read" | "pdf_close" => self.reader.command(action, &kw),
            "pdf_open" | "export" | "preview" | "pin" | "unpin" | "evict" => {
                self.file_action(action, &kw)
            }
            "mount" | "unmount" if kw.get("folder").is_some() => {
                let settings = {
                    let engine = self.lock()?;
                    if engine.demo() {
                        return Err(tr("找不到此空间。").into());
                    }
                    engine.settings.clone()
                };
                let link = kw["folder"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(|i| settings.links.get(i))
                    .filter(|l| l.mount())
                    .ok_or(tr("没有按需挂载的文件夹。"))?;
                let dir = link.destination(&self.mountpoint);
                if action == "mount" {
                    self.mount
                        .start_at(link, &self.mountpoint, &self.root, &self.shared)?;
                    self.lock()?.source.observe();
                    self.lock()?.log(&trf!("已挂载到 {}", dir.display()));
                } else {
                    self.mount.stop_at(&dir)?;
                    self.lock()?.log(tr("已卸载本机目录"));
                }
                Ok(json!({}))
            }
            "mount" => {
                let cfg = {
                    let engine = self.lock()?;
                    (!engine.demo()).then(|| engine.settings.clone())
                };
                self.mount
                    .start(&self.mountpoint, &self.root, &self.shared, cfg.as_ref())?;
                if cfg.as_ref().is_some_and(Settings::scoped) {
                    self.lock()?.source.observe();
                }
                self.lock()?
                    .log(&trf!("已挂载到 {}", self.mountpoint.display()));
                Ok(json!({}))
            }
            "unmount" => {
                self.mount.stop()?;
                self.resume.deferred.clear();
                self.lock()?.log(tr("已卸载本机目录"));
                Ok(json!({}))
            }
            _ => self.lock()?.command(action, kw),
        }
    }
}

#[cfg(test)]
mod tests;
