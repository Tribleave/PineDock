// SPDX-License-Identifier: MIT
//! Direct Synology Drive transport and compile-time demonstration data.
use crate::i18n::tr;
use crate::watch::Observer;
use crate::{Result, check_path, local};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sproto::{
    Client, Error, TlsMode,
    actions::list::{FileType, NodeInfo},
    actions::transfer::DownloadBasis,
    client::{Config, Credentials, MaxChannels, Port},
    read_session::{DeltaStats, DownloadTarget, ReadSession, WriteRoot},
};
use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
};
use tokio::runtime::Runtime;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Space {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub personal: bool,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Profile {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub server_name: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct Node {
    pub id: String,
    pub name: String,
    pub dir: bool,
    pub size: i64,
    pub mtime: i64,
    pub version: String,
    #[serde(skip)]
    pub native: Option<(u64, u64)>,
}

/// A prior sync record whose contents were also verified on local disk.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Candidate {
    name: String,
    id: String,
    size: u64,
    checksum: String,
}

/// A complete directory listing must account for non-transferable names.
#[derive(Clone)]
pub(crate) enum Member {
    Entry(Node),
    Link(String),
}
impl Member {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Entry(n) => &n.name,
            Self::Link(s) => s,
        }
    }
}

#[derive(Clone)]
pub(crate) enum Source {
    Offline,
    Demo,
    Drive(Arc<Drive>),
}

pub(crate) enum Upload<'a> {
    Paired(Option<DownloadBasis>),
    Mounted(&'a Path),
}

pub(crate) struct Drive {
    session: ReadSession,
    writes: HashMap<String, WriteRoot>,
    pub channels: usize,
    pub discovery_warning: Option<&'static str>,
    pub(super) observer: Observer,
    pub(super) pin: Option<Vec<u8>>,
    runtime: Runtime,
}

const STALE: &str = "文件已更改或移动，请刷新目录后重试。";
pub(crate) const EVENT_UNAVAILABLE: &str = "无法使用增量事件，请重新核对完整目录。";
// Never forward protocol errors, which may include peer-controlled strings.
pub(crate) fn safe(e: Error) -> &'static str {
    match e {
        Error::IdentityChanged => tr("服务器身份或证书与记录不符。请核对地址和证书。"),
        Error::StaleFile => tr(STALE),
        Error::WriteRefused => tr("服务器未授予写入权限或无法确认目标身份，已停止。"),
        Error::WriteUnconfirmed => {
            tr("服务器可能已经写入，但未能确认结果。请刷新并核对远端内容，勿直接重试。")
        }
        Error::Timeout(_) => tr("连接或读取超时，请检查网络"),
        Error::Tls(_) | Error::InvalidConfig(_) => tr("请检查证书名称、系统信任链及连接参数"),
        Error::SessionInvalid => tr("会话失效，请重新登录"),
        Error::DownloadPermissionDenied { .. } => tr("服务器拒绝下载该文件"),
        Error::Server { .. } => tr("服务器拒绝了请求"),
        Error::Io(e) if e.kind() == io::ErrorKind::InvalidData => {
            tr("TLS 验证或数据校验失败，请检查证书和服务器地址")
        }
        Error::Io(e)
            if matches!(
                e.kind(),
                io::ErrorKind::AlreadyExists
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::StorageFull
            ) =>
        {
            tr("无法保存文件，请检查缓存空间和权限")
        }
        Error::Io(_) | Error::ConnectionClosed => tr("连接或读写失败，请检查地址、端口和网络"),
        _ => tr("协议或内容校验失败，请刷新目录并检查 Drive Server 兼容性"),
    }
}

// A refusal during enumeration is not an authentication result. Preserve
// explicit session expiry, TLS and transport errors without exposing NAS text.
fn directory_error(error: Error) -> &'static str {
    match error {
        Error::Server { .. } => tr("无法读取此文件夹"),
        other => safe(other),
    }
}

// The UI receives only translated errors. Session restoration additionally
// needs a typed decision before converting any transport error into text.
#[derive(Debug)]
pub(super) enum OpenError {
    Network(&'static str),
    Identity(&'static str),
    Other(String),
}
impl OpenError {
    fn transport(error: Error) -> Self {
        use io::ErrorKind::*;
        match &error {
            Error::Io(e)
                if matches!(
                    e.kind(),
                    ConnectionRefused
                        | ConnectionReset
                        | ConnectionAborted
                        | NotConnected
                        | BrokenPipe
                        | TimedOut
                        | UnexpectedEof
                        | NetworkDown
                        | NetworkUnreachable
                        | HostUnreachable
                        | AddrNotAvailable
                ) =>
            {
                Self::Network(safe(error))
            }
            Error::Timeout(_) | Error::ConnectionClosed => Self::Network(safe(error)),
            Error::Io(e) if e.kind() == InvalidData => Self::Identity(safe(error)),
            Error::IdentityChanged | Error::Tls(_) => Self::Identity(safe(error)),
            _ => Self::Other(safe(error).into()),
        }
    }
    pub(super) fn message(self) -> String {
        match self {
            Self::Network(s) | Self::Identity(s) => s.into(),
            Self::Other(s) => s,
        }
    }
}
impl From<String> for OpenError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}
impl From<&str> for OpenError {
    fn from(message: &str) -> Self {
        Self::Other(message.into())
    }
}

impl Drive {
    pub(crate) fn restrict(&mut self, allowed: &[Space], read_only: bool) {
        self.observer.restrict(allowed);
        self.writes
            .retain(|id, _| !read_only && allowed.iter().any(|s| &s.id == id));
    }
    pub(crate) fn granted(&self, id: &str) -> bool {
        self.writes.contains_key(id)
    }
    pub(crate) fn listing(&self, space: &str, path: &str) -> Result<Vec<Node>> {
        self.opening_listing(space, path, true)
            .map_err(OpenError::message)
    }

    pub(super) fn opening_listing(
        &self,
        space: &str,
        path: &str,
        retry_stale: bool,
    ) -> std::result::Result<Vec<Node>, OpenError> {
        let view = space.parse().map_err(|_| tr("空间标识无效。"))?;
        let list = || self.runtime.block_on(self.session.list_dir(view, path));
        // The first directory read after suspend can find a dead pooled
        // channel. Retry only that read, once, on a fresh channel.
        let mut result = list();
        let stale = matches!(&result, Err(Error::ConnectionClosed))
            || matches!(&result, Err(Error::Io(e)) if matches!(e.kind(),
                io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof));
        if retry_stale && stale {
            result = list();
        }
        let nodes = result.map_err(|error| match error {
            Error::Server { .. } => OpenError::from(directory_error(error)),
            other => OpenError::transport(other),
        })?;
        Ok(nodes
            .into_iter()
            .map(|n| self.node(view, n))
            .collect::<Result<_>>()?)
    }
    fn node(&self, view: u64, n: NodeInfo) -> Result<Node> {
        Ok(Node {
            version: self.session.revision(view, &n),
            native: Some((n.sync_id, n.max_id)),
            id: n.file_id,
            name: n.name,
            dir: n.file_type == FileType::Dir,
            size: n.file_size.try_into().map_err(|_| tr("文件过大。"))?,
            mtime: n.mtime.try_into().map_err(|_| tr("时间戳无效。"))?,
        })
    }

    // Runtime::block_on accepts calls from separate synchronous worker
    // threads. The session is shared without holding the Engine lock in I/O.
    pub fn connect(
        p: &Profile,
        password: String,
        otp: String,
        channels: usize,
        expected: Option<&sproto::client::KnownServer>,
        auth_code: &mut Option<u32>,
    ) -> Result<Option<(Self, Vec<Space>)>> {
        let credentials = Credentials::Password {
            username: p.username.clone(),
            password,
            otp: (!otp.is_empty()).then_some(otp),
        };
        Self::open(p, channels, credentials, None, expected, auth_code, None)
            .map_err(OpenError::message)
    }

    pub(super) fn open(
        p: &Profile,
        channels: usize,
        credentials: Credentials,
        device_uuid: Option<String>,
        expected: Option<&sproto::client::KnownServer>,
        auth_code: &mut Option<u32>,
        required: Option<&[Space]>,
    ) -> std::result::Result<Option<(Self, Vec<Space>)>, OpenError> {
        // Interactive login discovers all spaces. A remembered session
        // validates only the categories it actually uses.
        let discover =
            |personal| required.is_none_or(|spaces| spaces.iter().any(|s| s.personal == personal));
        let runtime = local(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build(),
        )?;
        let client = match runtime.block_on(Client::connect_checked(
            Config {
                host: p.host.clone(),
                port: Port(p.port),
                tls: TlsMode::Verified,
                tls_server_name: (!p.server_name.is_empty()).then(|| p.server_name.clone()),
                trusted_ca_der: vec![],
                device_uuid,
                max_channels: MaxChannels(channels),
                credentials,
            },
            expected,
        )) {
            Ok(client) => client,
            Err(Error::VerificationRequired { code }) => {
                *auth_code = Some(code);
                return Ok(None);
            }
            Err(Error::AuthenticationRejected { code, credentials }) => {
                *auth_code = Some(code);
                let message = if credentials {
                    tr("账号或密码不正确")
                } else {
                    tr("登录被拒绝")
                };
                return Err(format!("{message} (Drive {code:#06x})").into());
            }
            Err(error) => return Err(OpenError::transport(error)),
        };
        let mut observer = Observer::new(client.clone());
        let mut spaces = Vec::new();
        let mut writes = HashMap::new();
        let home = discover(true)
            .then(|| runtime.block_on(client.personal_root()))
            .transpose();
        let home = match home {
            Err(error) if required.is_some() => {
                return Err(OpenError::transport(error));
            }
            other => other,
        };
        if let Ok(Some(root)) = &home
            && root.download_allowed
        {
            observer.add(root.view_id, root.node_id);
            if let Some(grant) = WriteRoot::personal(root) {
                writes.insert(root.view_id.to_string(), grant);
            }
            spaces.push(Space {
                id: root.view_id.to_string(),
                name: "我的文件".into(),
                personal: true,
            })
        }
        let teams = if discover(false) {
            runtime.block_on(client.list_shares())
        } else {
            Ok(Vec::new())
        };
        let teams = match teams {
            Err(error) if required.is_some() => return Err(OpenError::transport(error)),
            other => other,
        };
        if let Ok(shares) = &teams {
            for share in shares {
                let id = share.view_id.to_string();
                if share.can_sync
                    && share.can_download
                    && let Some(node) = share.node_id
                    && !spaces.iter().any(|s| s.id == id)
                {
                    observer.add(share.view_id, node);
                    if let Some(grant) = WriteRoot::team(share) {
                        writes.insert(id.clone(), grant);
                    }
                    spaces.push(Space {
                        id,
                        name: share.name.clone(),
                        personal: false,
                    })
                }
            }
        }
        let discovery_warning = if teams.is_err() {
            Some(tr("团队空间列表读取失败，请重新登录后再试。"))
        } else if matches!(&home, Err(e) if !matches!(e, Error::InvalidConfig(_))) {
            Some(tr("个人空间读取失败，请重新登录后再试。"))
        } else {
            None
        };
        if spaces.is_empty() {
            teams.map_err(safe)?;
            if let Err(e) = home
                && !matches!(e, Error::InvalidConfig(_))
            {
                return Err(safe(e).into());
            }
            return Err(tr("没有允许同步和下载的空间，请检查 Drive Server 权限。").into());
        }
        Ok(Some((
            Self {
                session: ReadSession::new(client),
                observer,
                pin: expected.map(|known| known.certificate_signature.clone()),
                discovery_warning,
                writes,
                channels,
                runtime,
            },
            spaces,
        )))
    }
}

macro_rules! samples {
    ($($path:literal),* $(,)?) => {
        &[$((concat!("/",$path),include_bytes!(concat!("../../demo/",$path)) as &[u8])),*]
    };
}

const FILES: &[(&str, &[u8])] = samples!(
    "山径徒步计划.md",
    "湖畔清晨.png",
    "拍摄器材清单.csv",
    "林间声音笔记.txt",
    "照片索引.py",
    "旅行影像/远山月色.png",
    "旅行影像/导出说明.txt",
    "旅行影像/松林与湖.png",
    "设计素材/标记说明.txt",
    "设计素材/松林色板.txt",
    "项目文档/欢迎使用 PineDock.md",
    "项目文档/镜头表.csv",
);

fn demo_listing(path: &str) -> Result<Vec<Node>> {
    let prefix = format!("{}/", path.trim_end_matches('/'));
    let mut nodes: Vec<Node> = Vec::new();
    for (index, &(file, bytes)) in FILES.iter().enumerate() {
        let Some(tail) = file.strip_prefix(&prefix) else {
            continue;
        };
        let (name, dir) = tail
            .split_once('/')
            .map_or((tail, false), |(name, _)| (name, true));
        if nodes.iter().any(|n| n.name == name) {
            continue;
        }
        let id = format!("{}{}", prefix, name)
            .trim_start_matches('/')
            .to_string();
        nodes.push(Node {
            native: None,
            version: if dir {
                id.clone()
            } else {
                format!("{:x}", Sha256::digest(bytes))
            },
            id,
            name: name.into(),
            dir,
            size: if dir { 0 } else { bytes.len() as i64 },
            mtime: 1798010580 - index as i64 * 92100,
        });
    }
    if nodes.is_empty() {
        return Err(tr("演示目录不存在。").into());
    }
    Ok(nodes)
}

impl Source {
    pub(crate) fn revision(&self, space: &str) -> u64 {
        match self {
            Self::Drive(d) => d.observer.revision(space),
            _ => 0,
        }
    }

    pub(crate) fn observation_status(&self) -> (bool, u64) {
        match self {
            Self::Drive(d) => d.observer.status(),
            _ => (false, 0),
        }
    }

    pub(crate) fn observe(&self) -> bool {
        match self {
            Self::Drive(d) => d.observer.start(&d.runtime),
            _ => false,
        }
    }

    pub fn restore_id(&self) -> &str {
        match self {
            Self::Demo => "demo",
            Self::Offline => "",
            Self::Drive(d) => d.session.restore_identity(),
        }
    }

    fn write_target(&self, space: &str) -> Result<(&Drive, &WriteRoot)> {
        let Self::Drive(d) = self else {
            return Err(tr("演示或离线空间不支持上传。").into());
        };
        let root = d
            .writes
            .get(space)
            .ok_or(tr("当前空间缺少写入权限或可验证的根身份。"))?;
        Ok((d, root))
    }

    pub fn writable(&self, space: &str) -> bool {
        self.write_target(space).is_ok()
    }

    pub fn events(
        &self,
        space: &str,
        path: &str,
        expected_root: &str,
        cursor: u64,
    ) -> Result<sproto::actions::native::EventBatch> {
        check_path(path)?;
        let (d, root) = self.write_target(space)?;
        d.runtime
            .block_on(d.session.events_at(root, path, expected_root, cursor))
            .map_err(|e| match e {
                Error::CursorReset { .. } | Error::UnsupportedServer { .. } | Error::Decode(_) => {
                    EVENT_UNAVAILABLE.into()
                }
                // A lost root, access denial or connection failure must pause
                // the task, not look like a quiet or unsupported event feed.
                _ => safe(e).into(),
            })
    }

    pub fn delta_stats(&self, space: &str) -> DeltaStats {
        match (self, space.parse()) {
            (Self::Drive(d), Ok(view)) => d.session.delta_stats(view),
            _ => DeltaStats::default(),
        }
    }

    pub fn upload(
        &self,
        space: &str,
        path: &str,
        expected: Option<&Node>,
        staged: &Path,
        parent: Option<&str>,
        mode: Upload<'_>,
    ) -> Result<(Node, Option<String>)> {
        check_path(path)?;
        let (d, root) = self.write_target(space)?;
        let view = space.parse().map_err(|_| tr("空间标识无效。"))?;
        if expected.is_some_and(|n| n.dir || path.rsplit('/').next() != Some(n.name.as_str())) {
            return Err(tr(STALE).into());
        }
        let base = expected.map(|n| (n.id.as_str(), n.version.as_str()));
        let file = local(
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(staged),
        )?;
        if !local(file.metadata())?.is_file() {
            return Err(tr("只能上传普通文件。").into());
        }
        let (n, digest) = match mode {
            Upload::Paired(basis) => {
                let n = d
                    .runtime
                    .block_on(
                        d.session
                            .upload_version_at(root, path, base, file, parent, basis),
                    )
                    .map_err(safe)?;
                (n, None)
            }
            Upload::Mounted(readback) => {
                let (n, digest) = d
                    .runtime
                    .block_on(
                        d.session
                            .upload_for_mount(root, path, base, file, parent, readback),
                    )
                    .map_err(safe)?;
                (n, Some(digest))
            }
        };
        Ok((d.node(view, n)?, digest))
    }

    pub fn rename(
        &self,
        space: &str,
        target: sproto::read_session::RenameTarget<'_>,
    ) -> Result<Node> {
        check_path(target.from)?;
        check_path(target.to)?;
        let (d, root) = self.write_target(space)?;
        let view = space.parse().map_err(|_| tr("空间标识无效。"))?;
        let n = d
            .runtime
            .block_on(d.session.rename_at(root, target))
            .map_err(safe)?;
        d.node(view, n)
    }

    /// One current, complete directory from the server. Do not descend into
    /// children, hydrate bodies or trust an offline cache for space reclamation.
    pub(super) fn compare(
        &self,
        space: &str,
        path: &str,
        files: Vec<Candidate>,
    ) -> Result<HashMap<String, String>> {
        check_path(path)?;
        let Self::Drive(d) = self else {
            return Err(tr("请先连接 NAS。").into());
        };
        let view = space.parse().map_err(|_| tr("空间标识无效。"))?;
        let mut expected = HashMap::new();
        for file in files {
            if file.name.is_empty()
                || file.name.contains('/')
                || matches!(file.name.as_str(), "." | "..")
                || file.id.is_empty()
                || file.checksum.len() != 32
                || !file.checksum.bytes().all(|v| v.is_ascii_hexdigit())
                || expected.insert(file.name.clone(), file).is_some()
            {
                return Err(tr("操作参数不完整。").into());
            }
        }
        let rows = d
            .runtime
            .block_on(d.session.list_dir(view, path))
            .map_err(directory_error)?;
        Ok(rows
            .into_iter()
            .filter_map(|n| {
                let known = expected.get(&n.name)?;
                if n.file_type != FileType::File
                    || n.file_id != known.id
                    || n.file_size != known.size
                    || !n.hash.eq_ignore_ascii_case(&known.checksum)
                {
                    return None;
                }
                let version = d.session.revision(view, &n);
                Some((n.name, version))
            })
            .collect())
    }

    pub fn members(&self, space: &str, path: &str) -> Result<Vec<Member>> {
        self.write_target(space)?;
        self.inventory(space, path)
    }
    pub(super) fn inventory(&self, space: &str, path: &str) -> Result<Vec<Member>> {
        check_path(path)?;
        let Self::Drive(d) = self else {
            return Err(tr("请先连接 NAS。").into());
        };
        let view = space.parse().map_err(|_| tr("空间标识无效。"))?;
        d.runtime
            .block_on(d.session.members_at(view, path))
            .map_err(directory_error)?
            .into_iter()
            .map(|n| match n.file_type {
                FileType::Symlink => Ok(Member::Link(n.name)),
                FileType::File | FileType::Dir => d.node(view, n).map(Member::Entry),
            })
            .collect()
    }

    pub fn mkdir(&self, space: &str, path: &str, parent: Option<&str>) -> Result<Node> {
        check_path(path)?;
        let (d, root) = self.write_target(space)?;
        let view = space.parse().map_err(|_| tr("空间标识无效。"))?;
        let n = d
            .runtime
            .block_on(d.session.mkdir_at(root, path, parent))
            .map_err(safe)?;
        d.node(view, n)
    }

    pub fn listing(&self, space: &str, path: &str) -> Result<Vec<Node>> {
        check_path(path)?;
        match self {
            Self::Offline => Err(tr("这个目录还没有本地索引，请先连接 NAS。").into()),
            Self::Demo => demo_listing(path),
            Self::Drive(d) => d.listing(space, path),
        }
    }

    // Return the digest computed during transfer. The cache stores it alongside
    // the immutable object so subsequent reads can detect local corruption.
    pub fn download(&self, space: &str, path: &str, node: &Node, dest: &Path) -> Result<String> {
        self.download_update(space, path, node, dest, None)
    }

    pub fn download_update(
        &self,
        space: &str,
        path: &str,
        node: &Node,
        dest: &Path,
        basis: Option<DownloadBasis>,
    ) -> Result<String> {
        check_path(path)?;
        match self {
            Self::Offline => Err(tr("离线期间只能读取已经缓存的文件。").into()),
            Self::Demo => {
                let (_, bytes) = FILES
                    .iter()
                    .find(|(name, _)| *name == path)
                    .ok_or(tr(STALE))?;
                let digest = format!("{:x}", Sha256::digest(bytes));
                if digest != node.version {
                    return Err(tr(STALE).into());
                }
                let mut file = local(OpenOptions::new().write(true).create_new(true).open(dest))?;
                local(file.write_all(bytes))?;
                local(file.sync_all())?;
                Ok(digest)
            }
            Self::Drive(d) => {
                if node.dir || path.rsplit('/').next() != Some(node.name.as_str()) {
                    return Err(tr(STALE).into());
                }
                let view = space.parse().map_err(|_| tr("空间标识无效。"))?;
                let size = node.size.try_into().map_err(|_| tr(STALE))?;
                let content = d
                    .runtime
                    .block_on(d.session.download_version_at(
                        view,
                        path,
                        DownloadTarget {
                            id: &node.id,
                            revision: &node.version,
                            size,
                        },
                        dest,
                        basis,
                    ))
                    .map_err(safe)?;
                Ok(content.sha256)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_transport_failures_can_schedule_reconnects() {
        use io::ErrorKind::*;
        for kind in [
            ConnectionRefused,
            NetworkUnreachable,
            HostUnreachable,
            NetworkDown,
            TimedOut,
            UnexpectedEof,
        ] {
            assert!(matches!(
                OpenError::transport(Error::Io(kind.into())),
                OpenError::Network(_)
            ));
        }
        for error in [
            Error::SessionInvalid,
            Error::WriteUnconfirmed,
            Error::Io(StorageFull.into()),
            Error::Io(PermissionDenied.into()),
        ] {
            assert!(matches!(OpenError::transport(error), OpenError::Other(_)));
        }
        for error in [Error::IdentityChanged, Error::Io(InvalidData.into())] {
            assert!(matches!(
                OpenError::transport(error),
                OpenError::Identity(_)
            ));
        }
    }

    #[test]
    fn non_network_sources_never_write() {
        for source in [Source::Demo, Source::Offline] {
            assert!(!source.writable("home"));
            assert!(source.mkdir("home", "/new", None).is_err());
            assert!(
                source
                    .upload(
                        "home",
                        "/new",
                        None,
                        Path::new("unused"),
                        None,
                        Upload::Paired(None)
                    )
                    .is_err()
            );
        }
        assert_eq!(Source::Demo.restore_id(), "demo");
        assert_eq!(Source::Offline.restore_id(), "");
    }

    #[test]
    fn worker_sources_share_across_threads_and_errors_hide_peer_text() {
        fn shared<T: Clone + Send + Sync>() {}
        shared::<Source>();
        for error in [
            Error::Server {
                code: 1,
                reason: "private".into(),
            },
            Error::Decode("private".into()),
            Error::InvalidConfig("private".into()),
        ] {
            assert!(!safe(error).contains("private"));
        }
        assert!(matches!(
            safe(Error::StaleFile),
            STALE | "File changed or moved. Refresh and try again."
        ));
    }
}
