#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Run under Xvfb. A private D-Bus host, disposable HOME and loopback NAS only."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import runpy
import socket
import subprocess
import threading
import time
from gi.repository import Gio, GLib

fixture = runpy.run_path(str(Path(__file__).with_name("check-lazy.py")))
connect = fixture["connect"]
fx = fixture["fx"]
APP = connect["APP"]
wait_for = fx["wait_for"]
WATCHER = "org.kde.StatusNotifierWatcher"
IFACE = "org.kde.StatusNotifierItem"
MENU = "com.canonical.dbusmenu"
ITEM_PATH = "/StatusNotifierItem"
XML = f"""<node><interface name="{WATCHER}">
<method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
<property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
<property name="ProtocolVersion" type="i" access="read"/>
</interface></node>"""


@contextmanager
def watcher():
    bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1"],
                           stdout=subprocess.PIPE, text=True)
    try:
        address = bus.stdout.readline().strip()
        assert address.startswith("unix:")
        flags = Gio.DBusConnectionFlags
        client = Gio.DBusConnection.new_for_address_sync(
            address, flags.AUTHENTICATION_CLIENT | flags.MESSAGE_BUS_CONNECTION, None, None)
        client.set_exit_on_close(False)
        items = []

        def receive(_, sender, path, interface, method, params, invocation):
            assert method == "RegisterStatusNotifierItem"
            items.append(params.unpack()[0])
            invocation.return_value(None)

        def prop(_, sender, path, iface, key):
            if key == "IsStatusNotifierHostRegistered":
                return GLib.Variant("b", True)
            return GLib.Variant("i", 0)

        schema = Gio.DBusNodeInfo.new_for_xml(XML)
        client.register_object("/StatusNotifierWatcher", schema.interfaces[0], receive, prop, None)
        owner = client.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
                                 "org.freedesktop.DBus", "RequestName",
                                 GLib.Variant("(su)", (WATCHER, 4)), None, 0, 1500, None)
        assert owner.unpack() == (1,)
        loop = GLib.MainLoop()
        thread = threading.Thread(target=loop.run, daemon=True)
        thread.start()

        def invoke(path, interface, method, signature, *args):
            return client.call_sync(items[-1], path, interface, method, GLib.Variant(signature, args),
                                    None, 0, 4000, None).unpack()

        try:
            yield address, items, invoke
        finally:
            loop.quit()
            thread.join(timeout=3)
            client.close_sync(None)
    finally:
        bus.terminate()
        bus.wait(timeout=5)


# Xvfb has no window manager. Send the same close request as a title-bar X,
# and only to a mapped PineDock window with the helper's exact PID.
def request_close(pid, env):
    import ctypes as ct
    import re

    class Message(ct.Union):
        _fields_ = [("data", ct.c_long * 5)]

    class Event(ct.Structure):
        _fields_ = [("type", ct.c_int), ("serial", ct.c_ulong), ("send_event", ct.c_int),
                    ("display", ct.c_void_p), ("window", ct.c_ulong), ("message_type", ct.c_ulong),
                    ("format", ct.c_int), ("message", Message), ("padding", ct.c_long * 24)]

    def mapped_window():
        tree = subprocess.check_output(["xwininfo", "-root", "-tree"], env=env, text=True)
        for wid in re.findall(r'(0x[0-9a-f]+) "PineDock".*?\d+x\d+\+', tree):
            props = subprocess.check_output(["xprop", "-id", wid, "_NET_WM_PID", "WM_PROTOCOLS"],
                                            env=env, text=True)
            if f"= {pid}\n" in props and "WM_DELETE_WINDOW" in props:
                return int(wid, 16)
        return None

    wait_for(mapped_window)
    x11 = ct.CDLL("libX11.so.6")
    x11.XOpenDisplay.restype = ct.c_void_p
    display = ct.c_void_p(x11.XOpenDisplay(env["DISPLAY"].encode()))
    assert display.value
    event = Event(type=33, display=display, window=mapped_window(), format=32)
    event.message_type = x11.XInternAtom(display, b"WM_PROTOCOLS", 0)
    event.message.data[0] = x11.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
    assert x11.XSendEvent(display, ct.c_ulong(event.window), 0, 0, ct.byref(event))
    x11.XSync(display, 0)
    x11.XCloseDisplay(display)


def main():
    assert os.environ.get("DISPLAY") and os.environ.get("GDK_BACKEND") == "x11"
    with watcher() as (address, items, invoke), connect["setup"](
            peer_factory=fixture["LazyPeer"]) as (peer, env, _, home):
        env.update(DBUS_SESSION_BUS_ADDRESS=address, LC_ALL="C.UTF-8", GTK_USE_PORTAL="0",
                   XDG_RUNTIME_DIR=str(home / "runtime"), NO_AT_BRIDGE="1",
                   WEBKIT_DISABLE_DMABUF_RENDERER="1", WEBKIT_DISABLE_COMPOSITING_MODE="1",
                   PATH=str(home) + os.pathsep + env["PATH"])
        env.pop("WAYLAND_DISPLAY", None)
        (home / "runtime").mkdir(mode=0o700)
        opened = home / "opened"
        script = home / "xdg-open"
        script.write_text('#!/bin/sh\nprintf "%s" "$1" > "$HOME/opened"\n')
        script.chmod(0o700)
        service = home / "data/pinedock-v2/service.sock"
        version = subprocess.check_output([APP, "--version"], env=env, text=True).split()[-1]

        def status():
            with socket.socket(socket.AF_UNIX) as conn:
                conn.settimeout(10)
                conn.connect(str(service))
                return fx["exchange"](conn, [version, "Status"])

        def prop(key):
            return invoke(ITEM_PATH, "org.freedesktop.DBus.Properties", "Get", "(ss)", IFACE, key)[0]

        def rows():
            layout = invoke(prop("Menu"), MENU, "GetLayout", "(iias)", 0, -1, [])[1]
            return {props["label"]: key for key, props, _ in layout[2] if "label" in props}

        def click(name):
            invoke(prop("Menu"), MENU, "Event", "(isvu)", rows()[name], "clicked",
                   GLib.Variant("i", 0), 0)

        def close(window):
            request_close(window.pid, env)
            assert window.wait(timeout=10) == 0
            wait_for(lambda: not status()["attached"])

        window = subprocess.Popen([APP, "--gui"], env=env)
        try:
            wait_for(lambda: service.is_socket() and status()["attached"] and items)
            assert prop("Id") == "pinedock" and prop("Status") == "Active"
            first = prop("IconPixmap")
            assert first[0][:2] == (64, 64) and len(first[0][2]) == 64 * 64 * 4
            assert list(rows()) == ["Open PineDock", "Connect to NAS", "Quit PineDock"], rows()
            subprocess.run([APP, "--gui"], env=env, timeout=8, check=True)
            assert window.poll() is None
            close(window)
            pid = service.stat().st_ino
            print("OK desktop started the daemon, second launch reused one window, close released UI slot")
            with socket.socket(socket.AF_UNIX) as conn:
                conn.settimeout(15)
                conn.connect(str(service))
                fx["exchange"](conn, [version, {"Attach": None}])

                def call(action, **kw):
                    return fx["exchange"](conn, [action, kw])
                connect["authenticate"](call, peer)
                links = [dict(space="9", mode="lazy", path="/", name="Personal"),
                         dict(space="10", mode="mount", path="/", name="Studio")]
                call("choose_spaces", ids=["9", "10"], folders=links, readOnly=False)
                call("mount")
            wait_for(lambda: not status()["attached"] and "Studio" in rows())
            assert list(rows()) == ["Open PineDock", "Personal", "Studio", "Quit PineDock"], rows()
            assert prop("IconPixmap") != first
            roots = [home / "PineDock" / name for name in ("Personal", "Studio")]
            assert all(p.is_mount() for p in roots)
            assert not peer.transfers and not peer.uploads
            for p in roots:
                click(p.name)
                wait_for(lambda: opened.is_file() and opened.read_text() == str(p))
            assert not peer.transfers
            print("OK tray exposes only mounted folders, opens the right paths, no file downloads")
            window = subprocess.Popen([APP, "--gui"], env=env)
            wait_for(lambda: status()["attached"])
            time.sleep(1)
            close(window)
            assert all(p.is_mount() for p in roots) and status()["online"]
            assert not peer.transfers
            with (roots[0] / "project.txt").open("r+b") as stream:
                refused = subprocess.run([APP, "--stop-daemon"], env=env, capture_output=True, timeout=10)
                assert refused.returncode != 0 and all(p.is_mount() for p in roots)
                assert stream.read() == fixture["PAYLOAD"]
            assert len(peer.transfers) == 1 and not peer.uploads
            print("OK close kept both mounts, edit blocked quit across mounts, first read hydrated one file")
            invoke(ITEM_PATH, IFACE, "Activate", "(ii)", 0, 0)
            wait_for(lambda: status()["attached"])
            assert len(set(items)) == 1 and service.stat().st_ino == pid and peer.auths == 1
            assert all(item["mounted"] for item in status()["locations"])
            time.sleep(1)
            click("Quit PineDock")
            wait_for(lambda: not service.exists() and not any(p.is_mount() for p in roots))
            assert not peer.uploads and len(peer.transfers) == 1
            print("OK tray reopened the same live session, explicit quit stopped both mounts")
        finally:
            if window.poll() is None:
                window.terminate()
                window.wait(timeout=8)
            if service.is_socket():
                subprocess.run([APP, "--stop-daemon"], env=env, timeout=10, check=False)


if __name__ == "__main__":
    main()
