"""Integration checks for the packaged binary. Run through headless.sh only."""

import ctypes as c
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import time
from contextlib import contextmanager

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, GLib

WD, MODE = sys.argv[1:3]
HOME = Path.home()
CONFIG = Path(os.environ["XDG_CONFIG_HOME"]) / "wd/config.toml"
assert HOME == Path(os.environ["XDG_RUNTIME_DIR"]).parent
assert os.environ["XDG_CURRENT_DESKTOP"] == "WDTest"
assert "DBUS_SESSION_BUS_ADDRESS" in os.environ


def run(*args, **opts):
    return subprocess.run(args, check=True, text=True, timeout=12,
                          capture_output=True, **opts).stdout


@contextmanager
def process(*args, **opts):
    child = subprocess.Popen(args, **opts)
    try:
        yield child
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=4)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def snapshot():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    try:
        reply = bus.call_sync("com.wd.daemon", "/com/wd/Diagnostics",
                              "com.wd.Diagnostics1", "Snapshot", None, None,
                              Gio.DBusCallFlags.NO_AUTO_START, 1500, None)
    except GLib.Error:
        return {}
    version, backend, data = json.loads(reply.unpack()[0])
    assert version in run_version
    assert MODE.lower() in backend.lower(), backend
    return data


def wait_for(predicate, timeout=12):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        status = snapshot()
        if status and predicate(status):
            return status
        time.sleep(0.08)
    raise AssertionError(f"Timed out waiting for daemon state. Last snapshot {status}")


def viewer():
    # A separate process is needed for each WM_CLASS. The same GTK PRIMARY
    # call is used in Papers. No real PDF, compositor policy or rendering here.
    GLib.set_prgname(sys.argv[3])
    from gi.repository import Gtk
    Gtk.init()
    win = Gtk.Window(title="private-test-title")
    win.present()
    loop = GLib.MainLoop()

    def publish():
        win.get_primary_clipboard().set(sys.argv[4])
        return False

    GLib.timeout_add(120, publish)
    GLib.timeout_add(1600, loop.quit)
    loop.run()


@contextmanager
def publish(app, text):
    env = dict(os.environ, GDK_BACKEND="x11")
    with process(sys.executable, __file__, WD, MODE, app, text, env=env):
        yield


def x11_keys():
    # This code is reachable only from xvfb-run with its own Xauthority.
    assert MODE == "x11" and "xvfb-run." in os.environ["XAUTHORITY"]
    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    d = c.c_void_p(x.XOpenDisplay(None))
    assert d.value
    x.XDefaultRootWindow.restype = c.c_ulong
    root = c.c_ulong(x.XDefaultRootWindow(d))
    key = x.XKeysymToKeycode(d, 0x77)
    assert key
    x.XGrabKey(d, key, 12, root, 0, 1, 1)
    x.XSync(d, 0)
    with process(WD, "--daemon") as daemon:
        wait_for(lambda h: h["hotkey"]["state"] == "Conflict" and
                 h["selection"]["state"] == "Ready")
        assert "X11 hotkey: Conflict" in run(WD, "doctor")
        x.XUngrabKey(d, key, 12, root)
        x.XSync(d, 0)
        wait_for(lambda h: h["hotkey"]["state"] == "Ready" and
                 h["hotkey"]["failures"] >= 1)
        print("PASS  Competing grab detected and recovered", flush=True)

        # The second invocation must exit before it can take over any grabs.
        run(WD, "--daemon")
        assert daemon.poll() is None
        assert snapshot()["hotkey"]["failures"] >= 1
        with publish("genericreader", "dictionary"):
            status = wait_for(lambda h: h["events"] >= 1)
            assert status["pdf"] == status["lookups"] == 0
            for code in [37, 64, key]:
                xt.XTestFakeKeyEvent(d, code, 1, 0)
            for code in [key, 64, 37]:
                xt.XTestFakeKeyEvent(d, code, 0, 0)
            x.XSync(d, 0)
            wait_for(lambda h: h["presses"] == 1 and h["mapped"] == h["moves"] == 1)
        print("PASS  Generic app ignored, Ctrl+Alt+W triggered one lookup", flush=True)

        with publish("papers", "one two three " + "字" * 30):
            wait_for(lambda h: h["too_long"] == 1)
        for i, name in enumerate(["papers", "evince", "okular"], 1):
            with publish(name, "dictionary"):
                wait_for(lambda h: h["accepted"] == i and
                         h["mapped"] == h["moves"] == i + 1)
        print("PASS  Unicode rejection, Papers, Evince, Okular and popup mapping", flush=True)

        with publish("papers", "private-marker text must never appear"):
            wait_for(lambda h: h["too_long"] >= 2)
            report = run(WD, "doctor", "--watch", "1")
            for private in ["private-marker", "private-test-title", str(HOME), "dictionary"]:
                assert private not in report, report
            assert report.count("Selection watcher: Ready") == 2, report
            assert "popup_requests=4 mapped=4" in report
        run(WD, "--lookup-selection")
        wait_for(lambda h: h["prompts"] == 1 and h["lookups"] == 4)
        # Xvfb has no window manager. Focus only our own test prompt, then
        # exercise a real Enter submission via XTest on this private display.
        for _ in range(40):
            tree = run("xwininfo", "-root", "-tree")
            found = re.search(r'(0x[0-9a-f]+) .*Look up a word', tree)
            if found:
                break
            time.sleep(0.05)
        assert found, tree
        x.XSetInputFocus(d, c.c_ulong(int(found[1], 16)), 2, 0)
        x.XSync(d, 0)
        time.sleep(0.2)
        for symbol in [*map(ord, "dictionary"), 0xff0d]:
            code = x.XKeysymToKeycode(d, symbol)
            xt.XTestFakeKeyEvent(d, code, 1, 0)
            xt.XTestFakeKeyEvent(d, code, 0, 0)
        x.XSync(d, 0)
        wait_for(lambda h: h["lookups"] == 5 and h["mapped"] == 5)
        print("PASS  Report redaction, timed comparison and confirmed prompt lookup", flush=True)
    x.XCloseDisplay(d)
    CONFIG.write_text('pdf_auto_trigger = false\nlookup_hotkey = ""\n')
    with process(WD, "--daemon"):
        wait_for(lambda h: h["selection"]["state"] == h["hotkey"]["state"] == "Disabled")
        assert "Selection watcher: Disabled" in run(WD, "doctor")
    CONFIG.unlink()
    print("PASS  Disabled listeners stay disabled", flush=True)


def wayland():
    assert "DISPLAY" not in os.environ
    socket = Path(os.environ["XDG_RUNTIME_DIR"]) / os.environ["WAYLAND_DISPLAY"]
    launcher = Path(os.environ["XDG_DATA_HOME"]) / "applications/org.gnome.Papers.desktop"
    launcher.parent.mkdir(parents=True, exist_ok=True)
    launcher.write_text("[Desktop Entry]\nType=Application\nName=Papers\nExec=papers %U\n")
    with process("weston", "--backend=headless-backend.so", "--idle-time=0",
                 "--no-config", "--socket=wd-headless", "--shell=kiosk-shell.so",
                 "--log=" + str(HOME / "weston.log")) as weston:
        for _ in range(100):
            if socket.exists():
                break
            if weston.poll() is not None:
                raise RuntimeError((HOME / "weston.log").read_text())
            time.sleep(0.05)
        assert socket.exists()
        # Start GTK on native Wayland before the separate test X server exists.
        # Xvfb is deliberately *not* a Wayland bridge.
        number = next(i for i in range(450, 600)
                      if not Path(f"/tmp/.X11-unix/X{i}").exists()
                      and not Path(f"/tmp/.X{i}-lock").exists())
        display = f":{number}"
        auth = str(HOME / "test.auth")
        Path(auth).touch(mode=0o600)
        run("xauth", "-f", auth, "add", display, ".", os.urandom(16).hex())
        os.environ.update(DISPLAY=display, XAUTHORITY=auth)
        with process(WD, "--daemon"):
            wait_for(lambda h: h["selection"]["failures"] > 0 and h["hotkey"]["failures"] > 0)
            assert "Exec=env GDK_BACKEND=x11 papers %U" in launcher.read_text()
            with process("Xvfb", display, "-nolisten", "tcp", "-auth", auth):
                wait_for(lambda h: h["selection"]["state"] == h["hotkey"]["state"] == "Ready")
                with publish("papers", "dictionary"):
                    status = wait_for(lambda h: h["mapped"] == 1)
                    assert status["moves"] == status["move_failures"] == 0
                assert "GdkWaylandDisplay" in run(WD, "doctor")
                print("PASS  Late X server, launcher override, native Wayland popup", flush=True)
            wait_for(lambda h: h["selection"]["state"] == "Retrying")
            with process("Xvfb", display, "-nolisten", "tcp", "-auth", auth):
                wait_for(lambda h: h["selection"]["state"] == h["hotkey"]["state"] == "Ready")
                with publish("evince", "dictionary"):
                    wait_for(lambda h: h["mapped"] == 2)
                print("PASS  Reconnected after X server loss", flush=True)


if __name__ == "__main__":
    if len(sys.argv) == 5:
        viewer()
    else:
        run_version = run(WD, "--version")
        assert "not running" in run(WD, "doctor")
        assert not CONFIG.exists(), "doctor created a config"
        assert "[WordNet]" in run(WD, "--word", "doctor")
        if MODE == "x11":
            x11_keys()
        elif MODE == "wayland":
            wayland()
        else:
            raise ValueError(MODE)
