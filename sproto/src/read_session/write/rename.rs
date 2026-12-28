// SPDX-License-Identifier: MIT
//! Reviewed namespace changes. Based on Drive Native's MIT namespace
//! implementation. Never send remove or fall back to a copy/delete pair.
use super::*;
use crate::actions::list::parse_node_info;

/// Both endpoints belong to the same view. A non-root parent must be
/// identified by its server-issued file ID at the time of review.
pub struct RenameTarget<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub file_id: &'a str,
    pub revision: &'a str,
    pub directory: bool,
    pub source_parent: Option<&'a str>,
    pub destination_parent: Option<&'a str>,
}

fn check_parent(path: &str, expected: Option<&str>, actual: &str) -> Result<()> {
    if expected.is_some_and(|id| id != actual) || (path != "/" && expected.is_none()) {
        return Err(Error::StaleFile);
    }
    Ok(())
}

pub(super) fn unique<'a>(rows: &'a [NodeInfo], name: &str) -> Result<Option<&'a NodeInfo>> {
    let folded = name.to_lowercase();
    let mut found = rows
        .iter()
        .filter(|n| !n.is_removed && n.name.to_lowercase() == folded);
    let row = found.next();
    if found.next().is_some() || row.is_some_and(|n| n.name != name) {
        return Err(Error::StaleFile);
    }
    Ok(row)
}

impl ReadSession {
    /// Unfiltered membership for a directory operation. A hidden child or a
    /// symlink must not travel unreviewed inside an otherwise clean subtree.
    pub async fn members_at(&self, view: u64, path: &str) -> Result<Vec<String>> {
        validate_path(path)?;
        Ok(self
            .client
            .list_dir(view, path)
            .await?
            .into_iter()
            .filter(|n| !n.is_removed)
            .map(|n| n.name)
            .collect())
    }

    pub async fn rename_at(&self, root: &WriteRoot, target: RenameTarget<'_>) -> Result<NodeInfo> {
        let view = root.view;
        let (src, old) = split(target.from)?;
        let (dst, new) = split(target.to)?;
        if !numeric(target.file_id)
            || target.from == target.to
            || target.to.starts_with(&format!("{}/", target.from))
            || target.from.starts_with(&format!("{}/", target.to))
        {
            return Err(Error::WriteRefused);
        }

        // Avoid AB/BA deadlocks on simultaneous cross-directory operations.
        let mut gates = Vec::new();
        for path in std::collections::BTreeSet::from([src, dst]) {
            gates.push(self.gate(view, path)?.lock_owned().await);
            self.cache()?.invalidate(view, path);
        }
        if target.directory {
            self.cache()?.0.retain(|d| d.view != view);
        }
        let src_id = root.parent_id(&self.client, src).await?;
        let dst_id = if src == dst {
            src_id.clone()
        } else {
            root.parent_id(&self.client, dst).await?
        };
        check_parent(src, target.source_parent, &src_id)?;
        check_parent(dst, target.destination_parent, &dst_id)?;
        let source = self.client.list_dir(view, src).await?;
        let current = unique(&source, old)?.ok_or(Error::StaleFile)?;
        let kind = if target.directory {
            FileType::Dir
        } else {
            FileType::File
        };
        if current.file_type != kind
            || current.file_id != target.file_id
            || self.revision(view, current) != target.revision
            || current.sync_id == 0
            || current.max_id == 0
        {
            return Err(Error::StaleFile);
        }
        let other;
        let dest = if src == dst {
            &source
        } else {
            other = self.client.list_dir(view, dst).await?;
            &other
        };
        if unique(dest, new)?.is_some() {
            return Err(Error::StaleFile);
        }

        let request = self.client.build_request(
            "rename",
            pmap! {
                "view_id"=>view,"src_path"=>target.from,"dst_path"=>target.to,
                "sync_id"=>current.sync_id,"max_id"=>current.max_id
            },
        );
        let mut guard = self.client.pool.acquire().await?;
        let result = guard.channel().request(frame::SCMD_REQUEST, &request).await;
        let response = guard
            .poison_on_err(result)
            .map_err(|_| Error::WriteUnconfirmed)?;
        drop(guard);
        let checked = async {
            let ack = parse_node_info(&response)?;
            if response.get("path").and_then(PObject::as_str) != Some(target.to)
                || response.get("parent_id").and_then(PObject::as_str) != Some(&dst_id)
                || response.get("is_removed").and_then(PObject::as_int) != Some(0)
                || ack.name != new
                || ack.file_type != kind
                || ack.file_id != current.file_id
                || ack.sync_id <= current.sync_id
                || ack.max_id < current.max_id
                || (!target.directory
                    && (ack.hash != current.hash || ack.file_size != current.file_size))
                || root.parent_id(&self.client, src).await? != src_id
                || (src != dst && root.parent_id(&self.client, dst).await? != dst_id)
            {
                return Err(Error::WriteUnconfirmed);
            }
            let after = self.client.list_dir(view, src).await?;
            if unique(&after, old)?.is_some() {
                return Err(Error::WriteUnconfirmed);
            }
            let after_dest = if src == dst {
                after
            } else {
                self.client.list_dir(view, dst).await?
            };
            let visible = unique(&after_dest, new)?.ok_or(Error::WriteUnconfirmed)?;
            if visible.file_type != kind
                || self.revision(view, visible) != self.revision(view, &ack)
            {
                return Err(Error::WriteUnconfirmed);
            }
            Ok(visible.clone())
        }
        .await;
        checked.map_err(|_| Error::WriteUnconfirmed)
    }
}
