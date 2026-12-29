// SPDX-License-Identifier: MIT
//! A mapping is bound to a space and a remote prefix, independent of the
//! current browser tab. Legacy profiles keep the single shared FUSE root.
use super::*;
use crate::{i18n::tr, shared::writeback::Editor};
use libc::{EISDIR, ENOENT};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Mount,
    Lazy,
    Sync,
    Browse,
    Upload,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub space: String,
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
}
impl Link {
    pub fn sync(&self) -> bool {
        self.mode == Some(Mode::Sync)
    }
    pub fn mount(&self) -> bool {
        matches!(self.mode, Some(Mode::Mount | Mode::Lazy))
    }
    pub fn lazy(&self) -> bool {
        self.mode == Some(Mode::Lazy)
    }
    pub fn writes(&self) -> bool {
        matches!(self.mode, Some(Mode::Sync | Mode::Lazy | Mode::Upload))
    }
    pub fn destination(&self, point: &Path) -> PathBuf {
        self.local.clone().unwrap_or_else(|| point.join(&self.name))
    }
}
pub fn scoped(links: &[Link]) -> bool {
    links.first().is_some_and(|l| l.mode.is_some())
}
pub fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
pub fn parse(value: &Value) -> Result<Vec<Link>> {
    serde_json::from_value(value.clone()).map_err(|_| tr("挂载目录设置无效。").into())
}

pub fn validate_locations(links: &[Link], root: &Path, point: &Path) -> Result<()> {
    validate_edit(links, root, point, None)
}

pub fn validate_edit(
    links: &[Link],
    root: &Path,
    point: &Path,
    mounted: Option<&Mounts>,
) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let mut used: Vec<PathBuf> = vec![];
    for l in links {
        if !l.mount() && !l.sync() {
            continue;
        }
        let dir = l.destination(point);
        if !dir.is_absolute()
            || dir.file_name().is_none()
            || dir == point
            || point.starts_with(&dir)
            || overlaps(&dir, root)
            || dir
                .components()
                .any(|c| c.as_os_str() == ".pinedock-history")
            || dir.to_str().is_none_or(|s| s.chars().any(char::is_control))
            || used.iter().any(|x| overlaps(&dir, x))
        {
            return Err(tr("本地位置重复或重叠，请选择独立目录。").into());
        }
        if l.mount() && mounted.is_some_and(|m| m.at(&dir)) {
            used.push(dir);
            continue;
        }
        if dir.is_symlink() || location(&dir)? != dir {
            return Err(tr("请选择已存在的本机绝对路径，不能使用根目录或符号链接。").into());
        }
        if dir.exists() || l.local.is_some() {
            let meta = local(dir.symlink_metadata())?;
            if !meta.is_dir()
                || (l.mount()
                    && (meta.uid() != unsafe { libc::geteuid() }
                        || local(std::fs::read_dir(&dir))?.next().is_some()))
            {
                return Err(tr("请选择当前用户拥有的空目录，不能使用符号链接。").into());
            }
        }
        used.push(dir);
    }
    Ok(())
}

pub fn validate_modes(
    links: &[Link],
    spaces: &[Space],
    can_write: impl Fn(&str) -> bool,
) -> Result<()> {
    validate(links, spaces)?;
    if !scoped(links)
        || spaces
            .iter()
            .any(|s| !links.iter().any(|l| l.space == s.id))
    {
        return Err(tr("请为每个空间选择工作模式。").into());
    }
    for (i, l) in links.iter().enumerate() {
        if l.writes() && !can_write(&l.space) {
            return Err(tr("当前空间不支持写入。请连接可写的 Drive 空间。").into());
        }
        if (l.sync() || l.lazy())
            && links[..i].iter().any(|a| {
                (a.sync() || a.lazy())
                    && a.space == l.space
                    && overlaps(Path::new(&a.path), Path::new(&l.path))
            })
        {
            return Err(tr("双向同步的远端目录不能重叠。").into());
        }
    }
    Ok(())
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
        if link.mode.is_some() != scoped(links)
            || (link.automatic && !link.sync())
            || (link.local.is_some() && !link.mount() && !link.sync())
        {
            return Err(tr("挂载目录设置无效。").into());
        }
        if !component(&link.name)
            || (link.local.is_none()
                && !matches!(link.mode, Some(Mode::Browse | Mode::Upload))
                && !names.insert(link.name.to_lowercase()))
        {
            return Err(tr("本地目录名无效或重复。请使用不含斜杠的独立目录名。").into());
        }
        if !spaces.iter().any(|s| s.id == link.space) {
            return Err(tr("找不到此空间。").into());
        }
        check_path(&link.path)?;
        if link.path.chars().any(char::is_control)
            || link.path.split('/').any(|s| s.len() > 255)
            || (link.mode.is_none() && !targets.insert((&link.space, &link.path)))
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
    if let Some(settings) = previous.filter(|s| !scoped(&s.links)) {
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
                    !scoped(&p.links)
                        && !p.links.is_empty()
                        && p.spaces.iter().any(|old| old.id == space.id)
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
            mode: None,
            local: None,
            automatic: false,
        });
    }
    result
}

pub struct Library(BTreeMap<String, (Shared, String)>);
impl Library {
    pub fn create(shared: &Shared, links: &[Link], spaces: &[Space]) -> Result<Self> {
        validate(links, spaces)?;
        if scoped(links) {
            return Err(tr("挂载目录设置无效。").into());
        }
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

struct Subtree {
    source: Shared,
    prefix: String,
    editor: Option<Editor>,
}
impl Subtree {
    fn create(shared: &Shared, link: &Link) -> Result<Arc<Self>> {
        let source = shared.bind(&link.space);
        source.ensure_index(&link.path, false)?;
        let editor = link.lazy().then(|| Editor::new(shared, link)).transpose()?;
        Ok(Arc::new(Self {
            source,
            prefix: link.path.clone(),
            editor,
        }))
    }
    fn resolve(&self, path: &str) -> std::result::Result<String, i32> {
        check_path(path).map_err(|_| libc::EINVAL)?;
        if path == "/" {
            Ok(self.prefix.clone())
        } else {
            Ok(format!("{}{}", self.prefix.trim_end_matches('/'), path))
        }
    }
}
impl mount::Source for Subtree {
    fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
    }
    fn list(&self, path: &str) -> std::result::Result<Vec<Value>, i32> {
        if let Some(editor) = &self.editor
            && let Some(rows) = editor.trash_list(path)?
        {
            return Ok(rows);
        }
        let mut rows = self.source.list(&self.resolve(path)?)?;
        if let Some(editor) = &self.editor {
            editor.include_pending(path, &mut rows)?;
        }
        Ok(rows)
    }
    fn open(&self, path: &str) -> std::result::Result<File, i32> {
        if path == "/" {
            return Err(EISDIR);
        }
        if let Some(editor) = &self.editor {
            return editor.open_reader(path, &self.resolve(path)?);
        }
        self.source.open(&self.resolve(path)?)
    }
}

#[derive(Default)]
pub struct Mounts(Vec<(PathBuf, Mount)>);
impl Mounts {
    pub fn item_change(&self, folder: &Path, kw: &Value) -> Result<()> {
        self.0
            .iter()
            .find(|(p, m)| p == folder && m.running())
            .ok_or(tr("本地目录不可用。"))?
            .1
            .item_change(kw)
    }

    pub fn paths(&self) -> Vec<crate::service::MountedFolder> {
        self.0
            .iter()
            .filter(|(_, mount)| mount.running())
            .map(|(p, mount)| crate::service::MountedFolder {
                path: p.clone(),
                writable: mount.writable(),
            })
            .collect()
    }
    pub fn running(&self) -> bool {
        self.0.iter().any(|(_, m)| m.running())
    }
    pub fn at(&self, path: &Path) -> bool {
        self.0.iter().any(|(p, m)| p == path && m.running())
    }
    pub fn reason(&self) -> String {
        if self.running() {
            String::new()
        } else {
            Mount::new().reason()
        }
    }
    pub fn stop_at(&mut self, path: &Path) -> Result<()> {
        let Some(i) = self.0.iter().position(|(p, _)| p == path) else {
            return Err(tr("本地目录不可用。").into());
        };
        self.0[i].1.stop()?;
        self.0.remove(i);
        Ok(())
    }
    pub fn start_at(
        &mut self,
        link: &Link,
        point: &Path,
        root: &Path,
        shared: &Shared,
    ) -> Result<()> {
        let dir = link.destination(point);
        if self.at(&dir) {
            return Err(tr("请先卸载当前目录。").into());
        }
        validate_locations(std::slice::from_ref(link), root, point)?;
        let mut session = Mount::new();
        session.start(&dir, Subtree::create(shared, link)?)?;
        self.0.retain(|(_, m)| m.running());
        self.0.push((dir, session));
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        Mount::seal_all(self.0.iter().map(|(_, mount)| mount))?;
        let mut error = None;
        for (_, m) in self.0.iter_mut().rev() {
            if let Err(e) = m.stop_sealed() {
                error = Some(e);
            }
        }
        self.0.retain(|(_, m)| m.running());
        error.map_or(Ok(()), Err)
    }
    pub fn start(
        &mut self,
        point: &Path,
        root: &Path,
        shared: &Arc<Shared>,
        settings: Option<&Settings>,
    ) -> Result<()> {
        if self.running() {
            return Err(tr("请先卸载当前目录。").into());
        }
        self.stop()?;
        let mut sources: Vec<(PathBuf, Arc<dyn mount::Source>)> = vec![];
        if let Some(s) = settings.filter(|s| !s.links.is_empty()) {
            if scoped(&s.links) {
                validate_locations(&s.links, root, point)?;
                for l in s.links.iter().filter(|l| l.mount()) {
                    sources.push((l.destination(point), Subtree::create(shared, l)?));
                }
                if sources.is_empty() {
                    return Err(tr("没有按需挂载的文件夹。").into());
                }
            } else {
                sources.push((
                    point.into(),
                    Arc::new(Library::create(shared, &s.links, &s.spaces)?),
                ));
            }
        } else {
            shared.ensure_index("/", false)?;
            sources.push((point.into(), shared.clone()));
        }
        for (path, source) in sources {
            let mut session = Mount::new();
            if let Err(error) = session.start(&path, source) {
                self.stop()?;
                return Err(error);
            }
            self.0.push((path, session));
        }
        Ok(())
    }
}
