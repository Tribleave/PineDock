// SPDX-License-Identifier: MIT
//! Opt-in resumption of a PineDock-issued session. The profile stores an
//! opaque keyring locator and the exact set of active mount identities.
//! Credentials never enter the app protocol or the preferences file.
use super::*;
use source::OpenError;
use sproto::client::{Credentials, KnownServer};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use zeroize::{Zeroize, Zeroizing};

const KEYRING: &str = "无法使用系统密钥环";
const LOGIN: &str = "无法恢复上次登录，请重新连接";
const MOUNT: &str = "已恢复登录，部分目录未挂载";
const PENDING: &str = "有待恢复改动的目录已暂停";
const TOOL: &str = "/usr/bin/secret-tool";
const LIMIT: usize = 32 * 1024;

pub(super) fn available() -> bool {
    Path::new(TOOL).is_file()
        && (std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|s| !s.is_empty())
            || std::env::var_os("XDG_RUNTIME_DIR")
                .is_some_and(|p| PathBuf::from(p).join("bus").exists()))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Bookmark {
    key: String,
    mounts: Vec<String>,
    // Bind subfolders to their NAS file IDs as well as the selected path.
    folders: HashMap<String, String>,
}

// A lookup must never be broad enough to clear other users' or instances' items.
fn keyring(action: &str, key: &str, data: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>> {
    if !available()
        || key.len() != 64
        || !key.bytes().all(|b| b.is_ascii_hexdigit())
        || data.is_some_and(|d| d.is_empty() || d.len() > LIMIT)
    {
        return Err(tr(KEYRING).into());
    }
    let mut cmd = Command::new(TOOL);
    cmd.arg(action);
    if action == "store" {
        cmd.arg("--label=PineDock");
    }
    // Only public lookup attributes are arguments. Never inherit a terminal
    // or forward Secret Service output/errors to any UI or diagnostic.
    let mut child = cmd
        .args(["application", "PineDock", "profile", key])
        .stdin(if data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| tr(KEYRING))?;
    let output = child.stdout.take().ok_or(tr(KEYRING))?;
    let reader = thread::spawn(move || {
        let mut out = Zeroizing::new(Vec::with_capacity(LIMIT + 1));
        output.take((LIMIT + 1) as u64).read_to_end(&mut out).ok()?;
        (out.len() <= LIMIT).then_some(out)
    });
    let input = data.map(|bytes| {
        let bytes = Zeroizing::new(bytes.to_owned());
        let pipe = child.stdin.take();
        thread::spawn(move || pipe.is_some_and(|mut p| p.write_all(&bytes).is_ok()))
    });
    let until = Instant::now() + Duration::from_secs(15);
    let success = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    if !success || input.is_some_and(|h| h.join().ok() != Some(true)) {
        return Err(tr(KEYRING).into());
    }
    reader
        .join()
        .ok()
        .flatten()
        .ok_or_else(|| tr(KEYRING).into())
}

fn fingerprint(value: &impl Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(value).map_err(|_| tr(LOGIN))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[derive(Serialize, Deserialize)]
struct Ticket {
    account: String,
    restore_id: String,
    pin: Option<Vec<u8>>,
    device: String,
    session: String,
    roots: Vec<(u64, u64)>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.session.zeroize();
    }
}

impl Ticket {
    fn capture(engine: &Engine) -> Result<Self> {
        let Source::Drive(d) = &engine.source else {
            return Err(tr(LOGIN).into());
        };
        let (session, device) = d.observer.session();
        if session.is_empty() || device.is_empty() || engine.source.restore_id().is_empty() {
            return Err(tr(LOGIN).into());
        }
        Ok(Self {
            account: fingerprint(&engine.settings.last)?,
            restore_id: engine.source.restore_id().to_owned(),
            pin: d.pin.clone(),
            device: device.to_owned(),
            session: session.to_owned(),
            roots: d.observer.roots(),
        })
    }

    fn reopen(
        mut self,
        prefs: &Settings,
        point: &Path,
        pending: &[usize],
    ) -> std::result::Result<Ready, OpenError> {
        let profile = prefs.last.as_ref().ok_or(tr(LOGIN))?;
        if self.account != fingerprint(&prefs.last)?
            || self.device.is_empty()
            || self.roots.is_empty()
        {
            return Err(tr(LOGIN).into());
        }
        let known = self.pin.take().map(|certificate_signature| KnownServer {
            certificate_signature,
            restore_id: self.restore_id.clone(),
        });
        let credentials = Credentials::Session {
            session: std::mem::take(&mut self.session),
            restore_id: self.restore_id.clone(),
        };
        let (mut drive, spaces) = Drive::open(
            profile,
            prefs.channels,
            credentials,
            Some(std::mem::take(&mut self.device)),
            known.as_ref(),
            &mut None,
            Some(&prefs.spaces),
        )?
        .ok_or(tr(LOGIN))?;
        if prefs.spaces.iter().any(|s| {
            !spaces
                .iter()
                .any(|live| live.id == s.id && live.personal == s.personal)
        }) {
            return Err(tr(LOGIN).into());
        }
        drive.restrict(&prefs.spaces, prefs.read_only && !prefs.scoped());
        if drive.observer.roots() != self.roots {
            return Err(tr(LOGIN).into());
        }
        if prefs.scoped() {
            links::validate_modes(&prefs.links, &prefs.spaces, |id| drive.granted(id))?;
        }
        let roots = drive.opening_listing(&prefs.space, "/", false)?;
        let drive = Arc::new(drive);
        let source = Source::Drive(drive.clone());
        let saved = prefs.remember.as_ref().ok_or(tr(LOGIN))?;
        let mut changed = HashSet::new();
        let mut indexes = std::collections::BTreeMap::new();
        for (link, count) in prefs.links.iter().zip(pending) {
            if saved.mounts.is_empty()
                || (prefs.scoped()
                    && (!link.mount() || !saved.mounts.contains(&mount_key(link, point)?)))
            {
                continue;
            }
            let key = folder_key(link)?;
            if link.path != "/" {
                let Some(original) = saved.folders.get(&key) else {
                    changed.insert(key);
                    continue;
                };
                match identify(&source, link) {
                    Ok(id) if &id == original => {}
                    Err(e @ (OpenError::Network(_) | OpenError::Identity(_))) => return Err(e),
                    _ => {
                        changed.insert(key);
                        continue;
                    }
                }
            }
            // Obtain the very same directory index Subtree::create needs
            // while the operation still has typed errors and can back off.
            // Do not enumerate children, unmounted links or deferred drafts.
            if !prefs.scoped() || *count > 0 || (link.space == prefs.space && link.path == "/") {
                continue;
            }
            let dir = (link.space.clone(), link.path.clone());
            if indexes.contains_key(&dir) {
                continue;
            }
            match drive.opening_listing(&link.space, &link.path, false) {
                Ok(rows) => {
                    indexes.insert(dir, rows);
                }
                Err(e @ (OpenError::Network(_) | OpenError::Identity(_))) => return Err(e),
                Err(_) => {
                    changed.insert(key);
                }
            }
        }
        Ok(Ready {
            source,
            roots,
            indexes,
            changed,
        })
    }
}

struct Ready {
    source: Source,
    roots: Vec<source::Node>,
    indexes: std::collections::BTreeMap<(String, String), Vec<source::Node>>,
    changed: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Issue {
    Network,
    Login,
    Identity,
    Keyring,
}
impl Issue {
    fn notice(self) -> &'static str {
        match self {
            Self::Network => "等待网络连接",
            Self::Login => LOGIN,
            Self::Identity => "服务器身份或证书与记录不符。请核对地址和证书。",
            Self::Keyring => KEYRING,
        }
    }
}

#[derive(Default)]
pub(super) struct Restore {
    worker: Option<(Receiver<std::result::Result<Ready, Issue>>, Instant)>,
    retry_at: Option<Instant>,
    failures: usize,
    pub(super) issue: Option<Issue>,
    // Keep the user's original selection across changes to other mounts.
    pub(super) deferred: HashSet<String>,
    pub(super) notice: Option<&'static str>,
}
impl Restore {
    pub(super) fn busy(&self) -> bool {
        self.worker.is_some()
    }
    pub(super) fn cancel(&mut self) {
        *self = Self::default();
    }
    pub(super) fn cancel_pending(&mut self) {
        // A manual connection attempt can be rejected while a mount is
        // running. Keep any pending per-folder decisions in that session.
        if self.busy() || self.issue.is_some() {
            self.cancel();
        }
    }
    pub(super) fn retry_in(&self) -> Option<u64> {
        self.retry_at
            .map(|t| t.saturating_duration_since(Instant::now()).as_secs() + 1)
    }
    fn failed(&mut self, issue: Issue) {
        self.notice = Some(issue.notice());
        self.issue = Some(issue);
        self.retry_at = None;
        if issue == Issue::Network {
            let seconds = [2, 5, 10, 20, 40].get(self.failures).copied().unwrap_or(60);
            self.failures = self.failures.saturating_add(1);
            self.retry_at = Some(Instant::now() + Duration::from_secs(seconds));
        }
    }
}

fn folder_key(link: &links::Link) -> Result<String> {
    fingerprint(&(&link.space, &link.path))
}

fn identify(source: &Source, link: &links::Link) -> std::result::Result<String, OpenError> {
    let (parent, name) = link.path.rsplit_once('/').ok_or(tr(MOUNT))?;
    let parent = if parent.is_empty() { "/" } else { parent };
    check_path(parent)?;
    let Source::Drive(drive) = source else {
        return Err(tr(MOUNT).into());
    };
    let rows = drive.opening_listing(&link.space, parent, false)?;
    let mut matches = rows.iter().filter(|row| row.name == name);
    let row = matches
        .next()
        .filter(|row| row.dir && !row.id.is_empty())
        .ok_or(tr(MOUNT))?;
    if matches.next().is_some() {
        return Err(tr(MOUNT).into());
    }
    Ok(fingerprint(&row.id)?)
}

fn mount_key(link: &links::Link, point: &Path) -> Result<String> {
    fingerprint(&(link, link.destination(point)))
}

impl App {
    fn active_mounts(&self, prefs: &Settings) -> Result<Vec<String>> {
        if prefs.scoped() {
            let mut active = Vec::new();
            for link in prefs.links.iter().filter(|l| l.mount()) {
                let key = mount_key(link, &self.mountpoint)?;
                if self.mount.at(&link.destination(&self.mountpoint))
                    || self.resume.deferred.contains(&key)
                {
                    active.push(key);
                }
            }
            Ok(active)
        } else if self.mount.at(&self.mountpoint) {
            Ok(vec![fingerprint(&(&self.mountpoint, &prefs.links))?])
        } else {
            Ok(Vec::new())
        }
    }

    fn bookmark(&self, settings: &Settings, key: String) -> Result<Bookmark> {
        let mounts = self.active_mounts(settings)?;
        let mut folders = HashMap::new();
        let source = self.lock()?.source.clone();
        if !mounts.is_empty() {
            for link in &settings.links {
                if link.path == "/"
                    || (settings.scoped() && !mounts.contains(&mount_key(link, &self.mountpoint)?))
                {
                    continue;
                }
                let id = folder_key(link)?;
                // A change to a sibling mapping must not silently rebind a
                // previously mounted folder to a new object with the same name.
                let old = settings.remember.as_ref().and_then(|b| b.folders.get(&id));
                let verified = match old {
                    Some(value) => value.clone(),
                    None => identify(&source, link).map_err(OpenError::message)?,
                };
                folders.insert(id, verified);
            }
        }
        Ok(Bookmark {
            key,
            mounts,
            folders,
        })
    }

    pub(super) fn checkpoint_mounts(&self) -> Result<()> {
        let mut settings = {
            let e = self.lock()?;
            if !matches!(e.source, Source::Drive(_)) {
                return Ok(());
            }
            e.settings.clone()
        };
        if let Some(saved) = &settings.remember {
            let active = self.bookmark(&settings, saved.key.clone())?;
            if &active != saved {
                settings.remember = Some(active);
                self.lock()?.save(settings)?;
            }
        }
        Ok(())
    }

    pub(super) fn selected_login(&mut self, previous: Option<Bookmark>, enable: bool) {
        self.resume.cancel();
        if enable && self.remember_session(true).is_err() {
            self.resume.notice = Some(KEYRING);
        }
        if let Some(old) = previous
            && keyring("clear", &old.key, None).is_err()
        {
            self.resume.notice = Some(KEYRING);
        }
    }

    pub(super) fn remember_session(&mut self, enabled: bool) -> Result<()> {
        self.resume.cancel();
        let mut settings = self.lock()?.settings.clone();
        if enabled == settings.remember.is_some() {
            return Ok(());
        }
        if !enabled {
            if let Some(old) = settings.remember.take() {
                let removed = keyring("clear", &old.key, None);
                self.lock()?.save(settings)?;
                removed?;
            }
            return Ok(());
        }
        let mut nonce = [0u8; 32];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut nonce))
            .map_err(|_| tr(KEYRING))?;
        let key = format!("{:x}", Sha256::digest(nonce));
        let ticket = Ticket::capture(&*self.lock()?)?;
        let data = Zeroizing::new(serde_json::to_vec(&ticket).map_err(|_| tr(KEYRING))?);
        settings.remember = Some(self.bookmark(&settings, key.clone())?);
        keyring("store", &key, Some(&data))?;
        if let Err(e) = self.lock()?.save(settings) {
            let _ = keyring("clear", &key, None);
            return Err(e);
        }
        Ok(())
    }

    // The old daemon must be able to load this exact session before an
    // unattended replacement. Keep the current session live on any failure.
    pub(super) fn prepare_upgrade(&mut self) -> Result<()> {
        self.setup.expire();
        if self.resume.busy()
            || self.setup.busy_for_upgrade()
            || self.pairing.busy_for_upgrade()
            || !shared::writeback::leftovers(&self.root).is_empty()
        {
            return Err(tr("登录、任务或待提交修改尚未完成，已暂停升级。").into());
        }
        // A failed automatic remount must not erase the last good selection.
        let saved = {
            let e = self.lock()?;
            e.settings
                .remember
                .clone()
                .filter(|_| matches!(e.source, Source::Drive(_)))
        };
        if let Some(saved) = saved {
            let bytes = keyring("lookup", &saved.key, None)?;
            let current = Ticket::capture(&*self.lock()?)?;
            let ticket: Ticket = serde_json::from_slice(&bytes).map_err(|_| tr(KEYRING))?;
            if ticket.account != current.account
                || ticket.roots != current.roots
                || ticket.session != current.session
                || ticket.device != current.device
                || ticket.pin != current.pin
                || ticket.restore_id != current.restore_id
            {
                return Err(tr(LOGIN).into());
            }
        }
        self.mount.stop()
    }

    pub(super) fn begin_restore(&mut self) -> Result<()> {
        let (prefs, pending) = {
            let e = self.lock()?;
            (e.settings.clone(), e.pending_by_link())
        };
        let point = self.mountpoint.clone();
        let Some(saved) = prefs.remember.clone() else {
            return Ok(());
        };
        self.resume.retry_at = None;
        let (tx, rx) = mpsc::channel();
        self.resume.worker = Some((rx, Instant::now()));
        thread::spawn(move || {
            let attempt = || {
                let bytes = keyring("lookup", &saved.key, None).map_err(|_| Issue::Keyring)?;
                let secret: Ticket = serde_json::from_slice(&bytes).map_err(|_| Issue::Login)?;
                secret
                    .reopen(&prefs, &point, &pending)
                    .map_err(|error| match error {
                        OpenError::Network(_) => Issue::Network,
                        OpenError::Identity(_) => Issue::Identity,
                        OpenError::Other(_) => Issue::Login,
                    })
            };
            let _ = tx.send(attempt());
        });
        Ok(())
    }

    pub(super) fn retry_restore(&mut self) -> Result<()> {
        let eligible = {
            let e = self.lock()?;
            matches!(e.source, Source::Offline) && e.settings.remember.is_some()
        };
        if !matches!(self.resume.issue, Some(Issue::Network | Issue::Keyring))
            || self.resume.busy()
            || self.mount.running()
            || !eligible
        {
            return Err(tr(LOGIN).into());
        }
        self.begin_restore()
    }

    pub(super) fn finish_restore(&mut self) {
        let Some((rx, started)) = &self.resume.worker else {
            if self
                .resume
                .retry_at
                .is_some_and(|when| Instant::now() >= when)
                && self.retry_restore().is_err()
            {
                self.resume.cancel();
            }
            return;
        };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) if started.elapsed() < Duration::from_secs(45) => return,
            Err(TryRecvError::Empty) => Err(Issue::Network),
            Err(TryRecvError::Disconnected) => Err(Issue::Login),
        };
        self.resume.worker = None;
        let previous = self.resume.notice;
        match result {
            Err(issue) => self.resume.failed(issue),
            Ok(ready) => {
                self.resume.cancel();
                self.resume.notice = self.reactivate(ready).err();
            }
        }
        if self.resume.notice != previous
            && let Some(message) = self.resume.notice
            && let Ok(mut e) = self.lock()
        {
            e.log(tr(message));
        }
    }

    pub(super) fn resume_deferred(&mut self) -> Result<()> {
        if self.resume.deferred.is_empty() {
            return Ok(());
        }
        let (prefs, source, counts) = {
            let e = self.lock()?;
            (e.settings.clone(), e.source.clone(), e.pending_by_link())
        };
        let Some(saved) = prefs.remember.as_ref() else {
            return Ok(());
        };
        let mut failed = false;
        for (link, count) in prefs.links.iter().zip(counts) {
            if count != 0 || !link.lazy() {
                continue;
            }
            let key = mount_key(link, &self.mountpoint)?;
            if !self.resume.deferred.contains(&key) || !saved.mounts.contains(&key) {
                continue;
            }
            let verified = link.path == "/"
                || saved
                    .folders
                    .get(&folder_key(link)?)
                    .is_some_and(|id| identify(&source, link).as_ref().ok() == Some(id));
            if verified
                && self
                    .mount
                    .start_at(link, &self.mountpoint, &self.root, &self.shared)
                    .is_ok()
            {
                self.resume.deferred.remove(&key);
                source.observe();
            } else {
                failed = true;
            }
        }
        if failed {
            self.resume.notice = Some(MOUNT);
            return Err(tr(MOUNT).into());
        }
        if self.resume.deferred.is_empty() && self.resume.notice == Some(PENDING) {
            self.resume.notice = None;
        }
        Ok(())
    }

    fn reactivate(&mut self, ready: Ready) -> std::result::Result<(), &'static str> {
        let (prefs, pending) = {
            let mut e = self.lock().map_err(|_| LOGIN)?;
            if !matches!(e.source, Source::Offline) || e.settings.remember.is_none() {
                return Err(LOGIN);
            }
            let scope = e.scope();
            e.cache
                .remember(&scope, "/", ready.roots)
                .map_err(|_| LOGIN)?;
            let mut fresh = Vec::new();
            for ((space, path), rows) in ready.indexes {
                let scope = e.settings.scope_for(&space);
                e.cache.remember(&scope, &path, rows).map_err(|_| MOUNT)?;
                fresh.push(format!("{scope}{path}"));
            }
            e.select(ready.source).map_err(|_| LOGIN)?;
            for key in fresh {
                e.fresh.insert(key, (Instant::now(), 0));
            }
            (e.settings.clone(), e.pending_by_link())
        };
        let wanted = &prefs.remember.as_ref().ok_or(LOGIN)?.mounts;
        if wanted.is_empty() {
            return Ok(());
        }
        if !prefs.scoped() {
            if !ready.changed.is_empty()
                || wanted != &[fingerprint(&(&self.mountpoint, &prefs.links)).map_err(|_| MOUNT)?]
            {
                return Err(MOUNT);
            }
            self.mount
                .start(&self.mountpoint, &self.root, &self.shared, Some(&prefs))
                .map_err(|_| MOUNT)?;
        } else {
            let mut active = 0;
            for (link, count) in prefs.links.iter().zip(pending).filter(|(l, _)| l.mount()) {
                let key = mount_key(link, &self.mountpoint).map_err(|_| MOUNT)?;
                if !wanted.contains(&key)
                    || ready
                        .changed
                        .contains(&folder_key(link).map_err(|_| MOUNT)?)
                {
                    continue;
                }
                if count > 0 {
                    self.resume.deferred.insert(key);
                } else if self
                    .mount
                    .start_at(link, &self.mountpoint, &self.root, &self.shared)
                    .is_ok()
                {
                    active += 1;
                }
            }
            if active > 0 {
                self.lock().map_err(|_| MOUNT)?.source.observe();
            }
            if active + self.resume.deferred.len() != wanted.len() {
                return Err(MOUNT);
            }
            if !self.resume.deferred.is_empty() {
                return Err(PENDING);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_bounded_and_never_retries_identity_or_authentication() {
        let mut restore = Restore::default();
        for seconds in [2, 5, 10, 20, 40, 60, 60] {
            let start = Instant::now();
            restore.failed(Issue::Network);
            let deadline = restore.retry_at.unwrap();
            let delay = Duration::from_secs(seconds);
            assert!(deadline >= start + delay);
            assert!(deadline <= Instant::now() + delay);
        }
        for issue in [Issue::Identity, Issue::Keyring, Issue::Login] {
            restore.failed(Issue::Network);
            restore.failed(issue);
            assert!(restore.retry_in().is_none());
        }
        restore.failed(Issue::Network);
        restore.cancel_pending();
        assert!(restore.issue.is_none() && restore.retry_in().is_none());
        assert_eq!(restore.failures, 0);
    }

    #[test]
    fn rejected_manual_connection_keeps_the_live_sessions_deferred_mounts() {
        let mut restore = Restore::default();
        restore.deferred.insert("mount A".into());
        restore.notice = Some(PENDING);
        restore.cancel_pending();
        assert!(restore.deferred.contains("mount A"));
        assert_eq!(restore.notice, Some(PENDING));
    }
}
