// SPDX-License-Identifier: MIT
//! A hint to reread directory metadata. Never a sync checkpoint or permission.
use crate::source::Space;
use sproto::{
    Client,
    actions::native::{EventCursor, Watch},
};
use std::{
    collections::HashMap,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    runtime::Runtime,
    task::JoinHandle,
    time::{Instant, sleep, sleep_until},
};

#[derive(Default)]
struct Clock {
    views: HashMap<u64, AtomicU64>,
    watching: AtomicBool,
    notifications: AtomicU64,
}

pub(crate) struct Observer {
    client: Client,
    roots: Vec<Watch>,
    clock: Arc<Clock>,
    task: OnceLock<JoinHandle<()>>,
}

impl Observer {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            roots: Vec::new(),
            clock: Arc::default(),
            task: OnceLock::new(),
        }
    }

    pub(crate) fn add(&mut self, view_id: u64, node_id: u64) {
        self.roots.push(Watch {
            view_id,
            node_id,
            path: "/".into(),
            cursor: EventCursor(0),
        });
    }

    pub(crate) fn restrict(&mut self, allowed: &[Space]) {
        self.roots
            .retain(|r| allowed.iter().any(|s| s.id == r.view_id.to_string()));
        self.clock = Arc::new(Clock {
            views: self
                .roots
                .iter()
                .map(|w| (w.view_id, AtomicU64::new(0)))
                .collect(),
            ..Clock::default()
        });
    }

    pub(super) fn session(&self) -> (&str, &str) {
        self.client.keyring_session()
    }

    pub(super) fn roots(&self) -> Vec<(u64, u64)> {
        let mut roots: Vec<_> = self.roots.iter().map(|w| (w.view_id, w.node_id)).collect();
        roots.sort_unstable();
        roots
    }

    pub(crate) fn revision(&self, space: &str) -> u64 {
        space
            .parse()
            .ok()
            .and_then(|id: u64| self.clock.views.get(&id))
            .map_or(0, |counter| counter.load(Relaxed))
    }

    pub(crate) fn status(&self) -> (bool, u64) {
        (
            self.clock.watching.load(Relaxed),
            self.clock.notifications.load(Relaxed),
        )
    }

    pub(crate) fn start(&self, runtime: &Runtime) -> bool {
        if self.roots.is_empty() {
            return false;
        }
        self.task.get_or_init(|| {
            runtime.spawn(listen(
                self.client.clone(),
                self.roots.clone(),
                self.clock.clone(),
            ))
        });
        self.clock.watching.load(Relaxed)
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        if let Some(task) = self.task.get() {
            task.abort();
        }
    }
}

// Subscribe at the current boundary, then invalidate the previous listing to
// close the startup/reconnect gap. No recursive enumeration on first login.
async fn sample(
    client: &Client,
    root: &mut Watch,
    clock: &Clock,
    notified: bool,
) -> sproto::Result<()> {
    let head = client.notification_head(root).await;
    if notified || head.is_ok() {
        clock.views[&root.view_id].fetch_add(1, Relaxed);
    }
    root.cursor = head?;
    Ok(())
}

async fn listen(client: Client, mut roots: Vec<Watch>, clock: Arc<Clock>) {
    let mut retry = 15;
    loop {
        let mut digest = String::new();
        let result: sproto::Result<()> = async {
            for root in &mut roots {
                sample(&client, root, &clock, false).await?;
            }
            clock.watching.store(true, Relaxed);
            loop {
                let start = Instant::now();
                let notice = client.wait_changes(&roots, &digest).await?;
                retry = 15;
                digest = notice.profile_digest;
                if notice.profile_changed
                    || notice
                        .changed_views
                        .iter()
                        .any(|v| clock.views.contains_key(v))
                {
                    clock.notifications.fetch_add(1, Relaxed);
                }
                for root in &mut roots {
                    if notice.profile_changed || notice.changed_views.contains(&root.view_id) {
                        sample(&client, root, &clock, true).await?;
                    }
                }
                // Coalesce bursts. Also bound traffic on immediate empty replies.
                sleep_until(start + Duration::from_secs(1)).await;
            }
        }
        .await;
        debug_assert!(result.is_err());
        clock.watching.store(false, Relaxed);
        sleep(Duration::from_secs(retry)).await;
        retry = (retry * 2).min(300);
    }
}
