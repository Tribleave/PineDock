// SPDX-License-Identifier: MIT
//! inotify is only a hint. Directory replacement, unmounts, overflows and
//! malformed notifications invalidate the entire watch set, never a file.
use super::*;
use std::{
    collections::HashMap,
    ffi::CString,
    io,
    os::fd::{AsRawFd, FromRawFd},
};

const SELF_INVALID: u32 = libc::IN_MOVE_SELF
    | libc::IN_DELETE_SELF
    | libc::IN_IGNORED
    | libc::IN_UNMOUNT
    | libc::IN_Q_OVERFLOW;
const MASK: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE
    | libc::IN_CREATE
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_ONLYDIR;

pub(super) struct Watcher {
    fd: File,
    tree: Tree,
    dirs: HashMap<i32, String>,
}
impl Watcher {
    pub(super) fn start(plan: &Plan) -> Option<Self> {
        // SAFETY: there are no pointer arguments. A successful call gives
        // us sole ownership of the descriptor, closed by File on all exits.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        let mut w = Self {
            // SAFETY: raw is the newly created, nonnegative descriptor above.
            fd: unsafe { File::from_raw_fd(raw) },
            dirs: HashMap::new(),
            tree: Tree::open(plan.pair.dir()).ok()?,
        };
        if w.tree.identity().ok()? != plan.pair.device {
            return None;
        }
        w.add("", plan.tree.watch_dir("", None).ok()?)?;
        for (rel, value) in &plan.disk {
            if let Local::Directory(ino) = value {
                w.add(rel, plan.tree.watch_dir(rel, Some(*ino)).ok()?)?;
            }
        }
        Some(w)
    }

    fn add(&mut self, rel: &str, dir: File) -> Option<()> {
        // Use the descriptor already resolved under the selected directory.
        let path = CString::new(format!("/proc/self/fd/{}", dir.as_raw_fd())).ok()?;
        // SAFETY: path is terminated and both file descriptors are live.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), path.as_ptr(), MASK) };
        if wd < 0 || self.dirs.insert(wd, rel.to_owned()).is_some() {
            return None;
        }
        Some(())
    }

    fn parse(&self, mut bytes: &[u8], changed: &mut BTreeSet<String>) -> Option<()> {
        const HEADER: usize = size_of::<libc::inotify_event>();
        while !bytes.is_empty() {
            let header = bytes.get(..HEADER)?;
            // SAFETY: a complete fixed-size header is present. inotify_event
            // contains only integer fields. read_unaligned accepts a byte slice.
            let e = unsafe {
                header
                    .as_ptr()
                    .cast::<libc::inotify_event>()
                    .read_unaligned()
            };
            let end = HEADER.checked_add(e.len as usize)?;
            let payload = bytes.get(HEADER..end)?;
            bytes = &bytes[end..];
            if e.mask & SELF_INVALID != 0 {
                return None;
            }
            let parent = self.dirs.get(&e.wd)?;
            if payload.is_empty() {
                continue;
            }
            let leaf =
                std::str::from_utf8(&payload[..payload.iter().position(|b| *b == 0)?]).ok()?;
            if hidden(leaf) {
                continue;
            }
            // Rebuild watches for directory topology changes. For plain file
            // creates wait for CLOSE_WRITE or MOVED_TO, avoiding half-writes.
            if e.mask & libc::IN_ISDIR != 0 && e.mask & libc::IN_ATTRIB == 0 {
                return None;
            }
            // A new hard link has no corresponding close-write event.
            // Resolve through the paired directory descriptor and never
            // follow a symlink just to classify a notification.
            if e.mask & !libc::IN_CREATE != 0 || self.tree.link_created(&relative(parent, leaf)) {
                changed.insert(parent.clone());
            }
        }
        Some(())
    }

    pub(super) fn drain(&mut self) -> Option<BTreeSet<String>> {
        let mut changed = BTreeSet::new();
        let mut buf = [0u8; 16384];
        for _ in 0..64 {
            match self.fd.read(&mut buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Some(changed),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(0) | Err(_) => return None,
                Ok(n) => self.parse(&buf[..n], &mut changed)?,
            }
        }
        // A continuous storm must not starve the command loop.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_or_truncated_record_requires_complete_repair() {
        let w = Watcher {
            fd: File::open("/dev/null").unwrap(),
            tree: Tree::open(Path::new("/")).unwrap(),
            dirs: HashMap::new(),
        };
        let mut dirty = BTreeSet::new();
        let mut event = [0_u8; size_of::<libc::inotify_event>()];
        event[0..4].copy_from_slice(&(-1_i32).to_ne_bytes());
        event[4..8].copy_from_slice(&libc::IN_Q_OVERFLOW.to_ne_bytes());
        assert!(w.parse(&event, &mut dirty).is_none());
        assert!(w.parse(&event[..10], &mut dirty).is_none());
        assert!(dirty.is_empty());
    }
}
