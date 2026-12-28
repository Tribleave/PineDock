// SPDX-License-Identifier: MIT
//! Only the owner of the sync engine publishes to the desktop. UI polling and
//! attaching a second client can't replay an event. Delivery is best-effort.
use crate::i18n::tr;
mod linux;
mod releases;
pub(crate) use releases::History;

use crate::{Engine, Result, Settings};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preferences {
    alerts: bool,
    summary: bool,
    updates: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            alerts: true,
            summary: false,
            updates: false,
        }
    }
}

struct Message {
    title: &'static str,
    body: String,
    quiet: bool,
}

#[derive(Default)]
struct Batch {
    alert: bool,
    paused: usize,
    issues: usize,
    up: u64,
    down: u64,
    moved: usize,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Batch {
    fn record(
        &mut self,
        prefs: Preferences,
        attention: (bool, usize, usize),
        result: Option<&Value>,
        now: Instant,
    ) {
        let (change, paused, issues) = attention;
        self.paused = paused;
        self.issues = issues;
        self.alert = prefs.alerts && (self.alert || change) && (paused > 0 || issues > 0);
        if !prefs.summary {
            self.up = 0;
            self.down = 0;
            self.moved = 0;
        }
        let mut transferred = false;
        if prefs.summary
            && let Some(v) = result
        {
            let up = v["uploaded"].as_u64().unwrap_or_default();
            let down = v["downloaded"].as_u64().unwrap_or_default();
            let moved = v["moved"].as_array().map_or(0, Vec::len);
            transferred = up > 0 || down > 0 || moved > 0;
            self.up = self.up.saturating_add(up);
            self.down = self.down.saturating_add(down);
            self.moved = self.moved.saturating_add(moved);
        }
        if (self.alert && change) || transferred {
            self.first.get_or_insert(now);
            self.last = Some(now);
        }
    }

    fn ready(&mut self, now: Instant) -> Option<Message> {
        let quiet = now.saturating_duration_since(self.last?);
        let elapsed = now.saturating_duration_since(self.first?);
        if quiet < Duration::from_secs(if self.alert { 2 } else { 5 })
            && elapsed < Duration::from_secs(30)
        {
            return None;
        }
        let batch = std::mem::take(self);
        let mut parts = Vec::new();
        if batch.alert {
            if batch.paused != 0 {
                parts.push(trf!("{} 个任务已暂停", batch.paused));
            }
            if batch.issues != 0 {
                parts.push(trf!("{} 项待核对", batch.issues));
            }
        }
        if batch.up > 0 {
            parts.push(trf!("上传 {} 项", batch.up));
        }
        if batch.down > 0 {
            parts.push(trf!("下载 {} 项", batch.down));
        }
        if batch.moved > 0 {
            parts.push(trf!("移动 {} 项", batch.moved));
        }
        if parts.is_empty() {
            return None;
        }
        let mut body = parts.join(if crate::i18n::english() { ", " } else { "，" });
        if batch.alert {
            body.push_str(tr("。请打开同步任务查看详情。"));
        }
        Some(Message {
            title: if batch.alert {
                tr("同步需要处理")
            } else {
                tr("同步动态")
            },
            body,
            quiet: !batch.alert,
        })
    }
}

#[derive(Default)]
pub(crate) struct Center {
    batch: Batch,
    check: releases::Check,
    release: Option<Version>,
    sending: Option<Receiver<Result<Option<Version>>>>,
    failed: bool,
}

impl Center {
    pub fn sync(
        &mut self,
        prefs: Preferences,
        attention: (bool, usize, usize),
        result: Option<&Value>,
    ) {
        self.batch.record(prefs, attention, result, Instant::now());
    }

    pub fn stop(&mut self) {
        self.batch = Batch::default();
    }

    pub fn status(&self, history: &History) -> Value {
        self.check.status(history)
    }

    pub fn start_check(&mut self) {
        self.check.start();
    }

    pub fn test() -> Result<Value> {
        linux::send(Message {
            title: tr("测试通知"),
            body: tr("PineDock 已连接到桌面通知服务。").into(),
            quiet: false,
        })?;
        Ok(json!({}))
    }

    pub fn configure(&mut self, engine: &mut Engine, kw: Value) -> Result<Value> {
        let prefs: Preferences = serde_json::from_value(kw).map_err(|_| tr("通知设置无效。"))?;
        engine.save(Settings {
            notifications: prefs,
            ..engine.settings.clone()
        })?;
        self.batch.record(
            prefs,
            (false, self.batch.paused, self.batch.issues),
            None,
            Instant::now(),
        );
        if !prefs.updates {
            self.release = None;
        }
        engine.log(tr("已保存通知与更新设置"));
        Ok(json!(prefs))
    }

    pub fn pulse(&mut self, engine: &mut Engine) {
        let now = chrono::Utc::now().timestamp();
        let mut history = engine.settings.releases.clone();
        let automatic = engine.settings.notifications.updates;
        let mut persist = false;
        if let Some(rx) = &self.sending {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.sending = None;
                    if let Ok(Ok(delivered)) = result {
                        self.failed = false;
                        if let Some(version) = delivered {
                            history.notified = Some(version);
                            persist = true;
                        }
                    } else if !self.failed {
                        self.failed = true;
                        engine.log(tr("桌面通知暂不可用，可在偏好设置中测试。"));
                    }
                }
            }
        }
        if self.check.collect(&mut history, now) {
            persist = true;
            self.release = if automatic && self.check.succeeded() {
                history.unannounced().cloned()
            } else {
                None
            };
            engine.log(
                self.status(&history)["message"]
                    .as_str()
                    .unwrap_or_default(),
            );
        } else if automatic && history.due(now) && !self.check.running() {
            self.check.start();
        }
        if persist
            && engine
                .save(Settings {
                    releases: history.clone(),
                    ..engine.settings.clone()
                })
                .is_err()
        {
            // A read-only or full disk must not cause a request every second.
            engine.settings.releases = history;
            engine.log(tr("未能保存版本检查时间。"));
        }
        if self.sending.is_some() {
            return;
        }
        let (msg, version) = if let Some(msg) = self.batch.ready(Instant::now()) {
            (msg, None)
        } else if let Some(version) = self.release.take() {
            (
                Message {
                    title: tr("PineDock 有新版本"),
                    body: trf!(
                        "已发布 {version}，当前为 {}。可在偏好设置中查看。",
                        releases::CURRENT,
                        version = version
                    ),
                    quiet: false,
                },
                Some(version),
            )
        } else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.sending = Some(rx);
        let _ = thread::Builder::new()
            .name("pinedock-notify".into())
            .spawn(move || {
                let _ = tx.send(linux::send(msg).map(|_| version));
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_by_default_and_cancels_resolved_or_muted_alerts() {
        let now = Instant::now();
        let mut b = Batch::default();
        let mut prefs = Preferences::default();
        let files = json!({"uploaded":2785,"path":"/private"});
        b.record(prefs, (false, 0, 0), Some(&files), now);
        assert!(b.ready(now + Duration::from_secs(60)).is_none());
        b.record(prefs, (true, 0, 1), None, now);
        b.record(prefs, (false, 0, 0), None, now);
        assert!(b.ready(now + Duration::from_secs(60)).is_none());
        b.record(prefs, (true, 1, 0), None, now);
        prefs.alerts = false;
        b.record(prefs, (false, 1, 0), None, now);
        assert!(b.ready(now + Duration::from_secs(60)).is_none());
    }

    #[test]
    fn bounded_bursts_merge_only_counts_and_prioritize_alerts() {
        crate::i18n::apply(crate::i18n::Language::Chinese);
        let now = Instant::now();
        let mut b = Batch::default();
        let prefs = Preferences {
            summary: true,
            ..Preferences::default()
        };
        let files = json!({"uploaded":1,"downloaded":2,"moved":[{"to":"/secret"}]});
        for n in 0..30 {
            let t = now + Duration::from_secs(n);
            b.record(prefs, (false, 0, 0), Some(&files), t);
            assert!(b.ready(t).is_none());
        }
        let summary = b.ready(now + Duration::from_secs(30)).unwrap();
        assert!(summary.quiet);
        assert_eq!(summary.body, "上传 30 项，下载 60 项，移动 30 项");
        b.record(prefs, (true, 1, 2785), Some(&files), now);
        let warning = b.ready(now + Duration::from_secs(2)).unwrap();
        assert!(!warning.quiet && warning.body.contains("2785 项待核对"));
        assert!(!warning.body.contains("secret"));
        crate::i18n::apply(crate::i18n::Language::English);
        b.record(prefs, (false, 0, 0), Some(&files), now);
        assert_eq!(
            b.ready(now + Duration::from_secs(5)).unwrap().body,
            "Uploaded 1, Downloaded 2, Moved 1"
        );
        assert!(b.ready(now + Duration::from_secs(6)).is_none());
    }
}
