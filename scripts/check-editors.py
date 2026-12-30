#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Save through the kernel against a disposable loopback peer. No real accounts."""
import errno
import os
from pathlib import Path
import runpy
import shutil
import subprocess
from contextlib import contextmanager
from unittest.mock import patch

fixture = runpy.run_path(str(Path(__file__).with_name("check-lazy.py")))
connect, fx = fixture["connect"], fixture["fx"]
fails = fixture["fails"]
before = fixture["PAYLOAD"]
after = before.replace(b"PineDock", b"Modified")
other = b"changed by another device"


@contextmanager
def mounted():
    with connect["setup"](peer_factory=fixture["LazyPeer"]) as (peer, env, _, home):
        env.update(LC_ALL="C.UTF-8", GIO_USE_VFS="local")
        with connect["service"](env) as call:
            connect["authenticate"](call, peer)
            call("choose_spaces", ids=["9"], readOnly=False,
                 folders=[dict(space="9", mode="lazy", path="/", name="Personal")])
            call("mount")
            root = home/"PineDock/Personal"
            assert root.is_mount() and peer.server_address[0] == "127.0.0.1"
            doc = root/"project.txt"
            assert doc.read_bytes() == before
            yield peer, call, home, env, doc


def save(tool):
    with mounted() as (peer, call, home, env, doc):
        if tool in ("gio", "vim", "sed"):
            cmd = {
                "gio": ["gio", "save", str(doc)],
                "vim": ["vim", "-Nu", "NONE", "-i", "NONE", "-n", "-es", "-c",
                        "%s/PineDock/Modified/g", "-c", "wq", str(doc)],
                "sed": ["sed", "-i", "s/PineDock/Modified/g", str(doc)],
            }[tool]
            subprocess.run(cmd, env=env, cwd=home, check=True, timeout=20,
                           input=after if tool == "gio" else None)
        else:
            tmp = doc.with_name(tool)
            if tool.endswith(".tmp"):
                # Writer creates a zero-length sibling, reopens it, syncs,
                # and finally renames it over the original document.
                tmp.touch()
                assert peer.uploads == 0
                with tmp.open("r+b") as stream:
                    stream.write(after)
                    stream.flush()
                    os.fsync(stream.fileno())
            else:
                tmp.write_bytes(after)
            assert peer.uploads == 0 and tmp.read_bytes() == after
            os.replace(tmp, doc)
            assert not tmp.exists()
        assert doc.read_bytes() == after and peer.nodes["/project.txt"].data == after
        assert peer.uploads == 1 and not peer.renames and list(peer.nodes) == ["/project.txt"]
        assert not call("state")["pendingEdits"]
        data = home/"data/pinedock-v2"
        assert not list(data.glob("pending/*/data"))
        assert [p.read_bytes() for p in data.glob("history/*/data")] == [before]
        print("OK", tool, "one upload, original backed up, no intermediate publication", flush=True)


def race(kind):
    with mounted() as (peer, call, home, env, doc):
        tmp = doc.with_name("work-save.part")
        tmp.write_bytes(after)
        assert peer.uploads == 0
        if kind == "replace":
            peer.nodes["/project.txt"] = fx["File"](404, other)
        elif kind == "change":
            peer.nodes["/project.txt"].update(other)
        elif kind == "remove":
            del peer.nodes["/project.txt"]
        elif kind == "receipt":
            peer.lose_reply = True
        else:
            raise AssertionError(kind)
        fails(lambda: os.replace(tmp, doc), errno.ESTALE, errno.EIO)
        # Editors may attempt to write the original in place on a failed
        # rename. Never allow this fallback to bypass an unresolved save.
        fails(lambda: doc.write_bytes(b""), errno.ESTALE, errno.EIO, errno.EBUSY)
        assert peer.uploads == int(kind == "receipt") and not peer.renames
        assert "/work-save.part" not in peer.nodes
        if kind == "remove":
            assert not peer.nodes
        else:
            assert peer.nodes["/project.txt"].data == (after if kind == "receipt" else other)
        row, = call("recovery_list")
        assert row["path"] == "/project.txt" and row["size"] == len(after)
        assert row["phase"] == ("unconfirmed" if kind == "receipt" else "conflict")
        copy = home/"copy.txt"
        call("recovery_keep", id=row["id"], dest=str(copy))
        assert copy.read_bytes() == after and not call("recovery_list")
        print("OK", kind, "preserve the remote state and edited bytes without fallback or retry", flush=True)


def ordinary_names():
    with mounted() as (peer, call, home, env, doc):
        # Name shape alone is insufficient to classify a GNU sed scratch file.
        normal = doc.with_name("sedA1b2C3")
        normal.write_bytes(after)
        assert peer.nodes["/sedA1b2C3"].data == after
        fails(lambda: os.replace(normal, doc), errno.EEXIST)
        assert peer.nodes["/project.txt"].data == before
        peer.nodes["/exists.part"] = fx["File"](404, before)
        call("list", path="/", refresh=True)
        existing = doc.with_name("exists.part")
        assert existing.read_bytes() == before
        existing.write_bytes(after)
        assert peer.nodes["/exists.part"].data == after
        fails(lambda: os.replace(existing, doc), errno.EEXIST)
        tmp = doc.with_name("abandoned.tmp")
        tmp.write_bytes(after)
        call("unmount")
        draft, = call("recovery_list")
        assert draft["path"] == "/abandoned.tmp" and draft["size"] == len(after)
        assert "/abandoned.tmp" not in peer.nodes
        print("OK normal names cannot replace an existing document. Unfinished temporary file preserved.")


if __name__ == "__main__":
    # Precompute mock receipts before the Python process holds any FUSE fd.
    samples = [before, after, other, b"", b"Studio projects\n", b"Research notes\n"]
    receipts = {body: fx["checksum"](body) for body in samples}
    with patch.dict(fx["File"].update.__globals__, checksum=receipts.__getitem__):
        for tool in ("sed", "work-save.part", "lu1234abcd.tmp", ".save.tmp", "gio", "vim"):
            if tool in ("gio", "vim") and not shutil.which(tool):
                print("SKIP", tool, "not installed")
                continue
            save(tool)
        for case in ("change", "replace", "remove", "receipt"):
            race(case)
        ordinary_names()
