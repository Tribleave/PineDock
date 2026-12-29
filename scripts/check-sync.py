#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Exercise the unmodified daemon on loopback. Requires OpenSSL 3 and rdiff.

No NAS, persisted profile, production certificate, or real login is used.
This is a synthetic peer for one candidate wire format, not hardware proof.
"""
import copy
import json
import os
import random
import socket
import socketserver
import ssl
import subprocess
import tempfile
import threading
import time
import traceback
from collections import Counter
from pathlib import Path

APP = Path(__file__).resolve().parents[1] / "pinedock-linux"
END = object()


def read(f, size):
    data = f.read(size)
    if len(data) != size:
        raise EOFError
    return data


def number(f, size):
    return int.from_bytes(read(f, size), "big")


def encode(value):
    if isinstance(value, str):
        data = value.encode()
        return b"\x10" + len(data).to_bytes(2, "big") + data
    if isinstance(value, int):
        return b"\x01\x08" + value.to_bytes(8, "big")
    if isinstance(value, bytes):
        return b"\x30" + len(value).to_bytes(8, "big") + value
    if isinstance(value, list):
        return b"A" + b"".join(map(encode, value)) + b"@"
    if isinstance(value, dict):
        return b"B" + b"".join(encode(k) + encode(v) for k, v in value.items()) + b"@"
    raise ValueError(type(value))


def decode(f, level=0):
    assert level < 32
    tag = number(f, 1)
    if tag == 0x40:
        return END
    if tag == 0:
        assert number(f, 1) == 0
        return None
    if tag == 1:
        return number(f, number(f, 1))
    if tag == 0x10:
        return read(f, number(f, 2)).decode()
    if tag == 0x30:
        size = number(f, 8)
        assert size <= 128 << 20
        return read(f, size)
    if tag == 0x41:
        result = []
        while (item := decode(f, level + 1)) is not END:
            result.append(item)
        return result
    if tag == 0x42:
        result = {}
        while (key := decode(f, level + 1)) is not END:
            result[key] = decode(f, level + 1)
        return result
    raise ValueError(tag)


def rdiff(base, payload, apply=False):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        (d / "base").write_bytes(base)
        (d / "input").write_bytes(payload)
        if apply:
            subprocess.run(["rdiff", "patch", "base", "input", "output"], cwd=d, check=True)
        else:
            subprocess.run(["rdiff", "signature", "base", "sig"], cwd=d, check=True)
            subprocess.run(["rdiff", "delta", "sig", "input", "output"], cwd=d, check=True)
        return (d / "output").read_bytes()


def checksum(payload):
    # Only for the wire checksum required by this fixture's content receipts.
    return subprocess.check_output(
        ["openssl", "dgst", "-provider", "legacy", "-md4", "-binary"], input=payload
    ).hex()


def certificates(d):
    def run(*args):
        subprocess.run(["openssl", *args], check=True, cwd=d, capture_output=True)

    keygen = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc"]
    run("req", "-x509", "-days", "1", *keygen, "-subj", "/CN=PineDock Fixture",
        "-addext", "basicConstraints=critical,CA:TRUE", "-keyout", "ca.key", "-out", "ca.crt")
    run("req", "-new", *keygen, "-subj", "/CN=localhost", "-keyout", "peer.key", "-out", "peer.csr")
    (d / "ext").write_text("subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n")
    run("x509", "-req", "-in", "peer.csr", "-CA", "ca.crt", "-CAkey", "ca.key",
        "-days", "1", "-extfile", "ext", "-out", "peer.crt")
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(d / "peer.crt", d / "peer.key")
    return ctx


class File:
    def __init__(self, fid, data):
        self.fid = str(fid)
        self.rev = 0
        self.old = b""
        self.data = b""
        self.update(data)

    def update(self, data):
        self.rev += 1
        self.old, self.data = self.data, data
        self.digest = checksum(data)

    def node(self, path):
        return dict(file_id=self.fid, node_id=1000 + int(self.fid), sync_id=self.rev,
                    max_id=self.rev, file_type="file", is_removed=False, path=path,
                    name=path[1:], file_hash=self.digest, file_size=len(self.data), mtime=1700000000)

    def reply(self, body=None, delta=False):
        file = dict(hash=self.digest, size=len(self.data))
        if body is not None:
            file.update(data=body, is_delta=delta, refer=False)
        if delta:
            file.update(size=len(body), real_size=len(self.data), base_size=len(self.old))
        return dict(file_id=self.fid, sync_id=self.rev, max_id=self.rev, file=file)


class Peer(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, directory, initial):
        self.tls = certificates(directory)
        self.nodes = {"/project.bin": File(101, initial)}
        self.lock = threading.RLock()
        self.transfers = []
        self.renames = []
        self.failures = []
        self.event_reads = 0
        self.events = []
        self.patch_mode = "supported"
        self.lose_reply = False
        super().__init__(("127.0.0.1", 0), Handler)

    def serve(self, cmd, request):
        if cmd == 0x19:
            return dict(database_restore_id="local-fixture", package_version=dict(build=17892))
        if cmd == 0x12:
            return dict(session="fixture")
        if cmd == 0x0E:
            return dict(alive=150)
        assert cmd in (1, 0x1A)
        action = request["action"]
        if action == "query_user_info":
            return dict(enable_mydrive=1, view_list=[dict(name="home", view_id=9, node_id=99,
                        privilege="read-write", disable_download=0)])
        if action == "list_team_folder":
            return dict(view_list=[])
        if action == "list":
            assert request["path"] == "/"
            rows = [n.node(p) for p, n in self.nodes.items()]
            return dict(total_count=len(rows), node_list=rows)
        if action == "pull_event":
            assert request["view_id"] == 9 and request["node_id"] == 99
            if request["recursive"]:
                self.event_reads += 1
            else:
                assert request["path"] == "/" and request["sync_id"] == 0
            root = dict(path="/", type="modify", file_id="100", sync_id=1,
                        file=dict(parent_id="0", file_type="dir", file_hash="", file_size=0,
                                  is_removed=False, max_id=1, mtime=1))
            rows = [e for e in [root, *self.events] if e["sync_id"] > request["sync_id"]]
            return dict(next_sync_id=1 + len(self.events), event_list=rows)
        if action == "rename":
            src, dst = request["src_path"], request["dst_path"]
            node = self.nodes[src]
            assert request["view_id"] == 9 and dst not in self.nodes
            assert request["sync_id"] == request["max_id"] == node.rev
            self.renames.append((src, dst))
            self.nodes[dst] = self.nodes.pop(src)
            node.rev += 1
            if self.lose_reply:
                self.lose_reply = False
                return None
            return dict(node.node(dst), parent_id="100")
        assert action in ("download", "upload"), action
        addr = request["path"]
        if addr.startswith("id:100/"):
            assert action == "upload" and request["sync_id"] == request["max_id"] == 0
            path = addr.removeprefix("id:100")
            assert path not in self.nodes and not request["file"]["is_delta"]
            data = request["file"]["data"]
            node = File(102 + len(self.nodes), data)
            assert node.digest == request["file"]["hash"]
            self.nodes[path] = node
            self.transfers.append(("create", len(data)))
            return node.reply()
        node = next(n for n in self.nodes.values() if addr == "id:" + n.fid)
        sync = request["sync_id"]
        assert sync == request["max_id"]
        if action == "download":
            assert request["target_sync_id"] == node.rev
            if sync:
                assert sync + 1 == node.rev
                data = rdiff(node.old, node.data)
                if self.patch_mode == "damaged":
                    data = data[:-1] + b"\xff"
                if self.patch_mode == "unknown":
                    data = b"????" + data[4:]
                self.transfers.append(("patch-down", len(data)))
                return node.reply(data, True)
            self.transfers.append(("full-down", len(node.data)))
            return node.reply(node.data)
        assert sync == node.rev and request["conflict_policy"] == "overwrite_client"
        f = request["file"]
        assert f["size"] == len(f["data"])
        if f["is_delta"]:
            assert f["base_size"] == len(node.data)
            result = rdiff(node.data, f["data"], apply=True)
            assert len(result) == f["real_size"]
            self.transfers.append(("patch-up", len(f["data"])))
        else:
            result = f["data"]
            self.transfers.append(("full-up", len(result)))
        assert checksum(result) == f["hash"]
        node.update(result)
        return node.reply()


# Keep enough files to cross two 1,000-entry page boundaries. Reuse
# sample contents but give every file an independent persistent identity.
TREE_SIZE = 2785


class TreePeer(Peer):
    def __init__(self, directory, initial):
        super().__init__(directory, initial)
        self.nodes.clear()
        self.path = "/codes"
        self.rev = 1
        self.pages = Counter()
        self.link = None
        self.children = {}
        samples = [
            File(9000 + i, f"// sample {i}\nint main(){{return {i};}}\n".encode())
            for i in range(32)
        ]
        for i in range(TREE_SIZE):
            n = copy.copy(samples[i % len(samples)])
            n.fid = str(5000 + i)
            self.children[f"{i:04d}.cpp"] = n
            self.nodes["id:" + n.fid] = n

    def folder(self):
        return dict(file_id="111", node_id=1111, sync_id=self.rev, max_id=self.rev,
                    file_type="dir", is_removed=False, path=self.path, name=self.path[1:],
                    parent_id="100", file_hash="", file_size=0, mtime=1700000000)

    def serve(self, cmd, request):
        action = request.get("action", "")
        if action == "list":
            path = request["path"]
            assert request["view_id"] == 9 and request["merge_local"] == 0
            criteria = request["search_criteria"]
            offset, limit = criteria["offset"], criteria["limit"]
            assert limit == 1000
            self.pages[(path, offset)] += 1
            link = None
            if self.link and Path(self.link).parent == Path(path):
                link = dict(self.folder(), file_id="4900", node_id=5900, file_type="symlink",
                            path=self.link, name=Path(self.link).name,
                            parent_id="100" if path == "/" else "111")
            if path == "/":
                rows = [self.folder()] + ([link] if link else [])
                return dict(total_count=len(rows), node_list=rows)
            assert path == self.path
            page = list(self.children.items())[offset:offset + limit]
            nodes = [
                dict(n.node(self.path + "/" + name), name=name, parent_id="111")
                for name, n in page
            ]
            if link and offset <= TREE_SIZE < offset + limit:
                nodes.append(link)
            return dict(total_count=TREE_SIZE + int(link is not None), node_list=nodes)
        if action == "rename":
            assert request["src_path"] == self.path and request["dst_path"] == "/archive"
            assert request["view_id"] == 9 and request["sync_id"] == request["max_id"] == self.rev
            self.renames.append((self.path, request["dst_path"]))
            self.path = request["dst_path"]
            self.rev += 1
            return self.folder()
        if action == "download":
            n = self.nodes[request["path"]]
            assert request["target_sync_id"] == n.rev and request["sync_id"] == 0
            self.transfers.append(n.fid)
            return n.reply(n.data)
        assert action not in ("remove", "upload", "delete", "mkdir")
        return super().serve(cmd, request)


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        conn = self.request
        conn.settimeout(120)
        try:
            with conn.makefile("rb") as f:
                assert read(f, 8)[5] == 0x16 and decode(f)["action"] == "encrypt_channel"
                conn.sendall(encode({}))
            with self.server.tls.wrap_socket(conn, server_side=True) as tls, tls.makefile("rb") as f:
                while True:
                    header = read(f, 8)
                    request = decode(f)
                    with self.server.lock:
                        reply = self.server.serve(header[5], request)
                    if reply is None:
                        return
                    tls.sendall(encode(reply))
        except (EOFError, ConnectionResetError, BrokenPipeError):
            pass
        except ssl.SSLError as e:
            if "ALERT" not in str(e):
                self.server.failures.append(traceback.format_exc())
        except Exception:
            self.server.failures.append(traceback.format_exc())
            traceback.print_exc()


def exchange(conn, value, error=False):
    payload = json.dumps(value).encode()
    conn.sendall(len(payload).to_bytes(4, "big") + payload)
    with conn.makefile("rb") as f:
        reply = json.loads(read(f, number(f, 4)))
    key = "Err" if error else "Ok"
    if key not in reply:
        raise AssertionError((value[0], reply))
    return reply[key]


def wait_for(ready, timeout=15):
    until = time.monotonic() + timeout
    while not ready():
        if time.monotonic() > until:
            raise TimeoutError("the daemon did not reach the expected state")
        time.sleep(0.1)


def exercise(conn, peer, directory, initial):
    def call(action, **args):
        return exchange(conn, [action, args])

    def plan():
        return call("sync_plan", path="/", local=str(directory))

    def apply(p, **options):
        return call("sync_apply", id=p["id"], auto=False, **options)

    login = dict(host="127.0.0.1", username="fixture", password="synthetic-only", readOnly=False,
                 server_name="localhost", port=peer.server_address[1])
    exchange(conn, ["connect", dict(login, server_name="wrong.invalid")], error=True)
    call("connect", **login)
    assert call("state")["writable"]
    file = directory / "project.bin"
    assert apply(plan())["downloaded"] == 1
    assert file.read_bytes() == initial

    # Remote edit first. Stock rdiff creates the patch. The client may learn
    # this layout only after checking the complete, reconstructed file.
    remote = initial[:65536] + b"x" * 4096 + initial[69632:]
    with peer.lock:
        peer.nodes["/project.bin"].update(remote)
    result = apply(plan())
    assert result["deltaDownloads"] == 1
    assert file.read_bytes() == remote
    assert peer.transfers[-1][0] == "patch-down"

    # Local save. Stock rdiff applies PineDock's patch. The client must also
    # validate an independent readback patch against the prior backup.
    local = remote[:119000] + b"d" * 4096 + remote[123096:]
    file.write_bytes(local)
    peer.transfers.clear()
    result = apply(plan())
    assert result["deltaUploads"] == 1 and result["deltaDownloads"] == 2
    assert peer.nodes["/project.bin"].data == local
    assert [kind for kind, n in peer.transfers] == ["patch-down", "patch-up", "patch-down"]
    total = sum(n for _, n in peer.transfers)
    assert 3 * len(local) - total == result["savedBytes"]
    print("TLS update", peer.transfers, "total", total, "saved", result["savedBytes"], flush=True)
    history = directory / ".pinedock-history"
    backups = [f.read_bytes() for f in history.glob("*/project.bin")]
    assert initial in backups and remote in backups

    # History is optional. Damaging it cannot bypass a fresh, complete NAS
    # backup or cause the client to use the wrong bytes as a patch basis.
    previous = next(f for f in history.glob("*/project.bin") if f.read_bytes() == remote)
    previous.write_bytes(b"damaged" + remote[7:])
    other = local[:524288] + b"y" * 4096 + local[528384:]
    file.write_bytes(other)
    peer.transfers.clear()
    result = apply(plan())
    assert result["deltaUploads"] == result["deltaDownloads"] == 1
    assert peer.nodes["/project.bin"].data == other
    assert [kind for kind, _ in peer.transfers] == ["full-down", "patch-up", "patch-down"]
    assert any(f.read_bytes() == local for f in history.glob("*/project.bin"))
    print("damaged basis ignored, full backup verified", flush=True)

    # A corrupt patch must fail closed. A different, unrecognised format
    # permits one whole-file read of the exact same advertised revision.
    latest = other[:16384] + b"n" * 4096 + other[20480:]
    with peer.lock:
        peer.nodes["/project.bin"].update(latest)
        peer.patch_mode = "damaged"
        peer.transfers.clear()
    exchange(conn, ["sync_apply", dict(id=plan()["id"], auto=False)], error=True)
    assert file.read_bytes() == other
    assert [k for k, _ in peer.transfers] == ["patch-down"]
    with peer.lock:
        peer.patch_mode = "unknown"
        peer.transfers.clear()
    assert apply(plan())["downloaded"] == 1
    assert file.read_bytes() == latest
    assert [k for k, _ in peer.transfers] == ["patch-down", "full-down"]
    peer.patch_mode = "supported"
    print("corrupt patch rejected, different format fetched whole once", flush=True)

    # Recycle and rename do not send a second file, require an explicit
    # selection, and never invoke a permanent remove operation.
    (directory / "note.txt").write_bytes(b"keep")
    assert apply(plan())["uploaded"] == 1
    (directory / "note.txt").rename(directory / "moved.txt")
    p = plan()
    assert p["reviews"][0]["action"] == "rename_remote"
    assert apply(p)["conflicts"] == 1 and not peer.renames
    p = plan()
    peer.lose_reply = True
    exchange(conn, ["sync_apply", dict(id=p["id"], auto=False, reviews=[0])], error=True)
    assert peer.renames == [("/note.txt", "/moved.txt")]
    # A fresh login with a new TLS session must reconcile, not resend.
    call("connect", **login)
    assert len(apply(plan())["moved"]) == 1
    assert len(peer.renames) == 1
    (directory / "moved.txt").unlink()
    p = plan()
    assert p["reviews"][0]["action"] == "recycle_remote"
    output = apply(p, reviews=[0])
    assert peer.nodes["/" + output["moved"][0]["to"]].data == b"keep"
    assert any(f.read_bytes() == b"keep" for f in history.glob("*/moved.txt"))
    assert not plan()["items"]
    print("lost rename receipt reconciled once, reversible recycle verified", flush=True)

    # The watch remains armed while the UI is idle.
    p = plan()
    task = call("sync_apply", id=p["id"], auto=True)
    wait_for(lambda: call("sync_status")["tasks"][0]["incremental"])
    pending = directory / "editor.txt"
    for data in [b"a", b"ab", b"final"]:
        pending.write_bytes(data)
    wait_for(lambda: "/editor.txt" in peer.nodes)
    assert peer.nodes["/editor.txt"].data == b"final"
    assert call("sync_status")["tasks"][0]["watching"]
    print("inotify, event bootstrap and isolated background service verified", flush=True)

    # Wait for the daemon's ordinary 30 s event poll without pressing refresh
    # or sending a manual sync command. A peer rename still needs consent.
    with peer.lock:
        changed = latest[:98304] + b"p" * 4096 + latest[102400:]
        project = peer.nodes["/project.bin"]
        project.update(changed)
        editor = peer.nodes.pop("/editor.txt")
        editor.rev += 1
        peer.nodes["/renamed.txt"] = editor
        peer.events = [
            dict(path="/project.bin", type="modify", file_id=project.fid, sync_id=2,
                 file=dict(project.node("/project.bin"), parent_id="100")),
            dict(path="/editor.txt", type="move", file_id=editor.fid, sync_id=3,
                 file=dict(editor.node("/renamed.txt"), parent_id="100"),
                 destination=dict(path="/renamed.txt", parent_ids=["100"])),
        ]
        before = peer.event_reads
        peer.transfers.clear()
    wait_for(lambda: peer.event_reads > before and file.read_bytes() == changed, timeout=65)
    status = call("sync_status")["tasks"][0]
    assert status["active"] and status["conflicts"] == 1 and status["downloaded"] == 1
    assert [kind for kind, _ in peer.transfers] == ["patch-down"]
    assert pending.read_bytes() == b"final" and not (directory / "renamed.txt").exists()
    review = call("sync_review", id=task["id"])
    assert review["reviews"][0]["action"] == "rename_local"
    result = call("sync_apply", id=review["id"], reviews=[0], auto=True)
    assert (directory / "renamed.txt").read_bytes() == b"final" and not pending.exists()
    assert call("sync_status")["tasks"][0]["conflicts"] == 0
    call("sync_stop", id=result["id"])
    assert not call("sync_status")["tasks"]
    assert not peer.failures, peer.failures
    print("remote cursor advanced, automatic delta received, reviewed local rename verified", flush=True)


def exercise_tree(conn, peer, directory, _initial):
    def call(action, **args):
        return exchange(conn, [action, args])

    def plan():
        return call("sync_plan", path="/", local=str(directory))

    def check_all(parent):
        for name, node in peer.children.items():
            assert (directory / parent / name).read_bytes() == node.data

    conn.settimeout(240)
    call("connect", host="127.0.0.1", username="fixture", password="synthetic-only", readOnly=False,
         server_name="localhost", port=peer.server_address[1])
    p = plan()
    assert p["download"] == TREE_SIZE + 1 and p["upload"] == p["conflicts"] == 0
    assert all(peer.pages[("/codes", i)] == 1 for i in (0, 1000, 2000))
    result = call("sync_apply", id=p["id"], auto=False)
    assert result["downloaded"] == TREE_SIZE + 1
    assert result["uploaded"] == result["conflicts"] == 0
    assert len(set(peer.transfers)) == len(peer.transfers) == TREE_SIZE
    check_all("codes")
    peer.transfers.clear()
    (directory / "codes").rename(directory / "archive")
    # A link that was not visible in the file browser can still occupy the
    # target or appear on the last page of the tree after the preview.
    for extra in ["/archive", "/codes/link"]:
        staged = plan()
        assert staged["reviewCount"] == 1
        peer.link = extra
        exchange(conn, ["sync_apply", dict(id=staged["id"], auto=False, reviews=[0])], error=True)
        assert not peer.renames and not peer.transfers
        peer.link = None
    peer.pages.clear()
    p = plan()
    assert p["download"] == p["upload"] == 0 and p["conflicts"] == p["reviewCount"] == 1
    assert p["reviews"][0]["count"] == TREE_SIZE + 1
    result = call("sync_apply", id=p["id"], auto=False, reviews=[0])
    assert result["moved"] == p["reviews"]
    assert result["uploaded"] == result["downloaded"] == result["conflicts"] == 0
    assert peer.renames == [("/codes", "/archive")] and not peer.transfers
    pages = sum(peer.pages.values())
    assert pages <= 18, peer.pages
    result = call("sync_apply", id=plan()["id"], auto=True)
    assert result["downloaded"] == result["uploaded"] == result["conflicts"] == 0
    for _ in range(4):
        result = call("sync_tick")
        assert result["downloaded"] == result["uploaded"] == result["conflicts"] == 0
        assert not peer.transfers and len(peer.renames) == 1
    check_all("archive")
    assert not (directory / "codes").exists()
    call("sync_stop")
    p = plan()
    assert p["items"] == [] and p["unchanged"] == TREE_SIZE + 1
    assert not peer.transfers and len(peer.renames) == 1 and not peer.failures
    print(f"{TREE_SIZE} files via TLS, late links blocked, {pages} listing pages for one reviewed rename, "
          "four full rescans, zero retransmissions", flush=True)


def run(peer_type, scenario, initial, setup=None):
    version = subprocess.check_output([APP, "--version"], text=True).split()[-1]
    with tempfile.TemporaryDirectory(prefix="pd-") as tmp:
        root = Path(tmp)
        folder = root / "pair"
        folder.mkdir()
        with peer_type(root, initial) as peer:
            thread = threading.Thread(target=peer.serve_forever, daemon=True)
            thread.start()
            env = dict(os.environ, HOME=tmp, DBUS_SESSION_BUS_ADDRESS="", XDG_DATA_HOME=str(root / "data"),
                       XDG_CACHE_HOME=str(root / "cache"), XDG_CONFIG_HOME=str(root / "config"),
                       SSL_CERT_FILE=str(root / "ca.crt"), SSL_CERT_DIR=str(root / "empty"))
            if setup:
                setup(root, env)
            daemon = subprocess.Popen([APP, "--daemon"], env=env)
            try:
                path = root / "data/pinedock-v2/service.sock"
                wait_for(path.is_socket)
                with socket.socket(socket.AF_UNIX) as conn:
                    conn.settimeout(90)
                    conn.connect(str(path))
                    exchange(conn, [version, {"Attach": None}])
                    scenario(conn, peer, folder, initial)
                subprocess.run([APP, "--stop-daemon"], check=True, env=env, timeout=10)
                assert daemon.wait(timeout=8) == 0
            finally:
                if daemon.poll() is None:
                    daemon.terminate()
                    daemon.wait(timeout=8)
                peer.shutdown()
                thread.join(timeout=3)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("This test requires Python assertions.")
    run(TreePeer, exercise_tree, b"")
    run(Peer, exercise, random.Random(42).randbytes(8 << 20))
