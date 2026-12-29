// SPDX-License-Identifier: MIT
//! Explicit full-folder previews run off the command thread. The worker
//! produces a plan only. Applying it still requires a fresh, single-use ID.
use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

#[derive(Default)]
pub(super) struct Progress {
    cancelled: AtomicBool,
    local: AtomicUsize,
    remote: AtomicUsize,
    compared: AtomicUsize,
}
impl Progress {
    pub(super) fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(tr(EXPIRED).into());
        }
        Ok(())
    }
    pub(super) fn local(&self) -> Result<()> {
        self.check()?;
        self.local.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    pub(super) fn remote(&self) -> Result<()> {
        self.check()?;
        self.remote.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    pub(super) fn compared(&self) -> Result<()> {
        self.check()?;
        self.compared.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

pub(super) struct Scan {
    id: String,
    progress: Arc<Progress>,
    worker: Option<JoinHandle<Result<Plan>>>,
    origin: Session,
    task: Option<String>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        // A request in flight can finish, but cannot publish a plan or
        // continue walking other folders once the client has detached.
        self.progress.cancelled.store(true, Ordering::Release);
    }
}

impl Coordinator {
    pub(super) fn prepare(
        &mut self,
        kw: &Value,
        origin: Session,
        root: &Path,
        mount: &Path,
        review: bool,
    ) -> Result<Value> {
        self.detach();
        let scope = Self::scope(&origin)?;
        let current = if review {
            let id = field(kw, "id")?;
            let job = self
                .tasks
                .iter()
                .find(|j| j.id == id && j.pair.scope == scope)
                .ok_or(tr(EXPIRED))?;
            Some((job.pair.clone(), job.id.clone()))
        } else {
            None
        };
        let task = current.as_ref().map(|(_, id)| id.clone());
        let active: Vec<_> = self
            .tasks
            .iter()
            .filter(|j| j.active() && Some(&j.id) != task.as_ref())
            .map(|j| j.pair.clone())
            .collect();
        let mut region = Region::all();
        let progress = Arc::new(Progress::default());
        region.progress = Some(progress.clone());
        let worker_session = origin.clone();
        let (root, mount, kw) = (root.to_owned(), mount.to_owned(), kw.clone());
        self.sequence = self.sequence.wrapping_add(1);
        let id = hash(&(self.sequence, std::time::SystemTime::now(), &scope))?;
        let worker = thread::Builder::new()
            .name("PineDock-scan".into())
            .spawn(move || {
                let pair = match current {
                    Some((pair, _)) => pair,
                    None => Pair::new(&kw, false, &scope, &worker_session, &root, &mount)?,
                };
                if active.iter().any(|other| other.overlaps(&pair)) {
                    return Err(tr(
                        "与已有任务的本地或远端目录重叠，请选择独立目录或先移除对应任务。",
                    )
                    .into());
                }
                region.check()?;
                Plan::build(pair, &worker_session, &root, None, &mut region)
            })
            .map_err(|_| tr("无法启动目录扫描。"))?;
        self.scan = Some(Scan {
            id: id.clone(),
            progress,
            worker: Some(worker),
            origin,
            task,
        });
        Ok(json!({"scan":id}))
    }
    pub(super) fn progress(&mut self, kw: &Value, cancel: bool) -> Result<Value> {
        let id = field(kw, "scan")?;
        let scan = self
            .scan
            .as_ref()
            .filter(|s| s.id == id)
            .ok_or(tr(EXPIRED))?;
        if cancel {
            self.scan = None;
            return Ok(json!({"cancelled":true}));
        }
        let p = &scan.progress;
        let mut result = json!({"scan":id,"localCount":p.local.load(Ordering::Relaxed),
            "remoteCount":p.remote.load(Ordering::Relaxed), "compared":p.compared.load(Ordering::Relaxed)});
        if scan.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            let mut scan = self.scan.take().ok_or(tr(EXPIRED))?;
            let worker = scan.worker.take().ok_or(tr(EXPIRED))?;
            let plan = worker.join().map_err(|_| tr("目录扫描中断。"))??;
            if Self::scope(&scan.origin)? != plan.pair.scope
                || self.tasks.iter().any(|j| {
                    j.active() && scan.task.as_ref() != Some(&j.id) && j.overlaps(&plan.pair)
                })
                || scan
                    .task
                    .as_ref()
                    .is_some_and(|id| !self.tasks.iter().any(|j| &j.id == id))
            {
                return Err(tr(EXPIRED).into());
            }
            self.origins
                .insert(plan.pair.scope.clone(), scan.origin.clone());
            let mut preview = self.stage_plan(plan, scan.task.take())?;
            preview["space"] = json!(scan.origin.space);
            preview["spaceName"] = json!(scan.origin.name);
            result["plan"] = preview;
        }
        Ok(result)
    }
}
