// SPDX-License-Identifier: MIT
//! Direct read-only Synology Drive transport and compile-time demonstration data.
use crate::{Result, check_path, local};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sproto::{
    Client, Error, TlsMode,
    actions::list::FileType,
    client::{Config, Credentials, MaxChannels, Port},
    read_session::ReadSession,
};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    sync::Arc,
};
use tokio::runtime::Runtime;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Space {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Serialize, Deserialize)]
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
}

#[derive(Clone)]
pub(crate) enum Source {
    Offline,
    Demo,
    Drive(Arc<Drive>),
}

pub(crate) struct Drive {
    session: ReadSession,
    runtime: Runtime,
}

const STALE: &str = "文件已更改或移动，请刷新目录后重试。";
// Never forward protocol errors, which may include peer-controlled strings.
fn safe(e: Error) -> &'static str {
    match e {
        Error::StaleFile => STALE,
        Error::Timeout(_) => "连接或读取超时，请检查网络",
        Error::Tls(_) | Error::InvalidConfig(_) => "请检查证书名称、系统信任链及连接参数",
        Error::SessionInvalid => "会话失效，请重新登录",
        Error::DownloadPermissionDenied { .. } => "服务器拒绝下载该文件",
        Error::Server { .. } => "服务器拒绝请求，请检查账号、密码、动态验证码及访问权限",
        Error::Io(e) if e.kind() == io::ErrorKind::InvalidData => {
            "TLS 验证或数据校验失败，请检查证书和服务器地址"
        }
        Error::Io(e)
            if matches!(
                e.kind(),
                io::ErrorKind::AlreadyExists
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::StorageFull
            ) =>
        {
            "无法保存文件，请检查缓存空间和权限"
        }
        Error::Io(_) | Error::ConnectionClosed => "连接或读写失败，请检查地址、端口和网络",
        _ => "协议或内容校验失败，请刷新目录并检查 Drive Server 兼容性",
    }
}

impl Drive {
    // Runtime::block_on accepts calls from separate synchronous worker
    // threads. The session is shared without holding the Engine lock in I/O.
    pub fn connect(p: &Profile, password: String, otp: String) -> Result<(Self, Vec<Space>)> {
        let runtime = local(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build(),
        )?;
        let client = runtime
            .block_on(Client::connect(Config {
                host: p.host.clone(),
                port: Port(p.port),
                tls: TlsMode::Verified,
                tls_server_name: (!p.server_name.is_empty()).then(|| p.server_name.clone()),
                trusted_ca_der: vec![],
                device_uuid: None,
                max_channels: MaxChannels::default(),
                credentials: Credentials::Password {
                    username: p.username.clone(),
                    password,
                    otp: (!otp.is_empty()).then_some(otp),
                },
            }))
            .map_err(safe)?;
        let mut spaces = Vec::new();
        let home = runtime.block_on(client.personal_root());
        if let Ok(root) = &home
            && root.download_allowed
        {
            spaces.push(Space {
                id: root.view_id.to_string(),
                name: "我的文件".into(),
            })
        }
        let teams = runtime.block_on(client.list_shares());
        if let Ok(shares) = &teams {
            for share in shares {
                let id = share.view_id.to_string();
                if share.can_sync
                    && share.can_download
                    && share.node_id.is_some()
                    && !spaces.iter().any(|s| s.id == id)
                {
                    spaces.push(Space {
                        id,
                        name: share.name.clone(),
                    })
                }
            }
        }
        if spaces.is_empty() {
            teams.map_err(safe)?;
            if let Err(e) = home
                && !matches!(e, Error::InvalidConfig(_))
            {
                return Err(safe(e).into());
            }
            return Err("没有允许同步和下载的空间，请检查 Drive Server 权限。".into());
        }
        Ok((
            Self {
                session: ReadSession::new(client),
                runtime,
            },
            spaces,
        ))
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
        return Err("演示目录不存在。".into());
    }
    Ok(nodes)
}

impl Source {
    pub fn listing(&self, space: &str, path: &str) -> Result<Vec<Node>> {
        check_path(path)?;
        match self {
            Self::Offline => Err("这个目录还没有本地索引，请先连接 NAS。".into()),
            Self::Demo => demo_listing(path),
            Self::Drive(d) => {
                let view = space.parse().map_err(|_| "空间标识无效。")?;
                let nodes = d
                    .runtime
                    .block_on(d.session.list_dir(view, path))
                    .map_err(safe)?;
                nodes
                    .into_iter()
                    .map(|n| {
                        Ok(Node {
                            version: d.session.revision(view, &n),
                            id: n.file_id,
                            name: n.name,
                            dir: n.file_type == FileType::Dir,
                            size: n.file_size.try_into().map_err(|_| "文件过大。")?,
                            mtime: n.mtime.try_into().map_err(|_| "时间戳无效。")?,
                        })
                    })
                    .collect()
            }
        }
    }

    // Return the digest computed during transfer. The cache stores it alongside
    // the immutable object so subsequent reads can detect local corruption.
    pub fn download(&self, space: &str, path: &str, node: &Node, dest: &Path) -> Result<String> {
        check_path(path)?;
        match self {
            Self::Offline => Err("离线期间只能读取已经缓存的文件。".into()),
            Self::Demo => {
                let (_, bytes) = FILES.iter().find(|(name, _)| *name == path).ok_or(STALE)?;
                let digest = format!("{:x}", Sha256::digest(bytes));
                if digest != node.version {
                    return Err(STALE.into());
                }
                let mut file = local(OpenOptions::new().write(true).create_new(true).open(dest))?;
                local(file.write_all(bytes))?;
                local(file.sync_all())?;
                Ok(digest)
            }
            Self::Drive(d) => {
                if node.dir || path.rsplit('/').next() != Some(node.name.as_str()) {
                    return Err(STALE.into());
                }
                let view = space.parse().map_err(|_| "空间标识无效。")?;
                let size = node.size.try_into().map_err(|_| STALE)?;
                let content = d
                    .runtime
                    .block_on(d.session.download_checked_at(
                        view,
                        path,
                        &node.id,
                        &node.version,
                        size,
                        dest,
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
        assert_eq!(safe(Error::StaleFile), STALE);
    }
}
