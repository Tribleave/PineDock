use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncWrite;
use uuid::Uuid;
#[cfg(test)]
#[path = "diagnostics_client_tests.rs"]
mod diagnostics_tests;

use crate::{
    Error, actions,
    channel::{self, Channel, TlsMode},
    error::Result,
    frame,
    pool::{self, Pool},
    pstream::PObject,
};

// Only interpret challenges on the direct password-auth reply. Other
// commands can use the same numbers for unrelated permission failures.
fn auth_response(result: Result<PObject>, submitted: bool) -> Result<PObject> {
    match result {
        Err(Error::Server { code, reason }) => {
            // Some builds supply a descriptive sentence or an underscore-
            // separated identifier instead of a fixed English reason.
            let words: Vec<_> = reason
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase)
                .collect();
            let has = |word: &str| words.iter().any(|v| v == word);
            let otp = has("otp")
                || has("totp")
                || has("2fa")
                || has("mfa")
                || (has("two") && has("factor"))
                || (has("one") && has("time") && has("password"));
            let required = has("required")
                || has("requires")
                || has("require")
                || has("need")
                || has("needed")
                || has("enforced")
                || has("missing");
            let invalid = has("invalid") || has("incorrect") || has("expired") || has("wrong");
            // Drive Server 16111 can request a second factor with only 0x1008.
            // A generic refusal mentioning several possible causes is ambiguous.
            let password_error = has("password") && invalid && !(has("one") && has("time"));
            let challenge = !password_error
                && !has("disabled")
                && !has("not")
                && ((code == 0x1008 && !has("privilege") && !has("locked"))
                    || (otp && (required || invalid))
                    || has("otprequired")
                    || has("needotp")
                    || ((words.is_empty() || has("unknown"))
                        && (code == 0x100d || (submitted && code == 0x100e))));
            if challenge && (0x1000..=0x1fff).contains(&code) {
                Err(Error::VerificationRequired { code })
            } else {
                let credentials = !otp
                    && !has("expired")
                    && !has("locked")
                    && (has("password") || has("username") || has("credentials"))
                    && (has("invalid") || has("incorrect") || has("wrong"));
                Err(Error::AuthenticationRejected { code, credentials })
            }
        }
        Ok(response)
            if response
                .get("session")
                .and_then(PObject::as_str)
                .is_none_or(str::is_empty)
                && ["otp_required", "need_otp"]
                    .iter()
                    .any(|key| response.get(key).and_then(PObject::as_int) == Some(1)) =>
        {
            Err(Error::VerificationRequired { code: 0 })
        }
        other => other,
    }
}

/// An authenticated client for the Synology Drive protocol.
///
/// Created via [`Client::connect`]. Cloning is cheap (the connection pool is shared).
#[derive(Clone)]
pub struct Client {
    pub(crate) pool: Arc<Pool>,
    agent: PObject,
    session: String,
    pub(crate) server_build: u64,
    restore_identity: String,
}

/// Extra checks for a server already known to another local client.
/// Neither value is a login credential. Do not expose them to UI logs.
#[derive(Clone)]
pub struct KnownServer {
    pub restore_id: String,
    pub certificate_signature: Vec<u8>,
}

async fn preauth(ch: &mut Channel, expected: Option<&KnownServer>) -> Result<(String, u64)> {
    let info = ch
        .request(
            frame::SCMD_SERVER_INFO,
            &pmap! { "_action" => "query_server_info", "get_all" => true },
        )
        .await?;
    let identity = info
        .get("database_restore_id")
        .and_then(PObject::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::Decode("missing preauth restore identity".into()))?;
    if expected.is_some_and(|server| server.restore_id != identity) {
        return Err(Error::IdentityChanged);
    }
    let build = info
        .get("package_version")
        .and_then(|v| v.get("build"))
        .and_then(PObject::as_int)
        .unwrap_or_default();
    Ok((identity.to_owned(), build))
}

/// Configuration for connecting to a Synology Drive server.
///
/// Use [`Config::builder()`] to construct. `host` and `credentials` are required;
/// all other fields have sensible defaults.
///
/// ```rust
/// use sproto::{Client, TlsMode};
/// use sproto::client::{Config, Credentials};
///
/// let config = Config::builder()
///     .host("192.168.1.100")
///     .port(6690)
///     .tls(TlsMode::Verified)
///     .credentials(Credentials::Password {
///         username: "admin".to_string(),
///         password: "secret".to_string(),
///         otp: None,
///     })
///     .build();
/// ```
#[derive(macon::Builder)]
pub struct Config {
    /// NAS hostname or IP address.
    #[builder(Default=!)]
    pub host: String,

    /// Certificate identity, when connecting through an IP/VPN address.
    /// Never disables chain or hostname verification.
    pub tls_server_name: Option<String>,

    /// Port number (default: 6690).
    #[builder(Default)]
    pub port: Port,

    /// TLS mode.
    ///
    /// For a private CA, provide `trusted_ca_der`; certificate names remain verified.
    #[builder(Default)]
    pub tls: TlsMode,

    /// Additional trusted CA certificates in DER encoding, scoped to this client.
    #[builder(Default)]
    pub trusted_ca_der: Vec<Vec<u8>>,

    /// Authentication credentials.
    pub credentials: Credentials,

    /// This device's UUID. Auto-generated if `None`.
    pub device_uuid: Option<String>,

    /// Maximum number of concurrent connections in the pool.
    #[builder(Default)]
    pub max_channels: MaxChannels,
}

/// Authentication credentials for a Synology Drive server.
///
/// ```rust
/// use sproto::client::Credentials;
///
/// // Username/password (with optional 2FA)
/// let creds = Credentials::Password {
///     username: "admin".to_string(),
///     password: "secret".to_string(),
///     otp: Some("123456".to_string()),
/// };
///
/// // A session previously established by this client (never read official credentials).
/// let creds = Credentials::Session {
///     session: "your-session-token".to_string(),
///     restore_id: "your-restore-id".to_string(),
/// };
/// ```
pub enum Credentials {
    /// Reuse an existing session token.
    Session { session: String, restore_id: String },
    /// Authenticate with username/password.
    Password {
        username: String,
        password: String,
        otp: Option<String>,
    },
}

/// Default port for the Synology Drive protocol.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Port(pub u16);

impl Default for Port {
    fn default() -> Self {
        Self(6690)
    }
}

impl From<u16> for Port {
    fn from(v: u16) -> Self {
        Self(v)
    }
}

/// Maximum number of concurrent pool channels.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaxChannels(pub usize);

impl MaxChannels {
    /// Keep directory and version requests responsive during file transfers.
    pub const METADATA_RESERVE: usize = 2;
    pub fn transfer_limit(self) -> usize {
        self.0.saturating_sub(Self::METADATA_RESERVE).max(1)
    }
}

impl Default for MaxChannels {
    fn default() -> Self {
        Self(5)
    }
}

impl From<usize> for MaxChannels {
    fn from(v: usize) -> Self {
        Self(v)
    }
}

impl Client {
    /// Check the native TLS upgrade and pre-login server identity. There is no
    /// credentials argument, no authentication frame and no access to a view.
    pub async fn probe(
        host: &str,
        port: u16,
        tls_name: Option<&str>,
        expected: Option<&KnownServer>,
    ) -> Result<u64> {
        let mut ch = Channel::connect(
            host,
            port,
            tls_name,
            TlsMode::Verified,
            None,
            expected.map(|s| s.certificate_signature.as_slice()),
        )
        .await?;
        Ok(preauth(&mut ch, expected).await?.1)
    }

    /// Connect to a Synology Drive server and authenticate.
    #[tracing::instrument(skip_all)]
    pub async fn connect(config: Config) -> Result<Self> {
        Self::connect_checked(config, None).await
    }

    /// Confirm identity on the same channel before sending any login data.
    pub async fn connect_checked(config: Config, expected: Option<&KnownServer>) -> Result<Self> {
        let device_uuid = config
            .device_uuid
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let tls_config = match config.tls {
            #[cfg(test)]
            TlsMode::None => None,
            _ => Some(Arc::new(channel::build_tls_config_with_ca(
                config.tls,
                &config.trusted_ca_der,
            )?)),
        };

        tracing::debug!("connecting auth channel");
        let mut ch = Channel::connect(
            &config.host,
            config.port.0,
            config.tls_server_name.as_deref(),
            config.tls,
            tls_config.as_ref(),
            expected.map(|s| s.certificate_signature.as_slice()),
        )
        .await?;

        // AuthSession in the official client uses ProtocolFactory's envelope.
        // Without agent.version this server returns 20481 even when
        // client_version is present. Obtain restore identity before login.
        let (initial_restore, _) = preauth(&mut ch, expected).await?;
        let auth_agent = crate::pool::agent_map(&device_uuid, &initial_restore);

        let (session, supplied_restore_id) = match &config.credentials {
            Credentials::Password {
                username,
                password,
                otp,
            } => {
                let req = pmap! {
                    "@proto" => protocol_header(),
                    "_agent" => auth_agent,
                    "_action" => "auth",
                    "dry_run" => false,
                    "renew_session" => "",
                    "client_type" => "drive",
                    "username" => username.as_str(),
                    "password" => password.as_str(),
                    "client" => "SynologyDriveClient",
                    "otp" => otp.as_deref().unwrap_or(""),
                    "client_version" => crate::frame::CLIENT_VERSION,
                };
                tracing::debug!("authenticating");
                let resp = auth_response(
                    ch.request(frame::SCMD_AUTH, &req).await,
                    otp.as_deref().is_some_and(|code| !code.is_empty()),
                )?;
                tracing::debug!("authenticated");
                let session = resp
                    .get("session")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| Error::Decode("missing session in auth response".into()))?
                    .to_string();

                (session, None)
            }
            Credentials::Session {
                session,
                restore_id,
            } => {
                // Check the verified peer before disclosing a bearer credential,
                // even when an imported certificate pin was never configured.
                if session.is_empty() || restore_id.is_empty() || *restore_id != initial_restore {
                    return Err(Error::IdentityChanged);
                }
                (session.clone(), Some(restore_id.as_str()))
            }
        };

        let info_req = pmap! {
            "_action" => "query_server_info",
            "get_all" => true,
            "session" => session.as_str(),
        };
        tracing::debug!("querying server info");
        let info_resp = ch.request(frame::SCMD_SERVER_INFO, &info_req).await?;
        tracing::debug!("server info received");

        let restore_id = info_resp
            .get("database_restore_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::Decode("missing database_restore_id".into()))?
            .to_string();
        if expected.is_some_and(|server| server.restore_id != restore_id)
            || supplied_restore_id.is_some_and(|id| id != restore_id)
        {
            return Err(Error::IdentityChanged);
        }

        let server_build = info_resp
            .get("package_version")
            .and_then(|v| v.get("build"))
            .and_then(PObject::as_int)
            .ok_or_else(|| Error::Decode("missing package_version.build".into()))?;

        let agent = crate::pool::agent_map(&device_uuid, &restore_id);

        let pool = Arc::new(Pool::new(pool::Config {
            tls_config,
            expected_signature: expected.map(|s| s.certificate_signature.clone()),
            restore_id: restore_id.clone(),
            device_uuid,
            tls: config.tls,
            host: config.host,
            tls_server_name: config.tls_server_name,
            port: config.port.0,
            session: session.clone(),
            max_channels: config.max_channels.0,
            max_waiters: config.max_channels.0.saturating_mul(8),
            queue_wait_timeout: std::time::Duration::from_secs(30),
        })?);

        tracing::debug!("donating auth channel to pool");
        pool.donate(ch).await?;
        tracing::debug!("client ready");

        Ok(Self {
            pool,
            agent,
            session,
            server_build,
            restore_identity: restore_id,
        })
    }

    /// For explicit OS keyring integration only. This pair is a credential.
    /// Never put it in a profile, log, IPC response or command line.
    pub fn keyring_session(&self) -> (&str, &str) {
        (
            &self.session,
            self.agent
                .get("device_uuid")
                .and_then(PObject::as_str)
                .unwrap_or_default(),
        )
    }

    /// One-way identity for matching server echoes across reconnects.
    pub fn commit_fingerprint(&self) -> String {
        session_fingerprint(&self.session)
    }

    /// Non-secret server build used for capability selection.
    pub fn server_build(&self) -> u64 {
        self.server_build
    }

    /// Compare with the persisted identity before resuming an event cursor.
    pub fn restore_identity(&self) -> &str {
        &self.restore_identity
    }

    /// Pre-create pool channels in parallel.
    ///
    /// Call this before bulk operations to avoid per-channel connection overhead.
    /// `count` is the number of channels to create (capped at the pool's max).
    pub async fn warm_pool(&self, count: usize) -> Result<()> {
        self.pool.warm(count).await
    }

    #[must_use]
    /// Build a request `PObject` with the standard envelope fields.
    pub(crate) fn build_request(&self, action: &str, fields: PObject) -> PObject {
        let mut map = BTreeMap::new();

        map.insert("@proto".into(), protocol_header());

        map.insert("_agent".into(), self.agent.clone());
        map.insert("_action".into(), PObject::Str(action.to_string()));
        map.insert("session".into(), PObject::Str(self.session.clone()));

        if let PObject::Map(mut extra) = fields {
            map.append(&mut extra);
        }

        PObject::Map(map)
    }

    /// List available shares/views.
    pub async fn list_shares(&self) -> Result<Vec<actions::list::ShareInfo>> {
        let mut guard = self.pool.acquire().await?;
        let result = actions::list::list_team_folder(guard.channel(), self).await;
        guard.poison_on_err(result)
    }

    /// List directory contents using the `list` action (paginated).
    pub async fn list_dir(&self, view_id: u64, path: &str) -> Result<Vec<actions::list::NodeInfo>> {
        crate::diagnostics::directory(async {
            let mut guard = self.pool.acquire().await?;
            let result = actions::list::list(guard.channel(), self, view_id, path).await;
            guard.poison_on_err(result)
        })
        .await
    }

    /// List directory contents for sync using `list_sync_to_device`.
    /// Only works with team folder view IDs from `list_shares`.
    ///
    /// Pass a `cursor` from a previous call to enable the server's change-detection
    /// fast path. If the directory is unchanged, the server returns the same cursor
    /// with no node list, skipping the full transfer.
    pub async fn list_sync(
        &self,
        view_id: u64,
        path: &str,
        cursor: Option<&str>,
    ) -> Result<actions::list::DirectoryListing> {
        let mut guard = self.pool.acquire().await?;
        let result =
            actions::list::list_sync_to_device(guard.channel(), self, view_id, path, cursor).await;
        guard.poison_on_err(result)
    }

    /// Download a single file by its `file_id` to a local path.
    ///
    /// The `file_id` comes from a prior `list_dir` call's `NodeInfo`.
    pub async fn download(&self, file_id: &str, dest: &Path) -> Result<()> {
        let mut guard = self.pool.acquire().await?;
        let result = actions::download::download(guard.channel(), self, file_id, dest).await;

        guard.poison_on_err(result)
    }

    /// Download a single file by its `file_id` to any `AsyncWrite` sink.
    pub async fn download_to<W: AsyncWrite + Unpin + Send>(
        &self,
        file_id: &str,
        dest: &mut W,
    ) -> Result<()> {
        let mut guard = self.pool.acquire().await?;
        let result = actions::download::download_to(guard.channel(), self, file_id, dest).await;

        guard.poison_on_err(result.map(|_| ()))
    }
}

fn protocol_header() -> PObject {
    pmap! {
        "type" => "header", "body-continue" => false,
        "date" => unix_timestamp(),
        "version" => pmap! { "major" => 7u64, "minor" => 0u64 },
    }
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Domain-separated digest; not usable to authenticate a connection.
pub(crate) fn session_fingerprint(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"drive-native-committer-v1\0");
    hash.update(value.as_bytes());
    format!("{:x}", hash.finalize())
}

#[cfg(test)]
mod auth_regression {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    #[test]
    fn otp_is_a_distinct_auth_result() {
        let needs_code = |code, reason: &str, sent| {
            matches!(
                auth_response(
                    Err(Error::Server {
                        code,
                        reason: reason.into()
                    }),
                    sent
                ),
                Err(Error::VerificationRequired { .. })
            )
        };
        assert!(needs_code(0x1008, "unknown", false));
        assert!(needs_code(0x1008, "Authentication failed", false));
        assert!(!needs_code(0x1008, "Invalid password", false));
        assert!(!needs_code(
            0x1001,
            "Invalid username or password or OTP",
            false
        ));
        assert!(needs_code(0x100d, "unknown", false));
        assert!(needs_code(0x1007, "OTP required", false));
        assert!(needs_code(0x100e, "Invalid otp", true));
        assert!(needs_code(0x100e, "Invalid otp", false));
        assert!(needs_code(
            0x1010,
            "The account requires an OTP code.",
            false
        ));
        assert!(needs_code(0x1010, "auth_need_otp", false));
        assert!(!needs_code(0x1010, "OTP not required", false));
        assert!(!needs_code(0x100d, "User privilege error", false));
        assert!(!needs_code(0x1001, "Invalid password", true));
        assert!(!needs_code(0x9003, "Otp required", false));
        for (reason, clearly_rejected) in [
            ("Invalid username or password", true),
            ("password expired", false),
            ("Invalid username or password or OTP", false),
            ("unknown", false),
        ] {
            assert!(
                matches!(auth_response(Err(Error::Server {code:0x1001,reason:reason.into()}),false),
                Err(Error::AuthenticationRejected{credentials,..}) if credentials==clearly_rejected)
            );
        }
        assert!(matches!(
            auth_response(Ok(pmap! { "otp_required" => 1_u64 }), false),
            Err(Error::VerificationRequired { .. })
        ));
        assert!(
            auth_response(
                Ok(pmap! { "session" => "active", "otp_required" => 1_u64 }),
                false
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn auth_uses_preauth_restore_and_complete_agent_envelope() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            for command in [
                frame::SCMD_SERVER_INFO,
                frame::SCMD_AUTH,
                frame::SCMD_SERVER_INFO,
                frame::SCMD_CONNECT,
            ] {
                let mut header = [0u8; 8];
                socket.read_exact(&mut header).await.unwrap();
                assert_eq!(header[5], command);
                let req = crate::pstream::decode_from(&mut socket, None)
                    .await
                    .unwrap();
                let response = if command == frame::SCMD_AUTH {
                    let agent = req.get("agent").unwrap();
                    assert_eq!(
                        agent.get("platform").and_then(PObject::as_str),
                        Some("linux")
                    );
                    assert_eq!(
                        agent.get("restore_id").and_then(PObject::as_str),
                        Some("fixture-restore")
                    );
                    assert_eq!(
                        agent.get("device_uuid").and_then(PObject::as_str),
                        Some("fixture-device")
                    );
                    assert_eq!(
                        agent
                            .get("version")
                            .unwrap()
                            .get("build")
                            .and_then(PObject::as_int),
                        Some(frame::CLIENT_BUILD)
                    );
                    assert!(req.get("@proto").is_some());
                    pmap! {"session"=>"fixture-session"}
                } else if command == frame::SCMD_SERVER_INFO {
                    pmap! {"database_restore_id"=>"fixture-restore","package_version"=>pmap!{"build"=>17892u64}}
                } else {
                    pmap! {"alive"=>150u64}
                };
                let mut wire = Vec::new();
                crate::pstream::encode(&response, &mut wire).unwrap();
                socket.write_all(&wire).await.unwrap();
            }
        });
        let client = Client::connect(
            Config::builder()
                .host("127.0.0.1")
                .port(port)
                .tls(TlsMode::None)
                .device_uuid("fixture-device".to_owned())
                .credentials(Credentials::Password {
                    username: "fixture".into(),
                    password: "fixture".into(),
                    otp: None,
                })
                .build(),
        )
        .await
        .unwrap();
        assert_eq!(client.restore_identity(), "fixture-restore");
        server.await.unwrap();
    }
}
