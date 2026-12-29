#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Exercise the built Vue app with an isolated WebKitGTK view and synthetic IPC."""
import json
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
    print("WebKitGTK did not finish within 45 seconds.", file=sys.stderr)
    Gtk.main_quit()
    return False


for fixture_name, width, height in [
    ("ui-connect.js", 212, 480),
    ("ui-connect.js", 225, 921),
    ("ui-connect.js", 375, 720),
    ("ui-connect.js", 520, 360),
    ("ui-connect.js", 750, 930),
    ("ui-connect.js", 800, 990),
    ("ui-connect.js", 800, 560),
    ("ui-connect.js", 828, 478),
    ("ui-connect.js", 840, 600),
    ("ui-connect.js", 1220, 820),
    ("ui-check.js", 1220, 820),
    ("ui-pdf.js", 820, 660),
]:
    passed = False
    fixture = (scripts / fixture_name).read_text()
    reader = fixture_name == "ui-pdf.js"
    if reader:
        fixture = (scripts / "ui-connect.js").read_text().split("function fits(")[0] + fixture
    html = f"""<!doctype html>
<html><head><meta charset="utf-8"><style>{styles.read_text()}</style></head>
<body><div id="app"></div>
<script>window.testViewport = [{width}, {height}];
{fixture}</script>
<script type="module">{client}</script>
</body></html>"""
    window = Gtk.Window()
    window.set_default_size(width, height)
    view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
    window.add(view)
    window.show_all()
    view.connect("notify::title", changed)
    if reader:
        view.get_settings().set_allow_file_access_from_file_urls(True)
    view.load_html(html, (dist.parent if reader else dist).as_uri() + "/")
    timer = GLib.timeout_add_seconds(45, timeout)
    Gtk.main()
    if not passed:
        sys.exit(1)
    GLib.source_remove(timer)
    window.destroy()
