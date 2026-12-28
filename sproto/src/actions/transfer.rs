//! Whole-file native transfers. MD4 is the protocol's content checksum, not an
//! authentication primitive; TLS authenticates the server. SHA-256 identifies
//! the immutable local blob. No caller may publish before all checks complete.
use super::native::NativeVersion;
use crate::{Client, Error, Result, frame, pstream::PObject};
use md4::{Digest, Md4};
use sha2::Sha256;
use std::{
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
    if f.get("is_delta").and_then(PObject::as_int).unwrap_or(0) != 0
        || f.get("refer").and_then(PObject::as_int).unwrap_or(0) != 0
    {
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

impl Client {
    /// Download latest bytes, accept only the exact identity/version observed in
    /// metadata. `sync_id=0` requests contents; nonzero is NOT a version selector.
    /// Old destination survives interruption, stale response, bad hash or full disk.
    pub async fn download_checked(
        &self,
        expected: &ContentVersion,
        dest: &Path,
    ) -> Result<VerifiedContent> {
        self.download_internal(expected, dest, false, false, None)
            .await
    }

    async fn download_internal(
        &self,
        expected: &ContentVersion,
        dest: &Path,
        file_flag: bool,
        force_current: bool,
        watch: Option<&super::native::Watch>,
    ) -> Result<VerifiedContent> {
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
            limit: expected.size,
        };
        // Official PrepareDownloadRequest at 0xc4b03 carries the event's
        // target_sync_id separately from the locally available sync_id/max_id.
        let file = if file_flag {
            PObject::from(true)
        } else {
            pmap! {"offset"=>0u64}
        };
        let mut fields = pmap! {"path"=>format!("id:{}",expected.file_id),
        "sync_id"=>0u64,"max_id"=>0u64,"target_sync_id"=>if force_current {0u64}else{expected.version.sync_id},"file"=>file};
        if file_flag {
            fields
                .as_map_mut()
                .unwrap()
                .insert("force_current_version".into(), PObject::from(force_current));
        }
        if let Some(watch) = watch {
            let map = fields.as_map_mut().unwrap();
            map.insert("root_node_id".into(), PObject::from(watch.node_id));
            map.insert("root_node_path".into(), PObject::from(watch.path.as_str()));
            // Ordinary ID-based official requests remove view_id but retain root identity.
            map.insert(
                "server_id".into(),
                pmap! {"restore_id"=>self.restore_identity()},
            );
        }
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
        let response = response?;
        crate::flow::phase(crate::flow::Phase::Verifying);
        let checksum = format!("{:x}", sink.md4.finalize());
        let sha256 = format!("{:x}", sink.sha256.finalize());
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
        Ok(VerifiedContent { remote, sha256 })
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
