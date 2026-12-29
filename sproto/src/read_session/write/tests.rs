// SPDX-License-Identifier: MIT
//! Synthetic TCP server; only the fixture can issue test credentials.
use super::*;
use crate::{
    pstream,
    test_support::{Reply, md4_hex, start_custom},
};
use std::{
    collections::BTreeMap,
    io::Write,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

struct Item {
    id: u64,
    rev: u64,
    dir: bool,
    bytes: Vec<u8>,
}
impl Item {
    fn node(&self, path: &str) -> PObject {
        pmap! {"file_id"=>self.id.to_string(),"node_id"=>self.id+1000,
        "sync_id"=>self.rev,"max_id"=>self.rev,"is_removed"=>false,
        "file_type"=>if self.dir{"dir"}else{"file"},"path"=>path,
        "name"=>path.rsplit('/').next().unwrap(),"file_hash"=>md4_hex(&self.bytes),
        "file_size"=>self.bytes.len() as u64,"mtime"=>1_700_000_000u64}
    }
    fn receipt(&self, download: bool, corrupt: bool) -> Reply {
        let mut file = pmap! {"hash"=>md4_hex(&self.bytes),"size"=>self.bytes.len() as u64};
        if download {
            file.as_map_mut().unwrap().insert(
                "data".into(),
                PObject::Binary {
                    length: self.bytes.len() as u64,
                },
            );
        }
        let packet = pmap! {"file_id"=>self.id.to_string(),"sync_id"=>self.rev,"max_id"=>self.rev,"file"=>file};
        if !download {
            return Reply::Object(packet);
        }
        let (metadata, suffix, _) = pstream::binary_parts(&packet).unwrap();
        let mut data = self.bytes.clone();
        if corrupt {
            data[0] ^= 1
        }
        Reply::Binary {
            metadata,
            data,
            suffix,
        }
    }
}

#[derive(Default)]
struct Nas {
    items: BTreeMap<String, Item>,
    writes: usize,
    downloads: usize,
    readonly: bool,
    change_before_commit: bool,
    bad_readback: bool,
    silent: bool,
    wrote: Arc<Notify>,
    replaced_parent: bool,
    home_parents: Vec<Option<&'static str>>,
    home_probes: usize,
}
impl Nas {
    fn request(&mut self, r: &PObject, bytes: &[u8]) -> Reply {
        match r["action"].as_str().unwrap() {
            "list_team_folder" => Reply::Object(pmap! {
                "view_list"=>vec![pmap!{"name"=>"team","view_id"=>10u64,"file_id"=>"100",
                    "capabilities"=>pmap!{"can_write"=>!self.readonly,"can_download"=>true,"can_sync"=>true}}]
            }),
            "query_user_info" => Reply::Object(pmap! {
                "enable_mydrive"=>1u64,
                "view_list"=>vec![pmap!{"name"=>"home","view_id"=>9u64,"node_id"=>99u64,
                    "privilege"=>if self.readonly{"read-only"}else{"read-write"},"disable_download"=>0u64},
                    pmap!{"name"=>"team","view_id"=>10u64,"node_id"=>110u64,
                         "privilege"=>"read-write","disable_download"=>0u64}]
            }),
            "pull_event" => {
                assert_eq!(r["recursive"].as_int(), Some(0));
                self.home_probes += 1;
                Reply::Object(pmap! {"next_sync_id"=>1u64,
                    "event_list"=>vec![pmap!{"path"=>"/","type"=>"modify","file_id"=>"100","sync_id"=>1u64,
                        "file"=>pmap!{"parent_id"=>"0","file_type"=>"dir","file_hash"=>"","file_size"=>0u64,
                                      "is_removed"=>false,"mtime"=>1u64}},
                                      pmap!{"path"=>"/old","type"=>"remove","sync_id"=>1u64,
                                         "file_id"=>"90","file"=>pmap!{"is_removed"=>true,"file_type"=>"file"}}]
                })
            }
            "list" => {
                let parent = r["path"].as_str().unwrap().trim_end_matches('/');
                let rows = self
                    .items
                    .iter()
                    .filter(|(p, _)| p.rsplit_once('/').unwrap().0 == parent)
                    .enumerate()
                    .map(|(i, (p, f))| {
                        let mut n = f.node(p);
                        if parent.is_empty()
                            && let Some(Some(id)) = self.home_parents.get(i)
                        {
                            n.as_map_mut()
                                .unwrap()
                                .insert("parent_id".into(), (*id).into());
                        }
                        n
                    })
                    .collect::<Vec<_>>();
                Reply::Object(pmap! {"total_count"=>rows.len() as u64,"node_list"=>rows})
            }
            "upload" => self.write(r, bytes),
            "download" => {
                self.downloads += 1;
                let id = r["path"].as_str().unwrap().strip_prefix("id:").unwrap();
                let item = self
                    .items
                    .values()
                    .find(|n| n.id.to_string() == id)
                    .unwrap();
                assert_eq!(r["target_sync_id"].as_int(), Some(item.rev));
                item.receipt(true, self.bad_readback)
            }
            _ => panic!("unexpected mock action"),
        }
    }

    fn write(&mut self, r: &PObject, bytes: &[u8]) -> Reply {
        self.writes += 1;
        assert!(r.get("view_id").is_none());
        assert_eq!(r["conflict_policy"].as_str(), Some("overwrite_client"));
        let address = r["path"].as_str().unwrap().strip_prefix("id:").unwrap();
        let sync = r["sync_id"].as_int().unwrap();
        let max = r["max_id"].as_int().unwrap();
        let dir = r["is_dir"].as_int() == Some(1);
        if !dir {
            assert_eq!(r["file"]["size"].as_int(), Some(bytes.len() as u64));
            assert_eq!(r["file"]["hash"].as_str(), Some(md4_hex(bytes).as_str()));
        }
        let conflict = || Reply::Object(pmap! {"error"=>pmap!{"code"=>24579u64}});
        let path = if let Some((parent, leaf)) = address.split_once('/') {
            assert_eq!((sync, max), (0, 0));
            let prefix = if parent == "100" {
                ""
            } else {
                self.items
                    .iter()
                    .find(|(_, item)| item.dir && item.id.to_string() == parent)
                    .unwrap()
                    .0
                    .as_str()
            };
            let path = format!("{prefix}/{leaf}");
            if self.change_before_commit {
                self.items.insert(
                    path.clone(),
                    Item {
                        id: 999,
                        rev: 11,
                        dir: false,
                        bytes: b"other".to_vec(),
                    },
                );
            }
            if self.items.contains_key(&path) {
                return conflict();
            }
            let id = 101 + self.items.len() as u64;
            self.items.insert(
                path.clone(),
                Item {
                    id,
                    rev: 1,
                    dir,
                    bytes: bytes.to_vec(),
                },
            );
            path
        } else {
            assert!(!dir && sync > 0 && max > 0);
            let (path, n) = self
                .items
                .iter_mut()
                .find(|(_, item)| item.id.to_string() == address)
                .unwrap();
            if self.change_before_commit {
                n.bytes = b"other".to_vec();
                n.rev += 1;
            }
            if n.rev != sync || n.rev != max {
                return conflict();
            }
            n.rev += 1;
            n.bytes = bytes.to_vec();
            path.clone()
        };
        self.wrote.notify_one();
        if self.silent {
            return Reply::Silent;
        }
        if self.replaced_parent {
            self.items.get_mut("/folder").unwrap().id += 900;
        }
        let item = &self.items[&path];
        if dir {
            Reply::Object(item.node(&path))
        } else {
            item.receipt(false, false)
        }
    }
}

async fn setup() -> (ReadSession, WriteRoot, Arc<Mutex<Nas>>) {
    let nas = Arc::new(Mutex::new(Nas::default()));
    let peer = nas.clone();
    let server = start_custom(Some(Arc::new(move |r, b| {
        peer.lock().unwrap().request(r, b)
    })))
    .await;
    let client = server.connect(5).await;
    let root = WriteRoot::personal(&client.personal_root().await.unwrap()).unwrap();
    (ReadSession::new(client), root, nas)
}
fn staged(data: &[u8]) -> File {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(data).unwrap();
    file
}

#[tokio::test]
async fn use_only_consistent_direct_parent_ids_for_personal_writes() {
    let (session, root, peer) = setup().await;
    session.mkdir_at(&root, "/a", None).await.unwrap();
    session.mkdir_at(&root, "/b", None).await.unwrap();
    let probes = peer.lock().unwrap().home_probes;
    assert!(probes > 0);
    for parents in [
        vec![Some("100"), Some("900")],
        vec![Some("100"), None],
        vec![None, Some("100")],
        vec![Some("0"); 2],
        vec![Some("0100"); 2],
        vec![Some("101"); 2], // A direct child cannot be its own parent.
    ] {
        peer.lock().unwrap().home_parents = parents;
        assert!(matches!(
            session.mkdir_at(&root, "/c", None).await,
            Err(Error::WriteRefused)
        ));
    }
    {
        let mut nas = peer.lock().unwrap();
        assert_eq!((nas.writes, nas.home_probes), (2, probes));
        nas.home_parents = vec![Some("100"); 3];
    }
    session.mkdir_at(&root, "/c", None).await.unwrap();
    let nas = peer.lock().unwrap();
    assert_eq!((nas.writes, nas.home_probes), (3, probes));
}

#[tokio::test]
async fn conditional_create_update_and_mkdir_roundtrip() {
    let (s, root, nas) = setup().await;
    s.mkdir_at(&root, "/folder", None).await.unwrap();
    assert!(matches!(
        s.mkdir_at(&root, "/folder", None).await,
        Err(Error::StaleFile)
    ));
    let path = "/folder/笔记.bin";
    let data = vec![42u8; 140_000];
    let n = s
        .upload_at(&root, path, None, staged(&data), Some("101"))
        .await
        .unwrap();
    assert_eq!(n.file_size, data.len() as u64);
    assert_eq!(nas.lock().unwrap().items[path].bytes, data);
    assert!(matches!(
        s.upload_at(&root, path, None, staged(b"duplicate"), Some("101"))
            .await,
        Err(Error::StaleFile)
    ));
    let old = s.revision(9, &n);
    let next = s
        .upload_at(
            &root,
            path,
            Some((&n.file_id, &old)),
            staged(b""),
            Some("101"),
        )
        .await
        .unwrap();
    assert_eq!(next.file_id, n.file_id);
    assert_eq!(next.file_size, 0);
    assert_ne!(s.revision(9, &next), old);
    assert!(matches!(
        s.upload_at(
            &root,
            path,
            Some((&n.file_id, &old)),
            staged(b"old"),
            Some("101")
        )
        .await,
        Err(Error::StaleFile)
    ));
    let server = nas.lock().unwrap();
    assert_eq!((server.writes, server.downloads), (3, 2));
    assert!(server.items[path].bytes.is_empty());
}

#[tokio::test]
async fn concurrent_change_after_preflight_cannot_overwrite_the_winner() {
    for create in [true, false] {
        let (s, root, nas) = setup().await;
        let path = "/doc";
        let prior = if create {
            None
        } else {
            let old = s
                .upload_at(&root, path, None, staged(b"original"), None)
                .await
                .unwrap();
            Some((old.file_id.clone(), s.revision(9, &old)))
        };
        nas.lock().unwrap().change_before_commit = true;
        let expected = prior.as_ref().map(|(id, ver)| (id.as_str(), ver.as_str()));
        let result = s
            .upload_at(&root, path, expected, staged(b"must not win"), None)
            .await;
        assert!(matches!(result, Err(Error::StaleFile)));
        assert_eq!(nas.lock().unwrap().items[path].bytes, b"other");
    }
}

#[tokio::test]
async fn lost_receipt_after_commit_is_uncertain_and_not_replayed() {
    let (s, root, nas) = setup().await;
    let wrote = {
        let mut state = nas.lock().unwrap();
        state.silent = true;
        state.wrote.clone()
    };
    let task = tokio::spawn(async move {
        s.upload_at(&root, "/doc", None, staged(b"once"), None)
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), wrote.notified())
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    assert!(matches!(task.await.unwrap(), Err(Error::WriteUnconfirmed)));
    let server = nas.lock().unwrap();
    assert_eq!(server.writes, 1);
    assert_eq!(server.items["/doc"].bytes, b"once");
}

#[tokio::test]
async fn bad_readback_or_replaced_parent_is_not_a_confirmed_upload() {
    for replace in [true, false] {
        let (s, root, nas) = setup().await;
        s.mkdir_at(&root, "/folder", None).await.unwrap();
        nas.lock().unwrap().replaced_parent = replace;
        nas.lock().unwrap().bad_readback = !replace;
        let result = s
            .upload_at(&root, "/folder/new", None, staged(b"body"), Some("101"))
            .await;
        assert!(matches!(result, Err(Error::WriteUnconfirmed)));
        assert_eq!(nas.lock().unwrap().writes, 2);
    }
}

#[tokio::test]
async fn never_writes_without_active_permission_or_a_valid_name() {
    let (s, root, nas) = setup().await;
    for path in ["/", "/../x", "/a//b", "/a\\b", "relative"] {
        assert!(s.mkdir_at(&root, path, None).await.is_err());
    }
    nas.lock().unwrap().readonly = true;
    assert!(matches!(
        s.mkdir_at(&root, "/new", None).await,
        Err(Error::WriteRefused)
    ));
    assert_eq!(nas.lock().unwrap().writes, 0);
}

#[tokio::test]
async fn absent_or_replaced_reviewed_parent_never_reaches_upload() {
    let (s, root, nas) = setup().await;
    s.mkdir_at(&root, "/folder", None).await.unwrap();
    for id in [None, Some("999")] {
        assert!(s.mkdir_at(&root, "/folder/child", id).await.is_err());
        assert!(
            s.upload_at(&root, "/folder/child", None, staged(b"test"), id)
                .await
                .is_err()
        );
    }
    assert_eq!(nas.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn team_root_requires_matching_sync_view_and_current_grant() {
    let (s, _, nas) = setup().await;
    let mut team = s.client.list_shares().await.unwrap().pop().unwrap();
    let root = WriteRoot::team(&team).unwrap();
    team.node_id = None;
    assert!(WriteRoot::team(&team).is_none());
    s.mkdir_at(&root, "/shared", None).await.unwrap();
    let row = s
        .upload_at(&root, "/shared/a.txt", None, staged(b"team"), Some("101"))
        .await
        .unwrap();
    assert_eq!(row.name, "a.txt");
    nas.lock().unwrap().readonly = true;
    let result = s
        .upload_at(&root, "/another", None, staged(b"stop"), None)
        .await;
    assert!(matches!(result, Err(Error::WriteRefused)));
    assert_eq!(nas.lock().unwrap().writes, 2);
}

#[tokio::test]
async fn changed_snapshot_aborts_before_finishing_wire_message() {
    use crate::{channel::Channel, frame};
    use tokio::io::AsyncReadExt;
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut channel = Channel::from_stream(client);
    let snapshot = Snapshot::prepare(staged(b"old")).await.unwrap();
    let wrong = b"new";
    let mut stream = &wrong[..];
    let packet = pmap! {"data"=>PObject::Binary{length:3}};
    assert!(
        channel
            .send_binary(&packet, &mut stream, &snapshot.sha256)
            .await
            .is_err()
    );
    drop(channel);
    let mut header = [0u8; 8];
    peer.read_exact(&mut header).await.unwrap();
    assert_eq!(header[5], frame::SCMD_REQUEST);
    let mut data = Vec::new();
    assert!(
        pstream::decode_from(&mut peer, Some(&mut data))
            .await
            .is_err()
    );
    assert_eq!(data, b"new");
}

#[tokio::test]
async fn scoped_event_watch_uses_reviewed_directory_node_and_resumes_at_exact_cursor() {
    let watches = Arc::new(Mutex::new(Vec::new()));
    let calls = watches.clone();
    let nas = Mutex::new(Nas::default());
    nas.lock().unwrap().items.insert(
        "/docs".into(),
        Item {
            id: 42,
            rev: 2,
            dir: true,
            bytes: vec![],
        },
    );
    let server = start_custom(Some(Arc::new(move |r, b| {
        if r["action"].as_str() == Some("pull_event") {
            calls.lock().unwrap().push((
                r["view_id"].as_int().unwrap(),
                r["node_id"].as_int().unwrap(),
                r["path"].as_str().unwrap().to_string(),
                r["sync_id"].as_int().unwrap(),
            ));
            assert_eq!(r["recursive"].as_int(), Some(1));
            return Reply::Object(pmap! {
                "next_sync_id"=>88u64,
                "event_list"=>Vec::<PObject>::new(),
            });
        }
        nas.lock().unwrap().request(r, b)
    })))
    .await;
    let client = server.connect(5).await;
    let home = WriteRoot::personal(&client.personal_root().await.unwrap()).unwrap();
    let team = WriteRoot::team(&client.list_shares().await.unwrap()[0]).unwrap();
    let session = ReadSession::new(client);
    assert_eq!(
        session.events_at(&home, "/", "/", 0).await.unwrap().next.0,
        88
    );
    session.events_at(&team, "/", "/", 3).await.unwrap();
    session.events_at(&home, "/docs", "42", 87).await.unwrap();
    assert!(matches!(
        session.events_at(&home, "/docs", "43", 87).await,
        Err(Error::StaleFile)
    ));
    assert_eq!(
        *watches.lock().unwrap(),
        vec![
            (9, 99, "/".into(), 0),
            (10, 110, "/".into(), 3),
            (9, 1042, "/docs".into(), 87),
        ]
    );
}

mod delta;

mod rename;

#[tokio::test]
async fn a_case_variant_cannot_occupy_an_already_used_name() {
    let (s, root, nas) = setup().await;
    s.upload_at(&root, "/Report.txt", None, staged(b"original"), None)
        .await
        .unwrap();
    assert!(
        s.upload_at(&root, "/report.txt", None, staged(b"other"), None)
            .await
            .is_err()
    );
    assert!(s.mkdir_at(&root, "/REPORT.txt", None).await.is_err());
    let nas = nas.lock().unwrap();
    assert_eq!(nas.writes, 1);
    assert_eq!(nas.items["/Report.txt"].bytes, b"original");
}
