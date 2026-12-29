#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Exercise writable and read-only kernel mounts against a disposable loopback peer."""
import errno
import socket
import json
import os
from pathlib import Path
import runpy
import subprocess
from unittest.mock import patch

connect = runpy.run_path(str(Path(__file__).with_name("check-connect.py")))
fx = connect["fx"]
PAYLOAD = connect["PAYLOAD"]


def folder(path, identity):
    return dict(file_type="dir", file_id=str(identity), node_id=1000 + identity,
                parent_id="100", path=path, name=Path(path).name, file_size=0, file_hash="",
                mtime=1700000000, sync_id=1, max_id=1, is_removed=False)


class LazyPeer(connect["Peer"]):
    def __init__(self, directory):
        super().__init__(directory)
        self.nodes = {"/project.txt": self.items[9]}
        self.dirs = {"/codes": folder("/codes", 111)}
        self.lists = []
        self.uploads = 0

    def serve(self, cmd, request):
        action = request["action"]
        view = request.get("view_id")
        if action == "list" and view == 9:
            path = request["path"]
            self.lists.append(path)
            # The subtree represents an arbitrarily large folder. Entering
            # the file library or writing its sibling must never enumerate it.
            assert path != "/codes", "unexpected recursive scan"
            rows = [dict(n.node(p), name=Path(p).name) for p, n in self.nodes.items()
                    if str(Path(p).parent) == path]
            rows.extend(n for p, n in self.dirs.items() if str(Path(p).parent) == path)
            return dict(total_count=len(rows), node_list=rows)
        if action == "download" and request["path"] == "id:102":
            return super().serve(cmd, request)
        if action == "upload":
            self.uploads += 1
            if request.get("is_dir"):
                path = request["path"].removeprefix("id:100")
                assert path.startswith("/") and path not in self.dirs
                self.dirs[path] = folder(path, 120 + len(self.dirs))
                return self.dirs[path]
            if request["path"].startswith("id:121/"):
                path = "/notes/" + request["path"].removeprefix("id:121/")
                assert path not in self.nodes
                item = fx["File"](555, request["file"]["data"])
                self.nodes[path] = item
                return item.reply()
            reply = fx["Peer"].serve(self, cmd, request)
            if self.lose_reply:
                self.lose_reply = False
                return None
            return reply
        if action in ("rename", "download") or (action == "pull_event" and view == 9):
            return fx["Peer"].serve(self, cmd, request)
        return super().serve(cmd, request)


def fails(operation, *codes):
    try:
        operation()
    except OSError as error:
        assert not codes or error.errno in codes, error
    else:
        raise AssertionError("unexpected success")


def test_mount():
    with connect["setup"](peer_factory=LazyPeer) as (peer, env, _, home), connect["service"](env) as call:
        connect["authenticate"](call, peer)
        links = [dict(space="9", mode="lazy", path="/", name="Personal"),
                 dict(space="10", mode="mount", path="/", name="Studio")]
        ids = ["9", "10"]
        call("choose_spaces", ids=ids, folders=links, readOnly=True, error=True)
        for mode in ("lazy", "sync"):
            call("choose_spaces", ids=ids, folders=links + [dict(links[0], name="Overlap",
                 path="/codes", mode=mode)], readOnly=False, error=True)
        call("choose_spaces", ids=ids, folders=links, readOnly=False)
        call("sync_plan", folder=0, error=True)
        call("mount")
        root = home / "PineDock/Personal"
        read_only = home / "PineDock/Studio"
        data = home / "data/pinedock-v2"
        assert root.is_mount() and read_only.is_mount() and not call("state")["tasks"]
        assert not os.statvfs(root).f_flag & os.ST_RDONLY and os.statvfs(read_only).f_flag & os.ST_RDONLY
        original = root / "project.txt"
        assert sorted(os.listdir(root)) == ["codes", "project.txt"]
        assert original.stat().st_size == len(PAYLOAD)
        assert (root / "codes").is_dir()
        assert (read_only / "project.txt").stat().st_size
        fails(lambda: (read_only / "no.txt").write_bytes(b"no"), errno.EROFS, errno.EACCES)
        with original.open("r+b") as f:
            call("unmount", folder=0, error=True)
            assert root.is_mount() and os.fstat(f.fileno()).st_size == len(PAYLOAD)
        assert not peer.transfers and not peer.uploads and set(peer.lists) == {"/"}
        print("OK no recursion, no hydration or uploads on setup, ls, stat, open or unmodified close")
        assert subprocess.check_output(["cat", "project.txt"], cwd=root) == original.read_bytes() == PAYLOAD
        assert peer.transfers == [("full-down",len(PAYLOAD))]
        with original.open("r+b", buffering=0) as f:
            assert f.read(2) == PAYLOAD[:2]
            f.write(b"EDIT")
            assert original.read_bytes()[:6] == PAYLOAD[:2] + b"EDIT"
            fails(lambda: original.open("ab"), errno.EBUSY)
            os.fsync(f.fileno())
            os.fsync(f.fileno())
        expected = PAYLOAD[:2] + b"EDIT" + PAYLOAD[6:]
        assert peer.uploads == 1 and peer.nodes["/project.txt"].data == expected
        assert [p.read_bytes() for p in data.glob("history/*/data")] == [PAYLOAD]
        assert not list(data.glob("pending/*/data"))
        transfers = peer.transfers.copy()
        assert original.read_bytes() == expected and peer.transfers == transfers
        print("OK partial write, idempotent fsync/close, old version retained, no second download after save")
        path = root / "new.txt"
        path.write_bytes(b"new")
        assert peer.nodes["/new.txt"].data == b"new"
        transfers = peer.transfers.copy()
        assert path.read_bytes() == b"new" and peer.transfers == transfers
        with path.open("ab") as f:
            f.write(b" tail")
        assert peer.nodes["/new.txt"].data == b"new tail"
        with path.open("r+b") as f:
            f.truncate(5)
        assert peer.nodes["/new.txt"].data == b"new t"
        path.write_bytes(b"fresh")
        assert peer.nodes["/new.txt"].data == b"fresh"
        with path.open("r+b", buffering=0) as f:
            f.write(b"F")
            os.fsync(f.fileno())
            assert peer.nodes["/new.txt"].data == b"Fresh"
            f.write(b"R")
            os.fsync(f.fileno())
        assert peer.nodes["/new.txt"].data == b"FResh"
        assert b"Fresh" in [p.read_bytes() for p in data.glob("history/*/data")]
        print("OK successive edits on one open handle preserve each confirmed revision")
        (root / "notes").mkdir()
        (root / "notes/hello.txt").write_bytes(b"hello")
        assert peer.nodes["/notes/hello.txt"].data == b"hello"
        path.rename(root / "renamed.txt")
        assert peer.renames == [("/new.txt", "/renamed.txt")]
        peer.renames.clear()
        fails(lambda: (root / "renamed.txt").rename(original), errno.EEXIST)
        fails(original.unlink, errno.EPERM)
        fails((root / "codes").rmdir, errno.EPERM)
        assert peer.nodes["/project.txt"].data == expected and "/codes" not in peer.lists
        print("OK create, append, truncate, nested create, rename, no remote delete or rename-over")
        n = peer.uploads
        gio = subprocess.run(["gio", "save", str(original)], input=b"desktop edit",
                             capture_output=True, env=env, timeout=15)
        assert gio.returncode == 0, (gio.returncode, gio.stderr)
        assert peer.nodes["/project.txt"].data == b"desktop edit" and peer.uploads == n + 1
        assert original.read_bytes() == b"desktop edit" and not list(data.glob("pending/*/data"))
        print("OK GLib editor save committed exactly once")
        tmp = root / ".goutputstream-fixture"
        n = peer.uploads
        tmp.write_bytes(b"atomic")
        assert tmp.read_bytes() == b"atomic" and peer.uploads == n
        tmp.replace(original)
        assert peer.nodes["/project.txt"].data == b"atomic" and peer.uploads == n + 1
        assert not tmp.exists() and not list(data.glob("pending/*/data"))
        print("OK editor scratch name stayed local, published once at rename")
        # A metadata refresh alone doesn't mean the editor read the new version.
        assert original.read_bytes() == b"atomic"
        with peer.lock:
            peer.nodes["/project.txt"].update(b"other device")
        call("list",path="/",refresh=True)
        fails(lambda: original.write_bytes(b"wrong version"), errno.ESTALE, errno.EIO)
        assert peer.nodes["/project.txt"].data == b"other device" and peer.uploads == n+1
        assert original.read_bytes() == b"other device"
        print("OK stale editor cannot truncate a newer revision even after a listing refresh")
        # Race a remote edit against fsync and then lose an upload receipt.
        f = original.open("wb", buffering=0)
        f.write(b"keep this local")
        with peer.lock:
            peer.nodes["/project.txt"].update(b"another user")
        fails(lambda: os.fsync(f.fileno()), errno.ESTALE, errno.EIO)
        fails(f.close, errno.ESTALE, errno.EIO)
        assert peer.nodes["/project.txt"].data == b"another user" and peer.uploads == n + 1
        peer.lose_reply = True
        fails(lambda: (root / "receipt.txt").write_bytes(b"lost receipt"), errno.EIO)
        assert peer.uploads == n + 2 and peer.nodes["/receipt.txt"].data == b"lost receipt"
        call("unmount")
        assert not root.is_mount() and not read_only.is_mount() and not os.listdir(root)
        assert "/codes" not in peer.lists and not call("state")["tasks"]
        assert call("state")["pendingEdits"] == 2
        call("release")
        pending = {json.loads(p.read_text())["path"]:p.with_name("data").read_bytes()
                   for p in data.glob("pending/*/info.json")}
        assert pending == {"/project.txt":b"keep this local","/receipt.txt":b"lost receipt"}, pending
        print("OK conflict and lost receipt kept local, no retry, clean unmount, no full scan")


def interrupted_edit():
    # Signal the isolated service with an open writer. The draft must still
    # be discoverable after restart, with no automatic upload or retry.
    with connect["setup"](peer_factory=LazyPeer) as (peer, env, _, home):
        app = connect["APP"]
        data = home / "data/pinedock-v2"
        version = subprocess.check_output([app,"--version"],env=env,text=True).split()[-1]
        daemon = subprocess.Popen([app,"--daemon"],env=env)
        try:
            path = data / "service.sock"
            fx["wait_for"](path.is_socket)
            with socket.socket(socket.AF_UNIX) as conn:
                conn.settimeout(12)
                conn.connect(str(path))
                fx["exchange"](conn,[version,{"Attach":None}])
                def call(action, **args):
                    return fx["exchange"](conn,[action,args])
                connect["authenticate"](call,peer)
                link = dict(space="9", mode="lazy", path="/", name="Personal")
                call("choose_spaces",ids=["9"],folders=[link],readOnly=False)
                call("mount")
                path = home / "PineDock/Personal/in-progress.txt"
                fd = os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
                try:
                    os.write(fd,b"recover me")
                    with socket.socket(socket.AF_UNIX) as ctrl:
                        ctrl.settimeout(5)
                        ctrl.connect(str(data/"service.sock"))
                        fx["exchange"](ctrl,[version,"Stop"],error=True)
                    assert call("state")["mounted"]
                    daemon.terminate()
                    assert daemon.wait(timeout=10) == 0
                finally:
                    try:
                        os.close(fd)
                    except OSError:
                        pass
        finally:
            if daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=10)
        with connect["service"](env) as call:
            state=call("state")
            assert state["pendingEdits"]==1 and not state["online"] and not state["mounted"]
            assert Path(state["recoveryFolder"])==data/"pending"
            assert [p.read_bytes() for p in data.glob("pending/*/data")]==[b"recover me"]
            assert not peer.uploads and not peer.transfers
            print("OK explicit stop refused while editing, interrupted draft recovered offline after restart")


if __name__ == "__main__":
    # The mock peer and the test client share a process. Starting OpenSSL
    # from a server thread while fsync waits for a reply would inherit the
    # writer fd and re-enter FUSE flush on exec. Compute receipts up front.
    payloads = [PAYLOAD, b"Studio projects\n", b"Research notes\n", PAYLOAD[:2]+b"EDIT"+PAYLOAD[6:],
                b"new", b"new tail", b"new t", b"fresh", b"Fresh", b"FResh", b"hello",
                b"atomic", b"desktop edit",
                b"another user", b"lost receipt", b"other device"]
    receipts = {body:fx["checksum"](body) for body in payloads}
    with patch.dict(fx["File"].update.__globals__, checksum=receipts.__getitem__):
        test_mount()
        interrupted_edit()
