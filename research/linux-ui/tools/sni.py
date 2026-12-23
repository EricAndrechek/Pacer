#!/usr/bin/env python3
"""The tray, without a desktop: a StatusNotifierWatcher, and what a tray would show of an item.

    sni.py watch            # be the session bus's org.kde.StatusNotifierWatcher; logs each item
    sni.py items            # the items that registered, as the watcher has them
    sni.py menu             # each item's menu, one row per line, as dbusmenu's GetLayout has it
    sni.py click LABEL      # what a click on the row LABEL does (Event "clicked")

A tray (KDE's, GNOME's AppIndicator extension, Xfce's, waybar) is a watcher plus a host that
draws the icon and opens the menu from GetLayout. This is the watcher, and the menu as text.
"""

import sys

from gi.repository import Gio, GLib

WATCHER = "org.kde.StatusNotifierWatcher"
XML = """<node><interface name="org.kde.StatusNotifierWatcher">
  <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
  <method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
  <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
  <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
  <property name="ProtocolVersion" type="i" access="read"/>
  <signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
  <signal name="StatusNotifierItemUnregistered"><arg type="s"/></signal>
  <signal name="StatusNotifierHostRegistered"/>
</interface></node>"""


def bus():
    return Gio.bus_get_sync(Gio.BusType.SESSION, None)


def watch():
    items = []
    node = Gio.DBusNodeInfo.new_for_xml(XML)

    def call(connection, sender, path, interface, method, args, invocation):
        if method == "RegisterStatusNotifierItem":
            item = args.unpack()[0]
            # An item names its bus name (ksni) or its object path (libappindicator).
            entry = sender + item if item.startswith("/") else item + "/StatusNotifierItem"
            if entry not in items:
                items.append(entry)
            print(f"registered {entry} (sender {sender})", flush=True)
            connection.emit_signal(None, "/StatusNotifierWatcher", WATCHER, "StatusNotifierItemRegistered",
                                   GLib.Variant("(s)", (entry,)))
        invocation.return_value(None)

    def get(connection, sender, path, interface, name):
        return {"RegisteredStatusNotifierItems": GLib.Variant("as", items),
                "IsStatusNotifierHostRegistered": GLib.Variant("b", True),
                "ProtocolVersion": GLib.Variant("i", 0)}[name]

    def gone(connection, sender_name, path, interface, signal, args):
        name, old, new = args.unpack()
        if new == "":
            for entry in [it for it in items if it.startswith(name + "/")]:
                items.remove(entry)
                print(f"unregistered {entry}", flush=True)

    connection = bus()
    connection.register_object("/StatusNotifierWatcher", node.interfaces[0], call, get, None)
    connection.signal_subscribe("org.freedesktop.DBus", "org.freedesktop.DBus", "NameOwnerChanged",
                                "/org/freedesktop/DBus", None, Gio.DBusSignalFlags.NONE, gone)
    Gio.bus_own_name_on_connection(connection, WATCHER, Gio.BusNameOwnerFlags.NONE, None, None)
    print("watching", flush=True)
    GLib.MainLoop().run()


def registered():
    answer = bus().call_sync(WATCHER, "/StatusNotifierWatcher", "org.freedesktop.DBus.Properties", "Get",
                             GLib.Variant("(ss)", (WATCHER, "RegisteredStatusNotifierItems")), None,
                             Gio.DBusCallFlags.NONE, 2000, None)
    return answer.unpack()[0]


def item_property(service, path, name):
    answer = bus().call_sync(service, path, "org.freedesktop.DBus.Properties", "Get",
                             GLib.Variant("(ss)", ("org.kde.StatusNotifierItem", name)), None,
                             Gio.DBusCallFlags.NONE, 2000, None)
    return answer.unpack()[0]


def layout(service):
    service, _, path = service.partition("/")
    path = "/" + path
    menu = item_property(service, path, "Menu")
    answer = bus().call_sync(service, menu, "com.canonical.dbusmenu", "GetLayout",
                             GLib.Variant("(iias)", (0, -1, [])), None, Gio.DBusCallFlags.NONE, 2000, None)
    _, (_, _, children) = answer.unpack()
    rows = []
    for child in children:
        item_id, properties, _ = child
        if properties.get("type") == "separator":
            rows.append((item_id, "----", False))
        else:
            label = properties.get("label", "").replace("__", "\0").replace("_", "").replace("\0", "_")
            rows.append((item_id, label, properties.get("enabled", True)))
    return service, menu, rows


def main():
    what = sys.argv[1] if len(sys.argv) > 1 else "items"
    if what == "watch":
        return watch()
    if what == "items":
        for item in registered():
            service, _, path = item.partition("/")
            print(item, "id:", item_property(service, "/" + path, "Id"), "title:",
                  item_property(service, "/" + path, "Title"))
        return 0
    for item in registered():
        service, menu, rows = layout(item)
        if what == "menu":
            print(f"{item} menu {menu}:")
            for item_id, label, enabled in rows:
                print(f"  {label}" + ("" if enabled else "   (a row, not a button)"))
        elif what == "click":
            for item_id, label, _ in rows:
                if label == sys.argv[2]:
                    bus().call_sync(service, menu, "com.canonical.dbusmenu", "Event",
                                    GLib.Variant("(isvu)", (item_id, "clicked", GLib.Variant("s", ""), 0)),
                                    None, Gio.DBusCallFlags.NONE, 2000, None)
                    print(f"clicked {label} of {item}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
