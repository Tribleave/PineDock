#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Replace a verified per-user installation and resume a running service."""
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess as sp
import sys
import time

ZH = os.getenv("LC_ALL", "") or os.getenv("LC_MESSAGES", "") or os.getenv("LANG", "")
HOME = Path.home()
LIB = HOME / ".local/lib"
APP = LIB / "pinedock"
LAUNCH = HOME / ".local/bin/pinedock"
DATA = Path(os.environ.get("XDG_DATA_HOME") or HOME / ".local/share")
ROOT = DATA / "pinedock-v2"
SERVICE = ROOT / "service.sock"
FILES = ".pinedock-files"


def msg(zh, en):
    return zh if ZH.lower().startswith("zh") else en


def require(test, zh, en):
    if not test:
        raise RuntimeError(msg(zh, en))


def managed(test):
    require(test, "安装文件或入口有改动，保留现有版本。", "Installation or launcher changed. Kept the current version.")


def private(path):
    return not path.is_symlink() and path.stat().st_uid == os.getuid()


def version_key(version):
    match = re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(dev|rc)\.([1-9]\d*))?", version)
    managed(match)
    major, minor, patch, channel, number = match.groups()
    return (int(major), int(minor), int(patch), {"dev": 0, "rc": 1, None: 2}[channel], int(number or 0))


def verify(app):
    manifest = app / FILES
    managed(private(app) and app.is_dir() and private(manifest) and manifest.is_file())
    sign, dest, *rows = manifest.read_bytes().split(b"\0")
    managed(sign == b"PineDock-0.9" and dest == os.fsencode(DATA) and rows.pop() == b"")
    expected = {}
    for row in rows:
        managed(row[64:68] == b"  ./" and re.fullmatch(rb"[0-9a-f]{64}", row[:64]))
        name = os.fsdecode(row[68:])
        managed(name and name not in expected and name != FILES)
        expected[name] = row[:64].decode()
    # Walk the actual tree. Never read a path supplied only by the manifest.
    for path in app.rglob("*"):
        managed(private(path))
        if path.is_dir() or path == manifest:
            continue
        managed(path.is_file())
        digest = expected.pop(str(path.relative_to(app)), None)
        managed(digest and digest == hashlib.sha256(path.read_bytes()).hexdigest())
    managed(not expected)
    versions = {sp.check_output([app / file, "--version"], timeout=10, text=True).strip()
                for file in ("pinedock-linux", "bin/pinedock-tui", "bin/pinedock-desktop")}
    managed(len(versions) == 1)
    label = versions.pop()
    managed(label.startswith("PineDock "))
    version = label[len("PineDock "):]
    version_key(version)
    return version


def links():
    for link, target in (
        (LAUNCH, "pinedock-linux"),
        (DATA / "applications/pinedock.desktop", "pinedock.desktop"),
        (DATA / "icons/hicolor/scalable/apps/pinedock.svg", "assets/pinedock.svg"),
    ):
        managed(link.is_symlink() and Path(os.readlink(link)) == APP / target)


def status():
    return json.loads(sp.check_output([LAUNCH, "--status"], timeout=12))


def wait_for(test, seconds=18):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        result = test()
        if result:
            return result
        time.sleep(0.15)
    raise RuntimeError(msg("后台服务未完成切换，请检查运行状态。", "Service transition timed out. Check PineDock status."))


def owner():
    # Preserve an existing systemd user service, without touching other units.
    with socket.socket(socket.AF_UNIX) as s:
        fd = os.open(ROOT, os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            s.connect(f"/proc/self/fd/{fd}/service.sock")
            pid, uid, _ = struct.unpack("3i", s.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            managed(uid == os.getuid() and pid > 0)
            managed((Path("/proc") / str(pid) / "exe").samefile(APP / "bin/pinedock-tui"))
        finally:
            os.close(fd)
    if not shutil.which("systemctl") or not os.getenv("XDG_RUNTIME_DIR"):
        return None
    for unit in ("pinedock.service", "pinedock-session.service"):
        proc = sp.run(["systemctl", "--user", "show", unit, "-p", "MainPID", "--value"],
                      capture_output=True, text=True, timeout=5)
        if proc.returncode == 0 and proc.stdout.strip() == str(pid):
            return unit
    return None


def stopped():
    return not SERVICE.exists()


def idle(state):
    require(not state.get("tasks") and not state.get("pendingEdits") and not state.get("restoring")
            and state.get("upgradeReady", True),
            "登录、任务或待提交修改尚未完成，已暂停升级。",
            "Update paused. Complete sign-in and resolve pending tasks and edits first.")
    draft = ROOT / "pending"
    managed(not draft.is_symlink())
    require(not draft.exists() or not any(draft.iterdir()),
            "存在待提交的本地修改，已暂停升级。", "Resolve local drafts before updating.")
    points = {e["local"] for e in state["locations"] if e["mounted"]} if state["perFolder"] else {state["mountpoint"]}
    if state["mounted"]:
        require(points and shutil.which("fuser"), "检查挂载占用需要 fuser，请安装 psmisc 或先卸载挂载目录。",
                "Install psmisc for fuser or unmount your folders first.")
        for point in points:
            managed(os.path.isabs(point) and os.path.ismount(point))
            proc = sp.run(["fuser", "-mM", point], capture_output=True, timeout=8)
            require(proc.returncode == 1 and not proc.stdout and not proc.stderr,
                    "请先关闭正在使用挂载目录的程序。", "Close programs using the mounts first.")


def stop(state):
    idle(state)
    cmd = [LAUNCH]
    if state["attached"]:
        cmd.append("--gui")
    if "upgradeReady" in state:
        cmd.append("--quit-for-upgrade")
    else:
        cmd.append("--quit" if state["attached"] else "--stop-daemon")
    sp.run(cmd, check=True, timeout=50)
    wait_for(stopped, 25)


def launch(unit, args, window=False):
    if unit:
        if unit == "pinedock.service" and not window:
            # Disabling login startup leaves the current service running,
            # but its unit file can already be gone. In that case resume in
            # a transient unit for this login without re-enabling autostart.
            load = sp.run(["systemctl", "--user", "show", unit, "-p", "LoadState", "--value"],
                          text=True, capture_output=True, timeout=5)
            if load.stdout.strip() != "not-found":
                sp.run(["systemctl", "--user", "start", unit], check=True, timeout=30)
                return
        name = "pinedock-window.service" if window else "pinedock-session.service"
        command = ["systemd-run", "--user", "--quiet", "--collect", "--unit="+name,
                   "--property=UMask=0077", "--working-directory="+str(HOME), LAUNCH, *args]
        # A transient unit can outlive the socket by a few milliseconds.
        for _ in range(25):
            if sp.run(command, capture_output=True, timeout=8).returncode == 0:
                return
            time.sleep(0.2)
        raise RuntimeError(msg("无法重启用户服务。", "Could not restart the user service."))
    return sp.Popen([LAUNCH, *args], start_new_session=True, cwd=HOME,
                    stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL)


def exchange(tree):
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    rename.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
    rename.restype = ctypes.c_int
    if rename(-100, os.fsencode(APP), -100, os.fsencode(tree), 2) != 0:  # RENAME_EXCHANGE
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err))


def restart(state, unit):
    child = launch(unit, ["--daemon", "--mountpoint", state["mountpoint"]])
    def started():
        if child and child.poll() is not None:
            raise RuntimeError(msg("后台启动失败。", "Service startup failed."))
        return SERVICE.is_socket()
    wait_for(started)
    after = wait_for(lambda: None if (s := status()).get("restoring") else s, 65)
    if state["attached"]:
        args = ["--gui"]
        if state["online"] and not after["online"]:
            args.append("--login")
        launch(unit, args, window=True)
        wait_for(lambda: status()["attached"])
    if state["online"] and not after["online"]:
        print(msg("请重新登录 PineDock。", "Sign in to PineDock again."))
    elif after["online"]:
        active = lambda s: {x["local"] for x in s["locations"] if x["mounted"]}
        if active(state) != active(after) or after["mounted"] != state["mounted"]:
            print(msg("已登录，请检查挂载目录。", "Signed in. Check your mounted folders."))
        else:
            print(msg("已恢复登录和挂载状态。", "Session and mount state restored."))


def update(tree):
    managed(os.getuid() != 0 and tree.name == "app" and tree.parent.parent == LIB
            and tree.parent.name.startswith(".pinedock-install-") and private(tree.parent))
    links()
    old, new = verify(APP), verify(tree)
    require(version_key(new) >= version_key(old) >= version_key("0.9.0"), "不支持该版本的原地升级。", "This version cannot be updated in place.")
    require(hasattr(ctypes.CDLL(None), "renameat2"),
            "该系统不支持原子切换。", "Atomic installation exchange is unavailable on this system.")
    managed(not ROOT.is_symlink() and not SERVICE.is_symlink())
    state = status() if SERVICE.is_socket() else None
    unit = owner() if state else None
    if state:
        managed(state["version"] == old)
        require(version_key(old) >= version_key("0.9.2"),
                "请先退出旧版 PineDock 再升级。", "Quit the older PineDock service before upgrading.")
        if state["mounted"]:
            managed((tree/"bin/pinedock-fuse3.so").is_file() or (tree/"bin/pinedock-fuse.so").is_file())
        stop(state)

    # Keep the previous tree by the new one. Do not uninstall, move or
    # recursively remove the data directory, even after an interrupted update.
    backup = tree.parent
    switched = False
    try:
        ROOT.mkdir(mode=0o700, exist_ok=True, parents=True)
        managed(private(ROOT))
        fd = os.open(ROOT/"cache.lock", os.O_NOFOLLOW | os.O_CREAT | os.O_RDWR, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            managed(stopped())
            prefs = ROOT/"preferences.json"
            if prefs.exists():
                managed(private(prefs) and prefs.is_file())
                shutil.copyfile(prefs, backup/"preferences.json")
            links()
            managed(verify(APP) == old and verify(tree) == new)
            exchange(tree)
            switched = True
            managed(verify(APP) == new)
        finally:
            os.close(fd)
        if state:
            restart(state, unit)
    except Exception:
        if state and not stopped():
            print(msg("后台仍在运行，保留现场。", "The service is running. Kept both versions."), file=sys.stderr)
        elif stopped():
            if switched:
                exchange(tree)
            if state:
                restart(state, unit)
        raise
    print(msg("已升级 PineDock，上一版本保留在 ", "PineDock updated. Previous version retained at ") + str(backup))


if __name__ == "__main__":
    try:
        update(Path(sys.argv[1]))
    except Exception as exc:
        print(msg("升级未完成。", "Update did not complete. "), str(exc), file=sys.stderr)
        sys.exit(1)
