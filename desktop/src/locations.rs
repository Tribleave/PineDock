// SPDX-License-Identifier: MIT
//! The UI identifies an existing mapping. Only the service supplies paths.
use super::{Command, Path, PathBuf, Response, Stdio, Value, env, json, tr};

fn target(state: &Value, args: &Value) -> Result<PathBuf, String> {
    let unavailable = tr("本地目录不可用。");
    let path = if let Some(area) = args["area"].as_str() {
        let key = match area {
            "pending" => "recoveryFolder",
            "history" => "historyFolder",
            _ => return Err(unavailable.into()),
        };
        PathBuf::from(state[key].as_str().ok_or(unavailable)?)
    } else if let Some(id) = args["task"].as_str() {
        let task = state["tasks"]
            .as_array()
            .and_then(|tasks| tasks.iter().find(|task| task["id"] == id))
            .ok_or(unavailable)?;
        PathBuf::from(task["local"].as_str().ok_or(unavailable)?)
    } else if state["perFolder"] == true {
        let id = args["folder"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(unavailable)?;
        let location = &state["locations"][id];
        if location["mounted"] != true && state["links"][id]["mode"] != "sync" {
            return Err(unavailable.into());
        }
        PathBuf::from(location["local"].as_str().ok_or(unavailable)?)
    } else {
        if state["mounted"] != true {
            return Err(unavailable.into());
        }
        let root = PathBuf::from(state["mountpoint"].as_str().ok_or(unavailable)?);
        if let Some(name) = args.get("name") {
            let name = name.as_str().ok_or(unavailable)?;
            if name.is_empty()
                || name.starts_with('.')
                || name.contains('/')
                || !state["links"]
                    .as_array()
                    .is_some_and(|links| links.iter().any(|link| link["name"] == name))
            {
                return Err(unavailable.into());
            }
            root.join(name)
        } else {
            root
        }
    };
    if !path.is_absolute() || path.parent().is_none() {
        return Err(unavailable.into());
    }
    let Some(remote) = args.get("remote") else {
        return Ok(path);
    };
    if !args["task"].is_null()
        || !args["area"].is_null()
        || !args["name"].is_null()
        || state["perFolder"] != true
    {
        return Err(unavailable.into());
    }
    let id = args["folder"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(unavailable)?;
    let link = &state["links"][id];
    let base = link["path"].as_str().ok_or(unavailable)?;
    let remote = remote.as_str().ok_or(unavailable)?;
    if args["space"].as_str().is_none()
        || args["space"] != link["space"]
        || args["space"] != state["space"]
        || !base.starts_with('/')
        || !remote.starts_with('/')
        || remote.chars().any(char::is_control)
        || (remote != "/" && remote[1..].split('/').any(|s| matches!(s, "" | "." | "..")))
    {
        return Err(unavailable.into());
    }
    let suffix = Path::new(remote)
        .strip_prefix(base)
        .map_err(|_| unavailable)?;
    Ok(path.join(suffix))
}

fn spawn(mut command: Command) -> bool {
    let Ok(mut child) = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    true
}

fn terminal(exe: &str, path: &Path) -> Command {
    let mut command = Command::new(exe);
    command.current_dir(path);
    // Some single-instance terminals delegate to a running process.
    match Path::new(exe).file_name().and_then(|v| v.to_str()) {
        Some("kitty") => {
            command.arg("--directory").arg(path);
        }
        Some("konsole") => {
            command.arg("--workdir").arg(path);
        }
        Some("gnome-terminal" | "xfce4-terminal" | "alacritty" | "foot" | "footclient") => {
            command.arg("--working-directory").arg(path);
        }
        Some("wezterm") => {
            command.args(["start", "--cwd"]).arg(path);
        }
        _ => {}
    }
    command
}

pub(super) fn open(state: &Value, args: &Value) -> Response {
    let path = target(state, args)?;
    if !path.is_dir() || path.canonicalize().ok().as_deref() != Some(&path) {
        return Err(tr("本地目录不可用。").into());
    }
    match args["app"].as_str() {
        Some("files") => {
            for (exe, flags) in [("xdg-open", &[][..]), ("gio", &["open"][..])] {
                let mut command = Command::new(exe);
                command.args(flags).arg(&path);
                if spawn(command) {
                    return Ok(json!({}));
                }
            }
            Err(tr("无法打开文件管理器。").into())
        }
        Some("terminal") => {
            let preferred = env::var("TERMINAL")
                .ok()
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace));
            for exe in preferred.as_deref().into_iter().chain([
                "xdg-terminal-exec",
                "x-terminal-emulator",
                "foot",
                "kitty",
                "konsole",
                "gnome-terminal",
                "xfce4-terminal",
                "alacritty",
                "wezterm",
                "xterm",
            ]) {
                if spawn(terminal(exe, &path)) {
                    return Ok(json!({}));
                }
            }
            Err(tr("未找到可用的终端。").into())
        }
        _ => Err(tr("不支持的操作").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opens_only_subdirectories_of_the_selected_mapping() {
        let state = json!({"perFolder":true,"space":"9","links":[{"space":"9","path":"/Team","mode":"lazy"}],
            "locations":[{"local":"/tmp/mount","mounted":true}],"historyFolder":"/tmp/history"});
        let args = |remote: &str| json!({"folder":0,"space":"9","remote":remote});
        assert_eq!(
            target(&state, &args("/Team/课程 1")).unwrap(),
            Path::new("/tmp/mount/课程 1")
        );
        assert_eq!(
            target(&state, &args("/Team")).unwrap(),
            Path::new("/tmp/mount")
        );
        for bad in [
            "/Teams",
            "/Team/../../etc",
            "/Team/./x",
            "/Team//x",
            "/Team/",
            "/Team/\n",
            "Team",
        ] {
            assert!(target(&state, &args(bad)).is_err());
        }
        for extra in [
            json!({"space":"8"}),
            json!({"area":"history"}),
            json!({"task":"t"}),
            json!({"folder":1}),
        ] {
            let mut kw = args("/Team");
            kw.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(target(&state, &kw).is_err());
        }
    }
    #[test]
    fn recovery_locations_are_selected_only_by_the_service() {
        let state = json!({"recoveryFolder":"/tmp/pending","historyFolder":"/tmp/history"});
        assert_eq!(
            target(&state, &json!({"area":"pending","path":"/tmp/wrong"})).unwrap(),
            Path::new("/tmp/pending")
        );
        assert_eq!(
            target(&state, &json!({"area":"history"})).unwrap(),
            Path::new("/tmp/history")
        );
        assert!(target(&state, &json!({"area":"../wrong"})).is_err());
        assert!(target(&Value::Null, &json!({"area":"pending"})).is_err());
    }

    #[test]
    fn service_owns_open_locations_and_argv() {
        let mut state = json!({"mounted":true,"mountpoint":"/home/mock/PineDock","links":[{"name":"笔记 $(exit)"}],
            "tasks":[{"id":"t","local":"/tmp/sync"}]});
        let path = target(&state, &json!({"name":"笔记 $(exit)","path":"/home/wrong"})).unwrap();
        assert_eq!(path, Path::new("/home/mock/PineDock/笔记 $(exit)"));
        let cmd = terminal("/usr/bin/foot", &path);
        assert_eq!(cmd.get_current_dir(), Some(path.as_path()));
        assert_eq!(cmd.get_args().len(), 2);
        assert_eq!(cmd.get_args().last(), Some(path.as_os_str()));
        for name in ["..", "bad/dir", "/tmp", "other"] {
            assert!(target(&state, &json!({"name":name})).is_err());
        }
        state["mounted"] = json!(false);
        assert!(target(&state, &json!({})).is_err());
        assert_eq!(
            target(&state, &json!({"task":"t"})).unwrap(),
            Path::new("/tmp/sync")
        );
        assert!(target(&state, &json!({"task":"fake"})).is_err());
    }
}
