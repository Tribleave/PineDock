// SPDX-License-Identifier: MIT
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    WrongParent,
    Occupied,
    WrongReply,
    Race,
    Diverged,
}
async fn exercise(fault: Fault) {
    let mut nas = Nas::default();
    for (id, path, dir) in [(111, "/old", false), (112, "/photos", true)] {
        nas.items.insert(
            path.into(),
            Item {
                id,
                rev: 3,
                dir,
                bytes: b"keep".to_vec(),
            },
        );
    }
    if fault == Fault::Occupied {
        nas.items.insert(
            "/photos/new".into(),
            Item {
                id: 222,
                rev: 4,
                dir: false,
                bytes: b"occupied".to_vec(),
            },
        );
    }
    let state = Arc::new(Mutex::new(nas));
    let peer = state.clone();
    let server = start_custom(Some(Arc::new(move |r, data| {
        let mut nas = peer.lock().unwrap();
        if r["action"].as_str() != Some("rename") {
            return nas.request(r, data);
        }
        assert_eq!(r["view_id"].as_int(), Some(9));
        assert_eq!(r["src_path"].as_str(), Some("/old"));
        assert_eq!(r["dst_path"].as_str(), Some("/photos/new"));
        assert_eq!(r["sync_id"].as_int(), Some(3));
        assert_eq!(r["max_id"].as_int(), Some(3));
        nas.writes += 1;
        if fault == Fault::Race {
            nas.items.get_mut("/old").unwrap().rev += 1;
            return Reply::Object(pmap! {"error"=>pmap!{"code"=>24579u64}});
        }
        let mut n = nas.items.remove("/old").unwrap();
        n.rev += 1;
        let mut ack = n.node("/photos/new");
        let parent = if fault == Fault::WrongReply {
            "999"
        } else {
            "112"
        };
        ack.as_map_mut()
            .unwrap()
            .insert("parent_id".into(), PObject::from(parent));
        if fault == Fault::Diverged {
            n.id += 1000;
        }
        nas.items.insert("/photos/new".into(), n);
        Reply::Object(ack)
    })))
    .await;
    let client = server.connect(5).await;
    let root = WriteRoot::personal(&client.personal_root().await.unwrap()).unwrap();
    let s = ReadSession::new(client);
    let n = s
        .list_dir(9, "/")
        .await
        .unwrap()
        .into_iter()
        .find(|n| n.file_id == "111")
        .unwrap();
    let version = s.revision(9, &n);
    let result = s
        .rename_at(
            &root,
            RenameTarget {
                from: "/old",
                to: "/photos/new",
                file_id: "111",
                revision: &version,
                directory: false,
                source_parent: None,
                destination_parent: Some(if fault == Fault::WrongParent {
                    "222"
                } else {
                    "112"
                }),
            },
        )
        .await;
    let nas = state.lock().unwrap();
    match fault {
        Fault::None => {
            assert_eq!(result.unwrap().file_id, "111");
            assert_eq!(nas.writes, 1);
            assert_eq!(nas.items["/photos/new"].bytes, b"keep");
            assert!(!nas.items.contains_key("/old"));
        }
        Fault::WrongParent | Fault::Occupied => {
            assert!(matches!(result, Err(Error::StaleFile)));
            assert_eq!(nas.writes, 0);
            assert_eq!(nas.items["/old"].bytes, b"keep");
        }
        _ => {
            assert!(matches!(result, Err(Error::WriteUnconfirmed)));
            assert_eq!(nas.writes, 1);
        }
    }
}

#[tokio::test]
async fn checked_move_binds_both_parents_and_never_replays_an_ambiguous_request() {
    for fault in [
        Fault::None,
        Fault::WrongParent,
        Fault::Occupied,
        Fault::Race,
        Fault::WrongReply,
        Fault::Diverged,
    ] {
        exercise(fault).await;
    }
}

#[tokio::test]
async fn alias_names_and_symlinks_count_as_occupied() {
    let item = Item {
        id: 100,
        dir: false,
        rev: 1,
        bytes: vec![],
    };
    let mut node = crate::actions::list::parse_node_info(&item.node("/new")).unwrap();
    node.file_type = FileType::Symlink;
    let rows = [node];
    assert!(super::super::rename::unique(&rows, "NEW").is_err());
    assert!(
        super::super::rename::unique(&rows, "new")
            .unwrap()
            .is_some()
    );
}
