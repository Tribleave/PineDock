// SPDX-License-Identifier: MIT
//! Connection discovery is optional. Never open a task database, reuse a
//! session, or copy another application's TLS exceptions.
use super::{Drive, Engine, Profile, Result, Settings, Source, Space, field, number};
use crate::source::safe;
use crate::{i18n::tr, links};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sproto::{Client, client::KnownServer};
use std::{
    fs::{self, Metadata},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
const CONFIG: &str = "无法读取本机 Drive 的直连设置。请手动输入服务器地址。";
const BUSY: &str = "官方客户端正在更新连接设置，请稍后再试。";
const EXPIRED: &str = "连接已过期，请重新验证服务器。";
const INVALID: &str = "请输入域名或 IP 和有效端口，不要包含网址、账号或路径。";
const LIFETIME: Duration = Duration::from_secs(300);
struct Account {
    display: String,
    profile: Profile,
    expected: KnownServer,
    fallback: Option<String>,
}
impl Account {
    fn reference(&self) -> String {
        let data = json!([
            self.profile,
            self.display,
            self.expected.restore_id,
            self.expected.certificate_signature
        ]);
        format!("{:x}", Sha256::digest(data.to_string().as_bytes()))
    }
}
fn stable(m: &Metadata) -> (u64, u64, u64, i64, i64) {
    (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec())
}
fn metadata(path: &Path) -> Result<Metadata> {
    let m = fs::symlink_metadata(path).map_err(|_| tr(CONFIG))?;
    // SAFETY: geteuid takes no arguments.
    if m.file_type().is_symlink() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0
    {
        return Err(tr(CONFIG).into());
    }
    Ok(m)
}
fn quiet(path: &Path) -> Result<()> {
    for tail in ["-journal", "-wal"] {
        let mut other = path.as_os_str().to_os_string();
        other.push(tail);
        if !matches!(fs::symlink_metadata(other), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Err(tr(BUSY).into());
        }
    }
    Ok(())
}
fn read_db<T>(
    data: &Path,
    relative: &str,
    query: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> Result<T> {
    let path = data.join(relative);
    for parent in path
        .ancestors()
        .skip(1)
        .take_while(|p| Some(*p) != data.parent())
    {
        if !metadata(parent)?.is_dir() {
            return Err(tr(CONFIG).into());
        }
    }
    quiet(&path)?;
    let before = metadata(&path)?;
    if !before.is_file() || before.nlink() != 1 {
        return Err(tr(CONFIG).into());
    }
    let escaped = path
        .to_str()
        .ok_or(tr(CONFIG))?
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = Connection::open_with_flags(format!("file:{escaped}?mode=ro&immutable=1"), flags)
        .map_err(|_| tr(CONFIG))?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
        .map_err(|_| tr(CONFIG))?;
    let result = query(&db);
    drop(db);
    quiet(&path)?;
    if stable(&metadata(&path)?) != stable(&before) {
        return Err(tr(BUSY).into());
    }
    result.map_err(|_| tr(CONFIG).to_string())
}

fn signature(s: &str) -> Result<Vec<u8>> {
    let parts = s.split(':').collect::<Vec<_>>();
    if !(32..=1024).contains(&parts.len()) {
        return Err(tr(CONFIG).into());
    }
    parts
        .into_iter()
        .map(|b| {
            if b.len() == 2 && b.bytes().all(|c| c.is_ascii_hexdigit()) {
                u8::from_str_radix(b, 16).map_err(|_| tr(CONFIG).to_string())
            } else {
                Err(tr(CONFIG).into())
            }
        })
        .collect()
}

fn alternate(domain: &str, label: &str) -> Option<String> {
    let name = domain.to_ascii_lowercase();
    let parts = name
        .strip_suffix(".direct.quickconnect.cn")
        .or_else(|| name.strip_suffix(".direct.quickconnect.to"))?;
    let (prefix, id) = parts.split_once('.')?;
    // Try a verified Synology DDNS name only for this same ID, on the same
    // network route, with the same recorded leaf signature and database ID.
    if label.eq_ignore_ascii_case(id)
        && id.len() <= 63
        && !id.is_empty()
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && prefix
            .replace('-', ".")
            .parse::<std::net::Ipv4Addr>()
            .is_ok()
    {
        Some(format!("{id}.synology.me"))
    } else {
        None
    }
}

fn db_home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| tr(CONFIG).into())
}
pub fn can_import() -> bool {
    db_home().is_ok_and(|home| home.join(".SynologyDrive/data/db/sys.sqlite").is_file())
}
fn discover() -> Result<Vec<Account>> {
    let home = db_home()?;
    let dir = home.join(".SynologyDrive");
    if !metadata(&dir)?.is_dir() {
        return Err(tr(CONFIG).into());
    }
    let profiles = read_db(&dir.join("data"), "db/sys.sqlite", |db| {
        let mut q=db.prepare("SELECT server_name, domain_name, server_ip, server_port, username, restore_id, ssl_signature
            FROM connection_table WHERE linked=1 AND use_ssl=1 AND use_tunnel=0 ORDER BY id LIMIT 100")?;
        q.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, String>(2)?,
                r.get::<_, u16>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    })?;
    let mut result = Vec::new();
    for (display, domain, ip, port, username, restore_id, sig) in profiles {
        if port == 0
            || [&display, &username, &restore_id]
                .iter()
                .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_control))
        {
            continue;
        }
        let host = if domain.is_empty() { ip } else { domain };
        if !valid_host(&host)
            || host.parse::<std::net::Ipv4Addr>().is_ok_and(|a| {
                u32::from(a) >> 17 == u32::from(std::net::Ipv4Addr::new(198, 18, 0, 0)) >> 17
            })
        {
            continue;
        }
        let Ok(certificate_signature) = signature(&sig) else {
            continue;
        };
        let fallback = alternate(&host, &display);
        result.push(Account {
            display,
            profile: Profile {
                host,
                port,
                username,
                server_name: String::new(),
            },
            expected: KnownServer {
                restore_id,
                certificate_signature,
            },
            fallback,
        });
    }
    if result.is_empty() {
        return Err(tr(CONFIG).into());
    }
    Ok(result)
}
pub fn profiles() -> Result<Value> {
    let choices:Vec<_>=discover()?.into_iter().map(|a|json!({
        "reference":a.reference(),"display":a.display,"username":a.profile.username,"host":a.profile.host,"port":a.profile.port})).collect();
    Ok(json!({"profiles":choices}))
}
fn valid_host(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok()
        || (s.len() <= 253
            && s.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|v| v.is_ascii_alphanumeric() || v == b'-')
            }))
}
pub struct Endpoint {
    profile: Profile,
    expected: Option<KnownServer>,
    reference: Option<String>,
    created: Instant,
}
pub struct Login {
    endpoint: Endpoint,
    drive: Drive,
    spaces: Vec<Space>,
}
// The native protocol requires password + OTP together. Keep only a
// short-lived continuation for the verified peer in this attached client.
struct Pending {
    profile: Profile,
    password: Zeroizing<String>,
    channels: usize,
    started: Instant,
}
#[derive(Default)]
pub struct Setup {
    pub(super) auth_code: Option<u32>,
    pending: Option<Pending>,
    endpoint: Option<Endpoint>,
    login: Option<Login>,
}
impl Endpoint {
    fn manual(kw: &Value) -> Result<Self> {
        let host = field(kw, "host")?.trim().to_owned();
        let port = u16::try_from(kw.get("port").map(number).transpose()?.unwrap_or(6690))
            .map_err(|_| tr(INVALID))?;
        let server_name = kw["server_name"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !valid_host(&host) || port == 0 || (!server_name.is_empty() && !valid_host(&server_name))
        {
            return Err(tr(INVALID).into());
        }
        Ok(Self {
            profile: Profile {
                host,
                port,
                username: String::new(),
                server_name,
            },
            expected: None,
            reference: None,
            created: Instant::now(),
        })
    }
    fn check(kw: &Value) -> Result<(Self, u64)> {
        let (mut endpoint, fallback) = if let Some(reference) = kw["reference"].as_str() {
            let account = discover()?
                .into_iter()
                .find(|a| a.reference() == reference)
                .ok_or(tr(CONFIG))?;
            (
                Self {
                    profile: account.profile,
                    expected: Some(account.expected),
                    reference: Some(reference.into()),
                    created: Instant::now(),
                },
                account.fallback,
            )
        } else {
            (Self::manual(kw)?, None)
        };
        let rt = super::local(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build(),
        )?;
        let p = &mut endpoint.profile;
        let probe = |tls_name: Option<&str>| {
            rt.block_on(Client::probe(
                &p.host,
                p.port,
                tls_name,
                endpoint.expected.as_ref(),
            ))
        };
        let build = match probe((!p.server_name.is_empty()).then_some(p.server_name.as_str())) {
            Ok(result) => result,
            Err(sproto::Error::Io(ref e))
                if e.kind() == std::io::ErrorKind::InvalidData && fallback.is_some() =>
            {
                let name = fallback.ok_or(tr(CONFIG))?;
                let result = probe(Some(&name)).map_err(safe)?;
                p.server_name = name;
                result
            }
            Err(e) => return Err(safe(e).into()),
        };
        Ok((endpoint, build))
    }
    fn credentials(&self, kw: &mut Value, channels: usize) -> Result<Pending> {
        if self.created.elapsed() > LIFETIME {
            return Err(tr(EXPIRED).into());
        }
        let mut profile = self.profile.clone();
        if self.expected.is_none() {
            profile.username = field(kw, "username")?.trim().to_owned();
        }
        let Value::String(password) = kw
            .get_mut("password")
            .map(Value::take)
            .unwrap_or(Value::Null)
        else {
            return Err(tr("请提供密码。").into());
        };
        if profile.username.is_empty()
            || profile.username.chars().any(char::is_control)
            || password.is_empty()
        {
            return Err(tr("请输入账号和密码。").into());
        }
        Ok(Pending {
            profile,
            password: Zeroizing::new(password),
            channels,
            started: Instant::now(),
        })
    }
    fn authenticate(
        &self,
        pending: &Pending,
        otp: &str,
        auth_code: &mut Option<u32>,
    ) -> Result<Option<Login>> {
        if self.created.elapsed() > LIFETIME {
            return Err(tr(EXPIRED).into());
        }
        let Some((drive, spaces)) = Drive::connect(
            &pending.profile,
            pending.password.to_string(),
            otp.to_owned(),
            pending.channels,
            self.expected.as_ref(),
            auth_code,
        )?
        else {
            return Ok(None);
        };
        let endpoint = Self {
            profile: pending.profile.clone(),
            expected: None,
            reference: self.reference.clone(),
            created: Instant::now(),
        };
        Ok(Some(Login {
            endpoint,
            drive,
            spaces,
        }))
    }
}
impl Setup {
    pub fn busy_for_upgrade(&self) -> bool {
        self.pending.is_some() || self.login.is_some()
    }
    pub fn expire(&mut self) {
        if self
            .endpoint
            .as_ref()
            .is_some_and(|s| s.created.elapsed() > LIFETIME)
        {
            self.endpoint = None;
            self.auth_code = None;
        }
        if self.endpoint.is_none()
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.started.elapsed() >= Duration::from_secs(120))
        {
            self.pending = None;
        }
        if self
            .login
            .as_ref()
            .is_some_and(|s| s.endpoint.created.elapsed() > LIFETIME)
        {
            self.login = None;
        }
    }
    pub fn check(&mut self, kw: &Value) -> Result<Value> {
        *self = Self::default();
        let (endpoint, build) = Endpoint::check(kw)?;
        let p = &endpoint.profile;
        let result = json!({"build":build,"host":p.host,"port":p.port,"server_name":p.server_name,"username":p.username});
        self.endpoint = Some(endpoint);
        Ok(result)
    }
    pub fn authorize(&mut self, kw: &mut Value, previous: &Settings) -> Result<Value> {
        self.login = None;
        self.expire();
        let endpoint = self.endpoint.as_ref().ok_or(tr(EXPIRED))?;
        let previous_attempt = self.pending.take();
        let pending = if kw.get("password").is_none() {
            if kw.as_object().is_none_or(|obj| obj.len() != 1)
                || field(kw, "otp")?.trim().is_empty()
            {
                return Err(tr("请输入动态验证码。").into());
            }
            previous_attempt.ok_or(tr(EXPIRED))?
        } else {
            drop(previous_attempt);
            let channels = kw
                .get("channels")
                .map(super::checked_channels)
                .transpose()?
                .unwrap_or(previous.channels);
            endpoint.credentials(kw, channels)?
        };
        let otp = kw["otp"].as_str().unwrap_or_default().trim();
        self.auth_code = None;
        let Some(login) = endpoint.authenticate(&pending, otp, &mut self.auth_code)? else {
            self.pending = Some(pending);
            return Ok(json!({"otpRequired":true, "invalidOtp":!otp.is_empty()}));
        };
        drop(pending);
        let same = login.same_account(previous);
        let spaces: Vec<_> = login
            .spaces
            .iter()
            .map(|s| {
                json!({"id":s.id,"name":if s.personal{tr("我的文件")}else{&s.name},"personal":s.personal,
                   "writable":login.drive.granted(&s.id),
                   "selected":if same{previous.spaces.iter().any(|a|a.id==s.id)}else{s.personal}
                })
            })
            .collect();
        self.endpoint = None;
        let warning = login.drive.discovery_warning;
        let saved = if same {
            json!(previous.links)
        } else {
            json!([])
        };
        self.login = Some(login);
        Ok(json!({"spaces":spaces,"warning":warning,"savedFolders":saved}))
    }
    pub fn folders(&mut self, kw: &Value) -> Result<Value> {
        self.expire();
        let login = self.login.as_mut().ok_or(tr(EXPIRED))?;
        let id = field(kw, "space")?;
        if !login.spaces.iter().any(|s| s.id == id) {
            return Err(tr("找不到此空间。").into());
        }
        let path = field(kw, "path")?;
        super::check_path(path)?;
        let rows=login.drive.listing(id,path)?.into_iter().filter(|n|n.dir).map(|n|{
            json!({"name":n.name,"dir":true,"rev":n.version,"path":format!("{}/{}",path.trim_end_matches('/'),n.name)})
        }).collect::<Vec<_>>();
        login.endpoint.created = Instant::now();
        Ok(json!({"entries":rows}))
    }
    pub fn select(&mut self, kw: &Value, engine: &mut Engine, point: &Path) -> Result<()> {
        let login = self.login.as_ref().ok_or(tr(EXPIRED))?;
        if login.endpoint.created.elapsed() > LIFETIME {
            return Err(tr(EXPIRED).into());
        }
        let ids = kw["ids"].as_array().ok_or(tr("请选择空间。"))?;
        let mut spaces: Vec<_> = login
            .spaces
            .iter()
            .filter(|s| ids.iter().any(|id| id == &s.id))
            .cloned()
            .collect();
        if ids.len() != spaces.len() || spaces.is_empty() {
            return Err(tr("请选择有效且不重复的空间。").into());
        }
        if let Some(i) = spaces.iter().position(|s| kw["primary"] == s.id) {
            spaces.swap(0, i);
        }
        let mut read_only = kw["readOnly"].as_bool().unwrap_or(true);
        let configured = if let Some(rows) = kw.get("folders") {
            let links = links::parse(rows)?;
            links::validate_modes(&links, &spaces, |id| login.drive.granted(id))?;
            links::validate_locations(&links, &engine.root, point)?;
            if read_only && links.iter().any(links::Link::writes) {
                return Err(tr("当前连接为只读。").into());
            }
            read_only = !links.iter().any(links::Link::writes);
            let mut seen = std::collections::HashSet::new();
            for l in &links {
                if l.path != "/" && seen.insert((&l.space, &l.path)) {
                    login.drive.listing(&l.space, &l.path)?;
                }
            }
            Some(links)
        } else {
            None
        };
        // If a root cannot be listed, keep the authenticated chooser alive so
        // the user can retry a different view without resubmitting credentials.
        login.prepare(engine, spaces, read_only, false, configured)?;
        self.login.take().ok_or(tr(EXPIRED))?.activate(engine)
    }
    pub fn connect(&mut self, kw: &mut Value, engine: &mut Engine) -> Result<()> {
        *self = Self::default();
        let endpoint = Endpoint::manual(kw)?;
        let pending = endpoint.credentials(kw, engine.settings.channels)?;
        let login = endpoint
            .authenticate(
                &pending,
                kw["otp"].as_str().unwrap_or_default().trim(),
                &mut self.auth_code,
            )?
            .ok_or(tr("请输入动态验证码。"))?;
        drop(pending);
        let spaces = login.spaces.clone();
        login.prepare(
            engine,
            spaces,
            kw["readOnly"].as_bool().unwrap_or(true),
            true,
            None,
        )?;
        login.activate(engine)
    }
}
impl Login {
    fn same_account(&self, settings: &Settings) -> bool {
        settings
            .last
            .as_ref()
            .is_some_and(|old| old == &self.endpoint.profile)
    }
    fn prepare(
        &self,
        engine: &mut Engine,
        spaces: Vec<Space>,
        read_only: bool,
        legacy: bool,
        configured: Option<Vec<links::Link>>,
    ) -> Result<()> {
        let first = spaces.first().ok_or(tr("没有可用的空间。"))?.id.clone();
        let same = self.same_account(&engine.settings);
        let links = configured
            .unwrap_or_else(|| links::defaults(&spaces, same.then_some(&engine.settings), legacy));
        let pending = Settings {
            remember: None,
            last: Some(self.endpoint.profile.clone()),
            channels: self.drive.channels,
            reference: self.endpoint.reference.clone(),
            read_only,
            space: first,
            spaces,
            links,
            ..engine.settings.clone()
        };
        let nodes = self.drive.listing(&pending.space, "/")?;
        engine.cache.remember(&pending.scope(), "/", nodes)?;
        engine.save(pending)
    }
    fn activate(mut self, engine: &mut Engine) -> Result<()> {
        // In per-folder mode a read-only selection is editable. Retain the
        // server's grants for selected spaces, but gate every transfer on an
        // explicit saved mapping. Legacy read-only sessions have no such gate.
        self.drive.restrict(
            &engine.settings.spaces,
            engine.settings.read_only && !engine.settings.scoped(),
        );
        engine.select(Source::Drive(Arc::new(self.drive)))
    }
}
