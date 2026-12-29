// SPDX-License-Identifier: MIT
//! Stage mappings until the user finishes setup. No switch changes the live session.
use crate::{
    model::{rows, text, yes},
    transfers,
};
use pinedock_core::i18n::tr;
use serde_json::{Value, json};
use std::path::Path;

pub fn mount(link: &Value) -> bool {
    matches!(text(&link["mode"]), "mount" | "lazy")
}

pub fn writes(link: &Value) -> bool {
    matches!(text(&link["mode"]), "lazy" | "sync" | "upload")
}

pub fn contains(link: &Value, state: &Value, path: &str) -> bool {
    link["space"] == state["space"] && Path::new(path).starts_with(text(&link["path"]))
}

pub fn title(row: &Value) -> &'static str {
    match text(&row["mode"]) {
        "mount" => tr("按需只读"),
        "lazy" => tr("按需双向"),
        "sync" => tr("全量双向"),
        "upload" => tr("手动上传"),
        _ => tr("仅浏览"),
    }
}

pub fn destination(row: &Value, state: &Value) -> String {
    if !matches!(text(&row["mode"]), "mount" | "lazy" | "sync") {
        return String::new();
    }
    row["local"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}/{}", text(&state["mountpoint"]), text(&row["name"])))
}

#[derive(Default)]
pub struct Draft {
    pub enrolling: bool,
    pub spaces: Vec<Value>,
    pub links: Vec<Value>,
    pub index: usize,
    pub dirty: bool,
}

impl Draft {
    pub fn setup(spaces: &[Value], saved: &[Value], mountable: bool) -> Self {
        let mut links = Vec::new();
        for space in spaces.iter().filter(|s| yes(&s["selected"])) {
            let first = links.len();
            for link in saved.iter().filter(|l| l["space"] == space["id"]) {
                let mut link = link.clone();
                if link["mode"].is_null() {
                    link["mode"] = json!("mount");
                }
                if (!mountable && mount(&link)) || (!yes(&space["writable"]) && writes(&link)) {
                    link["mode"] = json!("browse");
                    link.as_object_mut().unwrap().remove("automatic");
                    link.as_object_mut().unwrap().remove("local");
                }
                links.push(link);
            }
            if first == links.len() {
                let base = if yes(&space["personal"]) {
                    "Personal"
                } else {
                    text(&space["name"])
                };
                let mut name = if base.is_empty()
                    || base.contains('/')
                    || base.starts_with('.')
                    || base.trim() != base
                    || base.chars().any(char::is_control)
                {
                    format!("Space-{}", text(&space["id"]))
                } else {
                    base.to_owned()
                };
                let prefix = name.clone();
                let mut suffix = 2;
                while links
                    .iter()
                    .any(|l| text(&l["name"]).eq_ignore_ascii_case(&name))
                {
                    name = format!("{prefix} {suffix}");
                    suffix += 1;
                }
                links.push(json!({"space":space["id"],"name":name,"path":"/",
                    "mode": if mountable {"mount"} else {"browse"}}));
            }
        }
        Self {
            enrolling: true,
            spaces: spaces.to_vec(),
            links,
            ..Self::default()
        }
    }

    pub fn active(state: &Value, path: &str) -> Self {
        let links = rows(&state["links"]).to_vec();
        let index = links
            .iter()
            .enumerate()
            .filter(|(_, l)| contains(l, state, path))
            .max_by_key(|(_, l)| text(&l["path"]).len())
            .map_or(0, |(i, _)| i);
        Self {
            spaces: rows(&state["spaces"]).to_vec(),
            links,
            index,
            ..Self::default()
        }
    }

    pub fn mode(&mut self, digit: char, state: &Value) -> Result<(), String> {
        let link = &mut self.links[self.index];
        let mode = match digit {
            '1' => "mount",
            '2' => "lazy",
            '5' => "sync",
            '3' => "browse",
            _ => "upload",
        };
        if matches!(mode, "mount" | "lazy") && !text(&state["mountReason"]).is_empty() {
            return Err(text(&state["mountReason"]).to_owned());
        }
        if matches!(mode, "lazy" | "sync" | "upload")
            && !self
                .spaces
                .iter()
                .any(|s| s["id"] == link["space"] && yes(&s["writable"]))
        {
            return Err(tr("当前文件夹为只读。").into());
        }
        if link["mode"] != mode {
            link["mode"] = json!(mode);
            let fields = link.as_object_mut().unwrap();
            if !matches!(mode, "sync" | "lazy" | "mount") {
                fields.remove("local");
            }
            fields.remove("automatic");
            self.dirty = true;
        }
        Ok(())
    }

    pub fn save_location(&mut self, add: bool, path: &str, dest: &str) -> Result<(), String> {
        if !path.starts_with('/')
            || path.contains("//")
            || path.len() > 1 && path.ends_with('/')
            || path.split('/').any(|s| matches!(s, "." | ".."))
        {
            return Err(tr("远端目录无效。").into());
        }
        let mut link = self.links[self.index].clone();
        if add {
            link["mode"] = json!("browse");
            link.as_object_mut().unwrap().remove("automatic");
            link.as_object_mut().unwrap().remove("local");
        }
        link["path"] = json!(path);
        if dest.starts_with('/') || dest.starts_with("~/") {
            link["local"] = json!(transfers::absolute(dest)?);
            if !matches!(text(&link["mode"]), "sync" | "lazy" | "mount") {
                link["mode"] = json!("mount");
            }
        } else if !dest.is_empty() && !dest.starts_with('.') && !dest.contains('/') {
            link["name"] = json!(dest);
            link.as_object_mut().unwrap().remove("local");
        } else {
            return Err(tr("请输入有效的目录名").into());
        }
        if add {
            self.index = self.links.len();
            self.links.push(link);
        } else {
            self.links[self.index] = link;
        }
        self.dirty = true;
        Ok(())
    }

    pub fn args(&self, state: &Value) -> Value {
        if self.enrolling {
            let ids: Vec<_> = self
                .spaces
                .iter()
                .filter(|s| yes(&s["selected"]))
                .map(|s| &s["id"])
                .collect();
            json!({"ids":ids,"primary":state["space"],"folders":self.links,
                   "readOnly":!self.links.iter().any(writes)})
        } else {
            json!({"links":self.links})
        }
    }
}
