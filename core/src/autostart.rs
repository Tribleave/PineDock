// SPDX-License-Identifier: MIT
//! Desktop login registration belongs to the local installation, not a NAS
//! profile. Only touch links to this package. Never start or stop a live daemon.
use crate::{Result, i18n::tr, local};
use serde_json::{Value, json};
use std::{
    env, fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const SERVICE: &str = "pinedock.service";
const GRAPHICAL: &str = "graphical-session.target";

struct Registration {
    unit: PathBuf,
    wanted: PathBuf,
    default: PathBuf,
    desktop: PathBuf,
    service: PathBuf,
    entry: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Link {
    Missing,
    Ours,
    Other,
}

fn link(path: &Path, target: &Path) -> Result<Link> {
    match fs::read_link(path) {
        Ok(dest) if dest == target => Ok(Link::Ours),
        Ok(_) => Ok(Link::Other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Link::Missing),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(Link::Other),
        Err(e) => local(Err(e)),
    }
}

fn add(path: &Path, target: &Path) -> Result<()> {
    local(fs::create_dir_all(path.parent().unwrap()))?;
    local(symlink(target, path))
}

fn remove(path: &Path, target: &Path) -> Result<()> {
    if link(path, target)? == Link::Ours {
        local(fs::remove_file(path))?;
    }
    Ok(())
}

impl Registration {
    fn new(config: &Path, app: &Path) -> Self {
        let systemd = config.join("systemd/user");
        Self {
            unit: systemd.join(SERVICE),
            wanted: systemd.join("graphical-session.target.wants").join(SERVICE),
            default: systemd.join("default.target.wants").join(SERVICE),
            desktop: config.join("autostart/pinedock.desktop"),
            service: app.join("packaging/pinedock.service"),
            entry: app.join("pinedock-autostart.desktop"),
        }
    }

    fn status(&self) -> Result<Value> {
        let unit = link(&self.unit, &self.service)?;
        let wanted = link(&self.wanted, &self.service)?;
        let desktop = link(&self.desktop, &self.entry)?;
        let legacy = link(&self.default, &self.service)?;
        // Do not touch a manual service, masked unit, or externally managed
        // XDG entry, including a broken symlink.
        if [unit, wanted, desktop].contains(&Link::Other) || legacy != Link::Missing {
            return Ok(json!({"backend":"external"}));
        }
        if unit == Link::Ours && wanted == Link::Ours {
            Ok(json!({"enabled":true,"backend":"systemd"}))
        } else if desktop == Link::Ours {
            Ok(json!({"enabled":true,"backend":"xdg"}))
        } else {
            Ok(json!({"enabled":false,"backend":"off"}))
        }
    }

    /// Return whether the user manager needs to reload its unit files.
    fn update(&self, enable: bool, graphical: impl FnOnce() -> bool) -> Result<bool> {
        let current = self.status()?;
        if !current["enabled"].is_boolean() || (enable && current["enabled"] == true) {
            return Ok(false);
        }
        let unit = link(&self.unit, &self.service)? == Link::Ours;
        let wanted = link(&self.wanted, &self.service)? == Link::Ours;
        if !enable {
            remove(&self.wanted, &self.service)?;
            remove(&self.unit, &self.service)?;
            remove(&self.desktop, &self.entry)?;
            return Ok(unit || wanted);
        }
        // Finish an incomplete registration with the same backend. Otherwise
        // prefer the graphical session target and fall back to XDG Autostart.
        if !unit && !wanted && !graphical() {
            add(&self.desktop, &self.entry)?;
            return Ok(false);
        }
        if !unit {
            add(&self.unit, &self.service)?;
        }
        if !wanted && let Err(error) = add(&self.wanted, &self.service) {
            if !unit {
                remove(&self.unit, &self.service)?;
            }
            return Err(error);
        }
        Ok(true)
    }
}

fn systemctl(args: &[&str]) -> bool {
    env::var_os("XDG_RUNTIME_DIR").is_some_and(|dir| !dir.is_empty())
        && Command::new("timeout")
            .args([
                "4",
                "systemctl",
                "--user",
                "--no-pager",
                "--no-ask-password",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

/// The only inputs exposed to the UI are query, enable and disable. Paths and
/// the executable in each entry are fixed by the per-user installer.
pub fn configure(change: Option<bool>) -> Result<Value> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(tr("请设置 HOME 为绝对路径。"))?;
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let app = home.join(".local/lib/pinedock");
    let files = Registration::new(&config, &app);
    if !app.join(".pinedock-files").is_file()
        || !files.entry.is_file()
        || !files.service.is_file()
        || !env::current_exe().is_ok_and(|p| p.starts_with(app.join("bin")))
        || fs::read_link(home.join(".local/bin/pinedock"))
            .as_deref()
            .ok()
            != Some(&app.join("pinedock-linux"))
    {
        return Ok(json!({"backend":"portable"}));
    }
    if let Some(enabled) = change
        && files.update(enabled, || systemctl(&["is-active", "--quiet", GRAPHICAL]))?
    {
        // Registration persists even if the local user manager is offline.
        // Never use --now here: the active mounts belong to the current login.
        systemctl(&["daemon-reload"]);
    }
    files.status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_survives_reopening_and_never_duplicates_backends() {
        for graphical in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let new = || Registration::new(&tmp.path().join("配置 dir"), &tmp.path().join("app"));
            let reg = new();
            assert_eq!(reg.status().unwrap()["enabled"], false);
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
            assert_eq!(reg.update(true, || graphical).unwrap(), graphical);
            let state = new().status().unwrap();
            assert_eq!(state["enabled"], true);
            assert_eq!(state["backend"], if graphical { "systemd" } else { "xdg" });
            assert!(!reg.update(true, || panic!("already registered")).unwrap());
            assert_eq!(reg.desktop.is_symlink(), !graphical);
            assert_eq!(reg.wanted.is_symlink(), graphical);
            assert_eq!(reg.unit.is_symlink(), graphical);
            assert!(!reg.default.is_symlink());
            assert_eq!(reg.update(false, || panic!()).unwrap(), graphical);
            assert_eq!(new().status().unwrap()["enabled"], false);
            assert!(!reg.update(false, || panic!()).unwrap());
            assert!(
                !reg.unit.is_symlink() && !reg.wanted.is_symlink() && !reg.desktop.is_symlink()
            );
        }
    }

    #[test]
    fn external_units_and_user_desktop_overrides_survive_both_actions() {
        let tmp = tempfile::tempdir().unwrap();
        let reg = Registration::new(tmp.path(), &tmp.path().join("bin"));
        for file in [&reg.unit, &reg.wanted, &reg.default, &reg.desktop] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            for symlinked in [false, true] {
                if symlinked {
                    symlink("missing", file).unwrap();
                } else {
                    fs::write(file, "Hidden=true").unwrap();
                }
                for enabled in [true, false] {
                    assert_eq!(reg.status().unwrap()["backend"], "external");
                    assert!(!reg.update(enabled, || panic!()).unwrap());
                    if symlinked {
                        assert_eq!(fs::read_link(file).unwrap(), Path::new("missing"));
                    } else {
                        assert_eq!(fs::read_to_string(file).unwrap(), "Hidden=true");
                    }
                }
                fs::remove_file(file).unwrap();
            }
        }
    }

    #[test]
    fn partial_registration_and_publish_failure_are_recoverable() {
        let tmp = tempfile::tempdir().unwrap();
        let reg = Registration::new(tmp.path(), tmp.path());
        add(&reg.unit, &reg.service).unwrap();
        assert_eq!(reg.status().unwrap()["enabled"], false);
        assert!(reg.update(true, || panic!()).unwrap());
        assert_eq!(reg.status().unwrap()["backend"], "systemd");
        reg.update(false, || panic!()).unwrap();
        // Simulate a competing writer after the initial lookup.
        assert!(
            reg.update(true, || {
                fs::write(&reg.wanted, "keep me").unwrap();
                true
            })
            .is_err()
        );
        assert!(!reg.unit.is_symlink());
        assert_eq!(fs::read_to_string(&reg.wanted).unwrap(), "keep me");
    }
}
