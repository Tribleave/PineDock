// SPDX-License-Identifier: MIT
//! Recover only drafts the daemon discovered at startup or sealed after a
//! failed write. A path in metadata is never a local filesystem instruction.
use super::*;
use std::{
    fs::{self, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

#[derive(Deserialize)]
struct Record {
    scope: String,
    path: String,
    created: i64,
}

fn regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

fn record(data: &Path) -> Option<Record> {
    const LIMIT: u64 = 128 * 1024;
    let dir = data.parent()?;
    if !fs::symlink_metadata(dir).ok()?.is_dir()
        || !fs::symlink_metadata(dir.parent()?).ok()?.is_dir()
    {
        return None;
    }
    let file = regular(&dir.join("info.json")).ok()?;
    if file.metadata().ok()?.len() > LIMIT {
        return None;
    }
    let info: Record = serde_json::from_reader(file.take(LIMIT + 1)).ok()?;
    check_path(&info.path).ok()?;
    (info.path != "/" && info.created > 0 && !info.path.chars().any(char::is_control))
        .then_some(info)
}

impl Record {
    fn space<'a>(&self, prefs: &'a Settings) -> Option<&'a Space> {
        prefs
            .spaces
            .iter()
            .find(|s| prefs.scope_for(&s.id) == self.scope)
    }
}

impl Engine {
    // Unknown metadata can never authorize a write. A read-only mapping
    // cannot publish an edit, even when it shares the same remote prefix.
    pub(super) fn pending_by_link(&self) -> Vec<usize> {
        let mut counts = vec![0; self.settings.links.len()];
        for pending in self.recoveries.iter().filter(|p| p.is_file()) {
            let info = record(pending);
            let known = info
                .as_ref()
                .and_then(|r| r.space(&self.settings).map(|s| (s, Path::new(&r.path))));
            for (link, count) in self.settings.links.iter().zip(&mut counts) {
                if link.lazy()
                    && known.is_none_or(|(space, path)| {
                        space.id == link.space && links::overlaps(path, Path::new(&link.path))
                    })
                {
                    *count += 1;
                }
            }
        }
        counts
    }
}
