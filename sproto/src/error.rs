use crate::pstream::PObject;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the TLS certificate or Drive database identity changed")]
    IdentityChanged,
    #[error("remote write may have committed; refresh before planning any further action")]
    WriteUnconfirmed,
    #[error("missing required writable identity or permissions")]
    WriteRefused,
    #[error("file identity or version changed")]
    StaleFile,
    /// The server no longer accepts the durable cursor; rebuild, never rewind
    /// and continue applying deltas to the existing index.
    #[error("event cursor {requested} exceeds server cursor {available}; recovery required")]
    CursorReset { requested: u64, available: u64 },
    #[error("operation timed out: {0}")]
    Timeout(&'static str),
    /// I/O error
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// TLS error
    #[error("TLS error: {0}")]
    Tls(#[from] rustls::Error),

    /// Protocol error: bad magic
    #[error("Protocol error: bad magic")]
    BadMagic,

    /// Protocol error: version mismatch (expected 70-79)
    #[error("Protocol error: version mismatch (got {got}, expected 70-79)")]
    VersionMismatch { got: u8 },

    /// The password-authentication exchange requests a one-time code.
    #[error("verification code required")]
    VerificationRequired { code: u32 },
    /// Never include the authentication response in diagnostics.
    #[error("Drive sign-in refused ({code:#06x})")]
    AuthenticationRejected { code: u32, credentials: bool },

    /// Server error
    #[error("Server error {code:#06x}: {reason}")]
    Server { code: u32, reason: String },

    /// Classified only while receiving the identity-addressed download reply,
    /// never from authentication, channel acquisition or mutation preflight.
    #[error("native download permission denied ({code:#06x})")]
    DownloadPermissionDenied { code: u32 },

    /// An ACL/read-only response to a mutation, without proof that no partial
    /// commit occurred. Callers must reconcile, never turn this into a retry.
    /// The one proven pre-commit subset (upload `0x9003` on an existing node) is
    /// reported as [`Error::MutationPermissionDenied`] instead; everything else
    /// (filter-ambiguous, unreachable, rename/compound, creation) stays here.
    #[error("native mutation permission response ({code:#06x}); commit unconfirmed")]
    MutationPermissionUncertain { code: u32 },

    /// A direct `upload` reply refused by the server ACL middleware after the
    /// header was read and before `ReadBody`, the business handler and commit
    /// (docs/validation/issue7-native-001/server-static/REPORT.md). Only
    /// `0x9003` has one proven producer: the Create ACL test rejecting the
    /// request path because `can_read` is absent (`CreateACLTest::PermissionCheck`
    /// 0x223710 `-3`; `CreateACLTest::HandleError` 0x223140 emits `0x9003`). The
    /// code alone does not name a node: the caller must bind the current request
    /// identity, which is only sound for an identity-addressed upload of an
    /// existing node. Creations are addressed to a child that does not exist
    /// yet, so their capability check is not a CreateFile/CreateDir primitive.
    #[error("native mutation permission denial ({code:#06x}); refused before commit")]
    MutationPermissionDenied { code: u32 },

    /// `PStream` decode error
    #[error("PStream decode error: {0}")]
    Decode(String),

    /// Session expired or invalid
    #[error("Session expired or invalid")]
    SessionInvalid,

    /// Connection closed
    #[error("Connection closed")]
    ConnectionClosed,

    /// Invalid configuration
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    /// Server build too old for requested operation
    #[error("server build {build} is too old (need {min_build}+): {reason}")]
    UnsupportedServer {
        build: u64,
        min_build: u64,
        reason: String,
    },
}

/// The result type used throughout the library.
pub type Result<T> = std::result::Result<T, Error>;

/// Inspect a response `PObject` for an `"error"` field.
/// Maps session error codes (0x4001-0x4003) to `SessionInvalid`,
/// all other non-null errors to `Error::Server`.
pub fn check_server_error(obj: &PObject) -> Result<()> {
    let Some(err) = obj.get("error") else {
        return Ok(());
    };

    if matches!(err, PObject::Null) {
        return Ok(());
    }

    // A malformed wide integer must not alias a recognized permission code.
    let code = u32::try_from(err.get("code").and_then(PObject::as_int).unwrap_or(0))
        .map_err(|_| Error::Decode("server error code exceeds u32".into()))?;
    let reason = err
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();

    if (0x4001..=0x4003).contains(&code) {
        return Err(Error::SessionInvalid);
    }

    Err(Error::Server { code, reason })
}
