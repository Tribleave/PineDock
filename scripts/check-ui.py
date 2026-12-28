#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Exercise the built Vue app with an isolated WebKitGTK view and synthetic IPC."""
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
fixture = (scripts / "ui-check.js").read_text()
# Vite emits root-relative URLs for Tauri. The test view is rooted at
# dist/assets so resolve those same bundle assets below its file:// base.
client = bundle.read_text().replace('"/assets/', '"./')
html = f"""<!doctype html>
<html><head><meta charset="utf-8"><style>{styles.read_text()}</style></head>
<body><div id="app"></div>
<script>{fixture}</script>
<script type="module">{client}</script>
</body></html>"""

passed = False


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


window = Gtk.Window()
window.set_default_size(1220, 820)
view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
window.add(view)
window.show_all()
view.connect("notify::title", changed)
view.load_html(html, dist.as_uri() + "/")
GLib.timeout_add_seconds(45, timeout)
Gtk.main()
sys.exit(0 if passed else 1)
