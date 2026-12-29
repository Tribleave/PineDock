use std::collections::BTreeMap;

use crate::{
    channel::Channel,
    client::Client,
    error::{Error, Result},
    frame,
    pstream::PObject,
};

/// Metadata for a shared folder (team folder / view).
#[derive(Debug, Clone)]
pub struct ShareInfo {
    /// Present only when the server supplies the root node identity.
    pub node_id: Option<u64>,
    /// Unknown privilege is never promoted to writable.
    pub writable: bool,
    /// Server-assigned numeric identifier for this view.
    pub view_id: u64,

    /// Display name of the shared folder.
    pub name: String,

    /// Unique file identifier on the server.
    pub file_id: String,

    /// Whether the current user can download files from this share.
    pub can_download: bool,

    /// Whether the current user can sync this share to a device.
    pub can_sync: bool,
}

/// Metadata for a file or directory within a share.
/// The currently decoded native response has no effective per-action ACL.
/// Neither synthesized POSIX mode nor ShareInfo.writable proves a node grant.
#[derive(Debug, Clone)]
pub struct NodeInfo {
    /// Live parent file identity when supplied. This is distinct from node_id.
    pub parent_id: Option<String>,
    /// Server-assigned numeric node identifier.
    pub node_id: u64,

    /// Sync identifier used for change tracking.
    pub sync_id: u64,

    /// Content revision, distinct from the event cursor.
    pub max_id: u64,

    /// File or directory name (leaf name, not full path).
    pub name: String,

    /// Size in bytes (0 for directories).
    pub file_size: u64,

    /// Last-modified time as a Unix timestamp.
    pub mtime: u64,

    /// Content hash for integrity verification.
    pub hash: String,

    /// Unique file identifier on the server.
    pub file_id: String,

    /// Whether this node is a file, directory, or symlink.
    pub file_type: FileType,

    /// Whether this node has been deleted (tombstone).
    pub is_removed: bool,
}

/// The kind of filesystem entry a node represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    /// Regular file.
    File,
    /// Directory.
    Dir,
    /// Symbolic link.
    Symlink,
}

/// An unchanged response must never be interpreted as an empty directory.
#[derive(Debug)]
pub enum DirectoryListing {
    Unchanged {
        cursor: String,
    },
    Snapshot {
        nodes: Vec<NodeInfo>,
        cursor: String,
    },
}

/// List all available shares/views.
pub(crate) async fn list_team_folder(ch: &mut Channel, client: &Client) -> Result<Vec<ShareInfo>> {
    // Official CloudStation::ListTeamFolder omits zero-valued offset/limit.
    // On Drive 4.0.3, an explicit limit=0 returns no entries, not all entries.
    let request = client.build_request("list_team_folder", team_catalog_fields());
    let response = ch.request(frame::SCMD_REQUEST, &request).await?;
    // Team capabilities/file IDs and sync root node IDs are separate contracts.
    // Join by view identity, never by display name or a guessed node_id=1.
    let request = client.build_request("query_user_info", pmap! {"get_view" => true});
    let user = ch.request(frame::SCMD_REQUEST, &request).await?;
    parse_team_catalog(&response, &user)
}

fn team_catalog_fields() -> PObject {
    pmap! {"sort_by" => "name", "sort_direction" => "asc"}
}

fn parse_team_catalog(response: &PObject, user: &PObject) -> Result<Vec<ShareInfo>> {
    let teams = response
        .get("view_list")
        .and_then(PObject::as_array)
        .ok_or_else(|| Error::Decode("missing team view_list".into()))?;
    let views = user
        .get("view_list")
        .and_then(PObject::as_array)
        .ok_or_else(|| Error::Decode("missing sync view_list".into()))?;
    let mut identities = BTreeMap::new();
    for view in views {
        let map = view
            .as_map()
            .ok_or_else(|| Error::Decode("invalid sync view".into()))?;
        let id = required_int(map, "view_id")?;
        if identities.insert(id, map).is_some() {
            return Err(Error::Decode("duplicate sync view identity".into()));
        }
    }
    let mut shares = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for team in teams {
        let mut share = parse_share_info(team)?;
        if !seen.insert(share.view_id) {
            return Err(Error::Decode("duplicate team view identity".into()));
        }
        if let Some(view) = identities.get(&share.view_id) {
            let privilege = view.get("privilege").and_then(PObject::as_str);
            share.node_id = view.get("node_id").and_then(PObject::as_int);
            share.writable &= privilege == Some("read-write");
            share.can_sync &= matches!(privilege, Some("read-write" | "read-only"));
            share.can_download &= view.get("disable_download").and_then(PObject::as_int) == Some(0);
        } else {
            // Keep the visible entry, but do not offer an unverified sync root.
            share.node_id = None;
            share.writable = false;
            share.can_sync = false;
        }
        shares.push(share);
    }
    Ok(shares)
}

/// List directory contents using `list_sync_to_device`.
/// Returns all children (no pagination) + a cursor for change detection.
/// Only works with team folder view IDs from `list_team_folder`.
///
/// Pass a `cursor` from a previous call to enable the server's fast path:
/// if nothing changed, the server returns the same cursor with no `node_list`,
/// avoiding a full directory transfer.
pub(crate) async fn list_sync_to_device(
    ch: &mut Channel,
    client: &Client,
    view_id: u64,
    path: &str,
    cursor: Option<&str>,
) -> Result<DirectoryListing> {
    let mut fields = pmap! {
        "path" => path,
        "view_id" => view_id,
        "merge_local" => 0u64,
        "list_dir_only" => 0u64,
        "include_node_locking" => 0u64,
    };
    if let Some(c) = cursor {
        fields
            .as_map_mut()
            .expect("pmap! always produces a Map")
            .insert("cursor".to_string(), PObject::from(c));
    }
    let request = client.build_request("list_sync_to_device", fields);
    let resp = ch.request(frame::SCMD_LIST, &request).await?;
    let _parse = crate::diagnostics::parsing();

    let new_cursor = resp
        .get("cursor")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Decode("missing directory cursor".into()))?
        .to_string();

    let mut nodes = Vec::new();
    if let Some(node_list) = resp.get("node_list").and_then(|v| v.as_array()) {
        for node in node_list {
            nodes.push(parse_node_info(node)?);
        }
    } else if resp.get("node_list").is_none() && cursor == Some(new_cursor.as_str()) {
        crate::diagnostics::page(0);
        return Ok(DirectoryListing::Unchanged { cursor: new_cursor });
    } else {
        return Err(Error::Decode(
            "missing node_list for a changed directory".into(),
        ));
    }
    crate::diagnostics::page(nodes.len());
    Ok(DirectoryListing::Snapshot {
        nodes,
        cursor: new_cursor,
    })
}

/// List directory contents using `list` action (paginated).
pub(crate) async fn list(
    ch: &mut Channel,
    client: &Client,
    view_id: u64,
    path: &str,
) -> Result<Vec<NodeInfo>> {
    let mut all_nodes = Vec::new();
    let mut offset = 0u64;
    // Official sync enumeration excludes merged filesystem-only entries. On
    // 4.0.3 merge_local=1 returns the full directory with zero identities outside
    // the requested page. Never treat those synthetic entries as sync objects.
    let mut expected_total = None;
    let mut identities = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    let limit = 1000u64;

    loop {
        let request = client.build_request(
            "list",
            pmap! {
                "path" => path,
                "view_id" => view_id,
                "merge_local" => 0u64,
                "list_dir_only" => 0u64,
                "search_criteria" => pmap! {
                    "limit" => limit,
                    "offset" => offset,
                    "sort_by" => "name",
                    "sort_direction" => "asc",
                },
            },
        );
        let resp = ch.request(frame::SCMD_LIST, &request).await?;
        let parsing = crate::diagnostics::parsing();

        let node_list = resp
            .get("node_list")
            .and_then(|v| v.as_array())
            .ok_or_else(|| Error::Decode("missing node_list".into()))?;

        let total_count = resp
            .get("total_count")
            .and_then(PObject::as_int)
            .ok_or_else(|| Error::Decode("missing total_count".into()))?;
        if expected_total.is_some_and(|previous| previous != total_count)
            || node_list.len() as u64 > limit
            || offset + node_list.len() as u64 > total_count
        {
            return Err(Error::Decode(
                "directory changed or violated page bounds".into(),
            ));
        }
        expected_total = Some(total_count);
        if total_count > 1_000_000 || all_nodes.len() + node_list.len() > 1_000_000 {
            return Err(Error::Decode(
                "directory exceeds configured entry limit".into(),
            ));
        }
        if node_list.is_empty() && offset < total_count {
            return Err(Error::Decode(
                "directory pagination made no progress".into(),
            ));
        }

        for node in node_list {
            let node = parse_node_info(node)?;
            if !identities.insert(node.file_id.clone()) || !names.insert(node.name.clone()) {
                return Err(Error::Decode(
                    "directory repeated an identity or name across pages".into(),
                ));
            }
            all_nodes.push(node);
        }
        crate::diagnostics::page(node_list.len());
        drop(parsing);

        offset += node_list.len() as u64;
        if offset >= total_count || node_list.is_empty() {
            break;
        }
    }

    Ok(all_nodes)
}

fn get_int(map: &BTreeMap<String, PObject>, key: &str) -> u64 {
    map.get(key).and_then(PObject::as_int).unwrap_or(0)
}

fn parse_share_info(obj: &PObject) -> Result<ShareInfo> {
    let map = obj
        .as_map()
        .ok_or_else(|| Error::Decode("view is not a map".into()))?;

    let caps = |key: &str| -> bool {
        map.get("capabilities")
            .and_then(|c| c.get(key))
            .and_then(PObject::as_int)
            .is_some_and(|v| v != 0)
    };

    Ok(ShareInfo {
        node_id: map.get("node_id").and_then(PObject::as_int),
        writable: caps("can_write"),
        name: required_str(map, "name")?,
        can_sync: caps("can_sync"),
        view_id: required_int(map, "view_id")?,
        file_id: required_str(map, "file_id")?,
        can_download: caps("can_download") && get_int(map, "disable_download") == 0,
    })
}

pub(crate) fn parse_node_info(obj: &PObject) -> Result<NodeInfo> {
    let map = obj
        .as_map()
        .ok_or_else(|| Error::Decode("node is not a map".into()))?;

    let name = required_str(map, "name")?;
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(Error::Decode("invalid remote leaf name".into()));
    }
    if required_str(map, "file_id")?.is_empty()
        || required_str(map, "file_id")? == "0"
        || required_int(map, "sync_id")? == 0
        || required_int(map, "max_id")? == 0
    {
        return Err(Error::Decode(
            "directory contains an unversioned synthetic entry".into(),
        ));
    }
    Ok(NodeInfo {
        parent_id: match map.get("parent_id") {
            None => None,
            Some(PObject::Integer(n)) => Some(n.to_string()),
            Some(PObject::Str(s)) => Some(s.clone()),
            _ => return Err(Error::Decode("invalid parent identity".into())),
        },
        name,
        hash: required_str(map, "file_hash")?,
        mtime: required_int(map, "mtime")?,
        node_id: required_int(map, "node_id")?,
        sync_id: required_int(map, "sync_id")?,
        max_id: required_int(map, "max_id")?,
        file_id: required_str(map, "file_id")?,
        file_size: required_int(map, "file_size")?,
        is_removed: get_int(map, "is_removed") != 0,
        file_type: match map.get("file_type").and_then(|v| v.as_str()) {
            Some("dir") => FileType::Dir,
            Some("symlink") => FileType::Symlink,
            Some("file") => FileType::File,
            _ => return Err(Error::Decode("missing or unsupported file_type".into())),
        },
    })
}

fn required_int(map: &BTreeMap<String, PObject>, key: &str) -> Result<u64> {
    map.get(key)
        .and_then(PObject::as_int)
        .ok_or_else(|| Error::Decode(format!("missing integer field: {key}")))
}
fn required_str(map: &BTreeMap<String, PObject>, key: &str) -> Result<String> {
    map.get(key)
        .and_then(PObject::as_str)
        .map(str::to_string)
        .ok_or_else(|| Error::Decode(format!("missing string field: {key}")))
}
