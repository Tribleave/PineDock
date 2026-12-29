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
            rows = [dict(n.node(p), name=Path(p).name, parent_id="100" if path == "/" else self.dirs[path]["file_id"]) for p, n in self.nodes.items()
                    if str(Path(p).parent) == path]
            rows.extend(n for p, n in self.dirs.items() if str(Path(p).parent) == path)
            return dict(total_count=len(rows), node_list=rows)
        if action == "download" and request["path"] == "id:102":
            return super().serve(cmd, request)
        if action == "rename" and request["src_path"] in self.dirs:
            src, dst = request["src_path"], request["dst_path"]
            assert view == 9 and dst not in self.dirs and dst not in self.nodes
            node = self.dirs.pop(src)
            assert request["sync_id"] == node["sync_id"] and request["max_id"] == node["max_id"]
            self.renames.append((src, dst))
            self.dirs[dst] = dict(node, path=dst, name=Path(dst).name,
                                  sync_id=node["sync_id"] + 1, max_id=node["max_id"] + 1)
            for path in list(self.nodes):
                if path.startswith(src + "/"):
                    self.nodes[dst + path[len(src):]] = self.nodes.pop(path)
            return self.dirs[dst]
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
        fails((root / "notes").rmdir, errno.ENOTEMPTY)
        assert peer.nodes["/project.txt"].data == expected and "/codes" not in peer.lists
        print("OK create, append, truncate, nested create, rename, no rename-over or nonempty rmdir")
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
        assert call("folder_changes")["pendingEdits"] == 2
        call("release")
        pending = {json.loads(p.read_text())["path"]:p.with_name("data").read_bytes()
                   for p in data.glob("pending/*/info.json")}
        assert pending == {"/project.txt":b"keep this local","/receipt.txt":b"lost receipt"}, pending
        print("OK conflict and lost receipt kept local, no retry, clean unmount, no full scan")


def test_recycle():
    with connect["setup"](peer_factory=LazyPeer) as (peer, env, _, home), connect["service"](env) as call:
        connect["authenticate"](call, peer)
        links = [dict(space="9", mode="lazy", path="/", name="Personal"),
                 dict(space="10", mode="mount", path="/", name="Studio")]
        call("choose_spaces", ids=["9", "10"], folders=links, readOnly=False)
        call("mount")
        root = home / "PineDock/Personal"
        original = root / "project.txt"
        ro = home / "PineDock/Studio/project.txt"
        fails(ro.unlink, errno.EROFS, errno.EACCES)
        def row(path):
            return next(x for x in call("list", path="/", refresh=True)["entries"] if x["path"] == path)
        def request(path, op, name=None):
            args = dict(folder=0, space="9", path=path, rev=row(path)["rev"], op=op)
            if name is not None:
                args["name"] = name
            return args
        old = request("/project.txt", "recycle")
        for changes in (dict(folder=1), dict(space="10"), dict(rev="wrong"), dict(path="/"),
                        dict(op="rename", name="../bad"), dict(op="restore", name="fake")):
            call("item_change", error=True, **dict(old, **changes))
        assert not peer.renames
        assert original.stat().st_size == len(PAYLOAD)
        original.unlink()
        assert not original.exists() and len(peer.renames) == 1
        src, recovery = peer.renames[-1]
        assert src == "/project.txt" and recovery.startswith("/.pinedock-recycle-")
        assert peer.nodes[recovery].data == PAYLOAD and not peer.transfers
        fails((root / recovery[1:]).unlink, errno.EPERM)
        call("item_change", **request(recovery, "restore", "project.txt"))
        assert original.stat().st_size == len(PAYLOAD) and "/project.txt" in peer.nodes
        call("item_change", error=True, **old)
        print("OK kernel unlink recycled one file, desktop restored it, no content download")
        current = request("/project.txt", "recycle")
        with peer.lock:
            peer.nodes["/project.txt"].update(b"other device")
        call("item_change", error=True, **current)
        assert len(peer.renames) == 2 and peer.nodes["/project.txt"].data == b"other device"
        assert original.read_bytes() == b"other device"
        call("item_change", **request("/project.txt", "rename", "notes.txt"))
        call("item_change", **request("/notes.txt", "recycle"))
        hidden = peer.renames[-1][1]
        (root / "notes.txt").write_bytes(b"fresh")
        restore = request(hidden, "restore", "notes.txt")
        call("item_change", error=True, **restore)
        assert peer.nodes["/notes.txt"].data == b"fresh" and peer.nodes[hidden].data == b"other device"
        call("item_change", **dict(restore, name="recovered.txt"))
        assert peer.nodes["/recovered.txt"].data == b"other device"
        print("OK changed revision rejected, restore won't overwrite, new restore name accepted")
        call("item_change", op="mkdir", path="/", name="empty", folder=0, space="9")
        empty = root / "empty"
        assert empty.is_dir()
        empty.rmdir()
        assert not empty.exists() and peer.renames[-1][1].endswith("-empty")
        # Move an intact folder as one item without scanning the subtree.
        call("item_change", **request("/codes", "recycle"))
        hidden_dir = peer.renames[-1][1]
        assert "/codes" not in peer.dirs and hidden_dir in peer.dirs and "/codes" not in peer.lists
        call("item_change", **request(hidden_dir, "restore", "codes"))
        assert "/codes" in peer.dirs and "/codes" not in peer.lists
        print("OK empty rmdir, reversible directory move, no tree scan")
        # Use the native GIO implementation, with no access to the user's
        # real trash, desktop bus or network-backed GVFS locations.
        runtime = home / "gio-runtime"
        runtime.mkdir(mode=0o700)
        isolated = dict(env, XDG_RUNTIME_DIR=str(runtime), GIO_USE_VFS="local",
                        DBUS_SESSION_BUS_ADDRESS="", LC_ALL="C.UTF-8")
        trash = root / f".Trash-{os.getuid()}"
        target = root / "notes.txt"
        alias = trash / "files/notes.txt"
        info = trash / "info/notes.txt.trashinfo"
        counts = (len(peer.transfers), peer.uploads, len(peer.renames))
        subprocess.run(["gio", "trash", str(target)], env=isolated, timeout=15, check=True)
        assert not target.exists() and alias.is_file() and info.is_file()
        assert "Path=notes.txt" in info.read_text() and alias.stat().st_size == 5
        assert (len(peer.transfers), peer.uploads, len(peer.renames)) == (*counts[:2], counts[2]+1)
        assert not any(".Trash" in p for p in peer.nodes)
        fails(alias.unlink, errno.EPERM, errno.EACCES)
        fails(info.unlink, errno.EPERM)
        fails(lambda: info.write_text("not valid"), errno.EPERM)
        call("unmount")
        call("mount")
        assert alias.read_bytes() == b"fresh"
        fails(lambda: alias.rename(root / "recovered.txt"), errno.EEXIST)
        alias.rename(target)
        assert not alias.exists() and not info.exists()
        assert target.read_bytes() == b"fresh" and len(peer.renames) == counts[2]+2
        print("OK gio trash → remount → restore, protected metadata and no hidden uploads")
        trash_source = peer.renames[-1][0]
        path = root / "写入测试"
        path.write_bytes(b"")
        assert path.is_file() and path.stat().st_size == 0
        before = len(peer.renames)
        peer.lose_reply = True
        fails(path.unlink, errno.EIO)
        assert len(peer.renames) == before + 1 and peer.nodes[peer.renames[-1][1]].data == b""
        assert not path.exists()
        call("unmount")
        assert len(peer.renames) == before + 1 and not root.is_mount()
        assert [Path(src).name for src, _ in peer.renames] == [
            "project.txt", recovery[1:], "project.txt", "notes.txt", hidden[1:],
            "empty", "codes", hidden_dir[1:], "notes.txt", trash_source[1:], "写入测试"]
        peer.renames.clear()
        print("OK lost recycle receipt kept empty file recoverable without resending")


def test_kio(helper):
    # No desktop bus, clipboard, real profile or NAS. Run this separately
    # from GIO so KDE must discover a fresh mount on its own.
    with connect["setup"](peer_factory=LazyPeer) as (peer, env, _, home), connect["service"](env) as call:
        connect["authenticate"](call, peer)
        link = dict(space="9", mode="lazy", path="/", name="Personal")
        call("choose_spaces", ids=["9"], folders=[link], readOnly=False)
        call("mount")
        root = home / "PineDock/Personal"
        runtime = home / "runtime"
        runtime.mkdir(mode=0o700)
        for part in ("files", "info"):
            (home / "data/Trash" / part).mkdir(mode=0o700, parents=True)
        isolated = dict(env, XDG_RUNTIME_DIR=str(runtime), QT_QPA_PLATFORM="offscreen",
                        KDE_FORK_SLAVES="1", QT_FORCE_STDERR_LOGGING="1", LC_ALL="C.UTF-8")
        for name in ("project.txt", "空文件", "新建目录"):
            path = root / name
            if name == "空文件":
                path.write_bytes(b"")
            elif name == "新建目录":
                path.mkdir()
            original = (peer.dirs["/" + name]["file_id"] if name == "新建目录"
                        else peer.nodes["/" + name])
            snapshot = len(peer.transfers), peer.uploads
            assert path.exists()
            subprocess.run(["dbus-run-session", "--", helper, str(path)], env=isolated, timeout=25, check=True)
            assert (len(peer.transfers),peer.uploads) == snapshot
            assert len(peer.renames) == 2 and peer.renames[0][0] == "/" + name
            assert peer.renames[0][1].startswith("/.pinedock-recycle-")
            assert peer.renames[1] == peer.renames[0][::-1]
            assert path.exists()
            if name == "新建目录":
                assert path.is_dir() and peer.dirs["/" + name]["file_id"] == original
            else:
                assert peer.nodes["/" + name] is original
            peer.renames.clear()
        call("unmount")
        print("OK KDE KIO trash and restore, regular/empty files and a Unicode folder, no body transfers")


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
                b"atomic", b"desktop edit", b"",
                b"another user", b"lost receipt", b"other device"]
    receipts = {body:fx["checksum"](body) for body in payloads}
    with patch.dict(fx["File"].update.__globals__, checksum=receipts.__getitem__):
        test_mount()
        test_recycle()
        if helper := os.environ.get("PINEDOCK_KIO_TEST"):
            test_kio(helper)
        interrupted_edit()
