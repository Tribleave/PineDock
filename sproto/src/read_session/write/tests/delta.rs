// SPDX-License-Identifier: MIT
//! Wire tests with synthetic versions. The peer builds its patches by hand.
use super::*;
use crate::read_session::DownloadTarget;
use std::io::Cursor;

const SIZE: usize = 1 << 20;
const PATH: &str = "/test.bin";

#[derive(Default, Clone, Copy, Eq, PartialEq)]
enum Mode {
    #[default]
    Payload,
    Logical,
    Whole,
    Unknown,
    WrongBase,
    Stale,
    Corrupt,
    BadAck,
    Conflict,
}
#[derive(Default)]
struct Peer {
    nas: Nas,
    mode: Mode,
    old: Vec<u8>,
    uploads: Vec<(bool, usize)>,
    reads: Vec<u64>,
}

fn simple_patch(old: &[u8], new: &[u8]) -> Vec<u8> {
    let first = old.iter().zip(new).take_while(|(l, r)| l == r).count();
    let last = old[first..]
        .iter()
        .rev()
        .zip(new[first..].iter().rev())
        .take_while(|(l, r)| l == r)
        .count();
    let mut data = vec![0x72, 0x73, 2, 0x36];
    let copy = |out: &mut Vec<u8>, start: usize, len: usize| {
        if len > 0 {
            out.push(0x4f);
            out.extend((start as u32).to_be_bytes());
            out.extend((len as u32).to_be_bytes());
        }
    };
    copy(&mut data, 0, first);
    let added = &new[first..new.len() - last];
    if !added.is_empty() {
        data.push(0x43);
        data.extend((added.len() as u32).to_be_bytes());
        data.extend(added);
    }
    copy(&mut data, old.len() - last, last);
    data.push(0);
    data
}

impl Peer {
    fn request(&mut self, r: &PObject, wire: &[u8]) -> Reply {
        match r["action"].as_str().unwrap() {
            "download" => {
                let sync = r["sync_id"].as_int().unwrap();
                let n = &self.nas.items[PATH];
                self.reads.push(sync);
                assert_eq!(r["target_sync_id"].as_int(), Some(n.rev));
                assert_eq!(r["max_id"].as_int(), Some(sync));
                if sync == 0 || self.mode == Mode::Whole {
                    return n.receipt(true, false);
                }
                assert_eq!(sync + 1, n.rev);
                let mut data = simple_patch(&self.old, &n.bytes);
                match self.mode {
                    Mode::Corrupt => data[4] = 0xff,
                    Mode::Unknown => data[0] = 0x55,
                    _ => {}
                }
                let size = if self.mode == Mode::Logical {
                    n.bytes.len()
                } else {
                    data.len()
                };
                let file = pmap! {
                    "hash"=>md4_hex(&n.bytes),"size"=>size as u64,
                    "base_size"=>self.old.len() as u64+u64::from(self.mode==Mode::WrongBase),
                    "real_size"=>n.bytes.len() as u64,
                    "is_delta"=>true,"refer"=>false,
                    "data"=>PObject::Binary{length:data.len() as u64}
                };
                let packet = pmap! {
                    "file_id"=>n.id.to_string(),"sync_id"=>n.rev+u64::from(self.mode==Mode::Stale),
                    "max_id"=>n.rev,"file"=>file
                };
                let (metadata, suffix, _) = pstream::binary_parts(&packet).unwrap();
                Reply::Binary {
                    metadata,
                    data,
                    suffix,
                }
            }
            "upload" => {
                let f = &r["file"];
                let delta = f["is_delta"].as_int() == Some(1);
                self.uploads.push((delta, wire.len()));
                let n = self.nas.items.get_mut(PATH).unwrap();
                assert_eq!(r["path"].as_str(), Some("id:111"));
                assert_eq!(r["sync_id"].as_int(), Some(n.rev));
                assert_eq!(r["max_id"].as_int(), Some(n.rev));
                assert_eq!(r["conflict_policy"].as_str(), Some("overwrite_client"));
                self.old.clone_from(&n.bytes);
                if self.mode == Mode::Conflict {
                    n.rev += 1;
                    n.bytes = b"other".to_vec();
                    return Reply::Object(pmap! {"error"=>pmap!{"code"=>24579u64}});
                }
                if !delta {
                    return self.nas.request(r, wire);
                }
                let len = f["real_size"].as_int().unwrap();
                assert_eq!(f["base_size"].as_int(), Some(n.bytes.len() as u64));
                assert_eq!(
                    f["size"].as_int(),
                    Some(if self.mode == Mode::Logical {
                        len
                    } else {
                        wire.len() as u64
                    })
                );
                assert!(wire.len() as u64 <= len * 3 / 4);
                let mut result = Vec::new();
                crate::delta::apply(&mut Cursor::new(&n.bytes), wire, &mut result, len).unwrap();
                assert_eq!(f["hash"].as_str(), Some(md4_hex(&result).as_str()));
                n.rev += 1;
                n.bytes = result;
                if self.mode == Mode::BadAck {
                    return Reply::Object(pmap! {"file_id"=>"wrong"});
                }
                n.receipt(false, false)
            }
            _ => self.nas.request(r, wire),
        }
    }
}

fn base(bytes: &[u8], rev: u64) -> DownloadBasis {
    DownloadBasis {
        file: staged(bytes),
        file_id: "111".into(),
        version: NativeVersion {
            sync_id: rev,
            max_id: rev,
        },
        sha256: format!("{:x}", Sha256::digest(bytes)),
    }
}

async fn peer(mode: Mode) -> (ReadSession, WriteRoot, Arc<Mutex<Peer>>) {
    let mut bytes = vec![42u8; SIZE];
    bytes[25000] = 33;
    let mut state = Peer {
        old: vec![42u8; SIZE],
        mode,
        ..Default::default()
    };
    state.nas.items.insert(
        PATH.into(),
        Item {
            id: 111,
            rev: 2,
            dir: false,
            bytes,
        },
    );
    let server = Arc::new(Mutex::new(state));
    let clone = server.clone();
    let fixture = start_custom(Some(Arc::new(move |r, b| {
        clone.lock().unwrap().request(r, b)
    })))
    .await;
    let client = fixture.connect(5).await;
    let root = WriteRoot::personal(&client.personal_root().await.unwrap()).unwrap();
    (ReadSession::new(client), root, server)
}
async fn download(
    s: &ReadSession,
    output: &std::path::Path,
    basis: DownloadBasis,
) -> Result<NodeInfo> {
    let current = s.list_dir(9, "/").await?.pop().unwrap();
    let target = DownloadTarget {
        id: &current.file_id,
        revision: &s.revision(9, &current),
        size: current.file_size,
    };
    s.download_version_at(9, PATH, target, output, Some(basis))
        .await?;
    Ok(current)
}

#[tokio::test]
async fn checked_patch_download_unlocks_only_the_observed_view_then_conditional_upload() {
    for mode in [Mode::Payload, Mode::Logical] {
        let (s, root, peer) = peer(mode).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out");
        let n = download(&s, &dest, base(&vec![42; SIZE], 1)).await.unwrap();
        let mut bytes = std::fs::read(dest).unwrap();
        assert_eq!(bytes, peer.lock().unwrap().nas.items[PATH].bytes);
        assert!(s.layout(9).is_some());
        assert!(s.layout(10).is_none());
        let backup = base(&bytes, 2);
        bytes.splice(100000..100002, [3, 5, 7, 9]);
        let got = s
            .upload_version_at(
                &root,
                PATH,
                Some(("111", &s.revision(9, &n))),
                staged(&bytes),
                None,
                Some(backup),
            )
            .await
            .unwrap();
        assert_eq!(got.sync_id, 3);
        let server = peer.lock().unwrap();
        assert_eq!(server.nas.items[PATH].bytes, bytes);
        assert_eq!(server.reads, [1, 2]);
        assert_eq!(server.uploads.len(), 1);
        assert!(server.uploads[0].0);
        let stats = s.delta_stats(9);
        assert_eq!((stats.downloads, stats.uploads), (2, 1));
        assert!(stats.saved > 2 * SIZE as u64);
    }
}

#[tokio::test]
async fn whole_or_unknown_codec_cannot_enable_patch_uploads() {
    for mode in [Mode::Whole, Mode::Unknown] {
        let (s, root, peer) = peer(mode).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out");
        let n = download(&s, &dest, base(&vec![42; SIZE], 1)).await.unwrap();
        let mut bytes = std::fs::read(dest).unwrap();
        let backup = base(&bytes, 2);
        assert!(s.layout(9).is_none());
        assert_eq!(
            peer.lock().unwrap().reads,
            if mode == Mode::Whole {
                vec![1]
            } else {
                vec![1, 0]
            }
        );
        bytes[56000] = 2;
        s.upload_version_at(
            &root,
            PATH,
            Some(("111", &s.revision(9, &n))),
            staged(&bytes),
            None,
            Some(backup),
        )
        .await
        .unwrap();
        assert_eq!(peer.lock().unwrap().uploads, [(false, SIZE)]);
    }
}

#[tokio::test]
async fn wrong_basis_corrupt_or_moved_target_never_publishes_or_retries() {
    for mode in [Mode::Corrupt, Mode::Stale, Mode::WrongBase] {
        let (s, _, peer) = peer(mode).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out");
        let mut wrong = base(&vec![42; SIZE], 1);
        wrong.sha256.clear();
        assert!(download(&s, &dest, wrong).await.is_err());
        assert!(peer.lock().unwrap().reads.is_empty());
        assert!(download(&s, &dest, base(&vec![42; SIZE], 1)).await.is_err());
        assert!(!dest.exists());
        assert!(s.layout(9).is_none());
        assert_eq!(peer.lock().unwrap().reads, [1]);
    }
}

#[tokio::test]
async fn patch_commit_race_or_missing_receipt_cannot_cause_whole_file_replay() {
    for mode in [Mode::Conflict, Mode::BadAck] {
        let (s, root, peer) = peer(mode).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out");
        let n = download(&s, &dest, base(&vec![42; SIZE], 1)).await.unwrap();
        let mut bytes = std::fs::read(dest).unwrap();
        let backup = base(&bytes, 2);
        bytes[1000] = 7;
        let result = s
            .upload_version_at(
                &root,
                PATH,
                Some(("111", &s.revision(9, &n))),
                staged(&bytes),
                None,
                Some(backup),
            )
            .await;
        let server = peer.lock().unwrap();
        if mode == Mode::Conflict {
            assert!(matches!(result, Err(Error::StaleFile)));
            assert_eq!(server.nas.items[PATH].bytes, b"other");
        } else {
            assert!(matches!(result, Err(Error::WriteUnconfirmed)));
            assert_eq!(server.nas.items[PATH].bytes, bytes);
        }
        assert_eq!(server.uploads.len(), 1);
        assert!(server.uploads[0].0);
        assert_eq!(s.delta_stats(9).uploads, 0);
    }
}

#[tokio::test]
async fn changing_patch_format_revokes_prior_permission_for_the_view() {
    for mode in [Mode::Unknown, Mode::Logical] {
        let (s, root, peer) = peer(Mode::Payload).await;
        let dir = tempfile::tempdir().unwrap();
        let previous = vec![42; SIZE];
        download(&s, &dir.path().join("first"), base(&previous, 1))
            .await
            .unwrap();
        assert!(s.layout(9).is_some());
        peer.lock().unwrap().mode = mode;
        let dest = dir.path().join("second");
        let n = download(&s, &dest, base(&previous, 1)).await.unwrap();
        assert!(s.layout(9).is_none());
        assert!(!s.allow_basis(9));
        assert!(s.allow_basis(10));
        let mut bytes = std::fs::read(dest).unwrap();
        let backup = base(&bytes, 2);
        bytes[81000] = 2;
        peer.lock().unwrap().mode = Mode::Payload;
        s.upload_version_at(
            &root,
            PATH,
            Some(("111", &s.revision(9, &n))),
            staged(&bytes),
            None,
            Some(backup),
        )
        .await
        .unwrap();
        let server = peer.lock().unwrap();
        assert_eq!(server.uploads, [(false, SIZE)]);
        assert_eq!(server.reads.last(), Some(&0));
        assert_eq!(server.nas.items[PATH].bytes, bytes);
    }
}
