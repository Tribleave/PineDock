//! Native read contracts validated against Drive Server protocol build 17892.
//! Event cursors and content versions remain separate: a deletion advances sync_id
//! but its file.max_id can remain unchanged. Notifications are view IDs, not events.
use crate::{Client, Error, Result, frame, pstream::PObject};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventCursor(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeVersion {
    pub sync_id: u64,
    pub max_id: u64,
}

#[derive(Clone, Debug)]
pub struct PersonalRoot {
    pub view_id: u64,
    pub node_id: u64,
    pub writable: bool,
    pub download_allowed: bool,
}

#[derive(Clone, Debug)]
pub struct Watch {
    pub view_id: u64,
    pub node_id: u64,
    pub path: String,
    pub cursor: EventCursor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    Modify,
    Move {
        destination: String,
        parent_id: String,
    },
    Remove,
}

#[derive(Clone, Debug)]
pub struct NativeEvent {
    /// One-way fingerprint only; raw event session credentials never escape decoding.
    pub committer: Option<String>,
    pub kind: EventKind,
    pub path: String,
    pub file_id: String,
    pub parent_id: String,
    pub version: NativeVersion,
    pub file_type: super::list::FileType,
    pub size: u64,
    pub hash: String,
    pub mtime: u64,
    pub removed: bool,
}

#[derive(Debug)]
pub struct EventBatch {
    pub events: Vec<NativeEvent>,
    pub next: EventCursor,
    /// Rescan/merge signals must be handled before advancing any durable cursor.
    pub recovery_required: bool,
    /// The server asked for a rescan (#10); rebuild before advancing.
    pub rescan_later: bool,
    /// The server entered merge mode (#10); rebuild and label the cause.
    pub merge_mode: bool,
}

#[derive(Debug)]
pub struct Notification {
    pub changed_views: Vec<u64>,
    pub profile_changed: bool,
    pub profile_digest: String,
}

fn integer(o: &PObject, key: &str) -> Result<u64> {
    o.get(key)
        .and_then(PObject::as_int)
        .ok_or_else(|| Error::Decode(format!("missing native integer: {key}")))
}
fn string(o: &PObject, key: &str) -> Result<String> {
    o.get(key)
        .and_then(PObject::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Decode(format!("missing native string: {key}")))
}
fn identity(o: &PObject, key: &str) -> Result<String> {
    match o.get(key) {
        Some(PObject::Integer(n)) => Ok(n.to_string()),
        Some(PObject::Str(s)) if !s.is_empty() => Ok(s.clone()),
        _ => Err(Error::Decode(format!("missing native identity: {key}"))),
    }
}
pub(crate) fn validate_path(path: &str) -> Result<()> {
    if path == "/" {
        return Ok(());
    }
    if !path.starts_with('/')
        || path.contains('\0')
        || path[1..].split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Err(Error::InvalidConfig("invalid absolute native path".into()));
    }
    Ok(())
}

impl Client {
    /// Query the personal root explicitly; team-folder lists may omit My Drive.
    pub async fn personal_root(&self) -> Result<PersonalRoot> {
        let mut guard = self.pool.acquire().await?;
        let req = self.build_request("query_user_info", pmap! {"get_view" => true});
        let result = async {
            let r = guard.channel().request(frame::SCMD_REQUEST, &req).await?;
            parse_personal_root(&r)
        }
        .await;
        guard.poison_on_err(result)
    }

    /// Pull incremental changes. Persist the whole batch before committing `next`.
    /// Initial cursor zero is observed to return current nodes including the root;
    /// concurrent snapshot/bootstrap and cursor-reset cases still require validation.
    pub async fn pull_events(&self, watch: &Watch) -> Result<EventBatch> {
        self.pull_with(watch, true, |r| parse_events(r, watch.cursor))
            .await
    }

    /// Identity lookup only. No incremental events are consumed and no
    /// checkpoint is advanced, even when the server includes other records.
    pub(crate) async fn personal_file_id(&self, view_id: u64, node_id: u64) -> Result<String> {
        let root = Watch {
            view_id,
            node_id,
            path: "/".into(),
            cursor: EventCursor(0),
        };
        self.pull_with(&root, false, |r| parse_home_id(r, view_id, node_id))
            .await
    }

    async fn pull_with<T>(
        &self,
        watch: &Watch,
        recursive: bool,
        parse: impl FnOnce(&PObject) -> Result<T>,
    ) -> Result<T> {
        validate_path(&watch.path)?;
        let req = self.build_request(
            "pull_event",
            pmap! {
                "view_id" => watch.view_id, "node_id" => watch.node_id,
                "path" => watch.path.as_str(), "sync_id" => watch.cursor.0,
                "recursive" => recursive, "offset" => 0u64,
                "file" => true, "mtime" => true, "execbit" => true,
            },
        );
        let mut guard = self.pool.acquire().await?;
        let result = async {
            let response = guard.channel().request(frame::SCMD_REQUEST, &req).await?;
            parse(&response)
        }
        .await;
        guard.poison_on_err(result)
    }

    /// Ephemeral start point for a notification subscription. This is never a
    /// durable sync cursor. The request follows drive-native's watermark action.
    pub async fn notification_head(&self, root: &Watch) -> Result<EventCursor> {
        validate_path(&root.path)?;
        if root.view_id == 0 || root.node_id == 0 || self.restore_identity().is_empty() {
            return Err(Error::InvalidConfig("unbound notification root".into()));
        }
        let req = self.build_request(
            "get_max_sync_id",
            pmap! {
                "view_id" => root.view_id, "root_node_id" => root.node_id,
                "root_node_path" => root.path.as_str(), "path" => root.path.as_str(),
                "server_id" => pmap! { "restore_id" => self.restore_identity() },
            },
        );
        let mut guard = self.pool.acquire().await?;
        let result = async {
            let response = guard.channel().request(frame::SCMD_REQUEST, &req).await?;
            integer(&response, "max_sync_id").map(EventCursor)
        }
        .await;
        guard.poison_on_err(result)
    }

    /// A server-side blocking notification request; no directory polling.
    /// Cancellation drops its channel so a delayed response cannot pollute the pool.
    pub async fn wait_changes(&self, watches: &[Watch], digest: &str) -> Result<Notification> {
        if watches.is_empty() {
            return Err(Error::InvalidConfig("empty watch set".into()));
        }
        let mut subscriptions = Vec::new();
        for w in watches {
            validate_path(&w.path)?;
            subscriptions.push(pmap! {"view_id" => w.view_id,"node_id" => w.node_id,
            "path" => w.path.as_str(),"sync_id" => w.cursor.0,"recursive" => true});
        }
        let request = self.build_request(
            "long_poll",
            pmap! {
                "timeout" => 400u64,"subscribe" => subscriptions,"profile_digest" => digest,
            },
        );
        // Bound setup separately; queueing must not consume the response budget.
        // Long polls use the dedicated lane: a multi-minute notification wait
        // must not hold one of the shared metadata channels.
        let mut guard =
            tokio::time::timeout(Duration::from_secs(30), self.pool.acquire_long_poll())
                .await
                .map_err(|_| Error::Timeout("notification channel acquisition"))??;
        let result = async {
            let r = guard
                .channel()
                .request_with_read_idle(frame::SCMD_REQUEST, &request, Duration::from_secs(600))
                .await?;
            parse_notification(&r, digest)
        }
        .await;
        guard.poison_on_err(result)
    }
}

fn parse_personal_root(r: &PObject) -> Result<PersonalRoot> {
    if integer(r, "enable_mydrive")? != 1 {
        return Err(Error::InvalidConfig("personal Drive disabled".into()));
    }
    let views = r
        .get("view_list")
        .and_then(PObject::as_array)
        .ok_or_else(|| Error::Decode("missing personal view list".into()))?;
    let mut homes = views
        .iter()
        .filter(|v| v.get("name").and_then(PObject::as_str) == Some("home"));
    let home = homes
        .next()
        .ok_or_else(|| Error::Decode("personal home view missing".into()))?;
    if homes.next().is_some() {
        return Err(Error::Decode("ambiguous personal home view".into()));
    }
    let privilege = string(home, "privilege")?;
    if !matches!(privilege.as_str(), "read-write" | "read-only") {
        return Err(Error::InvalidConfig(
            "personal Drive permission denied".into(),
        ));
    }
    Ok(PersonalRoot {
        view_id: integer(home, "view_id")?,
        node_id: integer(home, "node_id")?,
        writable: privilege == "read-write",
        download_allowed: integer(home, "disable_download")? == 0,
    })
}

fn parse_notification(r: &PObject, previous_digest: &str) -> Result<Notification> {
    let changes = r
        .get("changes")
        .and_then(PObject::as_array)
        .ok_or_else(|| Error::Decode("missing notification changes".into()))?;
    let profile_changed = match r.get("profile_changed") {
        None => false,
        Some(PObject::Integer(0)) => false,
        Some(PObject::Integer(1)) => true,
        _ => return Err(Error::Decode("invalid profile_changed".into())),
    };
    let profile_digest = match r.get("profile_digest") {
        Some(PObject::Str(s)) => s.clone(),
        None if !profile_changed => previous_digest.to_owned(),
        _ => return Err(Error::Decode("missing changed profile digest".into())),
    };
    Ok(Notification {
        changed_views: changes
            .iter()
            .map(|c| {
                c.as_int()
                    .ok_or_else(|| Error::Decode("invalid changed view".into()))
            })
            .collect::<Result<_>>()?,
        profile_changed,
        profile_digest,
    })
}

fn recovery_flags(r: &PObject) -> (bool, bool) {
    let set = |key| !matches!(r.get(key), None | Some(PObject::Integer(0)));
    (set("rescan_later"), set("merge_mode"))
}

// Some peers return unrelated historical events with no file.max_id even
// for non-recursive requests. Never invent a file version for those records.
// Only the unique active directory at "/" can bind the upload address.
fn parse_home_id(r: &PObject, view: u64, node: u64) -> Result<String> {
    if view == 0 || node == 0 || recovery_flags(r) != (false, false) {
        return Err(Error::WriteRefused);
    }
    let next = integer(r, "next_sync_id")?;
    let rows = r
        .get("event_list")
        .and_then(PObject::as_array)
        .ok_or(Error::WriteRefused)?;
    let mut found = None;
    for event in rows {
        let path = event
            .get("path")
            .and_then(PObject::as_str)
            .ok_or(Error::WriteRefused)?;
        validate_path(path)?;
        if event
            .get("destination")
            .and_then(|dst| dst.get("path"))
            .and_then(PObject::as_str)
            == Some("/")
        {
            return Err(Error::WriteRefused);
        }
        if path != "/" {
            continue;
        }
        let file = event.get("file").ok_or(Error::WriteRefused)?;
        let id = identity(event, "file_id")?;
        if found.is_some()
            || event.get("type").and_then(PObject::as_str) != Some("modify")
            || !(1..=next).contains(&integer(event, "sync_id")?)
            || file.get("file_type").and_then(PObject::as_str) != Some("dir")
            || integer(file, "is_removed")? != 0
            || (file.get("file_id").is_some() && identity(file, "file_id")? != id)
            || [event, file].iter().any(|e| {
                e.get("view_id").is_some_and(|i| i.as_int() != Some(view))
                    || e.get("node_id").is_some_and(|i| i.as_int() != Some(node))
            })
        {
            return Err(Error::WriteRefused);
        }
        found = Some(id);
    }
    found.ok_or(Error::WriteRefused)
}

fn parse_events(r: &PObject, cursor: EventCursor) -> Result<EventBatch> {
    let next = integer(r, "next_sync_id")?;
    if next < cursor.0 {
        return Err(Error::CursorReset {
            requested: cursor.0,
            available: next,
        });
    }
    let list = r
        .get("event_list")
        .and_then(PObject::as_array)
        .ok_or_else(|| Error::Decode("missing event list".into()))?;
    let mut events = Vec::new();
    for e in list {
        let path = string(e, "path")?;
        validate_path(&path)?;
        let kind = match string(e, "type")?.as_str() {
            "modify" => EventKind::Modify,
            "remove" => EventKind::Remove,
            "move" => {
                let d = string(
                    e.get("destination")
                        .ok_or_else(|| Error::Decode("move destination missing".into()))?,
                    "path",
                )?;
                validate_path(&d)?;
                let parents = e
                    .get("destination")
                    .and_then(|d| d.get("parent_ids"))
                    .and_then(PObject::as_array)
                    .ok_or_else(|| Error::Decode("move destination parents missing".into()))?;
                let parent_id = match parents.last() {
                    Some(PObject::Integer(n)) => n.to_string(),
                    Some(PObject::Str(s)) if !s.is_empty() => s.clone(),
                    _ => return Err(Error::Decode("move destination parent missing".into())),
                };
                EventKind::Move {
                    destination: d,
                    parent_id,
                }
            }
            _ => {
                return Err(Error::Decode(
                    "unknown event kind; cursor not advanced".into(),
                ));
            }
        };
        let f = e
            .get("file")
            .ok_or_else(|| Error::Decode("event file metadata missing".into()))?;
        let sync_id = integer(e, "sync_id")?;
        if sync_id > next {
            return Err(Error::Decode("event beyond returned cursor".into()));
        }
        let file_type = match string(f, "file_type")?.as_str() {
            "dir" => super::list::FileType::Dir,
            "file" => super::list::FileType::File,
            "symlink" => super::list::FileType::Symlink,
            _ => return Err(Error::Decode("unsupported event file type".into())),
        };
        let removed = integer(f, "is_removed")? != 0;
        // Historical move/modify events can carry CURRENT tombstone metadata.
        // Live replay after delete showed a move at 11 with is_removed=1 followed
        // by remove at 12. Do not assume event payloads are immutable by sync_id.
        if matches!(kind, EventKind::Remove) && !removed {
            return Err(Error::Decode("remove event lacks tombstone".into()));
        }
        events.push(NativeEvent {
            committer: parse_committer(e)?,
            kind,
            path,
            file_id: identity(e, "file_id")?,
            parent_id: if removed {
                String::new()
            } else {
                identity(f, "parent_id")?
            },
            version: NativeVersion {
                sync_id,
                max_id: integer(f, "max_id")?,
            },
            file_type,
            size: if removed { 0 } else { integer(f, "file_size")? },
            hash: if removed {
                String::new()
            } else {
                string(f, "file_hash")?
            },
            mtime: if removed { 0 } else { integer(f, "mtime")? },
            removed,
        });
    }
    let (rescan_later, merge_mode) = recovery_flags(r);
    let batch = EventBatch {
        events,
        next: EventCursor(next),
        recovery_required: rescan_later || merge_mode,
        rescan_later,
        merge_mode,
    };
    crate::diagnostics::record_pull_response(
        batch.events.len(),
        next > cursor.0,
        batch.recovery_required,
    );
    Ok(batch)
}

#[cfg(test)]
mod pull_diagnostic_tests {
    use super::*;
    fn home_event() -> PObject {
        pmap! {"path"=>"/","type"=>"modify","sync_id"=>1u64,"file_id"=>"100",
        "file"=>pmap!{"file_type"=>"dir","parent_id"=>"0","is_removed"=>false}}
    }

    #[test]
    fn root_identity_is_independent_of_unversioned_history_but_replay_stays_strict() {
        let other = pmap! {"path"=>"/old","type"=>"remove","sync_id"=>2u64,"file_id"=>"200",
        "file"=>pmap!{"file_type"=>"file","is_removed"=>true}};
        let page = pmap! {"next_sync_id"=>2u64,"event_list"=>vec![other,home_event()]};
        assert_eq!(parse_home_id(&page, 9, 99).unwrap(), "100");
        assert!(
            matches!(parse_events(&page, EventCursor(0)), Err(Error::Decode(msg)) if msg.ends_with("max_id"))
        );
    }

    #[test]
    fn ambiguous_unbound_or_recovering_root_is_not_an_address() {
        let root = home_event();
        let refused = |rows: Vec<PObject>| {
            let page = pmap! {"next_sync_id"=>2u64,"event_list"=>rows};
            assert!(parse_home_id(&page, 9, 99).is_err());
        };
        refused(vec![]);
        refused(vec![root.clone(), root.clone()]);
        for (file, key, value) in [
            (true, "is_removed", PObject::from(true)),
            (true, "file_type", PObject::from("file")),
            (true, "file_id", PObject::from("101")),
            (true, "node_id", PObject::from(11u64)),
            (false, "view_id", PObject::from(10u64)),
            (false, "sync_id", PObject::from(3u64)),
            (false, "type", PObject::from("move")),
            (false, "path", PObject::from("/other")),
        ] {
            let mut row = root.clone();
            let mut map = row.as_map_mut().unwrap();
            if file {
                map = map.get_mut("file").unwrap().as_map_mut().unwrap();
            }
            map.insert(key.into(), value);
            refused(vec![row]);
        }
        for key in ["merge_mode", "rescan_later"] {
            let mut page = pmap! {"next_sync_id"=>2u64,"event_list"=>vec![root.clone()]};
            page.as_map_mut().unwrap().insert(key.into(), true.into());
            assert!(parse_home_id(&page, 9, 99).is_err());
        }
    }

    #[tokio::test]
    async fn real_parser_observes_stationary_nonempty_and_advancing_empty_responses() {
        let capture = crate::diagnostics::Capture::new();
        crate::diagnostics::scope(capture.clone(),async{
            let event=pmap!{"path"=>"/selected/A","type"=>"modify","sync_id"=>10u64,"file_id"=>"7",
                "file"=>pmap!{"parent_id"=>"6","file_type"=>"file","is_removed"=>0u64,
                    "max_id"=>10u64,"file_size"=>0u64,"file_hash"=>"private-hash","mtime"=>0u64}};
            let stationary=parse_events(&pmap!{"next_sync_id"=>10u64,"event_list"=>PObject::Array(vec![event])},EventCursor(10)).unwrap();
            assert_eq!(stationary.events.len(),1);
            let advanced=parse_events(&pmap!{"next_sync_id"=>11u64,"event_list"=>PObject::Array(vec![])},EventCursor(10)).unwrap();
            assert!(advanced.events.is_empty());
            assert!(parse_events(&pmap!{"next_sync_id"=>12u64},EventCursor(11)).is_err());
        }).await;
        let snapshot = capture.snapshot();
        assert!(snapshot.valid());
        assert_eq!(snapshot.pull.responses, 2);
        assert_eq!(snapshot.pull.raw_event_count, 1);
        assert_eq!(snapshot.pull.raw_empty_responses, 1);
        assert_eq!(snapshot.pull.cursor_advanced_responses, 1);
        assert_eq!(snapshot.pull.cursor_unchanged_responses, 1);
        assert_eq!(snapshot.pull.projected_pages, 0);
        assert!(
            !serde_json::to_string(&snapshot)
                .unwrap()
                .contains("private-hash")
        );
    }
}

fn parse_committer(event: &PObject) -> Result<Option<String>> {
    fn parse(value: Option<&PObject>) -> Result<Option<&str>> {
        match value {
            None | Some(PObject::Null) => Ok(None),
            Some(PObject::Str(s)) if s.is_empty() => Ok(None),
            Some(PObject::Str(s)) if s.len() <= 8192 => Ok(Some(s)),
            _ => Err(Error::Decode("invalid event committer identity".into())),
        }
    }
    let flat = parse(event.get("committer_session_id"))?;
    let nested = parse(event.get("committer").and_then(|x| x.get("session_id")))?;
    if let (Some(a), Some(b)) = (flat, nested) {
        if a != b {
            return Err(Error::Decode(
                "conflicting event committer identities".into(),
            ));
        }
    }
    // Server/filesystem-originated events can be anonymous. They still update
    // ordinary metadata, but can never confirm this client's uncertain mkdir.
    Ok(flat.or(nested).map(crate::client::session_fingerprint))
}
