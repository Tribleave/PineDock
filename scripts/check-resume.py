#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""End-to-end resume checks. Always create a private D-Bus and keyring."""
import errno
import json
import os
from pathlib import Path
import runpy
import subprocess as sp
import tempfile
import time

tests = runpy.run_path(str(Path(__file__).with_name("check-connect.py")))
TOKEN = "test-session-continuation-only"
APP = tests["APP"]


class Peer(tests["Peer"]):
    def __init__(self, directory):
        super().__init__(directory)
        self.reused = 0
        self.revoked = False
        self.moved = False
        self.restricted = False
        self.device = None
        self.replaced = False
        self.list_error = None
        self.reject = False
        self.rejected = 0
        self.unreachable_folder = None
        self.drop_listing = False

    def verify_request(self, request, addr):
        if self.reject:
            self.rejected += 1
            return False
        return True

    def serve(self, command, request):
        if request.get("action") == "list" and (request["view_id"], request["path"]) == self.unreachable_folder:
            return None
        if self.drop_listing and request.get("action") == "list":
            self.drop_listing = False
            return None
        if self.list_error and request.get("action") == "list":
            return dict(error=dict(code=self.list_error, reason="private details"))
        if command == 0x19 and request.get("session"):
            assert request["session"] == TOKEN
            self.reused += 1
            if self.revoked:
                return dict(error=dict(code=0x1001))
        reply = super().serve(command, request)
        if self.replaced and request.get("action") == "list" and request["view_id"] == 11 and request["path"] == "/":
            reply["node_list"][0].update(node_id=9802, file_id="9802")
        if command == 0x12 and reply.get("session"):
            self.device = request["agent"]["device_uuid"]
            return dict(session=TOKEN)
        if request.get("action") == "query_user_info":
            assert request["session"] == TOKEN
            assert request["agent"]["device_uuid"] == self.device
            if self.moved:
                reply["view_list"][0]["node_id"] += 200
            if self.restricted:
                reply["view_list"][0]["privilege"] = "read-only"
        return reply


def settled(call):
    tests["fx"]["wait_for"](lambda: not call("state")["restoring"], timeout=25)
    return call("state")


def check_comparison(call, peer, env, root):
    import socket
    entry, = call("list", path="/")["entries"]
    version = sp.check_output([APP, "--version"], env=env, text=True).split()[-1]
    candidate = dict(id=entry["id"], name=entry["name"], size=entry["size"],
                     checksum=peer.items[9].digest)
    def matches(files, error=False, **kw):
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(8)
            sock.connect(str(root/"service.sock"))
            args = dict(dict(space="9", scope=entry["scope"], path="/",files=files), **kw)
            return tests["fx"]["exchange"](sock, [version, {"Compare":args}],error=error)
    assert matches([candidate])["matches"] == {entry["name"]:entry["version"]}
    for change in [dict(id="other"), dict(size=0), dict(name="unknown"), dict(checksum="0"*32)]:
        assert matches([dict(candidate, **change)]) == {"matches":{}}
    for bad in [dict(path="/../"),dict(scope="other"),dict(space="11")]:
        matches([candidate], error=True, **bad)
    matches([candidate,candidate], error=True)
    assert not peer.transfers
    print("OK live comparison requires matching account, exact name, ID, length and checksum.")

    # Drive reuses some sign-in codes outside authentication. A listing
    # refusal must never turn into an OTP challenge or a cached success.
    auths = peer.auths
    try:
        peer.list_error = 0x1008
        for lang, text in [("en", "Could not read this folder."), ("zh-CN", "无法读取此文件夹")]:
            call("language", language=lang)
            assert matches([candidate], error=True) == text
            assert call("list", path="/", refresh=True, error=True) == text
            assert call("list", path="/", error=True) == text
        call("language", language="en")
        peer.list_error = 0x4001
        assert matches([candidate], error=True) == "Session expired. Sign in again."
    finally:
        peer.list_error = None
    assert matches([candidate])["matches"] == {entry["name"]:entry["version"]}
    assert call("list", path="/")["entries"][0]["version"] == entry["version"]
    assert peer.auths == auths and not peer.transfers
    print("OK refused listings and expired sessions are distinct. Recovery did not reauthenticate.")


def check():
    with tests["setup"](True, Peer) as (peer, env, _, home):
        env["DBUS_SESSION_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
        root = home / "data/pinedock-v2"
        with tests["service"](env) as call:
            peer.challenge = True
            assert call("state")["canRemember"] and not call("state")["remembered"]
            tests["authenticate"](call, peer)
            links = [dict(space="9", path="/", mode="lazy", name="Personal"),
                     dict(space="10", path="/", mode="mount", name="Studio")]
            call("choose_spaces", ids=["9", "10"], folders=links, readOnly=False, remember=True)
            state = call("state")
            assert state["remembered"] and state["online"], state.get("loginNotice")
            check_comparison(call, peer, env, root)
            call("mount")
            call("unmount", folder=1)
            assert [l["mounted"] for l in call("state")["locations"]] == [True, False]
            assert not peer.transfers and peer.auths == 1
        prefs = root / "preferences.json"
        def check_clean(state):
            for text in [json.dumps(state), prefs.read_text()]:
                assert TOKEN not in text and "123452" not in text and "password" not in text.lower()
            assert peer.auths == 1 and not peer.transfers
        with tests["service"](env) as call:
            s = settled(call)
            check_clean(s)
            assert s["online"] and s["remembered"] and s["writable"]
            assert [l["mounted"] for l in s["locations"]] == [True, False]
            call("mount", folder=1)
        print("OK one login, preserved device, exact subset of mounts, no data transfer.")
        before = peer.reused
        old = peer.identity
        peer.identity = "replacement-server"
        with tests["service"](env) as call:
            s = settled(call)
            assert not s["online"] and not s["mounted"] and s["loginNotice"]
            assert peer.reused == before
            assert s["restoreIssue"] == "identity" and s["retryIn"] is None
            call("retry_restore", error=True)
        peer.identity = old
        for problem in ["moved", "restricted", "revoked"]:
            setattr(peer, problem, True)
            try:
                with tests["service"](env) as call:
                    s = settled(call)
                    check_clean(s)
                    assert not s["online"] and not s["mounted"] and s["loginNotice"]
                    assert s["restoreIssue"] == "login" and s["retryIn"] is None
                    call("retry_restore", error=True)
            finally:
                setattr(peer, problem, False)
        print("OK changed server, remapped space, revoked grant and expired session stay offline.")
        with tests["service"](env) as call:
            s = settled(call)
            check_clean(s)
            assert s["online"] and all(l["mounted"] for l in s["locations"])
            assert not s["tasks"]
            call("remember_session", enabled=False)
            assert not call("state")["remembered"] and call("state")["online"]
        before = len(peer.commands)
        with tests["service"](env) as call:
            s = settled(call)
            check_clean(s)
            assert not s["remembered"] and not s["mounted"] and not s["online"]
            assert len(peer.commands) == before
        print("OK explicit forget leaves configuration intact and makes no request on restart.")



def reconnect():
    wait = tests["fx"]["wait_for"]
    with tests["setup"](True, Peer) as (peer, env, _, home):
        env["DBUS_SESSION_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
        with tests["service"](env) as call:
            tests["authenticate"](call, peer)
            links = [dict(space="9", path="/", mode="lazy", name="Personal"),
                     dict(space="10", path="/", mode="mount", name="Studio")]
            call("choose_spaces", ids=["9", "10"], folders=links, readOnly=False, remember=True)
            call("mount", folder=0)
        # No GUI or terminal is connected while Wi-Fi comes back.
        peer.reject = True
        root = home / "data/pinedock-v2"
        daemon = sp.Popen([APP, "--daemon"], env=env)
        def status():
            return json.loads(sp.check_output([APP, "--status"], env=env, timeout=10))
        try:
            wait((root / "service.sock").is_socket)
            wait(lambda: peer.rejected > 0 and not status()["restoring"], timeout=25)
            s = status()
            assert not s["online"] and s["remembered"] and not s["attached"]
            assert s["restoreIssue"] == "network" and 0 < s["retryIn"] <= 3
            wait(lambda: peer.rejected >= 2 and not status()["restoring"], timeout=8)
            assert 2 < status()["retryIn"] <= 6
            peer.reject = False
            wait(lambda: (home/"PineDock/Personal").is_mount(), timeout=12)
            s = status()
            assert s["online"] and not s["attached"] and s["retryIn"] is None
            assert [x["mounted"] for x in s["locations"]] == [True, False]
        finally:
            peer.reject = False
            if (root/"service.sock").is_socket():
                sp.run([APP, "--stop-daemon"], env=env, check=True, timeout=12)
            daemon.wait(timeout=12)
        with tests["service"](env) as call:
            s = settled(call)
            assert s["online"]
            # Model a half-open channel after sleep. Only a read may be retried.
            before = list(peer.views)
            peer.drop_listing = True
            assert call("list", path="/", refresh=True)["entries"]
            assert not peer.drop_listing and call("state")["online"]
            assert peer.views == before + [9], "a cached response masked a dead connection"
            call("retry_restore", error=True)
        # A locked/unavailable Secret Service must not cause a network retry loop.
        unavailable = dict(env, DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(home/"missing-bus"))
        before = peer.reused
        with tests["service"](unavailable) as call:
            s = settled(call)
            assert s["restoreIssue"] == "keyring" and s["retryIn"] is None
            assert not s["mounted"] and not s["online"] and s["remembered"]
            call("retry_restore")
            assert settled(call)["restoreIssue"] == "keyring"
            assert peer.reused == before
        for stage in ["reject", "list_team_folder", "list"]:
            peer.reject = stage == "reject"
            peer.unavailable = {stage}
            with tests["service"](env) as call:
                s = settled(call)
                assert not s["online"] and s["restoreIssue"] == "network" and s["retryIn"]
                peer.reject = False
                peer.unavailable.clear()
                call("retry_restore")
                assert settled(call)["online"]
        peer.reject = True
        with tests["service"](env) as call:
            assert settled(call)["retryIn"]
            call("offline")
            peer.reject = False
            time.sleep(2.5)
            s = call("state")
            assert not s["online"] and not s["retryIn"] and not s["mounted"]
        assert peer.auths == 1 and not peer.transfers
        print("OK network backoff, wake-up read, keyring, manual retry, offline override and exact mounts.")
    # A personal-only account can sign in when team discovery is unsupported.
    # Restoring the same selection must not make that endpoint a dependency.
    with tests["setup"](True, Peer) as (peer, env, _, home):
        env["DBUS_SESSION_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
        with tests["service"](env) as call:
            tests["authenticate"](call, peer)
            links = [dict(space="9", path="/", mode="mount", name="Personal")]
            call("choose_spaces", ids=["9"], folders=links, readOnly=True, remember=True)
            call("mount")
        peer.unavailable.add("list_team_folder")
        peer.commands.clear()
        with tests["service"](env) as call:
            s = settled(call)
            assert s["online"] and s["mounted"] and not s["retryIn"], s["restoreIssue"]
            assert "list_team_folder" not in peer.commands
            assert peer.auths == 1 and not peer.transfers
        print("OK optional discovery cannot prevent personal-only recovery.")


def subfolders():
    with tests["setup"](True, Peer) as (peer, env, _, home):
        env["DBUS_SESSION_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
        peer.with_subfolder = True
        with tests["service"](env) as call:
            tests["authenticate"](call, peer)
            links = [dict(space="9", path="/", mode="lazy", name="Personal"),
                     dict(space="11", path="/Reports", mode="mount", name="Reports")]
            call("choose_spaces", ids=["9", "11"], folders=links, readOnly=False, remember=True)
            call("mount")
        # Lose the network after login and root identity checks, while
        # opening just the second mount. No partial result should get stuck.
        peer.unreachable_folder = (11, "/Reports")
        with tests["service"](env) as call:
            s = settled(call)
            assert not s["online"] and not s["mounted"] and s["restoreIssue"] == "network"
            peer.unreachable_folder = None
            call("retry_restore")
            assert all(row["mounted"] for row in settled(call)["locations"])
        for replaced, occupied in [(True, False), (False, True), (False, False)]:
            peer.replaced = replaced
            local = home/"PineDock/Reports/keep"
            if occupied:
                local.parent.mkdir(exist_ok=True)
                local.write_text("local")
            with tests["service"](env) as call:
                state = settled(call)
                assert state["online"] and state["remembered"]
                expected = not replaced and not occupied
                assert [row["mounted"] for row in state["locations"]] == [True, expected]
                assert bool(state["loginNotice"]) != expected
            if occupied:
                assert local.read_text() == "local"
                local.unlink()
        assert not peer.transfers and peer.auths == 1
        print("OK a replaced NAS subfolder or occupied local directory suspends only its own mount.")


class RecoveryPeer(Peer):
    """Commit one new personal file, then drop the acknowledgement."""
    def __init__(self, directory):
        super().__init__(directory)
        self.nodes = {"/project.txt": self.items[9]}
        self.uploads = 0
        self.deny_download = False
        self.race = False

    def serve(self, command, request):
        action = request.get("action")
        if action == "list" and request["view_id"] == 9:
            assert request["path"] == "/"
            rows = [dict(node.node(path), parent_id="100") for path, node in self.nodes.items()]
            return dict(total_count=len(rows), node_list=rows)
        if action == "upload":
            self.uploads += 1
            tests["fx"]["Peer"].serve(self, command, request)
            return None
        if action == "download" and request["path"] == "id:103":
            if self.deny_download:
                return dict(error=dict(code=0x9003, reason="private details"))
            reply = tests["fx"]["Peer"].serve(self, command, request)
            if self.race:
                self.race = False
                self.nodes["/note.txt"].update(b"replaced!")
            return reply
        if action == "pull_event" and request["view_id"] == 9:
            return tests["fx"]["Peer"].serve(self, command, request)
        return super().serve(command, request)


def recovery():
    with tests["setup"](True, RecoveryPeer) as (peer, env, _, home):
        env["DBUS_SESSION_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
        data = home / "data/pinedock-v2"
        links = [dict(space="9", path="/", mode="lazy", name="Personal"),
                 dict(space="10", path="/", mode="lazy", name="Studio"),
                 dict(space="11", path="/", mode="mount", name="Research")]
        with tests["service"](env) as call:
            tests["authenticate"](call, peer)
            call("choose_spaces", ids=["9", "10", "11"], folders=links, readOnly=False, remember=True)
            call("mount")
            try:
                (home/"PineDock/Personal/note.txt").write_bytes(b"only once")
            except OSError as error:
                assert error.errno == errno.EIO, error
            else:
                raise AssertionError("lost reply was not detected")
            assert peer.uploads == 1 and peer.nodes["/note.txt"].data == b"only once"
            assert call("state")["pendingEdits"] == 1
        info, = (data/"pending").glob("edit-*/info.json")
        assert info.with_name("data").read_bytes() == b"only once"
        mounts = lambda state: [row["mounted"] for row in state["locations"]]
        with tests["service"](env) as call:
            state = settled(call)
            assert state["online"] and mounts(state) == [False, True, True], state["locations"]
            assert [row["pendingEdits"] for row in state["locations"]] == [1, 0, 0]
            call("mount", folder=0, error=True)
            call("unmount", folder=2)
            assert peer.transfers == [("create", 9)]
        with tests["service"](env) as call:
            assert mounts(settled(call)) == [False, True, False]
            call("mount", folder=2)
        # An unreadable record cannot authorize a comparison or block a read-only mapping.
        meta = info.read_bytes()
        info.write_bytes(b"{")
        with tests["service"](env) as call:
            assert mounts(settled(call)) == [False, False, True]
        info.write_bytes(meta)
        assert peer.auths == 1 and peer.uploads == 1 and peer.transfers == [("create", 9)]
        print("OK an uncertain write only blocks its own mount. Unknown metadata preserves read-only mounts.")
        with tests["service"](env) as call:
            state = settled(call)
            assert mounts(state) == [False, True, True]
            draft, = call("recovery_list")
            assert draft["space"] == "9" and draft["path"] == "/note.txt"
            assert draft["size"] == 9 and draft["created"] > 0 and draft["phase"] == "unconfirmed"
            assert draft["comparable"] and "scope" not in draft
            key = dict(id=draft["id"])
            call("recovery_compare", id="../pending", error=True)
            call("recovery_resolve", **key, error=True)
            local = home/"note.txt"
            local.write_bytes(b"already here")
            for bad in [local, home/"PineDock/Studio/note.txt", home/"PineDock/Personal/note.txt",
                        data/"history/alias", home/"missing"/"note.txt"]:
                call("recovery_keep", **key, dest=str(bad), error=True)
            assert local.read_bytes() == b"already here" and call("recovery_list") == [draft]
            assert peer.transfers == [("create", 9)] and peer.uploads == 1

            def compare():
                return call("recovery_compare", **key)["result"]

            remote = peer.nodes.pop("/note.txt")
            assert compare() == "missing"
            peer.nodes["/note.txt"] = remote
            remote.update(b"not equal")
            assert compare() == "different"
            call("recovery_resolve", **key, error=True)
            remote.update(b"only once")
            peer.deny_download = True
            call("recovery_compare", **key, error=True)
            peer.deny_download = False
            peer.race = True
            call("recovery_compare", **key, error=True)
            assert remote.data == b"replaced!" and call("recovery_list") == [draft]
            remote.update(b"only once")
            assert compare() == "same"
            # An old comparison cannot settle a changed file.
            remote.update(b"document updated elsewhere")
            call("recovery_resolve", **key, error=True)
            assert info.with_name("data").read_bytes() == b"only once"
            remote.update(b"only once")
            assert compare() == "same"
            observed = list(peer.transfers)
            call("recovery_resolve", **key)
            assert call("recovery_list") == [] and not info.exists()
            assert mounts(call("state")) == [True, True, True]
            assert peer.transfers == observed and peer.uploads == 1
            assert [p.read_bytes() for p in data.glob("history/recovered-*/data")] == [b"only once"]
            call("recovery_resolve", **key, error=True)
        print("OK verify one receipt without re-upload. Deletion, conflicts, revoked access and races preserve drafts.")


def upgrade():
    """Run the packaged updater while mounted, with a real private keyring."""
    import socket
    import shutil
    wait = tests["fx"]["wait_for"]
    with tests["setup"](True, Peer) as (peer, env, _, home):
        env["DBUS_SESSION_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
        app = home/".local/bin/pinedock"
        data = home/"data/pinedock-v2"
        install = APP.parent/"packaging/install.sh"
        sp.run([install], env=env, check=True, stdout=sp.DEVNULL)
        version = sp.check_output([app, "--version"], env=env, text=True).split()[-1]
        def status():
            return json.loads(sp.check_output([app, "--status"], env=env, timeout=15))
        def autostart(action):
            return json.loads(sp.check_output([app, "--autostart", action], env=env, timeout=15))
        def update(ok):
            result = sp.run([install, "--upgrade"], env=env, capture_output=True, text=True, timeout=80)
            assert (result.returncode == 0) == ok, (result.stdout, result.stderr)
        def mounted():
            return all((home/"PineDock"/p).is_mount() for p in ("Personal", "Studio"))
        daemon = sp.Popen([app, "--daemon"], env=env, stdout=sp.DEVNULL)
        try:
            wait((data/"service.sock").is_socket)
            with socket.socket(socket.AF_UNIX) as co:
                co.settimeout(15)
                co.connect(str(data/"service.sock"))
                exchange = tests["fx"]["exchange"]
                exchange(co, [version, {"Attach": None}])
                def call(action, **kw):
                    return exchange(co, [action, kw])
                tests["authenticate"](call, peer)
                links = [dict(space="9", path="/", mode="lazy", name="Personal"),
                         dict(space="10", path="/", mode="mount", name="Studio")]
                call("choose_spaces", ids=["9", "10"], folders=links, readOnly=False, remember=True)
                call("mount")
            wait(lambda: not status()["attached"])
            assert mounted() and status()["remembered"]
            prefs = (data/"preferences.json").read_bytes()
            # This private bus has no graphical systemd target. Enable XDG
            # without restarting or writing anything to the NAS or keyring.
            assert autostart("on") == {"backend": "xdg", "enabled": True}
            assert mounted() and daemon.poll() is None
            assert prefs == (data/"preferences.json").read_bytes()
            inode = (app.resolve()).stat().st_ino
            pending = data/"pending"/"edit-sample"
            pending.mkdir(parents=True, exist_ok=False)
            (pending/"data").write_bytes(b"recover me")
            update(False)
            assert (pending/"data").read_bytes() == b"recover me"
            assert mounted() and daemon.poll() is None and app.resolve().stat().st_ino == inode
            (pending/"data").unlink()
            pending.rmdir()
            with (home/"PineDock/Personal/project.txt").open("rb") as f:
                update(False)
                assert mounted() and os.fstat(f.fileno()).st_size
            assert (data/"preferences.json").read_bytes() == prefs
            prior = len(peer.transfers)
            update(True)
            assert daemon.wait(timeout=10) == 0 and mounted()
            state = status()
            assert state["online"] and state["version"] == version and state["remembered"]
            assert not state["pendingEdits"] and not state["tasks"]
            assert prefs == (data/"preferences.json").read_bytes()
            assert app.resolve().stat().st_ino != inode
            assert peer.auths == 1 and len(peer.transfers) == prior
            assert autostart("status") == {"backend": "xdg", "enabled": True}
            assert autostart("off") == {"backend": "off", "enabled": False}
            assert mounted() and status()["remembered"]
            print("OK managed package exchange, opt-in login startup, draft and open-handle guards, both mounts resumed.")
            # Build a temporary release that passes version checks but fails
            # during daemon startup. The real build and personal HOME stay intact.
            previous = app.resolve().stat().st_ino
            broken = home/"broken"
            shutil.copytree(app.resolve().parent, broken)
            tui = broken/"bin/pinedock-tui"
            tui.write_text(f"""#!/bin/sh
if [ "$1" = --version ]; then echo 'PineDock {version}'; exit 0; fi
touch "$HOME/attempted-new-start"
exit 1
""")
            result = sp.run([broken/"packaging/install.sh", "--upgrade"], env=env,
                            capture_output=True, timeout=80)
            assert result.returncode != 0 and (home/"attempted-new-start").exists()
            assert app.resolve().stat().st_ino == previous and mounted()
            assert status()["online"] and status()["remembered"]
            assert prefs == (data/"preferences.json").read_bytes()
            assert peer.auths == 1 and len(peer.transfers) == prior
            print("OK simulated startup failure restores the previous installation and both mounts.")
        finally:
            if (data/"service.sock").is_socket():
                sp.run([app, "--stop-daemon"], env=env, check=True, timeout=12)
            daemon.wait(timeout=10)
            assert not mounted()


def main():
    with tempfile.TemporaryDirectory(prefix="pine-key-test-") as tmp:
        # A fresh bus is mandatory even on an already unlocked workstation.
        env = dict(PATH="/usr/bin:/bin", LANG="C.UTF-8", HOME=tmp, XDG_RUNTIME_DIR=tmp,
                   XDG_CONFIG_HOME=tmp+"/config", XDG_DATA_HOME=tmp+"/data",
                   XDG_CACHE_HOME=tmp+"/cache", GNOME_KEYRING_CONTROL=tmp+"/control")
        sp.run(["dbus-run-session", "--", "bash", "-eu", "-c", r"""
            printf %s ephemeral-test | gnome-keyring-daemon --unlock --components=secrets \
                --control-directory="$GNOME_KEYRING_CONTROL" >/dev/null
            exec python3 -I -B -c 'import runpy,sys;ctx=runpy.run_path(sys.argv[1]);ctx["recovery"]();ctx["reconnect"]();ctx["check"]();ctx["subfolders"]();ctx["upgrade"]()' "$1"
        """, "pinedock-test", str(Path(__file__).resolve())], env=env, check=True, timeout=180)


if __name__ == "__main__":
    main()
