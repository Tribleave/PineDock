// SPDX-License-Identifier: MIT
//! Stable, read-only aliases under one FUSE root. A mount captures the chosen
//! view IDs and prefixes, never the workspace currently open in the browser.
use super::*;
use crate::i18n::tr;
use libc::{EISDIR, ENOENT};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub space: String,
    pub name: String,
    pub path: String,
}

fn component(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s == s.trim()
        && s.len() <= 255
        && !s.contains('/')
        && !s.chars().any(char::is_control)
}

pub fn validate(links: &[Link], spaces: &[Space]) -> Result<()> {
    if links.is_empty() {
        return Err(tr("请保留至少一个挂载目录。").into());
    }
    let mut names = HashSet::new();
    let mut targets = HashSet::new();
    for link in links {
        if !component(&link.name) || !names.insert(link.name.to_lowercase()) {
            return Err(tr("本地目录名无效或重复。请使用不含斜杠的独立目录名。").into());
        }
        if !spaces.iter().any(|s| s.id == link.space) {
            return Err(tr("找不到此空间。").into());
        }
        check_path(&link.path)?;
        if link.path.chars().any(char::is_control)
            || link.path.split('/').any(|s| s.len() > 255)
            || !targets.insert((&link.space, &link.path))
        {
            return Err(tr("远端目录无效或已添加。").into());
        }
    }
    Ok(())
}

pub fn defaults(spaces: &[Space], previous: Option<&Settings>, legacy: bool) -> Vec<Link> {
    let mut result = Vec::new();
    if legacy && spaces.len() == 1 {
        return result;
    }
    if let Some(settings) = previous {
        result.extend(
            settings
                .links
                .iter()
                .filter(|link| spaces.iter().any(|s| s.id == link.space))
                .cloned(),
        );
    }
    for space in spaces {
        if result.iter().any(|link| link.space == space.id)
            || (!result.is_empty()
                && previous.is_some_and(|p| {
                    !p.links.is_empty() && p.spaces.iter().any(|old| old.id == space.id)
                }))
        {
            continue;
        }
        let base = if space.personal {
            "Personal"
        } else if component(&space.name) {
            &space.name
        } else {
            "Team"
        };
        let mut name = base.to_owned();
        let mut i = 1;
        while result
            .iter()
            .any(|link| link.name.to_lowercase() == name.to_lowercase())
        {
            name = format!("Space-{}-{i}", space.id);
            i += 1;
        }
        result.push(Link {
            space: space.id.clone(),
            name,
            path: "/".into(),
        });
    }
    result
}

pub struct Library(BTreeMap<String, (Shared, String)>);
impl Library {
    pub fn create(shared: &Shared, links: &[Link], spaces: &[Space]) -> Result<Self> {
        validate(links, spaces)?;
        Ok(Self(
            links
                .iter()
                .map(|l| (l.name.clone(), (shared.bind(&l.space), l.path.clone())))
                .collect(),
        ))
    }
    fn resolve(&self, path: &str) -> std::result::Result<(&Shared, String), i32> {
        check_path(path).map_err(|_| libc::EINVAL)?;
        let relative = path.strip_prefix('/').ok_or(ENOENT)?;
        let (first, rest) = relative.split_once('/').unwrap_or((relative, ""));
        let (source, prefix) = self.0.get(first).ok_or(ENOENT)?;
        Ok((
            source,
            if rest.is_empty() {
                prefix.clone()
            } else {
                format!("{}/{rest}", prefix.trim_end_matches('/'))
            },
        ))
    }
}
impl mount::Source for Library {
    fn list(&self, path: &str) -> std::result::Result<Vec<Value>, i32> {
        if path == "/" {
            return Ok(self
                .0
                .keys()
                .map(|name| json!({"name":name,"dir":true,"size":0,"mtime":0}))
                .collect());
        }
        let (source, path) = self.resolve(path)?;
        source.list(&path)
    }
    fn open(&self, path: &str) -> std::result::Result<File, i32> {
        if path == "/" {
            return Err(EISDIR);
        }
        let (source, path) = self.resolve(path)?;
        if path == "/" {
            return Err(EISDIR);
        }
        source.open(&path)
    }
}
