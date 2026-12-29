// SPDX-License-Identifier: MIT
//! One job per disjoint folder pair. Notifications only select directories to
//! check. Ordinary identity, conflict and conditional-write rules still apply.
use super::*;
use watch::Watcher;

const POLL: Duration = Duration::from_secs(30);
const REPAIR: Duration = Duration::from_secs(15 * 60);
const FALLBACK: Duration = Duration::from_secs(5 * 60);
const QUIET: Duration = Duration::from_secs(2);
const MAX_WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Region {
    pub(super) progress: Option<std::sync::Arc<scan::Progress>>,
    pub(super) full: bool,
    dirs: BTreeSet<String>,
    route: BTreeSet<String>,
}
impl Region {
    pub(super) fn check(&self) -> Result<()> {
        if let Some(progress) = &self.progress {
            progress.check()?;
        }
        Ok(())
    }
    pub(super) fn all() -> Self {
        Self {
            full: true,
            ..Self::default()
        }
    }
    fn affected(dirs: BTreeSet<String>) -> Self {
        let mut route = BTreeSet::new();
        for dir in &dirs {
            if dir.is_empty() {
                continue;
            }
            if dir.starts_with('/') || dir.split('/').any(|s| leaf(s).is_err() || hidden(s)) {
                return Self::all();
            }
            for p in Path::new(dir).ancestors().filter_map(Path::to_str) {
                if !p.is_empty() {
                    route.insert(p.to_owned());
                }
            }
        }
        Self {
            full: false,
            progress: None,
            dirs,
            route,
        }
    }
    pub(super) fn includes(&self, parent: &str, rel: &str) -> bool {
        self.full || self.dirs.contains(parent) || self.route.contains(rel)
    }
    pub(super) fn descends(&self, rel: &str) -> bool {
        self.full || self.route.contains(rel)
    }
}

#[derive(Default)]
struct Dirty {
    first: Option<Instant>,
    last: Option<Instant>,
    full: bool,
    dirs: BTreeSet<String>,
}
impl Dirty {
    fn push(&mut self, now: Instant, changes: Option<BTreeSet<String>>) {
        match changes {
            Some(s) if s.is_empty() => return,
            Some(s) => self.dirs.extend(s),
            None => self.full = true,
        }
        self.first.get_or_insert(now);
        self.last = Some(now);
    }
    fn ready(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|t| now.saturating_duration_since(t) >= QUIET)
            || self
                .first
                .is_some_and(|t| now.saturating_duration_since(t) >= MAX_WAIT)
    }
}

pub(super) struct Job {
    pub(super) id: String,
    pub(super) pair: Pair,
    pub(super) scan: ScanCache,
    watch: Option<Watcher>,
    dirty: Dirty,
    pub(super) poll_at: Instant,
    remote_revision: u64,
    repair_at: Instant,
    incremental: bool,
    error: Option<String>,
    issues: BTreeMap<String, &'static str>,
    // The first scan may say "initial mismatch" and the next "unresolved".
    // A reason change on the same unresolved path is not a new incident.
    attention: bool,
    last: i64,
    revision: u64,
    uploaded: u64,
    downloaded: u64,
    moved: usize,
    saved: u64,
    transfers_at: i64,
}

impl Job {
    pub(super) fn start(
        id: String,
        plan: &mut Plan,
        scan: ScanCache,
        remote: &impl Remote,
        root: &Path,
    ) -> Result<(Self, Value)> {
        let now = Instant::now();
        let mut job = Self {
            id,
            pair: plan.pair.clone(),
            scan,
            watch: None,
            dirty: Dirty::default(),
            // Bootstrap after the first transfer. Reconcile the window between
            // the confirmation scan and installing the inotify watches.
            poll_at: now + QUIET,
            remote_revision: 0,
            repair_at: now + QUIET,
            incremental: false,
            error: None,
            issues: BTreeMap::new(),
            attention: false,
            last: 0,
            revision: 0,
            uploaded: 0,
            downloaded: 0,
            moved: 0,
            saved: 0,
            transfers_at: 0,
        };
        let result = job.execute(plan, &Region::all(), remote, root)?;
        job.repair_at = job.poll_at;
        Ok((job, result))
    }

    pub(super) fn active(&self) -> bool {
        self.error.is_none()
    }

    pub(super) fn needs_review(&self) -> bool {
        !self.active() || !self.issues.is_empty()
    }

    pub(super) fn attention(&mut self) -> (bool, bool, usize) {
        (
            std::mem::take(&mut self.attention),
            !self.active(),
            self.issues.len(),
        )
    }

    pub(super) fn continue_alerts(&mut self, previous: &Self) {
        self.attention = self.issues.keys().any(|p| !previous.issues.contains_key(p));
    }

    pub(super) fn status(&self) -> Value {
        let issues: Vec<_> = self
            .issues
            .iter()
            .take(100)
            .map(|(p, msg)| format!("{p} · {msg}"))
            .collect();
        json!({"id":self.id,"local":self.pair.local,"path":self.pair.path,"active":self.active(),
               "watching":self.watch.is_some(),"incremental":self.incremental,
               "error":self.error.as_deref().unwrap_or(""),"last":self.last,"revision":self.revision,
               "savedBytes":self.saved,"moved":self.moved,"transferTime":self.transfers_at,
               "uploaded":self.uploaded,"downloaded":self.downloaded,"conflicts":self.issues.len(),"issues":issues})
    }
    pub(super) fn overlaps(&self, p: &Pair) -> bool {
        self.pair.overlaps(p)
    }
    fn collect(&mut self, now: Instant) {
        if let Some(w) = &mut self.watch {
            let changes = w.drain();
            if changes.is_none() {
                self.watch = None;
            }
            self.dirty.push(now, changes);
        }
    }
    // A view notification can only bring forward a normal event poll. Keep
    // local debounce, identity checks, the event journal and the full repair
    // timer independent. Never turn noisy hints into repeated full scans.
    pub(super) fn notify(&mut self, revision: u64, now: Instant) {
        if self.remote_revision != revision {
            self.remote_revision = revision;
            if self.incremental {
                self.poll_at = self.poll_at.min(now + QUIET);
            }
        }
    }
    pub(super) fn due(&mut self, now: Instant) -> bool {
        if !self.active() {
            return false;
        }
        self.collect(now);
        // A remote poll should not defeat the local save debounce.
        if self.dirty.first.is_some() {
            return self.dirty.ready(now);
        }
        now >= self.poll_at || now >= self.repair_at
    }

    fn execute(
        &mut self,
        plan: &mut Plan,
        region: &Region,
        remote: &impl Remote,
        root: &Path,
    ) -> Result<Value> {
        // Carry unrelated conflicts across partial passes. A resolved path
        // must drop out even when both ends have now removed it.
        let previous_issues = self.issues.clone();
        self.issues.retain(|path, _| {
            let parent = path.rsplit_once('/').map_or("", |(dir, _)| dir);
            !region.includes(parent, path)
        });
        for item in &plan.items {
            if item.action == Action::Conflict {
                self.issues.insert(item.path.clone(), item.reason);
            }
        }
        let result = plan.run(remote, root, true)?;
        self.attention |= self
            .issues
            .keys()
            .any(|path| !previous_issues.contains_key(path));
        let now = Instant::now();
        if region.full {
            // Arm the replacement first, then collect any hints from the old
            // descriptors so a save during a long transfer is not forgotten.
            let replacement = Watcher::start(plan);
            self.collect(now);
            self.watch = replacement;
            self.repair_at = now
                + if self.watch.is_some() {
                    REPAIR
                } else {
                    FALLBACK
                };
        }
        self.last = chrono::Utc::now().timestamp();
        let uploads = result["uploaded"].as_u64().unwrap_or_default();
        let downloads = result["downloaded"].as_u64().unwrap_or_default();
        let moved = result["moved"].as_array().map_or(0, Vec::len);
        let transferred = uploads != 0 || downloads != 0 || moved != 0;
        if transferred {
            self.uploaded = uploads;
            self.downloaded = downloads;
            self.moved = moved;
            self.saved = result["savedBytes"].as_u64().unwrap_or_default();
            self.transfers_at = self.last;
        }
        // A self-generated close or no-op repair must not erase the most
        // recent transfer summary or trigger repeated UI refreshes.
        if transferred || previous_issues != self.issues || self.revision == 0 {
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(result)
    }

    fn reconcile(
        &mut self,
        remote: &impl Remote,
        root: &Path,
        now: Instant,
        force: bool,
    ) -> Result<Option<Value>> {
        let dirty = std::mem::take(&mut self.dirty);
        let mut dirs = dirty.dirs;
        let mut full = force || dirty.full || now >= self.repair_at;
        let journal = Journal::open(root, &self.pair, true)?;
        let batch = if !force && now >= self.poll_at {
            let hints = events::poll(&journal, &self.pair, remote)?;
            self.incremental = hints.enabled;
            self.poll_at = Instant::now() + if hints.enabled { POLL } else { FALLBACK };
            self.last = chrono::Utc::now().timestamp();
            full |= hints.full || !hints.enabled;
            dirs.extend(hints.dirs.iter().cloned());
            Some(hints)
        } else {
            None
        };
        let result = if full || !dirs.is_empty() {
            let mut region = if full {
                Region::all()
            } else {
                Region::affected(dirs)
            };
            let mut plan = Plan::build(
                self.pair.clone(),
                remote,
                root,
                Some(&mut self.scan),
                &mut region,
            )?;
            Some(self.execute(&mut plan, &region, remote, root)?)
        } else {
            None
        };
        // A failed or interrupted file operation must leave the event inbox
        // uncommitted. Replaying hints is safe, replaying a mutation is not.
        if let Some(hints) = batch {
            hints.commit(&journal)?;
        }
        Ok(result)
    }

    pub(super) fn tick(
        &mut self,
        scope: &str,
        remote: &impl Remote,
        root: &Path,
        now: Instant,
        force: bool,
    ) -> Result<Option<Value>> {
        let result = if self.pair.scope != scope {
            Err(CHANGED.into())
        } else {
            self.reconcile(remote, root, now, force)
        };
        if let Err(msg) = &result {
            self.pause(msg);
        }
        result
    }

    pub(super) fn pause(&mut self, msg: &str) {
        self.attention |= self.active();
        self.watch = None;
        self.incremental = false;
        self.scan = ScanCache::default();
        self.error = Some(msg.into());
        self.revision = self.revision.wrapping_add(1);
        self.last = chrono::Utc::now().timestamp();
    }
}
