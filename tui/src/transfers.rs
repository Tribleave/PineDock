// SPDX-License-Identifier: MIT
//! Rendering helpers for terminal transfer plans. The core owns the plan and
//! rechecks the filesystem at execution time. Never send displayed paths back.
use crate::model::{bytes, clean, num, rows, text, yes};
use pinedock_core::i18n::tr;
use pinedock_core::trf;
use serde_json::Value;
use std::fmt::Write;
use std::path::Path;

pub fn absolute(value: &str) -> Result<String, String> {
    let path = if let Some(name) = value.strip_prefix("~/") {
        let home = std::env::var("HOME").map_err(|_| tr("无法获取主目录。"))?;
        format!("{home}/{name}")
    } else {
        value.to_owned()
    };
    if !Path::new(&path).is_absolute() || path.contains('\0') {
        return Err(tr("请输入本地绝对路径，可使用 ~/ 表示主目录。").into());
    }
    Ok(path)
}

pub struct MoveChoice {
    pub label: String,
    pub selected: bool,
    pub count: u64,
    pub recycle_remote: bool,
}

fn move_label(v: &Value) -> Option<String> {
    let action = match text(&v["action"]) {
        "rename_local" => tr("本机改名或移动"),
        "rename_remote" => tr("NAS 改名或移动"),
        "recycle_local" => tr("回收本机原件"),
        "recycle_remote" => tr("回收 NAS 原件"),
        _ => return None,
    };
    let (from, to) = (text(&v["path"]), text(&v["to"]));
    if from.is_empty() || to.is_empty() || num(&v["count"]) == 0 || !v["directory"].is_boolean() {
        return None;
    }
    Some(trf!(
        "{action} · {} 项\n  {}  →  {}",
        num(&v["count"]),
        clean(from),
        clean(to),
        action = action
    ))
}

pub fn choices(v: &Value) -> Option<Vec<MoveChoice>> {
    if v.get("reviews").is_none() {
        return Some(Vec::new());
    }
    let list = v["reviews"].as_array()?;
    if list.len() > 100 || list.len() as u64 > num(&v["conflicts"]) {
        return None;
    }
    list.iter()
        .map(|entry| {
            Some(MoveChoice {
                label: move_label(entry)?,
                selected: false,
                count: num(&entry["count"]),
                recycle_remote: entry["action"] == "recycle_remote",
            })
        })
        .collect()
}

pub fn moved(v: &Value) -> String {
    rows(&v["moved"])
        .iter()
        .filter_map(move_label)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn plan(v: &Value, sync: bool, state: &Value) -> String {
    let space = rows(&state["spaces"])
        .iter()
        .find(|s| s["id"] == state["space"])
        .map(|s| text(&s["name"]))
        .unwrap_or_default();
    let mut body = trf!(
        "空间    {}  {}\n本机    {}\nDrive   {}\n\n上传 {}    下载 {}    冲突 {}    不变 {}\n",
        clean(text(&state["profile"])),
        clean(v["spaceName"].as_str().unwrap_or(space)),
        clean(text(&v["local"])),
        clean(text(&v["path"])),
        num(&v["upload"]),
        num(&v["download"]),
        num(&v["conflicts"]),
        num(&v["unchanged"])
    );
    if sync {
        body.push_str(tr("数量包含新建目录。\n\n本机新增文件及单边修改会上传，云端新增文件及单边修改会写入本机。\n两端都修改时跳过。默认不传播删除，只有本次勾选的项目会改名或回收。\n跳过以点开头的隐藏项目。替换前的旧版保存在本机同步目录的 .pinedock-history 中。\n"));
    } else {
        body.push_str(tr(
            "\n只上传本次选定的文件。云端已有同名项目时跳过，不覆盖。\n",
        ));
    }
    let reviews = rows(&v["reviews"]);
    if !reviews.is_empty() {
        let _ = writeln!(
            body,
            "{}",
            trf!(
                "\n改名与回收    可核对 {} / {} 组",
                reviews.len(),
                num(&v["reviewCount"])
            )
        );
        body.push_str(tr(
            "回收会将原件改为同目录下的隐藏名称，NAS 原件另有本机备份。\n",
        ));
    }
    let items = rows(&v["items"]);
    let total = num(&v["upload"])
        .saturating_add(num(&v["download"]))
        .saturating_add(num(&v["conflicts"]));
    if total == 0 {
        body.push_str(tr("\n没有需要传输的项目。"));
    } else {
        let _ = writeln!(
            body,
            "{}",
            trf!(
                "\n变更与冲突    显示 {} / {total}",
                items.len().min(100),
                total = total
            )
        );
        // Surface conflicts even if the preview contains many successful changes.
        for conflict in [true, false] {
            for item in items
                .iter()
                .take(100)
                .filter(|v| (v["action"] == "conflict") == conflict)
            {
                if let Some(i) = reviews.iter().position(|r| r["path"] == item["path"]) {
                    let _ = writeln!(
                        body,
                        "{}",
                        trf!("核对 #{}  {}", i + 1, clean(text(&item["path"])))
                    );
                    continue;
                }
                let label = match text(&item["action"]) {
                    "upload" => tr("上传"),
                    "download" => tr("下载"),
                    "mkdir_local" => tr("本机新建目录"),
                    "mkdir_remote" => tr("云端新建目录"),
                    "conflict" => tr("冲突，跳过"),
                    _ => tr("其他"),
                };
                let _ = write!(body, "{label}  {}", clean(text(&item["path"])));
                let reason = text(&item["reason"]);
                if !reason.is_empty() {
                    let _ = write!(body, "    {}", clean(reason));
                }
                body.push('\n');
            }
        }
    }
    body
}

pub fn summary(v: &Value) -> String {
    let mut summary = trf!(
        "已上传 {}  已下载 {}  冲突 {}{}",
        num(&v["uploaded"]),
        num(&v["downloaded"]),
        num(&v["conflicts"]),
        if v["auto"] == true {
            tr("  ·  已开启自动同步")
        } else {
            ""
        }
    );
    let moved = v["moved"]
        .as_u64()
        .unwrap_or_else(|| rows(&v["moved"]).len() as u64);
    if moved > 0 {
        let _ = write!(summary, "{}", trf!("  移动 {moved}", moved = moved));
    }
    if num(&v["savedBytes"]) > 0 {
        let _ = write!(
            summary,
            "{}",
            trf!("  差量节省 {}", bytes(num(&v["savedBytes"])))
        );
    }
    summary
}

pub fn changes(previous: &Value, current: &Value) -> Option<(String, bool)> {
    let changed = rows(&current["tasks"]).iter().filter(|t| {
        !rows(&previous["tasks"]).iter().any(|old| {
            old["id"] == t["id"] && old["revision"] == t["revision"] && old["error"] == t["error"]
        })
    });
    let mut last = None;
    for task in changed {
        let error = text(&task["error"]);
        let old = rows(&previous["tasks"])
            .iter()
            .find(|t| t["id"] == task["id"]);
        if !error.is_empty()
            || num(&task["conflicts"]) > 0
                && old.is_none_or(|t| {
                    t["conflicts"] != task["conflicts"] || t["issues"] != task["issues"]
                })
        {
            let reason = if error.is_empty() {
                tr("同步冲突")
            } else {
                tr("任务已停止")
            };
            return Some((
                trf!(
                    "{reason}  ·  t 查看详情  {}",
                    clean(text(&task["path"])),
                    reason = reason
                ),
                true,
            ));
        }
        if num(&task["uploaded"]) > 0 || num(&task["downloaded"]) > 0 || num(&task["moved"]) > 0 {
            last = Some((trf!("{}  ·  t 查看任务", summary(task)), false));
        }
    }
    last
}

pub fn task_body(task: &Value) -> String {
    let mode = if yes(&task["active"]) {
        format!(
            "{}  ·  {}",
            if yes(&task["watching"]) {
                tr("本机监听")
            } else {
                tr("本机扫描")
            },
            if yes(&task["incremental"]) {
                tr("NAS 增量")
            } else {
                tr("NAS 扫描")
            }
        )
    } else {
        tr("已停止").into()
    };
    let last = task["last"]
        .as_i64()
        .filter(|t| *t > 0)
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| tr("尚未检查").into());
    let mut body = trf!(
        "Drive   {}  {}\n本机    {}\n\n{}\n上次检查  {}\n{}",
        clean(text(&task["spaceName"])),
        clean(text(&task["path"])),
        clean(text(&task["local"])),
        mode,
        last,
        summary(task)
    );
    let error = text(&task["error"]);
    if !error.is_empty() {
        let _ = write!(body, "{}", trf!("\n\n异常    {}", clean(error)));
    }
    let issues = rows(&task["issues"]);
    if !issues.is_empty() {
        body.push_str(tr("\n\n需要检查的项目"));
        for issue in issues {
            let _ = write!(body, "\n{}", clean(text(issue)));
        }
        if num(&task["conflicts"]) > issues.len() as u64 {
            let _ = write!(body, "{}", trf!("\n仅列出前 {} 项", issues.len()));
        }
    }
    body
}

pub fn activity(state: &Value) -> String {
    let mut details = String::new();
    let tasks = rows(&state["tasks"]);
    if !tasks.is_empty() {
        let mode = if yes(&state["background"]) {
            tr("后台运行，退出终端后继续")
        } else {
            tr("前台运行，退出终端后停止")
        };
        let _ = writeln!(
            details,
            "{}",
            trf!(
                "\n同步任务  {}   ·  {mode}\nt 管理任务   Shift+Y 停止全部",
                tasks.len(),
                mode = mode
            )
        );
        for task in tasks {
            let _ = writeln!(details, "\n{}", task_body(task));
        }
    }
    let untracked = num(&state["stats"]["untracked"]);
    if untracked > 0 {
        let _ = writeln!(details, "{}", trf!("已保留未登记数据 {}", bytes(untracked)));
    }
    details
}
