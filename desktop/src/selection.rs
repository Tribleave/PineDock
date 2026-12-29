// SPDX-License-Identifier: MIT
//! A folder chosen by the native picker is scoped to this window and login.
//! The renderer may also keep an unchanged mapping or create an empty default
//! child beneath the trusted mountpoint.
use super::*;
use std::{collections::HashMap, os::unix::fs::MetadataExt};

#[derive(Default)]
pub(super) struct Selection {
    dirs: HashMap<PathBuf, (u64, u64)>,
    saved: Vec<Value>,
}

fn identity(dir: &Path) -> Option<(u64, u64)> {
    let meta = dir.symlink_metadata().ok()?;
    if !meta.is_dir() || dir.canonicalize().ok().as_deref() != Some(dir) {
        return None;
    }
    Some((meta.dev(), meta.ino()))
}
impl Selection {
    pub fn remember(&mut self, kw: Value) -> Response {
        let path = PathBuf::from(kw["local"].as_str().ok_or(tr("本地目录不可用。"))?);
        let key = identity(&path).ok_or(tr("本地目录不可用。"))?;
        self.dirs.insert(path, key);
        Ok(kw)
    }
    pub fn observe(&mut self, action: &str, reply: &Response) {
        if matches!(
            action,
            "cancel_login"
                | "connection_check"
                | "demo"
                | "offline"
                | "authorize"
                | "choose_spaces"
                | "links_save"
        ) {
            if reply.is_ok() || matches!(action, "connection_check" | "cancel_login" | "authorize")
            {
                *self = Self::default();
            }
            if action == "authorize"
                && let Ok(value) = reply
            {
                self.saved = value["savedFolders"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
        }
    }
    pub fn validate(&self, action: &str, kw: &Value, state: &Value) -> Result<(), String> {
        let (key, saved) = if action == "choose_spaces" {
            ("folders", self.saved.as_slice())
        } else {
            (
                "links",
                state["links"].as_array().map_or(&[][..], Vec::as_slice),
            )
        };
        let Some(rows) = kw[key].as_array() else {
            return Ok(());
        };
        let point = Path::new(state["mountpoint"].as_str().ok_or(tr("本地目录不可用。"))?);
        for row in rows {
            let Some(mode) = row["mode"].as_str() else {
                continue;
            };
            if !matches!(mode, "mount" | "lazy" | "sync") {
                continue;
            }
            let name = row["name"].as_str().ok_or(tr("本地目录不可用。"))?;
            if name.is_empty() || name.starts_with('.') || name.contains('/') {
                return Err(tr("本地目录不可用。").into());
            }
            let explicit = row["local"].as_str();
            let dir = explicit
                .map(PathBuf::from)
                .unwrap_or_else(|| point.join(name));
            if saved.iter().any(|s| {
                ["space", "name", "local", "path", "mode"]
                    .iter()
                    .all(|key| s[*key] == row[*key])
            }) {
                continue;
            }
            if self
                .dirs
                .get(&dir)
                .is_some_and(|id| Some(*id) == identity(&dir))
            {
                continue;
            }
            if explicit.is_none()
                && (matches!(mode, "mount" | "lazy")
                    || !dir.try_exists().unwrap_or(true)
                    || (identity(&dir).is_some()
                        && dir.read_dir().is_ok_and(|mut it| it.next().is_none())))
            {
                continue;
            }
            return Err(tr("请通过文件夹按钮选择现有的本地目录。").into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cannot_configure_arbitrary_local_directories_from_webview() {
        let state = json!({"mountpoint":"/tmp/mockroot","links":[]});
        let mut selected = Selection::default();
        let l = json!({"space":"4","path":"/work","mode":"sync","name":"Work","local":"/tmp"});
        let request = json!({"folders":[l]});
        assert!(
            selected
                .validate("choose_spaces", &request, &state)
                .is_err()
        );
        selected.remember(json!({"local":"/tmp"})).unwrap();
        assert!(selected.validate("choose_spaces", &request, &state).is_ok());
        selected.observe("cancel_login", &Ok(json!({})));
        assert!(
            selected
                .validate("choose_spaces", &request, &state)
                .is_err()
        );
        selected.observe("authorize", &Ok(json!({"savedFolders":[l]})));
        assert!(selected.validate("choose_spaces", &request, &state).is_ok());
        let mut forged = request;
        forged["folders"][0]["path"] = json!("/other");
        assert!(selected.validate("choose_spaces", &forged, &state).is_err());
    }
}
