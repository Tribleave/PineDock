// SPDX-License-Identifier: MIT
//! Optional, read-only checks against one public release feed. Never accept a
//! URL, executable, command, title, body or download instruction from a feed.
use crate::Result;
use crate::i18n::tr;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

pub(super) const CURRENT: &str = env!("CARGO_PKG_VERSION");
const FEED: &str = "https://api.github.com/repos/Tribleave/PineDock/releases/latest";
const MAX_BODY: usize = 256 * 1024;
const DAY: i64 = 86400;
const FAILED: &str = "暂时无法检查版本。请检查网络和 curl，稍后再试。";
const INVALID: &str = "未能识别正式版本信息。";

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct History {
    attempted: i64,
    checked: i64,
    latest: Option<Version>,
    pub(super) notified: Option<Version>,
}

fn parse(value: &str) -> Option<Version> {
    let tag = value.strip_prefix('v').unwrap_or(value);
    let version = Version::parse(tag).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn decode(data: &[u8]) -> Result<Option<Version>> {
    let end = data.iter().rposition(|&b| b == b'\n').ok_or(tr(INVALID))?;
    let (body, status) = (&data[..end], &data[end + 1..]);
    match status {
        b"404" => return Ok(None),
        b"403" | b"429" => return Err(tr("GitHub 暂时限制了请求，请稍后重试或查看发布页。").into()),
        b"200" => {}
        _ => return Err(tr(FAILED).into()),
    }
    let release: Value = serde_json::from_slice(body).map_err(|_| tr(INVALID))?;
    if release["draft"] != false || release["prerelease"] != false {
        return Err(tr(INVALID).into());
    }
    release["tag_name"]
        .as_str()
        .and_then(parse)
        .map(Some)
        .ok_or_else(|| tr(INVALID).into())
}

fn fetch() -> Result<Option<Version>> {
    // -q must be first to ignore .curlrc (redirects, credentials and output
    // files). Use the system trust store and no token or NAS profile data.
    let mut process = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--proto",
            "=https",
            "--connect-timeout",
            "4",
            "--max-time",
            "8",
            "--max-filesize",
            "262144",
            "--user-agent",
            "PineDock",
            "-H",
            "Accept: application/vnd.github+json",
            "--write-out",
            "\n%{http_code}",
            FEED,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| tr(FAILED))?;
    let mut bytes = Vec::new();
    let read = process
        .stdout
        .take()
        .ok_or(tr(FAILED))?
        .take((MAX_BODY + 5) as u64)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > MAX_BODY + 4 {
        let _ = process.kill();
        let _ = process.wait();
        return Err(tr(FAILED).into());
    }
    if !process.wait().is_ok_and(|exit| exit.success()) {
        return Err(tr(FAILED).into());
    }
    decode(&bytes)
}

impl History {
    pub(super) fn due(&self, now: i64) -> bool {
        self.attempted == 0 || now < self.attempted || now.saturating_sub(self.attempted) >= DAY
    }

    pub(super) fn newer(&self) -> Option<&Version> {
        let installed = Version::parse(CURRENT).ok()?;
        self.latest
            .as_ref()
            .filter(|v| v.pre.is_empty() && v.build.is_empty() && **v > installed)
    }

    pub(super) fn unannounced(&self) -> Option<&Version> {
        self.newer()
            .filter(|v| self.notified.as_ref().is_none_or(|seen| seen < *v))
    }
}

#[derive(Default)]
pub(super) struct Check {
    running: Option<Receiver<Result<Option<Version>>>>,
    error: Option<String>,
}

impl Check {
    pub(super) fn succeeded(&self) -> bool {
        self.error.is_none() && !self.running()
    }
    pub(super) fn running(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn start(&mut self) {
        if self.running() {
            return;
        }
        self.error = None;
        let (sender, receiver) = mpsc::channel();
        self.running = Some(receiver);
        // A failed spawn drops the channel and is reported as a failed check.
        let _ = thread::Builder::new()
            .name("pinedock-release".into())
            .spawn(move || {
                let _ = sender.send(fetch());
            });
    }

    pub(super) fn collect(&mut self, history: &mut History, now: i64) -> bool {
        let Some(rx) = &self.running else {
            return false;
        };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(tr(FAILED).into()),
            Ok(value) => value,
        };
        self.running = None;
        history.attempted = now;
        match result {
            Ok(version) => {
                history.latest = version;
                history.checked = now;
                self.error = None;
            }
            Err(message) => self.error = Some(message),
        }
        true
    }

    pub(super) fn status(&self, history: &History) -> Value {
        let message = if self.running() {
            tr("正在检查 GitHub 正式版…").into()
        } else if let Some(message) = &self.error {
            message.clone()
        } else if history.attempted > history.checked {
            tr(FAILED).into()
        } else if history.checked == 0 {
            tr("尚未检查更新").into()
        } else if let Some(version) = history.newer() {
            trf!("发现新版本 {version}", version = version)
        } else if history.latest.is_some() {
            tr("没有更新的正式版").into()
        } else {
            tr("暂未找到正式发布的版本").into()
        };
        json!({"current":CURRENT,"message":message,"checked":history.checked,
               "checking":self.running(),"available":history.newer().is_some(),
               "failed":self.error.is_some() || (!self.running() && history.attempted > history.checked)})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_a_stable_version_from_a_successful_response() {
        let release = |tag: &str| {
            format!(
                "{}\n200",
                json!({"draft":false, "prerelease":false, "tag_name":tag})
            )
        };
        for tag in ["1.23.4", "v1.23.4"] {
            assert_eq!(
                decode(release(tag).as_bytes()),
                Ok(Some(Version::new(1, 23, 4)))
            );
        }
        for tag in [
            "v0.7.0-rc.1",
            "1.0",
            "<b>text</b>",
            "2.0.0+r",
            "1.0.0\nextra",
        ] {
            assert!(decode(release(tag).as_bytes()).is_err());
        }
        assert_eq!(decode(b"{}\n404"), Ok(None));
        for data in [
            "{}\n200",
            "bad\n200",
            "{}\n403",
            "{}\n302",
            "no status",
            "{\"draft\":true,\"prerelease\":false,\"tag_name\":\"v1.0.0\"}\n200",
            "{\"draft\":false,\"prerelease\":true,\"tag_name\":\"v1.0.0\"}\n200",
        ] {
            assert!(decode(data.as_bytes()).is_err());
        }
    }

    #[test]
    fn failed_check_is_throttled_and_does_not_erase_a_verified_version() {
        let mut record = History::default();
        let mut check = Check::default();
        assert!(record.due(1234));
        let v = Version::new(9, 10, 0);
        let (tx, rx) = mpsc::channel();
        check.running = Some(rx);
        assert!(!check.collect(&mut record, 1234));
        tx.send(Ok(Some(v.clone()))).unwrap();
        assert!(check.collect(&mut record, 1234));
        assert_eq!(record.unannounced(), Some(&v));
        record.notified = Some(v.clone());
        assert!(record.unannounced().is_none());
        let (tx, rx) = mpsc::channel();
        check.running = Some(rx);
        drop(tx);
        assert!(check.collect(&mut record, 1235));
        assert!(!record.due(1235 + DAY - 1));
        assert!(record.due(1235 + DAY));
        assert_eq!(record.newer(), Some(&v));
        assert!(
            check.status(&record)["message"]
                .as_str()
                .unwrap()
                .contains("无法检查")
        );
    }
}
