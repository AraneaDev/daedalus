"""Approve client-local requests in the workbench and operate the native file picker."""

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from workbench import Workbench, enable_accessibility, fixture, running, until
from Xlib import X, display
from Xlib.error import BadWindow


def picker(ui, title):
    def find():
        for window in ui.screen.screen().root.query_tree().children:
            if window.get_attributes().map_state != X.IsViewable:
                continue
            name = window.get_full_property(
                ui.screen.intern_atom("_NET_WM_NAME"), X.AnyPropertyType
            )
            if name and name.value.decode() == title:
                return window
            # The Zenity fallback uses the toolkit's default title.
            if any("zenity" in value.lower() for value in window.get_wm_class() or ()):
                return window
        return None

    window = until(title, find)
    # GTK maps the window before its file list and location entry are ready.
    time.sleep(0.25)
    window.set_input_focus(X.RevertToParent, X.CurrentTime)
    ui.screen.sync()
    return window


def choose(ui, title, path):
    window = picker(ui, title)
    ui.key("Control_L", "l")
    time.sleep(0.15)
    ui.key("Control_L", "a")
    keys = {"/": "slash", ".": "period", "-": "minus", " ": "space"}
    for char in str(path):
        if char == "_":
            ui.key("Shift_L", "minus")
        elif "A" <= char <= "Z":
            ui.key("Shift_L", char.lower())
        else:
            ui.key(keys.get(char, char))
    close_picker(ui, window, "Return")


def close_picker(ui, window, key):
    # GTK maps the chooser before it can accept its initial selection. Wait
    # for the actual window to close and keep input scoped to that window.
    next_key = 0.0

    def closed():
        nonlocal next_key
        try:
            if window.get_attributes().map_state != X.IsViewable:
                return True
            now = time.monotonic()
            if now >= next_key:
                window.set_input_focus(X.RevertToParent, X.CurrentTime)
                ui.key(key)
                next_key = now + 0.35
        except BadWindow:
            return True
        return False

    until("native file picker to close", closed)


def exercise(bin_dir, scratch, screen):
    project, env = fixture(scratch)
    saved = project / "Saved workspace.toml"
    zenity = shutil.which("zenity", path=os.environ["PATH"])
    assert zenity, "Install Zenity to exercise native file dialogs"
    chooser = scratch / "bin/zenity"
    # Start Open in the fixture at the known test file. The GTK picker still
    # has to accept or cancel the selection through its own controls.
    chooser.write_text(
        """#!/bin/sh
for argument do
    if [ "$argument" = "--save" ]; then
        exec "$NATIVE_ZENITY" "$@"
    fi
done
exec "$NATIVE_ZENITY" "$@" --filename "$NATIVE_OPEN_FILE"
"""
    )
    chooser.chmod(0o755)
    env.update(
        NATIVE_ZENITY=zenity,
        NATIVE_OPEN_FILE=str(saved),
        GTK_A11Y="atspi",
    )
    capture = scratch / "opener-args"
    opener = scratch / "bin/open-fixture"
    opener.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$OPENER_CAPTURE"\n')
    opener.chmod(0o755)
    (scratch / "bin/xdg-open").symlink_to(opener)
    config = scratch / "workbench.toml"
    config.write_text(f'editor = "{opener} {{path}} {{line}} {{col}}"\n')
    env.update(OPENER_CAPTURE=str(capture), GDK_BACKEND="x11", XDG_CURRENT_DESKTOP="")
    args = [
        "--runtime-dir",
        scratch / "daemon",
        "--state-file",
        scratch / "state.json",
        "--events-socket",
        scratch / "events.sock",
        "--automation-token",
        "desktop-fixture",
    ]

    def rpc(request, session=None):
        envelope = {"request": request}
        if session:
            envelope.update(request_id=str(uuid4()), session_id=session)
        reply = subprocess.run(
            [bin_dir / "daedalus-ctl", "--auth-token", "desktop-fixture", "rpc", "run"],
            env=env,
            input=json.dumps(envelope),
            capture_output=True,
            text=True,
            timeout=5,
            check=True,
        )
        return json.loads(reply.stdout)["result"]["value"]

    def session_id():
        sessions = rpc({"action": "client.sessions.list"})
        return next(
            (
                session["session_id"]
                for session in sessions
                if session["client_type"] == "desktop"
            ),
            None,
        )

    with running(bin_dir / "daedalusd", args, project, env):
        until("daemon", lambda: Path(env["DAEDALUS_SOCKET"]).is_socket())
        with running(
            bin_dir / "daedalus-ui",
            ["--no-auto-spawn", "--config", config],
            project,
            env,
        ) as process:
            ui = Workbench(screen, process)
            session = until("desktop session registration", session_id)

            def submit(action, **fields):
                return rpc({"action": action, **fields}, session)

            def status(receipt):
                return rpc({"action": "client.request.status", "receipt": receipt})

            def settled(receipt):
                def check():
                    result = status(receipt)
                    return (
                        result
                        if result["state"] not in ("pending", "running")
                        else None
                    )

                return until("local action to settle", check)

            def review(title, receipt, decision):
                node = ui.wait_control(title)
                description = ui.a11y.property(node, "Description")
                assert "Automation (authenticated)" in description
                assert status(receipt)["state"] == "pending"
                ui.click_control(decision)
                return description

            text = 'version = 1\nname = "Disposable café"\n'
            declined = submit("clipboard.write_text", text=text)
            review("Write clipboard text", declined, "Decline")
            assert settled(declined) == {"state": "declined"}

            write = submit("clipboard.write_text", text=text)
            review("Write clipboard text", write, "Replace clipboard once")
            assert settled(write) == {"state": "completed", "result": {"type": "done"}}
            read = submit("clipboard.read_text")
            description = review("Read clipboard text", read, "Share clipboard once")
            assert "returned to the requester" in description
            assert settled(read) == {
                "state": "completed",
                "result": {"type": "clipboard_text", "text": text},
            }

            save = submit(
                "file.pick_save", kind="workspace", basename=saved.name, text=text
            )
            review("Save Workspace TOML", save, "Save TOML once")
            choose(ui, "Workspace TOML", saved)
            assert settled(save) == {"state": "completed", "result": {"type": "done"}}
            assert saved.read_text() == text

            opened = submit("file.pick_open", kind="workspace")
            description = review("Open Workspace TOML", opened, "Choose TOML file")
            assert "returned to the requester" in description
            close_picker(ui, picker(ui, "Workspace TOML"), "Return")
            assert settled(opened) == {
                "state": "completed",
                "result": {
                    "type": "selected_file",
                    "basename": saved.name,
                    "text": text,
                },
            }

            cancelled = submit("file.pick_open", kind="widget_template")
            review("Open Widget-template TOML", cancelled, "Choose TOML file")
            close_picker(ui, picker(ui, "Widget-template TOML"), "Escape")
            assert settled(cancelled) == {"state": "cancelled"}

            editor_file = project / "editor file.txt"
            editor_file.write_text("Disposal fixture")
            editor = submit("app.open_editor", path=str(editor_file), line=3, column=4)
            description = review("Open in editor", editor, "Open editor once")
            assert (
                str(editor_file) in description
                and "Line 3" in description
                and "Column 4" in description
            )
            assert settled(editor) == {"state": "completed", "result": {"type": "done"}}
            until(
                "editor invocation",
                lambda: capture.is_file() and capture.stat().st_size,
            )
            assert capture.read_text().splitlines() == [str(editor_file), "3", "4"]

            capture.unlink()
            url = "https://example.test/client-local"
            launch = submit("app.open_url", url=url)
            assert url in review("Open link", launch, "Open link once")
            assert settled(launch) == {"state": "completed", "result": {"type": "done"}}
            until(
                "link invocation", lambda: capture.is_file() and capture.stat().st_size
            )
            assert capture.read_text().splitlines() == [url]
            ui.close(process)


if __name__ == "__main__":
    enable_accessibility()
    screen = display.Display()
    try:
        with TemporaryDirectory(prefix="daedalus-local-") as folder:
            # The GTK test types a path with the X11 keymap, which needs only
            # letters, digits, and unshifted punctuation for this fixture.
            scratch = Path(folder) / "test"
            scratch.mkdir()
            exercise(Path(sys.argv[1]).resolve(), scratch, screen)
    finally:
        screen.close()
