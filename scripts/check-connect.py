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
        self.unavailable = set()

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
                return None
        if action == "query_user_info":
            return dict(enable_mydrive=1, view_list=[
                dict(name=name, view_id=view, node_id=90 + view, disable_download=int(view == 12),
                     privilege="read-only" if view == 11 else "read-write")
                for view, name in [(9, "home"), (10, "Studio"), (11, "Research"), (12, "Restricted")]])
        if action == "list_team_folder":
            return dict(view_list=[dict(name=name, view_id=view, file_id=str(view * 10),
                        capabilities=dict(can_write=True, can_download=True, can_sync=True))
                        for view, name in [(10, "Studio"), (11, "Research"), (12, "Restricted"), (13, "Ghost")]])
        if action == "list":
            view = request["view_id"]
            self.views.append(view)
            return dict(total_count=1, node_list=[self.items[view].node("/" + NAME)])
        if action == "download":
            node = next(n for n in self.items.values() if request["path"] == "id:" + n.fid)
            self.transfers.append(("full-down", len(node.data)))
            return node.reply(node.data)
        if action == "pull_event":
            view = request["view_id"]
            assert view in (9, 10) and request["node_id"] == 90 + view
            return dict(next_sync_id=1, event_list=[dict(path="/", type="modify", file_id=str(view * 10),
                        sync_id=1, file=dict(parent_id="0", file_type="dir", file_hash="", file_size=0,
                                            is_removed=False, max_id=1, mtime=1))])
        assert command not in (1, 0x1A), action
        return super().serve(command, request)


@contextmanager
def setup(importable=False):
    with tempfile.TemporaryDirectory(prefix="pine-connect-") as tmp:
        home = Path(tmp)
        peer = Peer(home)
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
            call("authorize", username="example", password="wrong", error=True)
            assert not call("state")["hasSaved"]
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
    imported()
