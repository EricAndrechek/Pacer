#!/usr/bin/env python3
"""The X windows of a process, without a window manager.

    xwin.py find PID [NAME]  # the id of PID's biggest mapped top-level window (or one named NAME)
    xwin.py close ID         # what the window's close button does: WM_DELETE_WINDOW
"""

import sys
import time

from Xlib import X, display, protocol


def windows(screen):
    for window in screen.root.query_tree().children:
        try:
            attributes = window.get_attributes()
            geometry = window.get_geometry()
        except Exception:
            continue
        yield window, attributes, geometry


def pid_of(d, window):
    atom = d.intern_atom("_NET_WM_PID")
    try:
        value = window.get_full_property(atom, X.AnyPropertyType)
    except Exception:
        return None
    return value.value[0] if value else None


def find(pid, name=None):
    d = display.Display()
    best = None
    for window, attributes, geometry in windows(d.screen()):
        if attributes.map_state != X.IsViewable:
            continue
        candidates = [window] + list(window.query_tree().children)
        for candidate in candidates:
            if pid_of(d, candidate) != pid and not (name and (candidate.get_wm_name() or "") == name):
                continue
            area = geometry.width * geometry.height
            if best is None or area > best[0]:
                best = (area, window.id)
    return best[1] if best else None


def close(window_id):
    d = display.Display()
    window = d.create_resource_object("window", window_id)
    protocols = d.intern_atom("WM_PROTOCOLS")
    delete = d.intern_atom("WM_DELETE_WINDOW")
    event = protocol.event.ClientMessage(window=window, client_type=protocols,
                                         data=(32, [delete, X.CurrentTime, 0, 0, 0]))
    window.send_event(event)
    d.flush()


def main():
    if sys.argv[1] == "find":
        name = sys.argv[3] if len(sys.argv) > 3 else None
        for _ in range(600):
            found = find(int(sys.argv[2]), name)
            if found:
                print(hex(found))
                return 0
            time.sleep(0.1)
        return 1
    if sys.argv[1] == "close":
        close(int(sys.argv[2], 0))
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
