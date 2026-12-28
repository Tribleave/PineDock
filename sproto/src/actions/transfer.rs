//! Native transfers with an optional identity-bound delta basis. MD4 is the protocol's content checksum, not an
//! authentication primitive; TLS authenticates the server. SHA-256 identifies
//! the immutable local blob. No caller may publish before all checks complete.
use super::native::NativeVersion;
use crate::{Client, Error, Result, frame, pstream::PObject};
use md4::{Digest, Md4};
use sha2::Sha256;
use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::Path,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::AsyncWrite;

#[derive(Clone, Debug)]
pub struct ContentVersion {
    pub file_id: String,
    pub version: NativeVersion,
    pub size: u64,
    pub hash: String,
}
#[derive(Debug)]
pub struct VerifiedContent {
    pub remote: ContentVersion,
    pub sha256: String,
    pub wire_size: u64,
    pub(crate) delivery: Delivery,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Delivery {
    Whole,
    UnknownPatch,
    Patch(Layout),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Layout {
    PayloadSize,
    ContentSize,
}

/// The last common version. The supplied file is opened by the caller below
/// the paired directory, with symlinks excluded. Never trust a path or mtime.
pub struct DownloadBasis {
    pub file: File,
    pub file_id: String,
    pub version: NativeVersion,
    pub sha256: String,
}

impl DownloadBasis {
    fn valid_for(&self, target: &ContentVersion) -> bool {
        target.size >= crate::delta::MIN_SIZE
            && self.file_id == target.file_id
            && self.version.sync_id > 0
            && self.version.max_id > 0
            && self.version.sync_id < target.version.sync_id
            && self.version.max_id <= target.version.max_id
    }

    fn check(mut self) -> Result<Self> {
        let metadata = self.file.metadata()?;
        if !metadata.is_file() {
            return Err(Error::StaleFile);
        }
        self.file.rewind()?;
        let mut digest = Sha256::new();
        let count = std::io::copy(&mut self.file, &mut digest)?;
        if count != metadata.len() || format!("{:x}", digest.finalize()) != self.sha256 {
            return Err(Error::StaleFile);
        }
        Ok(self)
    }
}

fn flag(f: &PObject, name: &str) -> Result<bool> {
    match f.get(name) {
        None | Some(PObject::Integer(0)) => Ok(false),
        Some(PObject::Integer(1)) => Ok(true),
        _ => Err(Error::Decode("invalid transfer flag".into())),
    }
}

struct HashingWriter<W> {
    inner: W,
    md4: Md4,
    sha256: Sha256,
    count: u64,
    limit: u64,
}
impl<W: AsyncWrite + Unpin> AsyncWrite for HashingWriter<W> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let s = self.get_mut();
        if buf.len() as u64 > s.limit.saturating_sub(s.count) {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "download exceeds expected content size",
            )));
        }
        match Pin::new(&mut s.inner).poll_write(cx, buf) {
            Poll::Ready(Ok(n)) => {
                s.md4.update(&buf[..n]);
                s.sha256.update(&buf[..n]);
                s.count += n as u64;
                Poll::Ready(Ok(n))
            }
            other => other,
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}
fn number(o: &PObject, k: &str) -> Result<u64> {
    o.get(k)
        .and_then(PObject::as_int)
        .ok_or_else(|| Error::Decode(format!("missing transfer {k}")))
}
fn text(o: &PObject, k: &str) -> Result<String> {
    o.get(k)
        .and_then(PObject::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Decode(format!("missing transfer {k}")))
}

pub(crate) fn receipt(r: &PObject) -> Result<ContentVersion> {
    let f = r
        .get("file")
        .ok_or_else(|| Error::Decode("missing transfer file block".into()))?;
    Ok(ContentVersion {
        file_id: text(r, "file_id")?,
        version: NativeVersion {
            sync_id: number(r, "sync_id")?,
            max_id: number(r, "max_id")?,
        },
        size: number(f, "size")?,
        hash: text(f, "hash")?,
    })
}

fn check_content(
    r: &PObject,
    expected: &ContentVersion,
    md4: &str,
    count: u64,
) -> Result<ContentVersion> {
    let got = receipt(r)?;
    let f = r.get("file").unwrap();
    match f.get("data") {
        Some(PObject::Binary { length }) if *length == count => {}
        Some(PObject::BinaryEx { length, send_hash }) if *length == count && send_hash == md4 => {}
        _ => {
            return Err(Error::Decode(
                "missing or unverified download payload".into(),
            ));
        }
    }
    if got.file_id != expected.file_id || got.version != expected.version {
        return Err(Error::StaleFile);
    }
    if got.size != expected.size
        || got.hash != expected.hash
        || got.hash != md4
        || count != expected.size
    {
        return Err(Error::Decode(
            "download identity, version, size or checksum changed".into(),
        ));
    }
    if flag(f, "is_delta")? || flag(f, "refer")? || flag(f, "refer_local")? {
        return Err(Error::Decode("delta/refer is not a complete file".into()));
    }
    Ok(got)
}

fn download_reply_error(error: Error) -> Error {
    match error {
        // Official ProtoResp2ErrorCode: no permission / disabled download.
        // Only this read-reply boundary can attach a node Read observation.
        Error::Server {
            code: code @ (0x3002 | 0x3008),
            ..
        } => Error::DownloadPermissionDenied { code },
        error => error,
    }
}

/// Validate the reply before decoding or considering a format fallback.
/// An unknown format can be fetched whole. A mismatched ID, revision, hash,
/// length or corrupt command cannot silently turn into a retry.
fn patch_layout(
    response: &PObject,
    expected: &ContentVersion,
    wire_md4: &str,
    wire_size: u64,
    base_size: u64,
) -> Result<Option<Layout>> {
    let got = receipt(response)?;
    let f = response.get("file").ok_or(Error::StaleFile)?;
    if got.file_id != expected.file_id
        || got.version != expected.version
        || got.hash != expected.hash
    {
        return Err(Error::StaleFile);
    }
    match f.get("data") {
        Some(PObject::Binary { length }) if *length == wire_size => {}
        Some(PObject::BinaryEx { length, send_hash })
            if *length == wire_size && send_hash == wire_md4 => {}
        _ => return Err(Error::Decode("invalid patch payload".into())),
    }
    if flag(f, "refer")? || flag(f, "refer_local")? || wire_size == 0 {
        return Err(Error::Decode("invalid patch flags".into()));
    }
    if f.get("base_size").is_none() || f.get("real_size").is_none() {
        return Ok(None);
    }
    if number(f, "base_size")? != base_size || number(f, "real_size")? != expected.size {
        return Err(Error::StaleFile);
    }
    if wire_size == expected.size {
        return Ok(None);
    }
    if got.size == wire_size {
        Ok(Some(Layout::PayloadSize))
    } else if got.size == expected.size {
        Ok(Some(Layout::ContentSize))
    } else {
        Err(Error::Decode("invalid patch size".into()))
    }
}

fn reconstruct(
    mut base: DownloadBasis,
    patch: tempfile::NamedTempFile,
    expected: &ContentVersion,
    dest: &Path,
) -> Result<Option<String>> {
    let mut wire = patch.reopen()?;
    let mut magic = [0; 4];
    wire.read_exact(&mut magic)?;
    if magic != crate::delta::MAGIC {
        return Ok(None);
    }
    wire.rewind()?;
    let parent = patch.path().parent().ok_or(Error::StaleFile)?;
    let mut new = tempfile::NamedTempFile::new_in(parent)?;
    let mut md4 = Md4::new();
    let mut sha256 = Sha256::new();
    {
        let mut writer = std::io::BufWriter::with_capacity(65536, new.as_file_mut());
        // Compute digests over exactly the bytes written to the private file.
        struct DigestWriter<'a, W>(&'a mut W, &'a mut Md4, &'a mut Sha256);
        impl<W: Write> Write for DigestWriter<'_, W> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let n = self.0.write(bytes)?;
                self.1.update(&bytes[..n]);
                self.2.update(&bytes[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.0.flush()
            }
        }
        crate::delta::apply(
            &mut base.file,
            wire,
            DigestWriter(&mut writer, &mut md4, &mut sha256),
            expected.size,
        )?;
        writer.flush()?;
    }
    if format!("{:x}", md4.finalize()) != expected.hash {
        return Err(Error::Decode("reconstructed checksum mismatch".into()));
    }
    new.as_file().sync_all()?;
    new.persist_noclobber(dest).map_err(|e| e.error)?;
    File::open(parent)?.sync_all()?;
    Ok(Some(format!("{:x}", sha256.finalize())))
}

fn worker_error(_: tokio::task::JoinError) -> Error {
    Error::Decode("local delta worker failed".into())
}

impl Client {
    /// Only the exact identity/version observed in the listing may be published.
    pub async fn download_checked(
        &self,
        expected: &ContentVersion,
        dest: &Path,
    ) -> Result<VerifiedContent> {
        self.download_internal(expected, dest, None)
            .await?
            .ok_or_else(|| Error::Decode("unexpected patch for full download".into()))
    }

    pub(crate) async fn download_update(
        &self,
        expected: &ContentVersion,
        dest: &Path,
        basis: DownloadBasis,
    ) -> Result<VerifiedContent> {
        if basis.valid_for(expected) {
            let checked = tokio::task::spawn_blocking(move || basis.check())
                .await
                .map_err(worker_error)??;
            if let Some(content) = self
                .download_internal(expected, dest, Some(checked))
                .await?
            {
                return Ok(content);
            }
            let mut content = self.download_checked(expected, dest).await?;
            content.delivery = Delivery::UnknownPatch;
            return Ok(content);
        }
        self.download_checked(expected, dest).await
    }

    async fn download_internal(
        &self,
        expected: &ContentVersion,
        dest: &Path,
        basis: Option<DownloadBasis>,
    ) -> Result<Option<VerifiedContent>> {
        if expected.file_id.is_empty() || !expected.file_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::InvalidConfig(
                "native file identity must be decimal".into(),
            ));
        }
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let tmp = tempfile::NamedTempFile::new_in(parent)?;
        crate::flow::begin(
            crate::flow::Direction::Download,
            expected.size,
            crate::flow::Phase::Queued,
        );
        let mut sink = HashingWriter {
            inner: tokio::fs::File::from_std(tmp.reopen()?),
            md4: Md4::new(),
            sha256: Sha256::new(),
            count: 0,
            limit: if basis.is_some() {
                expected.size.saturating_add(expected.size / 8)
            } else {
                expected.size
            },
        };
        // The local version and the requested remote revision are distinct.
        let (sync, max) = basis
            .as_ref()
            .map_or((0, 0), |b| (b.version.sync_id, b.version.max_id));
        let fields = pmap! {"path"=>format!("id:{}",expected.file_id),
        "sync_id"=>sync, "max_id"=>max, "target_sync_id"=>expected.version.sync_id,
        "file"=>pmap!{"offset"=>0u64}};
        let request = self.build_request("download", fields);
        let mut guard = self.pool.acquire_transfer().await?;
        let response = crate::flow::idle_timeout(Duration::from_secs(1800), async {
            let ch = guard.channel();
            ch.send(frame::SCMD_REQUEST, &request).await?;
            crate::flow::phase(crate::flow::Phase::Transferring);
            ch.recv_download(&mut sink)
                .await
                .map_err(download_reply_error)
        })
        .await
        .map_err(|_| Error::Timeout("download"))?;
        let response = guard.poison_on_err(response)?;
        crate::flow::phase(crate::flow::Phase::Verifying);
        let checksum = format!("{:x}", sink.md4.finalize());
        let sha256 = format!("{:x}", sink.sha256.finalize());
        if let Some(basis) = basis
            && let Some(file) = response.get("file")
            && flag(file, "is_delta")?
        {
            let layout = guard.poison_on_err(patch_layout(
                &response,
                expected,
                &checksum,
                sink.count,
                basis.file.metadata()?.len(),
            ))?;
            drop(guard);
            let Some(layout) = layout else {
                return Ok(None);
            };
            sink.inner.sync_all().await?;
            drop(sink.inner);
            let target = expected.clone();
            let path = dest.to_owned();
            let result =
                tokio::task::spawn_blocking(move || reconstruct(basis, tmp, &target, &path))
                    .await
                    .map_err(worker_error)??;
            return Ok(result.map(|sha256| VerifiedContent {
                remote: expected.clone(),
                sha256,
                wire_size: sink.count,
                delivery: Delivery::Patch(layout),
            }));
        }
        let remote =
            guard.poison_on_err(check_content(&response, expected, &checksum, sink.count))?;
        // The protocol exchange is complete; fsync/persist below can take a long
        // time and must not keep a transfer (or metadata) permit occupied.
        drop(guard);
        sink.inner.sync_all().await?;
        drop(sink.inner);
        tmp.persist_noclobber(dest).map_err(|e| e.error)?;
        #[cfg(unix)]
        std::fs::File::open(parent)?.sync_all()?;
        Ok(Some(VerifiedContent {
            remote,
            sha256,
            wire_size: sink.count,
            delivery: Delivery::Whole,
        }))
    }
}

#[cfg(test)]
mod pinedock_tests {
    use super::*;
    use crate::test_support::{file_node_with_content, start};

    #[tokio::test]
    async fn pages_and_verified_download_never_replace_existing_destination() {
        let server = start().await;
        let client = server.connect(5).await;
        server.set_files("/", 1003);
        assert_eq!(client.list_dir(1, "/").await.unwrap().len(), 1003);
        assert_eq!(server.stats().list_pages, 2);
        server.set_directory("/docs", vec![file_node_with_content(1, b"abc")]);
        let n = client.list_dir(1, "/docs").await.unwrap().pop().unwrap();
        let want = ContentVersion {
            file_id: n.file_id,
            version: NativeVersion {
                sync_id: n.sync_id,
                max_id: n.max_id,
            },
            size: n.file_size,
            hash: n.hash,
        };
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("staging");
        server.set_download(&want.file_id, b"bad".to_vec());
        assert!(client.download_checked(&want, &dst).await.is_err());
        assert!(!dst.exists());
        server.set_download(&want.file_id, b"abc".to_vec());
        client.download_checked(&want, &dst).await.unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"abc");
        std::fs::write(&dst, b"old").unwrap();
        assert!(client.download_checked(&want, &dst).await.is_err());
        assert_eq!(std::fs::read(&dst).unwrap(), b"old");
    }
}
