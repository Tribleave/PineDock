#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Exercise the built Vue app with an isolated WebKitGTK view and synthetic IPC."""
import json
import subprocess
import sys
from pathlib import Path

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import GLib, Gtk, WebKit2

scripts = Path(__file__).resolve().parent
dist = scripts.parent / "frontend" / "dist" / "assets"
bundle, = dist.glob("index-*.js")
styles, = dist.glob("index-*.css")
# Vite emits root-relative URLs for Tauri. The test view is rooted at
# dist/assets so resolve those same bundle assets below its file:// base.
client = bundle.read_text().replace('"/assets/', '"./')
passed = False

# A webview test alone cannot detect a native minimum. A tiling compositor can
# squeeze an oversized GTK surface into the tile without resizing the DOM.
window_config = json.loads((scripts.parent / "desktop/tauri.conf.json").read_text())["app"]["windows"][0]
if window_config.get("minWidth") or window_config.get("minHeight"):
    sys.exit("Allow the window manager to set the PineDock tile size.")


def changed(view, _prop):
    global passed
    title = view.get_title() or ""
    if title.startswith(("OK ", "ERROR ")):
        print(title, flush=True)
        passed = title.startswith("OK ")
        Gtk.main_quit()


def timeout():
    print("WebKitGTK did not finish within 45 seconds.", view.get_title(), view.get_estimated_load_progress(), file=sys.stderr)
    Gtk.main_quit()
    return False


cases = [
    ("ui-start.js", 760, 700),
    ("ui-start.js", 780, 700),
    ("ui-start.js", 800, 700),
    ("ui-start.js", 810, 700),
    ("ui-start.js", 500, 600),
    ("ui-start.js", 480, 660),
    ("ui-connect.js", 212, 480),
    ("ui-connect.js", 225, 921),
    ("ui-connect.js", 375, 720),
    ("ui-connect.js", 501, 968),
    ("ui-connect.js", 520, 360),
    ("ui-connect.js", 750, 930),
    ("ui-connect.js", 800, 990),
    ("ui-connect.js", 800, 560),
    ("ui-connect.js", 828, 478),
    ("ui-connect.js", 840, 600),
    ("ui-connect.js", 1220, 820),
    ("ui-check.js", 1220, 820),
    ("ui-pdf.js", 820, 660),
    ("ui-actions.js", 750, 930),
    ("ui-actions.js", 295, 460),
    ("ui-actions.js", 1220, 820),
    ("ui-background.js", 510, 850),
    ("ui-background.js", 1040, 700),
    ("ui-autostart.js", 350, 540),
    ("ui-autostart.js", 1120, 720),
    ("ui-recovery.js", 320, 550),
    ("ui-recovery.js", 1120, 840),
]
# Each WebKitGTK process owns an ephemeral context. Reusing a single GTK
# main loop for many independent contexts can stall later web processes.
if len(sys.argv) == 1:
    for index in range(len(cases)):
        subprocess.run([sys.executable, "-B", __file__, str(index)], check=True, timeout=60)
    sys.exit(0)

for fixture_name, width, height in [cases[int(sys.argv[1])]]:
    print(f"Running {fixture_name} {width} × {height}", flush=True)
    passed = False
    fixture = (scripts / fixture_name).read_text()
    reader = fixture_name == "ui-pdf.js"
    if reader or fixture_name in ("ui-start.js", "ui-actions.js", "ui-background.js", "ui-autostart.js", "ui-recovery.js"):
        fixture = (scripts / "ui-connect.js").read_text().split("function fits(")[0] + fixture
    html = f"""<!doctype html>
<html><head><meta charset="utf-8"><style>{styles.read_text()}</style></head>
<body><div id="app"></div>
<script>window.testViewport = [{width}, {height}];
window.addEventListener('error', e => {{ document.title='ERROR ' + e.message; }});
window.addEventListener('unhandledrejection', e => {{ document.title='ERROR ' + String(e.reason); }});
{fixture}</script>
<script type="module">{client}</script>
</body></html>"""
    window = Gtk.Window()
    window.set_default_size(width, height)
    view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
    window.add(view)
    window.show_all()
    view.connect("notify::title", changed)
    def terminated(_view, reason):
        print("WebKitGTK process terminated:", reason.value_nick, file=sys.stderr)
        Gtk.main_quit()
    view.connect("web-process-terminated", terminated)
    if reader:
        view.get_settings().set_allow_file_access_from_file_urls(True)
    view.load_html(html, (dist.parent if reader else dist).as_uri() + "/")
    timer = GLib.timeout_add_seconds(45, timeout)
    Gtk.main()
    if not passed:
        sys.exit(1)
    GLib.source_remove(timer)
    window.destroy()
    del view, window
