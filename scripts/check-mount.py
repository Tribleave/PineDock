#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Optional real-kernel FUSE check. Only a new temporary HOME and a TLS peer."""
import errno
import os
import random
import runpy
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

fixture = runpy.run_path(str(Path(__file__).with_name("check-sync.py")))


def exercise(conn, peer, directory, content):
    def call(action, **args):
        return fixture["exchange"](conn, [action, args])

    call("connect", host="127.0.0.1", username="fixture", password="synthetic-only",
         server_name="localhost", port=peer.server_address[1])
    point = directory.parent / "PineDock"
    assert Path(call("state")["mountpoint"]) == point
    assert not point.exists()
    call("mount")
    try:
        assert point.is_mount() and call("state")["mounted"]
        assert os.listdir(point) == ["project.bin"]
        item = point / "project.bin"
        assert item.stat().st_size == len(content)
        with item.open("rb"):
            pass
        assert not peer.transfers, "listing, stat or open downloaded the file"

        def chunk(offset):
            with item.open("rb") as stream:
                stream.seek(offset)
                assert stream.read(128) == content[offset:offset + 128]

        with ThreadPoolExecutor(6) as pool:
            list(pool.map(chunk, [1024, 102400, 0, 300, len(content) - 128, 0]))
        assert item.read_bytes() == content
        assert peer.transfers == [("full-down", len(content))], peer.transfers
        for operation in (lambda: item.write_bytes(b"denied"), item.unlink,
                          lambda: (point / "new").touch(), lambda: item.rename(point / "other")):
            try:
                operation()
            except OSError as e:
                assert e.errno in (errno.EROFS, errno.EPERM, errno.EACCES)
            else:
                raise AssertionError("the mount accepted a write")
        assert not peer.renames and not peer.failures
        assert item.read_bytes() == content and len(peer.transfers) == 1
    finally:
        try:
            call("unmount")
        finally:
            if point.is_mount():
                subprocess.run(["fusermount3", "-u", str(point)], check=True, timeout=8)
    assert not point.is_mount() and not call("state")["mounted"]
    assert not list(point.iterdir())
    print("Kernel FUSE verified: metadata only until read, 6 readers, 1 download, "
          "4 writes denied, clean unmount", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("This test requires Python assertions.")
    fixture["run"](fixture["Peer"], exercise, random.Random(13).randbytes(2 << 20))
