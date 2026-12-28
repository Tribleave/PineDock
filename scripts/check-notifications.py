#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Isolated session bus, TLS peer and fake public release feed. No real desktop."""
import json
import os
import runpy
import shutil
import socket
import subprocess
import threading
import time
from contextlib import contextmanager
from pathlib import Path

from gi.repository import Gio, GLib

fx = runpy.run_path(str(Path(__file__).with_name("check-sync.py")))
wait_for = fx["wait_for"]
exchange = fx["exchange"]
INTERFACE = "org.freedesktop.Notifications"
XML = """<node><interface name="org.freedesktop.Notifications">
<method name="GetServerInformation">
  <arg type="s" direction="out"/><arg type="s" direction="out"/>
  <arg type="s" direction="out"/><arg type="s" direction="out"/>
</method>
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="Notify">
  <arg type="s" direction="in"/><arg type="u" direction="in"/>
  <arg type="s" direction="in"/><arg type="s" direction="in"/>
  <arg type="s" direction="in"/><arg type="as" direction="in"/>
  <arg type="a{sv}" direction="in"/><arg type="i" direction="in"/>
  <arg type="u" direction="out"/>
</method>
</interface></node>"""


@contextmanager
def private_bus():
    bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1"],
                           stdout=subprocess.PIPE, text=True)
    try:
        address = bus.stdout.readline().strip()
        assert address.startswith("unix:")
        flags = Gio.DBusConnectionFlags
        client = Gio.DBusConnection.new_for_address_sync(
            address, flags.AUTHENTICATION_CLIENT | flags.MESSAGE_BUS_CONNECTION, None, None)
        client.set_exit_on_close(False)
        messages = []

        def receive(_, sender, path, interface, method, params, invocation):
            if method == "GetServerInformation":
                invocation.return_value(GLib.Variant("(ssss)", ("test", "test", "1", "1.2")))
                return
            if method == "GetCapabilities":
                invocation.return_value(GLib.Variant("(as)", (["body", "icon-static"],)))
                return
            messages.append(params.unpack())
            invocation.return_value(GLib.Variant("(u)", (len(messages),)))

        schema = Gio.DBusNodeInfo.new_for_xml(XML)
        client.register_object("/org/freedesktop/Notifications", schema.interfaces[0], receive, None, None)
        owner = client.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
                                 "org.freedesktop.DBus", "RequestName",
                                 GLib.Variant("(su)", (INTERFACE, 4)), None, 0, 1500, None)
        assert owner.unpack() == (1,)
        loop = GLib.MainLoop()
        thread = threading.Thread(target=loop.run, daemon=True)
        thread.start()
        try:
            yield address, messages
        finally:
            loop.quit()
            thread.join(timeout=3)
            client.close_sync(None)
    finally:
        bus.terminate()
        bus.wait(timeout=5)


def settings(address):
    def setup(root, env):
        env["DBUS_SESSION_BUS_ADDRESS"] = address
        env["PATH"] = str(root) + os.pathsep + env["PATH"]
        env.pop("DISPLAY", None)
        env.pop("WAYLAND_DISPLAY", None)
        # Test the release parser without any external request, token or
        # production override. Only this subprocess sees the fake executable.
        curl = root / "curl"
        curl.write_text("""#!/bin/sh
set -eu
test "$1" = -q
printf '%s\\n' "$@" >> "$HOME/requests"
cat "$HOME/feed"
""")
        curl.chmod(0o700)
        (root / "feed").write_text('{"tag_name":"v9.19.1","draft":false,"prerelease":false}\n200')
    return setup


def check_icon(hints):
    # Check the actual pixels, not just the theme name. Quickshell can accept
    # an unresolvable icon name and display a checkerboard instead.
    width, height, stride, alpha, bits, channels, raw = hints["image-data"]
    assert (width, height, stride, alpha, bits, channels) == (64, 64, 256, True, 8, 4)
    data = bytes(raw)
    assert len(data) == height * stride and data[3] == 0

    def pixel(x, y):
        offset = y * stride + x * channels
        return tuple(data[offset:offset + channels])

    assert pixel(32, 32) == (255, 255, 255, 255)
    assert pixel(46, 17) == (154, 255, 236, 255)
    assert pixel(10, 32)[2] > pixel(10, 32)[0]


def exercise(messages):
    def scenario(conn, peer, directory, initial):
        root = directory.parent
        requests = root / "requests"
        client = conn

        def call(action, **kw):
            return exchange(client, [action, kw])

        call("language",language="zh-CN")
        state = call("state")
        assert state["notifications"] == dict(alerts=True, summary=False, updates=False)
        call("notification_test")
        assert len(messages) == 1 and messages[0][3] == "测试通知"
        call("connect", host="127.0.0.1", username="fixture", password="synthetic-only", readOnly=False,
             server_name="localhost", port=peer.server_address[1])
        plan = call("sync_plan", path="/", local=str(directory))
        result = call("sync_apply", id=plan["id"], auto=True)
        assert result["downloaded"] == 1
        wait_for(lambda: call("sync_status")["tasks"][0]["incremental"])
        call("notification_settings", alerts=True, summary=True, updates=False)
        # No UI remains to produce a toast, request a poll or trigger a read.
        client.close()
        original = directory / "secret-name"
        for body in ["a", "ab", "abc"]:
            original.write_text(body)
        wait_for(lambda: len(messages) >= 2, timeout=22)
        assert messages[1][3:5] == ("同步动态", "上传 1 项"), messages
        assert messages[1][6]["urgency"] == 0 and messages[1][6]["suppress-sound"]
        assert peer.nodes["/secret-name"].data == b"abc"
        original.rename(directory / "private-document")
        wait_for(lambda: len(messages) >= 3)
        assert messages[2][3] == "同步需要处理" and "1 项待核对" in messages[2][4]
        assert not peer.renames and not requests.exists()
        print("Detached UI: one coalesced transfer, one review alert, no remote rename", flush=True)

        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(15)
            client.connect(str(root / "data/pinedock-v2/service.sock"))
            exchange(client, [state["update"]["current"], {"Attach": None}])
            assert call("state")["notifications"]["summary"]
            for _ in range(3):
                assert call("sync_tick")["conflicts"] == 1
            time.sleep(3.1)
            assert len(messages) == 3
            directory.rename(root / "disconnected")
            exchange(client, ["sync_tick", {}], error=True)
            wait_for(lambda: len(messages) >= 4)
            assert "1 个任务已暂停" in messages[3][4]
            assert not call("sync_status")["tasks"][0]["active"]
            call("sync_stop")
            assert not requests.exists()

            call("notification_settings", alerts=False, summary=False, updates=True)
            wait_for(lambda: len(messages) >= 5)
            assert "9.19.1" in messages[4][4] and call("update_status")["available"]
            feed = "https://api.github.com/repos/Tribleave/PineDock/releases/latest"
            assert requests.read_text().splitlines().count(feed) == 1

            def check():
                call("check_update")
                wait_for(lambda: not call("update_status")["checking"])
                return call("update_status")

            assert check()["available"]
            (root / "feed").write_text("forbidden\n403")
            failed = check()
            assert failed["failed"] and failed["available"] and "限制" in failed["message"]
            (root / "feed").write_text("{}\n404")
            assert not check()["available"]
            assert requests.read_text().splitlines().count(feed) == 4
            assert len(messages) == 5, messages
            call("language", language="en")
            call("notification_test")
            assert messages[-1][3:5] == ("Test notification", "PineDock is connected to the desktop notification service.")
            for app, _, icon, title, body, actions, hints, timeout in messages:
                assert (app, icon, actions, timeout) == ("PineDock", "", [], -1)
                check_icon(hints)
                assert hints["desktop-entry"] == "pinedock" and hints["urgency"] in [0, 1]
            data = json.dumps(messages) + requests.read_text()
            for secret in ["127.0.0.1", "fixture", "synthetic-only", "secret-name",
                           "private-document", "project.bin", str(root)]:
                assert secret not in data
            assert not peer.failures
            print("Private D-Bus: pause, no duplicates, opt-in releases, rate limit, "
                  "empty feed and metadata privacy verified", flush=True)

    return scenario


def helpers(address, messages):
    def minimal(root, env):
        for name in ["bash", "dirname", "readlink", "notify-send"]:
            (root / name).symlink_to(shutil.which(name))
        env.update(PATH=str(root), DBUS_SESSION_BUS_ADDRESS=address)

    def fallback(conn, *_):
        before = len(messages)
        exchange(conn,["language",{"language":"zh-CN"}])
        exchange(conn, ["notification_test", {}])
        assert len(messages) == before + 1 and messages[-1][3] == "测试通知"
        assert messages[-1][6]["desktop-entry"] == "pinedock"
        check_icon(messages[-1][6])

    def headless(conn, *_):
        before = len(messages)
        error = exchange(conn, ["notification_test", {}], error=True)
        assert "D-Bus" in error and len(messages) == before
        assert exchange(conn, ["state", {}])["background"]

    fx["run"](fx["Peer"], headless, b"headless")
    fx["run"](fx["Peer"], fallback, b"fallback", minimal)
    print("Headless service and notify-send fallback verified", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("This test requires Python assertions.")
    with private_bus() as (address, messages):
        fx["run"](fx["Peer"], exercise(messages), b"body", settings(address))
        helpers(address, messages)
