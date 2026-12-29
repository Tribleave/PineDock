#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Drive the shipped Ratatui terminal through a pseudo-terminal and local TLS."""
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import runpy
import select
import struct
import subprocess
import termios
import time

fixture = runpy.run_path(str(Path(__file__).with_name("check-connect.py")))


def exercise():
    with fixture["setup"]() as (peer, env, _, home):
        env.update(TERM="xterm-256color", LC_ALL="C.UTF-8")
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 140, 0, 0))
        child = subprocess.Popen([fixture["APP"], "--tui"], env=env, stdin=slave, stdout=slave,
                                 stderr=slave)
        os.close(slave)
        output = bytearray()
        prefs = home / "data/pinedock-v2/preferences.json"

        def read():
            if select.select([master], [], [], .05)[0]:
                try:
                    output.extend(os.read(master, 65536))
                except OSError as exc:
                    if exc.errno != errno.EIO:
                        raise

        def displayed(label):
            plain = re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", bytes(output))
            return label.encode() in plain

        def wait(label):
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline and child.poll() is None:
                read()
                if displayed(label):
                    return
            raise AssertionError((label, peer.commands, child.poll(), output[-1200:]))

        def send(data):
            output.clear()
            os.write(master, data)

        try:
            wait("Host / IP")
            assert not peer.commands
            assert not displayed("Two-step verification")
            peer.challenge = True
            send(b"localhost\t\x15" + str(peer.server_address[1]).encode()
                 + b"\texample\tfixture\t\r")
            wait("Two-step verification")
            assert not displayed("fixture") and peer.auths == 1
            send(b"123452\r")
            wait("Research")
            assert not displayed("fixture") and not displayed("123452")
            assert peer.auths == 2 and not peer.views and not peer.transfers
            send(b"j j \r")
            wait("Folder settings")
            assert not peer.transfers and not peer.views
            # Research is read-only. Scan the list and assign two other
            # modes to the first two spaces before entering the library.
            send(b"jj5")
            wait("read-only")
            send(b"3k5e")
            wait("Local folder name")
            send(b"\t\x15Projects\r")
            wait("Projects")
            send(b"k3\r")
            wait("project.txt")
            assert not displayed("Run once") and not peer.transfers
            saved = json.loads(prefs.read_text())
            assert len(saved["spaces"]) == 3 and not peer.transfers
            assert [l["mode"] for l in saved["links"]] == ["browse","sync","browse"]
            assert saved["links"][1]["name"] == "Projects"
            assert not (home / "PineDock/Projects/project.txt").exists()
            assert "fixture" not in str(saved) and "123452" not in str(saved)
            send(b"?")
            wait("Browse")
            send(b"\x1b")
            wait("project.txt")
            send(b"C\x158\r")
            wait("Connection limit saved")
            assert json.loads(prefs.read_text())["channels"] == 8
            send(b"L")
            wait("语言已更新")
            send(b"L")
            wait("Language updated")
            assert json.loads(prefs.read_text())["language"] == "en"
            send(b"M")
            wait("Folder settings")
            assert not peer.transfers
            send(b"jy")
            wait("Run once")
            assert not peer.transfers and not (home / "PineDock/Projects/project.txt").exists()
            send(b"\x1b")
            wait("project.txt")
            send(b"q")
            assert child.wait(timeout=6) == 0
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=6)
            os.close(master)
        print("Terminal sign-in, private input, three spaces, help, mappings, language and channels verified.")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("This test requires Python assertions.")
    exercise()
