#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Production sign-in, independent views and optional import on loopback TLS."""
from contextlib import contextmanager, closing
import json
import os
from pathlib import Path
import re
import runpy
import socket
import sqlite3
import subprocess
import tempfile
import threading

fx = runpy.run_path(str(Path(__file__).with_name("check-sync.py")))
APP = fx["APP"]
PAYLOAD = ("PineDock personal notes\n" * 112).encode()
NAME = "project.txt"


class Peer(fx["Peer"]):
    def __init__(self, directory):
        super().__init__(directory, PAYLOAD)
        self.items = {9: fx["File"](101, PAYLOAD), 10: fx["File"](102, b"Studio projects\n"),
                      11: fx["File"](103, b"Research notes\n")}
        self.commands = []
        self.views = []
        self.identity = "fixture-restore"
        self.auths = 0
        self.challenge = False
        self.unavailable = set()
        self.with_subfolder = False
        self.observed = []
        self.notifications = threading.Condition(self.lock)
        self.changed = []
        self.listening = False
        self.supports_push = False

    def serve(self, command, request):
        action = request["action"]
        self.commands.append(action)
        if action in self.unavailable:
            return None
        if command == 0x19:
            return dict(database_restore_id=self.identity, package_version=dict(build=16111))
        if command == 0x12:
            self.auths += 1
            if request.get("username") != "example" or request.get("password") != "fixture":
                return dict(error=dict(code=0x1001, reason="Invalid password"))
            if self.challenge:
                code = request.get("otp")
                if not code:
                    return dict(error=dict(code=0x1008, reason="Authentication failed"))
                if code != "123452":
                    return dict(error=dict(code=0x100e, reason="Invalid otp"))
        if action == "query_user_info":
            return dict(enable_mydrive=1, view_list=[
                dict(name=name, view_id=view, node_id=90 + view, disable_download=int(view == 12),
                     privilege="read-only" if view == 11 else "read-write")
                for view, name in [(9, "home"), (10, "Studio"), (11, "Research"), (12, "Restricted")]])
        if action == "list_team_folder":
            return dict(view_list=[dict(name=name, view_id=view, file_id=str(view * 10),
                        capabilities=dict(can_write=True, can_download=True, can_sync=True))
                        for view, name in [(10, "Studio"), (11, "Research"), (12, "Restricted"), (13, "Ghost")]])
        if action == "get_max_sync_id":
            if not self.supports_push:
                return None
            view = request["view_id"]
            assert request["root_node_id"] == 90 + view
            assert request["path"] == request["root_node_path"] == "/"
            assert request["server_id"]["restore_id"] == self.identity
            return dict(max_sync_id=self.items[view].rev)
        if action == "long_poll":
            assert self.supports_push and request["timeout"] == 400
            subscribed = request["subscribe"]
            assert all(row["path"] == "/" and row["recursive"] and
                       row["node_id"] == row["view_id"] + 90 for row in subscribed)
            self.observed.append({row["view_id"]:row["sync_id"] for row in subscribed})
            if self.notifications.wait_for(lambda: self.changed or not self.listening, timeout=15):
                if not self.listening:
                    return None
                views, self.changed = self.changed, []
                return dict(changes=views)
            return dict(changes=[])
        if action == "list":
            view = request["view_id"]
            self.views.append(view)
            node = self.items[view].node("/" + NAME)
            if self.with_subfolder and view == 11:
                if request["path"] == "/":
                    node.update(file_type="dir", path="/Reports", name="Reports",
                                file_size=0, file_hash="", node_id=9801, file_id="9801")
                else:
                    assert request["path"] == "/Reports"
                    node.update(path="/Reports/" + NAME)
            return dict(total_count=1, node_list=[node])
        if action == "download":
            node = next(n for n in self.items.values() if request["path"] == "id:" + n.fid)
            self.transfers.append(("full-down", len(node.data)))
            return node.reply(node.data)
        if action == "pull_event":
            view = request["view_id"]
            assert view in (9, 10) and request["node_id"] == 90 + view
            self.event_reads += 1
            root = dict(path="/", type="modify", file_id=str(view * 10), sync_id=1,
                        file=dict(parent_id="0", file_type="dir", file_hash="", file_size=0,
                                  is_removed=False, max_id=1, mtime=1))
            return dict(next_sync_id=1+len(self.events),event_list=[
                e for e in [root,*self.events] if e["sync_id"]>request["sync_id"]])
        assert command not in (1, 0x1A), action
        return super().serve(command, request)


@contextmanager
def setup(importable=False, peer_factory=Peer):
    with tempfile.TemporaryDirectory(prefix="pine-connect-") as tmp:
        home = Path(tmp)
        peer = peer_factory(home)
        data = home / ".SynologyDrive/data"
        sysdb = data / "db/sys.sqlite"
        if importable:
            pem = subprocess.check_output(["openssl", "x509", "-in", str(home / "peer.crt"),
                                           "-noout", "-text"], text=True)
            signature = "".join(pem.rsplit("Signature Value:", 1)[-1].split())
            assert re.fullmatch(r"([0-9a-f]{2}:){30,}[0-9a-f]{2}", signature)
            sysdb.parent.mkdir(parents=True)
            with closing(sqlite3.connect(sysdb)) as db:
                db.execute("""CREATE TABLE connection_table(id,server_name,domain_name,server_ip,
                           server_port,username,restore_id,ssl_signature,linked,use_ssl,use_tunnel)""")
                db.execute("""INSERT INTO connection_table VALUES
                           (1,'Studio NAS','localhost','127.0.0.1',?,'example',?,?,1,1,0)""",
                           (peer.server_address[1], peer.identity, signature))
                db.commit()
        env = dict(os.environ, HOME=tmp, SSL_CERT_FILE=str(home / "ca.crt"),
                   SSL_CERT_DIR=str(home / "empty"), XDG_DATA_HOME=str(home / "data"),
                   XDG_CACHE_HOME=str(home / "cache"), XDG_CONFIG_HOME=str(home / "etc"),
                   XDG_STATE_HOME=str(home / "state"), DBUS_SESSION_BUS_ADDRESS="")
        worker = threading.Thread(target=peer.serve_forever, daemon=True)
        worker.start()
        try:
            yield peer, env, sysdb, home
            assert not peer.failures, peer.failures
            assert not peer.renames
            assert not list(data.rglob("*-wal")) and not list(data.rglob("*-journal"))
            assert data.exists() == importable
        finally:
            peer.shutdown()
            peer.server_close()
            worker.join(timeout=3)


@contextmanager
def service(env):
    version = subprocess.check_output([APP, "--version"], text=True).split()[-1]
    daemon = subprocess.Popen([APP, "--daemon"], env=env)
    try:
        path = Path(env["XDG_DATA_HOME"]) / "pinedock-v2/service.sock"
        fx["wait_for"](path.is_socket)
        with socket.socket(socket.AF_UNIX) as conn:
            conn.settimeout(20)
            conn.connect(str(path))
            fx["exchange"](conn, [version, {"Attach": None}])

            def call(action, error=False, **args):
                return fx["exchange"](conn, [action, args], error=error)
            yield call
        subprocess.run([APP, "--stop-daemon"], check=True, env=env, timeout=10)
        assert daemon.wait(timeout=8) == 0
    finally:
        if daemon.poll() is None:
            daemon.terminate()
            daemon.wait(timeout=8)


def authenticate(call, peer, **settings):
    endpoint = dict(host="localhost", port=peer.server_address[1])
    assert call("connection_check", **endpoint)["build"] == 16111
    result = call("authorize", username="example", password="fixture", otp="123452", **settings)
    assert [(r["id"], r["writable"]) for r in result["spaces"]] == [
        ("9", True), ("10", True), ("11", False)]
    return result


def first_run(mount):
    with setup() as (peer, env, _, home):
        with service(env) as call:
            first = call("state")
            assert not first["hasSaved"] and not first["canImport"] and not first["demo"]
            assert not call("list", path="/")["entries"] and not peer.commands
            assert first["channels"] == 5
            assert first["channelPolicy"] == dict(min=3, max=16, default=5, reserved=2)
            assert first["language"] == "system"
            call("language", language="zh-CN")
            assert "常规连接数" in call("channels", channels=20, error=True)
            call("language", language="en")
            assert "connection limit" in call("channels", channels=0, error=True)
            assert call("state")["language"] == "en"
            call("channels", channels=4)
            call("connection_check", host="https://example.invalid", error=True)
            call("connection_check", host="127.0.0.1", port=peer.server_address[1], error=True)
            assert not peer.auths
            call("connection_check", host="localhost", port=peer.server_address[1])
            denied = call("authorize", username="example", password="wrong", error=True)
            assert "Incorrect username or password" in denied and "0x1001" in denied and "Invalid password" not in denied and "wrong" not in denied
            assert not call("state")["hasSaved"]
            peer.challenge = True
            before = peer.auths
            assert call("authorize", username="example", password="fixture", channels=11) == dict(
                otpRequired=True, invalidOtp=False)
            assert not call("state")["hasSaved"] and peer.auths == before + 1
            call("cancel_login")
            call("authorize", otp="123452", error=True)
            call("connection_check", host="localhost", port=peer.server_address[1])
            call("authorize", otp="123452", error=True)
            assert peer.auths == before + 1
            assert call("authorize", username="example", password="fixture")["otpRequired"]
            assert call("authorize", otp="777777") == dict(otpRequired=True, invalidOtp=True)
            assert len(call("authorize", otp="123452")["spaces"]) == 3
            assert peer.auths == before + 4
            assert not call("state")["hasSaved"] and call("state")["channels"] == 4
            call("cancel_login")
            peer.challenge = False
            peer.unavailable.add("list_team_folder")
            call("connection_check", host="localhost", port=peer.server_address[1])
            partial = call("authorize", username="example", password="fixture")
            assert len(partial["spaces"]) == 1 and "team folders" in partial["warning"]
            call("cancel_login")
            peer.unavailable.clear()
            authenticate(call, peer, channels=11)
            call("cancel_login")
            assert call("state")["channels"] == 4
            call("choose_spaces", ids=["9"], error=True)
            call("channels", channels=5)
            authenticate(call, peer, channels=4)
            assert call("state")["channels"] == 5
            assert not peer.views and not peer.transfers
            call("choose_spaces", ids=["12"], error=True)
            peer.unavailable.add("list")
            call("choose_spaces", ids=["10"], error=True)
            assert not call("state")["hasSaved"]
            peer.unavailable.clear()
            assert call("state")["channels"] == 5
            call("choose_spaces", ids=["9", "10", "11"])
            state = call("state")
            assert state["activeChannels"] == 4 and not state["writable"] and state["readOnly"]
            assert [link["name"] for link in state["links"]] == ["Personal", "Studio", "Research"]
            assert peer.views == [9] and not peer.transfers
            call("sync_plan", path="/", local=str(home), error=True)
            call("general_settings", channels=8)
            assert call("state")["activeChannels"] == 4 and call("state")["channels"] == 8
            if mount:
                point = home / "PineDock"
                call("mount")
                try:
                    assert point.is_mount()
                    assert sorted(os.listdir(point)) == ["Personal", "Research", "Studio"]
                    for name in os.listdir(point):
                        assert (point / name / NAME).stat().st_size > 0
                    assert not peer.transfers
                    call("space", id="11")
                    call("links_save", links=state["links"], error=True)
                    from concurrent.futures import ThreadPoolExecutor
                    def read(view):
                        label = {9: "Personal", 10: "Studio", 11: "Research"}[view]
                        assert (point / label / NAME).read_bytes() == peer.items[view].data
                    with ThreadPoolExecutor(6) as workers:
                        list(workers.map(read, [9, 10, 11, 9, 10, 11]))
                    assert len(peer.transfers) == 3
                finally:
                    call("unmount")
                assert not point.is_mount()
            revisions = set()
            for view in (9, 11, 10, 9):
                call("space", id=str(view))
                row, = call("list", path="/")["entries"]
                assert row["name"] == NAME and not call("state")["writable"]
                revisions.add(row["rev"])
                for _ in range(2):
                    data = call("preview", path=row["path"], rev=row["rev"])
                    assert data["text"].encode() == peer.items[view].data
            assert len(revisions) == 3 and len(peer.transfers) == 3
            call("space", id="12", error=True)
            saved = state["links"]
            saved[1]["name"] = "My studio"
            call("links_save", links=saved)
        prefs = json.loads((home / "data/pinedock-v2/preferences.json").read_text())
        assert "fixture" not in str(prefs) and "123452" not in str(prefs)
        with service(env) as call:
            state = call("state")
            assert not state["online"] and state["links"] == saved and state["language"] == "en"
            row, = call("list", path="/")["entries"]
            assert call("preview", path=row["path"], rev=row["rev"])["text"].encode() == PAYLOAD
            authenticate(call, peer)
            call("choose_spaces", ids=["9", "10", "11"], readOnly=False)
            assert call("state")["links"] == saved and call("state")["activeChannels"] == 8
            jobs = []
            for view in (9, 10):
                call("space", id=str(view))
                local = home / f"files-{view}"
                local.mkdir()
                if jobs:
                    call("sync_plan", path="/", local=str(home / "files-9"), error=True)
                plan = call("sync_plan", path="/", local=str(local))
                assert plan["space"] == str(view)
                jobs.append(call("sync_apply", id=plan["id"], auto=True)["id"])
                assert (local / NAME).read_bytes() == peer.items[view].data
            call("space", id="11")
            assert not call("state")["writable"]
            call("sync_plan", path="/", local=str(home), error=True)
            assert [t["space"] for t in call("sync_status")["tasks"]] == ["9", "10"]
            for view, job in zip((9, 10), jobs):
                check = call("sync_review", id=job)
                assert check["space"] == str(view) and not check["items"]
                call("sync_tick", id=job)
            call("sync_stop", id=jobs[0])
            assert [t["space"] for t in call("sync_status")["tasks"]] == ["10"]
            call("sync_stop")
        print("Clean profile, TLS, sign-in, multiple views, cold and warm reads, offline restart, "
              "connection limits and independent sync jobs verified. Kernel mount:", mount)


def cancellable_scan():
    class Slow(Peer):
        def __init__(self, directory):
            super().__init__(directory)
            self.paused = threading.Event()
            self.resume = threading.Event()
            self.returned = threading.Event()
            self.block = False

        def serve(self, cmd, request):
            if self.block and request.get("action") == "list" and request["view_id"] == 10:
                self.paused.set()
                assert self.resume.wait(timeout=7), "status or stop blocked on the scan"
                self.block = False
                self.returned.set()
                return dict(total_count=1, node_list=[dict(self.items[10].node("/nested"),
                    name="nested", file_type="dir", file_size=0, file_hash="")])
            return super().serve(cmd, request)

    with setup(peer_factory=Slow) as (peer, env, _, home), service(env) as call:
        authenticate(call, peer)
        links = [dict(space="9", mode="lazy", path="/", name="Personal"),
                 dict(space="10", mode="sync", path="/", name="Studio")]
        call("choose_spaces", ids=["9","10"], folders=links, readOnly=False)
        call("sync_prepare", folder=0, error=True)
        peer.block = True
        scan = call("sync_prepare", folder=1)["scan"]
        try:
            assert peer.paused.wait(timeout=4)
            assert call("state")["online"]
            call("sync_cancel", scan="wrong", error=True)
            assert call("sync_progress", scan=scan)["remoteCount"] == 0
            assert call("sync_cancel", scan=scan)["cancelled"]
        finally:
            peer.resume.set()
        assert peer.returned.wait(timeout=4)
        call("sync_progress", scan=scan, error=True)
        call("sync_apply", id=scan, auto=True, error=True)
        assert not call("state")["tasks"] and not peer.transfers
        scan = call("sync_prepare", folder=1)["scan"]
        updates = []
        def complete():
            updates.append(call("sync_progress",scan=scan))
            return "plan" in updates[-1]
        fx["wait_for"](complete)
        result = updates[-1]
        assert result["localCount"] == 0 and result["remoteCount"] == result["compared"] == 1
        plan = result["plan"]
        assert plan["space"] == "10" and plan["download"] == 1 and plan["id"] != scan
        assert not os.listdir(home / "PineDock/Studio") and not peer.transfers
        call("links_save", links=[links[0],dict(links[1],mode="browse")])
        call("sync_apply", id=plan["id"],auto=False,error=True)
        print("Explicit full scan stayed responsive, cancelled and rejected late results.")


def configure_later(mount):
    with setup() as (peer, env, _, home), service(env) as call:
        authenticate(call, peer)
        browse = [dict(space=i, mode="browse", path="/", name=name)
                  for i, name in [("9", "Personal"), ("10", "Studio"), ("11", "Research")]]
        call("choose_spaces", ids=["9", "10", "11"], folders=browse, readOnly=True)
        state = call("state")
        assert state["readOnly"] and not state["mounted"] and not state["writable"]
        assert [s["writable"] for s in state["spaces"]] == [True, True, False]
        assert all(not row["local"] for row in state["locations"])
        call("upload_plan", path="/", local=str(home / "peer.crt"), error=True)
        call("sync_plan", folder=1, error=True)
        call("links_save", links=[*browse[:2], dict(browse[2], mode="sync")], error=True)
        links = [dict(browse[0], mode="mount"), *browse[1:]]
        call("links_save", links=links)
        if mount:
            call("mount", folder=0)
        links[1] = dict(browse[1], mode="sync", automatic=False)
        call("links_save", links=links)
        state = call("state")
        assert not state["readOnly"] and not state["writable"] and not state["tasks"]
        assert state["locations"][0]["mounted"] == mount
        plan = call("sync_plan", folder=1)
        assert plan["space"] == "10" and plan["local"] == str(home/"PineDock/Studio")
        call("links_save", links=[links[0], *browse[1:]])
        call("sync_apply", id=plan["id"], auto=True, error=True)
        assert call("state")["readOnly"] and not call("state")["tasks"]
        if mount:
            assert (home/"PineDock/Personal").is_mount()
            call("unmount", folder=0)
        assert peer.auths == 1 and not peer.transfers
        print("Late folder configuration, permission boundaries and preview cancellation verified.", mount)


def per_folder(mount):
    with setup() as (peer, env, _, home), service(env) as call:
        peer.with_subfolder = True
        authenticate(call, peer)
        call("setup_folders", space="12", path="/", error=True)
        call("setup_folders", space="11", path="/../bad", error=True)
        folders = call("setup_folders", space="11", path="/")["entries"]
        assert [r["path"] for r in folders] == ["/Reports"]
        assert not call("setup_folders", space="11", path="/Reports")["entries"]
        assert not peer.transfers
        local = home / "团队 文档 $test"
        local.mkdir()
        point = home / "PineDock"
        personal, sync = point / "Personal", point / "Studio"
        links = [
            dict(space="9", mode="mount", path="/", name="Personal"),
            dict(space="10", mode="sync", path="/", name="Studio", automatic=True),
            dict(space="11", mode="mount", path="/Reports", name="Reports", local=str(local)),
        ]
        ids = ["9", "10", "11"]
        duplicate = [dict(row) for row in links]
        duplicate[2]["local"] = str(sync)
        call("choose_spaces", ids=ids, folders=duplicate, readOnly=False, error=True)
        duplicate[2].update(local=str(home / "data"), mode="mount")
        call("choose_spaces", ids=ids, folders=duplicate, readOnly=False, error=True)
        duplicate[2].update(local=str(local), mode="sync")
        call("choose_spaces", ids=ids, folders=duplicate, readOnly=False, error=True)
        call("choose_spaces", ids=ids, folders=links + [dict(links[1], name="Part", path="/part")],
             readOnly=False, error=True)
        call("choose_spaces", ids=ids, folders=links, readOnly=True, error=True)
        assert not call("state")["hasSaved"]
        call("choose_spaces", ids=ids, folders=links, readOnly=False)
        state = call("state")
        assert state["perFolder"] and state["links"] == links and not state["writable"]
        assert [x["local"] for x in state["locations"]] == [str(personal), str(sync), str(local)]
        assert not call("folders", space="11", path="/Reports")["entries"]
        assert not peer.transfers
        call("sync_plan", local=str(home), path="/", error=True)
        call("sync_plan", folder=0, error=True)
        call("upload_plan", local=str(home / "peer.crt"), path="/", error=True)
        call("links_save", links=[dict(space="9", name="Test", path="/")], error=True)
        if mount:
            # A failure on a later mount must not leave earlier folders active.
            bad = dict(links[2], local=str(home / "missing"))
            bad_path = Path(bad["local"])
            bad_path.mkdir()
            call("links_save", links=[links[0], links[1], bad])
            (bad_path / "keep").write_bytes(b"local")
            call("mount", error=True)
            assert not personal.is_mount() and (bad_path / "keep").read_bytes() == b"local"
            call("links_save", links=links)
            call("mount")
            assert not point.is_mount() and personal.is_mount() and local.is_mount()
            call("unmount",folder=1,error=True)
            call("unmount",folder=2)
            assert personal.is_mount() and not local.is_mount() and not os.listdir(local)
            call("mount",folder=2)
            assert personal.is_mount() and local.is_mount()
            assert [x["mounted"] for x in call("state")["locations"]] == [True,False,True]
            for folder in [personal,local]:
                assert os.statvfs(folder).f_flag & os.ST_RDONLY
                assert os.listdir(folder) == [NAME]
                assert subprocess.check_output(["sh", "-c", "pwd"], cwd=folder).decode().strip() == str(folder)
                if __import__("shutil").which("gio"):
                    assert NAME in subprocess.check_output(["gio","list",str(folder)],text=True)
            assert not peer.transfers
        try:
            plan = call("sync_plan", folder=1, path="/ignored", local=str(home))
            assert plan["space"] == "10" and plan["local"] == str(sync)
            assert not list(sync.iterdir()) and not peer.transfers
            assert call("state")["space"] == "9"
            result = call("sync_apply", id=plan["id"], auto=True)
            assert result["downloaded"] == 1 and result["uploaded"] == 0
            assert (sync / NAME).read_bytes() == peer.items[10].data
            call("space", id="11")
            assert not call("state")["writable"]
            if mount:
                call("links_save",links=[dict(links[0],name="Changed"),*links[1:]],error=True)
                call("links_save",links=[links[0],dict(links[1],name="Changed"),links[2]],error=True)
                second = home / "More reports"
                second.mkdir()
                bigger = [*links,dict(links[2],local=str(second))]
                call("links_save",links=bigger)
                call("mount",folder=3)
                assert second.is_mount() and personal.is_mount()
                assert (second / NAME).read_bytes() == peer.items[11].data
                call("unmount",folder=3)
                call("links_save",links=links)
                assert (local / NAME).read_bytes() == peer.items[11].data
                assert (personal / NAME).read_bytes() == peer.items[9].data
                assert len(peer.transfers)==3
            call("sync_stop")
        finally:
            if mount:
                call("unmount")
                assert not local.is_mount() and not personal.is_mount()
                assert (sync / NAME).read_bytes() == peer.items[10].data
        plan = call("sync_plan", folder=1)
        call("links_save", links=links)
        call("sync_apply", id=plan["id"], auto=True, error=True)
        saved = authenticate(call, peer)["savedFolders"]
        assert saved == links
        call("cancel_login")
        print("Per-folder setup, read-only subtrees, direct sync review and independent locations verified.", mount)


def push_updates():
    # The remote side wakes one subscription while ordinary directory requests
    # remain available. Never enumerate a subtree just to start watching.
    with setup() as (peer, env, _, _), service(env) as call:
        peer.supports_push = peer.listening = True
        authenticate(call, peer)
        call("choose_spaces", ids=["9", "11"], readOnly=True)
        assert not call("state")["writable"]
        try:
            call("folder_changes")
            fx["wait_for"](lambda: len(peer.observed) == 1, timeout=5)
            status = call("folder_changes")
            assert status == dict(space="9",revision=1,watching=True,pendingEdits=0), status
            assert peer.observed == [{9:1,11:1}]
            call("list",path="/")
            call("space",id="11")
            old = call("list",path="/")["entries"][0]["size"]
            history = list(peer.views)
            call("list",path="/")
            assert history == peer.views, "fresh listing wasn't reused"
            with peer.notifications:
                peer.items[11].update(b"An updated research document on the remote system")
                peer.changed = [11]
                peer.notifications.notify_all()
            fx["wait_for"](lambda: call("folder_changes")["revision"] == 2, timeout=5)
            assert history == peer.views, "a hint must not crawl the remote tree"
            assert call("list",path="/")["entries"][0]["size"] != old
            assert peer.views == history + [11], "only the changed view should be invalidated"
            call("space",id="9")
            assert call("folder_changes") == status
            fx["wait_for"](lambda: len(peer.observed) == 2, timeout=5)
            assert peer.observed[1] == {9:1,11:2}
            live = json.loads(subprocess.check_output([APP, "--status"], env=env, text=True))
            assert live["folderWatch"] == {"watching": True, "received": 1}
            assert "locations" in live and not live["mounted"]
            with peer.notifications:
                peer.listening = False
                peer.notifications.notify_all()
            fx["wait_for"](lambda: not call("folder_changes")["watching"], timeout=5)
            # The ordinary refresh path remains usable with the listener down.
            assert call("list",path="/",refresh=True)["entries"]
            # Model a suspended subscription and an edit made while disconnected.
            # The new subscription must invalidate cached metadata even if no
            # notification for the missed change will be delivered.
            history = list(peer.views)
            with peer.notifications:
                peer.items[9].update(b"edited during suspend")
                peer.listening = True
            fx["wait_for"](lambda: len(peer.observed) >= 3, timeout=24)
            resumed = call("folder_changes")
            assert resumed["watching"] and resumed["revision"] > status["revision"]
            assert history == peer.views
            assert call("list",path="/")["entries"][0]["size"] == len(b"edited during suspend")
            assert peer.views == history + [9]
            assert not peer.transfers and "pull_event" not in peer.commands
            assert not call("sync_status")["tasks"]
        finally:
            with peer.notifications:
                peer.listening = False
                peer.notifications.notify_all()
        print("Read-only long poll, per-view cache invalidation, rearm and fallback verified.")


def push_sync():
    with setup() as (peer, env, _, home), service(env) as call:
        peer.supports_push = peer.listening = True
        authenticate(call,peer)
        links = [dict(space="9",mode="browse",path="/",name="Personal"),
                 dict(space="10",mode="sync",path="/",name="Studio")]
        call("choose_spaces",ids=["9","10"],readOnly=False,folders=links)
        plan = call("sync_plan",folder=1)
        assert not peer.transfers and not peer.observed
        call("sync_apply",id=plan["id"],auto=True)
        target = home / "PineDock/Studio" / NAME
        try:
            fx["wait_for"](lambda: call("sync_status")["tasks"][0]["incremental"] and peer.observed, timeout=8)
            assert target.read_bytes() == peer.items[10].data
            with peer.notifications:
                before=peer.event_reads
                remote=peer.items[10]
                remote.update(b"New remote contents without a manual refresh")
                path="/"+NAME
                peer.events=[dict(path=path,type="modify",file_id=remote.fid,sync_id=2,
                                  file=dict(remote.node(path),parent_id="100"))]
                peer.changed = [10]
                peer.notifications.notify_all()
            # This must beat the normal 30 s event poll while browsing another view.
            fx["wait_for"](lambda: peer.event_reads>before and target.read_bytes()==remote.data, timeout=10)
            assert call("state")["space"]=="9"
            assert len(peer.transfers)==2 and all(t[0]=="full-down" for t in peer.transfers)
            call("sync_stop")
        finally:
            with peer.notifications:
                peer.listening=False
                peer.notifications.notify_all()
        print("Approved team task woke on a remote hint while browsing personal files.")


def imported():
    with setup(True) as (peer, env, db, _), service(env) as call:
        before = db.read_bytes()
        record, = call("drive_profiles")["profiles"]
        assert not peer.commands
        ref = record["reference"]
        peer.identity = "wrong"
        call("connection_check", reference=ref, error=True)
        peer.identity = "fixture-restore"
        call("connection_check", reference=ref)
        peer.identity = "changed"
        call("authorize", password="fixture", error=True)
        assert not peer.auths
        peer.identity = "fixture-restore"
        call("connection_check", reference=ref)
        call("authorize", password="fixture")
        call("choose_spaces", ids=["10"])
        assert call("state")["space"] == "10" and not peer.transfers
        assert db.read_bytes() == before
        with closing(sqlite3.connect(db)) as con:
            con.execute("UPDATE connection_table SET ssl_signature=?", (":".join(["ff"] * 70),))
            con.commit()
        ref = call("drive_profiles")["profiles"][0]["reference"]
        n = len(peer.commands)
        call("connection_check", reference=ref, error=True)
        assert len(peer.commands) == n
        print("Read-only profile import, server identity and leaf signature checks verified.")


if __name__ == "__main__":
    import sys
    if not __debug__:
        raise RuntimeError("This test requires Python assertions.")
    first_run("--mount" in sys.argv)
    configure_later("--mount" in sys.argv)
    cancellable_scan()
    per_folder("--mount" in sys.argv)
    push_updates()
    push_sync()
    imported()
