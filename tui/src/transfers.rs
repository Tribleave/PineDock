// SPDX-License-Identifier: MIT
//! Rendering helpers for terminal transfer plans. The core owns the plan and
//! rechecks the filesystem at execution time. Never send displayed paths back.
use crate::model::{bytes, clean, num, rows, text, yes};
use serde_json::Value;
use std::fmt::Write;
use std::path::Path;

pub fn absolute(value: &str) -> Result<String, String> {
    let path = if let Some(name) = value.strip_prefix("~/") {
        let home = std::env::var("HOME").map_err(|_| "无法获取主目录。")?;
        format!("{home}/{name}")
    } else {
        value.to_owned()
    };
    if !Path::new(&path).is_absolute() || path.contains('\0') {
        return Err("请输入本地绝对路径，可使用 ~/ 表示主目录。".into());
    }
    Ok(path)
}

pub fn plan(v: &Value, sync: bool, state: &Value) -> String {
    let space = rows(&state["spaces"])
        .iter()
        .find(|s| s["id"] == state["space"])
        .map(|s| text(&s["name"]))
        .unwrap_or_default();
    let mut body = format!(
        "空间    {}  {}\n本机    {}\nDrive   {}\n\n上传 {}    下载 {}    冲突 {}    不变 {}\n",
        clean(text(&state["profile"])),
        clean(space),
        clean(text(&v["local"])),
        clean(text(&v["path"])),
        num(&v["upload"]),
        num(&v["download"]),
        num(&v["conflicts"]),
        num(&v["unchanged"])
    );
    if sync {
        body.push_str("数量包含新建目录。\n\n本机新增文件及单边修改会上传，云端新增文件及单边修改会写入本机。\n首次同名但内容不同、两端同时修改的文件会跳过。不传播删除。\n跳过以点开头的隐藏项目。替换前的旧版保存在本机同步目录的 .pinedock-history 中。\n");
    } else {
        body.push_str("\n只上传本次选定的文件。云端已有同名项目时跳过，不覆盖。\n");
    }
    let items = rows(&v["items"]);
    let total = num(&v["upload"])
        .saturating_add(num(&v["download"]))
        .saturating_add(num(&v["conflicts"]));
    if total == 0 {
        body.push_str("\n没有需要传输的项目。");
    } else {
        let _ = writeln!(
            body,
            "\n变更与冲突    显示 {} / {total}",
            items.len().min(100)
        );
        // Surface conflicts even if the preview contains many successful changes.
        for conflict in [true, false] {
            for item in items
                .iter()
                .take(100)
                .filter(|v| (v["action"] == "conflict") == conflict)
            {
                let label = match text(&item["action"]) {
                    "upload" => "上传",
                    "download" => "下载",
                    "mkdir_local" => "本机新建目录",
                    "mkdir_remote" => "云端新建目录",
                    "conflict" => "冲突，跳过",
                    _ => "其他",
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
    format!(
        "已上传 {}  已下载 {}  冲突 {}{}",
        num(&v["uploaded"]),
        num(&v["downloaded"]),
        num(&v["conflicts"]),
        if v["auto"] == true {
            "  ·  已开启自动同步"
        } else {
            ""
        }
    )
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
                "同步冲突"
            } else {
                "任务已停止"
            };
            return Some((
                format!("{reason}  ·  t 查看详情  {}", clean(text(&task["path"]))),
                true,
            ));
        }
        if num(&task["uploaded"]) > 0 || num(&task["downloaded"]) > 0 {
            last = Some((format!("{}  ·  t 查看任务", summary(task)), false));
        }
    }
    last
}

pub fn task_body(task: &Value) -> String {
    let mode = if yes(&task["active"]) {
        format!(
            "{}  ·  {}",
            if yes(&task["watching"]) {
                "本机监听"
            } else {
                "本机扫描"
            },
            if yes(&task["incremental"]) {
                "NAS 增量"
            } else {
                "NAS 扫描"
            }
        )
    } else {
        "已停止".into()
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
        .unwrap_or_else(|| "尚未检查".into());
    let mut body = format!(
        "Drive   {}\n本机    {}\n\n{}\n上次检查  {}\n{}",
        clean(text(&task["path"])),
        clean(text(&task["local"])),
        mode,
        last,
        summary(task)
    );
    let error = text(&task["error"]);
    if !error.is_empty() {
        let _ = write!(body, "\n\n异常    {}", clean(error));
    }
    let issues = rows(&task["issues"]);
    if !issues.is_empty() {
        body.push_str("\n\n需要检查的项目");
        for issue in issues {
            let _ = write!(body, "\n{}", clean(text(issue)));
        }
        if num(&task["conflicts"]) > issues.len() as u64 {
            let _ = write!(body, "\n仅列出前 {} 项", issues.len());
        }
    }
    body
}

pub fn activity(state: &Value) -> String {
    let mut details = String::new();
    let tasks = rows(&state["tasks"]);
    if !tasks.is_empty() {
        let mode = if yes(&state["background"]) {
            "后台运行，退出终端后继续"
        } else {
            "前台运行，退出终端后停止"
        };
        let _ = writeln!(
            details,
            "\n同步任务  {}   ·  {mode}\nt 管理任务   Shift+Y 停止全部",
            tasks.len()
        );
        for task in tasks {
            let _ = writeln!(details, "\n{}", task_body(task));
        }
    }
    let untracked = num(&state["stats"]["untracked"]);
    if untracked > 0 {
        let _ = writeln!(details, "已保留未登记数据 {}", bytes(untracked));
    }
    details
}
