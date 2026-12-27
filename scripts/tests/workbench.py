"""Drive the Linux workbench under Xvfb with a disposable daemon and package manager."""

import json
import os
import re
import shutil
import subprocess
import sys
import time
from collections import deque
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import ClassVar

from Xlib import XK, X, display, protocol
from Xlib.ext import xtest

# The Agent Board copy native and browser share, so these steps follow it.
BOARD_COPY = json.loads(
    (Path(__file__).resolve().parent / "fixtures" / "agent-board-copy.json").read_text(
        encoding="utf-8"
    )
)
CONVERSATION = BOARD_COPY["conversation_labels"]


def result_owner(outcome, name):
    return f"{outcome} · {name}"


def result_card(outcome, name, goal):
    return f"{result_owner(outcome, name)} · {goal}"


for _case in BOARD_COPY["result_card"]:
    _outcome = _case["outcome"].capitalize()
    assert result_owner(_outcome, _case["name"]) == _case["owner"], _case
    assert result_card(_outcome, _case["name"], _case["goal"]) == _case["label"], _case


def until(description, check):
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {description}")


@contextmanager
def running(binary, args, project, env):
    with (project.parent / f"{binary.name}.log").open("w+") as log:
        process = subprocess.Popen(
            [binary, *args], cwd=project, env=env, stdout=log, stderr=subprocess.STDOUT
        )
        try:
            yield process
        except BaseException:
            log.seek(0)
            print(log.read(), file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def dbus(connection, destination, path, method, *arguments):
    result = subprocess.run(
        [
            "dbus-send",
            connection,
            "--print-reply",
            "--reply-timeout=1000",
            f"--dest={destination}",
            path,
            method,
            *arguments,
        ],
        capture_output=True,
        text=True,
        timeout=3,
    )
    # A control can disappear between calls while the view updates.
    return result.stdout if result.returncode == 0 else ""


class Accessibility:
    ROOT = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")

    def __init__(self):
        reply = dbus(
            "--session", "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus.GetAddress"
        )
        address = re.search(r'string "([^"]+)"', reply)
        assert address, f"AT-SPI bus unavailable: {reply}"
        self.connection = f"--bus={address[1]}"

    def call(self, node, interface, *arguments):
        return dbus(self.connection, *node, interface, *arguments)

    def children(self, node):
        return re.findall(
            r'string "([^"]+)"\s+object path "([^"]+)"',
            self.call(node, "org.a11y.atspi.Accessible.GetChildren"),
        )

    def property(self, node, name):
        reply = self.call(
            node,
            "org.freedesktop.DBus.Properties.Get",
            "string:org.a11y.atspi.Accessible",
            f"string:{name}",
        )
        match = re.search(r'string "([^"]*)"', reply)
        return match[1] if match else ""

    def find_all(self, root, label, *, prefix=False, description=None, timed=False):
        nodes = deque(self.children(root))
        while nodes:
            node = nodes.popleft()
            name = self.property(node, "Name")
            # A conversation entry starts with the time it happened.
            if timed:
                name = re.sub(r"^\d\d:\d\d · ", "", name)
            matches = name.startswith(label) if prefix else name == label
            # A description is the exact text, or a test for text that carries an age.
            actual = self.property(node, "Description")
            if matches and (
                description is None
                or (
                    description(actual)
                    if callable(description)
                    else actual == description
                )
            ):
                yield node
            nodes.extend(self.children(node))

    def find(self, root, label, *, prefix=False, description=None, timed=False):
        return next(
            self.find_all(
                root, label, prefix=prefix, description=description, timed=timed
            ),
            None,
        )

    def window(self):
        for app in self.children(self.ROOT):
            window = self.find(app, "Daedalus Workbench")
            if window:
                return window
        return None

    def has_state(self, node, state):
        reply = self.call(node, "org.a11y.atspi.Accessible.GetState")
        words = re.findall(r"uint32 (\d+)", reply)
        return bool(words and int(words[0]) & (1 << state))

    def focused(self, node):
        return self.has_state(node, 12)  # ATSPI_STATE_FOCUSED

    def text(self, node):
        reply = self.call(node, "org.a11y.atspi.Text.GetText", "int32:0", "int32:-1")
        match = re.search(r'string "([^"]*)"', reply)
        return match[1] if match else None

    def checked(self, node):
        return self.has_state(node, 4)  # ATSPI_STATE_CHECKED

    def center(self, node, *, button):
        if button:
            actions = self.call(node, "org.a11y.atspi.Action.GetActions")
            if 'string "click"' not in actions:
                return None
        bounds = self.extents(node)
        if bounds:
            x, y, width, height = bounds
            return x + width // 2, y + height // 2
        return None

    def extents(self, node):
        reply = self.call(node, "org.a11y.atspi.Component.GetExtents", "uint32:0")
        bounds = [int(value) for value in re.findall(r"int32 (-?\d+)", reply)]
        if len(bounds) == 4:
            x, y, width, height = bounds
            if width > 0 and height > 0:
                return x, y, width, height
        return None


class Workbench:
    def __init__(self, screen, process):
        self.screen = screen

        def visible_window():
            if process.poll() is not None:
                raise AssertionError(
                    f"Workbench exited during startup: {process.returncode}"
                )
            for window in screen.screen().root.query_tree().children:
                if (
                    window.get_wm_name() == "Daedalus Workbench"
                    and window.get_attributes().map_state == X.IsViewable
                ):
                    return window
            return None

        self.window = until("mapped workbench", visible_window)
        self.window.set_input_focus(X.RevertToParent, X.CurrentTime)
        screen.sync()
        self.a11y = Accessibility()
        self.tree = until("accessible workbench", self.a11y.window)

    def key(self, *names):
        keys = [self.screen.keysym_to_keycode(XK.string_to_keysym(n)) for n in names]
        for key in keys:
            xtest.fake_input(self.screen, X.KeyPress, key)
        for key in reversed(keys):
            xtest.fake_input(self.screen, X.KeyRelease, key)
        self.screen.sync()

    def shortcut(self, name):
        self.key("Control_L", "Shift_L", name)

    # Characters whose key needs a name, and Shift on a US layout.
    TYPED_KEYS: ClassVar[dict[str, tuple[str, ...]]] = {
        " ": ("space",),
        "@": ("Shift_L", "at"),
        "-": ("minus",),
        "_": ("Shift_L", "underscore"),
        ".": ("period",),
    }

    def type_text(self, text):
        for char in text:
            self.key(*self.TYPED_KEYS.get(char, (char,)))

    def click(self, x, y):
        xtest.fake_input(self.screen, X.MotionNotify, x=x, y=y)
        for event in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(self.screen, event, 1)
        self.screen.sync()

    def find(self, label, *, prefix=False, description=None, timed=False):
        return self.a11y.find(
            self.tree, label, prefix=prefix, description=description, timed=timed
        )

    def wait_control(self, label, *, prefix=False, timed=False):
        return until(label, lambda: self.find(label, prefix=prefix, timed=timed))

    def wait_absent(self, label, *, prefix=False):
        until(f"{label} to close", lambda: not self.find(label, prefix=prefix))

    def wait_focus(self, label, *, description=None):
        def focused():
            node = self.find(label, description=description)
            return node if node and self.a11y.focused(node) else None

        return until(f"keyboard focus on {label}", focused)

    def control_center(
        self,
        label,
        *,
        prefix=False,
        button=True,
        index=0,
        description=None,
        within=None,
    ):
        nodes = self.a11y.find_all(
            within or self.tree, label, prefix=prefix, description=description
        )
        centers = (self.a11y.center(node, button=button) for node in nodes)
        for match, center in enumerate(value for value in centers if value):
            if match == index:
                return center
        return None

    def click_control(
        self,
        label,
        *,
        prefix=False,
        button=True,
        index=0,
        description=None,
        within=None,
    ):
        center = until(
            f"enabled, visible {label}",
            lambda: self.control_center(
                label,
                prefix=prefix,
                button=button,
                index=index,
                description=description,
                within=within,
            ),
        )
        self.click(*center)

    def activate_button(self, label, *, description=None):
        def activated():
            for node in self.a11y.find_all(self.tree, label, description=description):
                if self.a11y.center(node, button=True):
                    reply = self.a11y.call(
                        node, "org.a11y.atspi.Action.DoAction", "int32:0"
                    )
                    return "boolean true" in reply
            return False

        until(f"accessibility click on {label}", activated)

    def close(self, process):
        event = protocol.event.ClientMessage(
            window=self.window,
            client_type=self.screen.intern_atom("WM_PROTOCOLS"),
            data=(
                32,
                [self.screen.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0],
            ),
        )
        self.window.send_event(event)
        self.screen.flush()
        assert process.wait(timeout=15) == 0


def fixture(scratch):
    project = scratch / "orbit"
    project.mkdir()
    for name in ("config", "runtime", "state", "bin"):
        (scratch / name).mkdir(mode=0o700)
    for name in ("sh", "touch", "cat", "mkdir", "chmod", "env", "git", "hostname"):
        (scratch / "bin" / name).symlink_to(shutil.which(name))
    npm = scratch / "bin/npm"
    npm.write_text(
        """#!/bin/sh
set -eu
case "$*" in
    'install -g @openai/codex')
        cat > "$PATH/codex" <<'AGENT'
#!/bin/sh
touch agent-started
exec cat
AGENT
        chmod +x "$PATH/codex" ;;
    ci) mkdir node_modules ;;
    test)
        if [ -f fail-tests ]; then
            echo "parity runner failure"
            exit 9
        fi
        echo ran >> test-runs ;;
    'run dev') touch server-started ;;
    *) exit 3 ;;
esac
"""
    )
    npm.chmod(0o755)
    cargo = scratch / "bin/cargo"
    cargo.write_text(
        '#!/bin/sh\n[ "$*" = "test --workspace" ] || exit 3\ntouch cargo-test-ran\n'
    )
    cargo.chmod(0o755)
    (project / "package.json").write_text('{"scripts":{"dev":"demo","test":"fixture"}}')
    (project / "package-lock.json").write_text("{}")
    (project / ".daedalus.toml").write_text('[agent]\ncommand = ["codex"]\n')
    env = dict(
        os.environ,
        PATH=str(scratch / "bin"),
        HOME=str(scratch),
        XDG_CONFIG_HOME=str(scratch / "config"),
        XDG_RUNTIME_DIR=str(scratch / "runtime"),
        XDG_STATE_HOME=str(scratch / "state"),
        DAEDALUS_SOCKET=str(scratch / "daemon.sock"),
        WINIT_X11_SCALE_FACTOR="1",
    )
    for name in ("WAYLAND_DISPLAY", "DAEDALUS_CONFIG", "DAEDALUS_AUTH_TOKEN"):
        env.pop(name, None)
    return project, env


def capture_window(ui, directory, name):
    time.sleep(0.15)
    subprocess.run(
        ["import", "-window", hex(ui.window.id), Path(directory) / name],
        check=True,
        timeout=5,
    )


def capture_setup_review(ui, directory, name, *, capture_scrolled=False):
    original = ui.window.get_geometry()
    ui.window.configure(x=0, y=0, width=320, height=420)
    ui.screen.sync()

    labels = ("Back", "Cancel", "Check executables", "Open and start 1 terminal")

    def compact_footer():
        centers = [ui.control_center(label) for label in labels]
        if all(centers):
            back, cancel, check, launch = centers
            if (
                back[0] == check[0] < cancel[0] == launch[0]
                and back[1] == cancel[1] < check[1] == launch[1] < 420
            ):
                return centers
        return None

    try:
        footer = until("compact Setup Review footer", compact_footer)
        assert ui.control_center("Coding agent command", button=False) is None
        if directory:
            capture_window(ui, directory, name)
        ui.click_control("Command details")
        command = until(
            "coding agent command",
            lambda: ui.control_center("Coding agent command", button=False),
        )
        xtest.fake_input(ui.screen, X.MotionNotify, x=160, y=180)
        for event in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(ui.screen, event, 5)
        ui.screen.sync()
        until(
            "scroll Setup Review draft",
            lambda: ui.control_center("Coding agent command", button=False) != command,
        )
        assert compact_footer() == footer, "scrolling the draft moved its footer"
        if capture_scrolled:
            capture_window(ui, directory, "desktop-setup-review-scrolled.png")
        ui.click_control("Command details")
        # X sync only flushes input. Wait for the app to collapse the editor
        # before resizing moves the disclosure away from the click.
        ui.wait_absent("Coding agent command")
    finally:
        ui.window.configure(
            x=original.x, y=original.y, width=original.width, height=original.height
        )
        ui.screen.sync()
    until(
        "restored Setup Review",
        lambda: (
            ui.control_center("Review setup", button=False)
            == (original.x + original.width // 2, original.y + original.height // 2)
        ),
    )


def capture_docs_setup_review(
    binaries, ui_args, project, env, screen, directory, project_name_field
):
    data = Path(__file__).resolve().parents[1] / "data"
    manifest = json.loads((data / "docs-screenshots.json").read_text(encoding="utf-8"))
    name = manifest["desktop"]["desktop-setup-review.png"]
    # The scale of the other desktop images. At the tests' own scale of 1 the
    # dialog is too small to read on a screen of this size.
    env = dict(env, WINIT_X11_SCALE_FACTOR="2.5")
    with running(binaries / "daedalus-ui", ui_args, project, env) as client:
        ui = Workbench(screen, client)
        ui.wait_control(project_name_field)
        ui.window.configure(x=0, y=0, width=2560, height=1440)
        ui.screen.sync()
        ui.key("Return")
        ui.wait_control("Start coding agent")
        capture_window(ui, directory, name)


def exercise(binaries, scratch, screen):
    project, env = fixture(scratch)
    screenshots = os.environ.get("DAEDALUS_WIDGET_SCREENSHOTS")
    desktop_captures = os.environ.get("DAEDALUS_DESKTOP_CAPTURE_DIR")
    docs_captures = os.environ.get("DAEDALUS_DOCS_CAPTURE_DIR")
    ui_args = ["--no-auto-spawn"]
    if docs_captures:
        ui_config = scratch / "ui.toml"
        ui_config.write_text('theme = "daedalus-dark"\n', encoding="utf-8")
        ui_args.extend(["--config", ui_config])

    def capture(ui, name):
        if screenshots:
            capture_window(ui, screenshots, name)

    def cli(*args):
        return subprocess.run(
            [binaries / "daedalus-ctl", *args],
            env=env,
            capture_output=True,
            text=True,
            timeout=5,
        )

    args = [
        "--runtime-dir",
        scratch / "daemon",
        "--state-file",
        scratch / "state.json",
        "--events-socket",
        scratch / "events.sock",
    ]
    # The UI suggests the daemon host's home as the folder, not its own working dir.
    with running(binaries / "daedalusd", args, project, dict(env, HOME=str(project))):
        until("daemon", lambda: cli("ping").returncode == 0)
        # The workspace rail button and this dialog share the New workspace name.
        project_name_field = "Name (optional)"
        if docs_captures:
            capture_docs_setup_review(
                binaries,
                ui_args,
                project,
                env,
                screen,
                docs_captures,
                project_name_field,
            )
        with running(binaries / "daedalus-ui", ui_args, project, env) as client:
            ui = Workbench(screen, client)
            ui.wait_control(project_name_field)
            ui.key("Escape")
            ui.wait_absent(project_name_field)
            assert "panes=" not in cli("workspace", "list").stdout
            ui.shortcut("n")
            ui.wait_control(project_name_field)
            ui.key("Return")
            ui.wait_control("Review setup")
            launch = ui.wait_control("Start coding agent")
            assert ui.a11y.checked(launch)
            ui.click_control("Start coding agent")
            until("launch checkbox cleared", lambda: not ui.a11y.checked(launch))
            ui.wait_focus("Start coding agent")
            ui.key("space")
            until(
                "launch checkbox restored from the keyboard",
                lambda: ui.a11y.checked(launch),
            )
            if docs_captures:
                capture_setup_review(ui, None, None)
            elif desktop_captures:
                capture_setup_review(
                    ui,
                    desktop_captures,
                    "desktop-setup-review.png",
                    capture_scrolled=True,
                )
            ui.click_control("Install here")
            until(
                "tool installation", lambda: os.access(scratch / "bin/codex", os.X_OK)
            )
            ui.wait_control("Installer finished. Tool availability refreshed.")
            ui.wait_absent("Install here")
            ui.click_control("Install project dependencies", prefix=True)
            until("project dependencies", lambda: (project / "node_modules").is_dir())
            ui.wait_absent("Install project dependencies", prefix=True)
            ui.click_control("Open and start 1 terminal")
            until("agent launched", lambda: (project / "agent-started").exists())
            assert not (project / "server-started").exists()
            assert not (project / "test-runs").exists()
            ui.wait_absent("Review setup")
            ui.wait_control("Workspace orbit")
            ui.wait_control("Run tests")
            exercise_keyboard(ui)
            ui.shortcut("t")
            runs = project / "test-runs"
            until(
                "on-demand test", lambda: runs.exists() and runs.read_text() == "ran\n"
            )
            ui.shortcut("s")
            ui.click_control("Pane widgets")
            ui.click_control("+ Add service widget")
            ui.click_control("Service preset", prefix=True)
            ui.click_control("Service")
            ui.click_control("Service label", button=False)
            ui.key("a")
            ui.key("p")
            ui.key("i")
            ui.click_control("Runner preset", prefix=True)
            ui.click_control("Cargo Check")
            ui.click_control("Show duration", prefix=True)
            ui.click_control("Hide")
            ui.click_control("Show warnings", prefix=True)
            ui.click_control("Show")
            ui.key("Control_L", "s")

            def widget_settings():
                result = cli("workspace", "configure", "--dir", project, "--json")
                assert result.returncode == 0, result.stderr
                widgets = json.loads(result.stdout)["document"].get("pane_widgets")
                if widgets:
                    for role in ("service", "runner"):
                        widgets[role] = {
                            key: value
                            for key, value in widgets[role].items()
                            if value is not None
                        }
                return widgets

            saved = until("saved widget settings", widget_settings)
            assert saved["service_enabled"] is True
            assert saved["service"] == {"preset": "service", "label": "api"}
            assert saved["runner"] == {
                "preset": "cargo-check",
                "show_duration": False,
                "show_warnings": True,
            }
            ui.wait_control("Done")
            ui.click_control("Remove service widget")
            ui.wait_control("+ Add service widget")
            ui.key("Control_L", "s")
            until(
                "removed service widget",
                lambda: widget_settings().get("service_enabled") is False,
            )
            assert widget_settings()["service"] == {}
            assert widget_settings()["runner"] == saved["runner"]
            assert not list((scratch / "config").glob("*/config.widgets/*.toml"))
            ui.wait_control("Done")
            ui.key("Escape")
            ui.wait_absent("Save widgets")
            ui.shortcut("s")
            ui.click_control("Custom widgets")
            ui.click_control("+ New widget")
            ui.click_control("Template")
            ui.click_control("Git Worktree")
            ui.click_control("Load template")

            def template_loaded():
                # Loading the template replaces the accessible editor controls.
                name = ui.find("Widget name")
                return name and 'string "Git Worktree"' in ui.a11y.call(
                    name, "org.a11y.atspi.Text.GetText", "int32:0", "int32:-1"
                )

            until("Git Worktree template loads into the editor", template_loaded)
            capture(ui, "widget-editor.png")
            ui.click_control("Appearance")
            ui.click_control("Spacious")
            ui.click_control("Flat")
            ui.click_control("Save widget")
            until(
                "custom widget stored on the daemon",
                lambda: (
                    "Git Worktree" in cli("widget", "list", "--dir", project).stdout
                ),
            )
            # The daemon writes before the editor receives its save acknowledgement.
            ui.wait_control("Close")
            if screenshots:
                export = cli(
                    "workspace",
                    "export",
                    "--dir",
                    project,
                    "--file",
                    project / ".daedalus-workspace.toml",
                )
                assert export.returncode == 0, export.stderr
                ui.click_control("Import / export")
                ui.click_control("Preview shared repo file")
                ui.wait_control("Apply workspace")
                capture(ui, "workspace-import.png")
            ui.key("Escape")
            ui.wait_control("Run tests")
            created = cli("widget", "list", "--dir", project, "--json")
            assert created.returncode == 0, created.stderr
            git_widget = next(
                widget
                for widget in json.loads(created.stdout)
                if widget["name"] == "Git Worktree"
            )
            assert git_widget["definition"]["display"]["appearance"] == {
                "density": "spacious",
                "surface": "flat",
                "status": "light_and_text",
            }
            cargo_patch = scratch / "cargo-button.json"
            cargo_patch.write_text(
                json.dumps(
                    {
                        "template": "cargo-test",
                        "order": 1,
                        "definition": {
                            "display": {"appearance": {"accent": "#D34DF2"}}
                        },
                    }
                )
            )
            created = cli(
                "widget",
                "configure",
                "cargo-test",
                "--create",
                "--dir",
                project,
                "--patch",
                cargo_patch,
            )
            assert created.returncode == 0, created.stderr
            ui.click_control("Run Cargo Test")
            until(
                "Cargo button ran tests", lambda: (project / "cargo-test-ran").exists()
            )
            subprocess.run(["git", "init", "-q", project], env=env, check=True)
            diff_patch = scratch / "git-button.json"
            diff_patch.write_text(
                json.dumps(
                    {
                        "pinned": True,
                        "definition": {
                            "display": {
                                "elements": [{"kind": "button", "action": "open"}]
                            }
                        },
                    }
                )
            )
            changed = cli(
                "widget",
                "configure",
                git_widget["id"],
                "--dir",
                project,
                "--patch",
                diff_patch,
            )
            assert changed.returncode == 0, changed.stderr
            ui.click_control("View diff")
            ui.wait_control("Widget output")
            assert not ui.find("Settings sections")
            ui.click_control("Close")
            ui.wait_absent("Widget output")
            ui.close(client)

        # Reconnect to the daemon and run the saved assignment again.
        with running(
            binaries / "daedalus-ui", ["--no-auto-spawn"], project, env
        ) as client:
            ui = Workbench(screen, client)
            ui.wait_control("Workspace orbit")
            ui.wait_control("Run tests")
            ui.shortcut("t")
            until("restored test assignment", lambda: runs.read_text() == "ran\nran\n")
            listing = cli("workspace", "list")
            assert listing.returncode == 0 and listing.stdout.count("panes=") == 1, (
                listing
            )
            ui.close(client)

        # Close the workspace, then reopen the project from the recent list.
        ids = [
            line.split()[0]
            for line in cli("workspace", "list").stdout.splitlines()
            if line.strip()
        ]
        assert len(ids) == 1, ids
        assert cli("workspace", "close", ids[0]).returncode == 0
        assert "panes=" not in cli("workspace", "list").stdout
        assert "orbit" in cli("workspace", "recent").stdout
        (project / "agent-started").unlink()
        with running(
            binaries / "daedalus-ui", ["--no-auto-spawn"], project, env
        ) as client:
            ui = Workbench(screen, client)
            ui.wait_control(project_name_field)
            try:
                ui.activate_button(f"orbit, {project}", description="Open saved setup")
                ui.wait_control("Workspace orbit")
                until("agent relaunched", lambda: (project / "agent-started").exists())
            except AssertionError as error:
                try:
                    if desktop_captures:
                        capture_window(
                            ui, desktop_captures, "desktop-reopen-timeout.png"
                        )
                    labels = [
                        ui.a11y.property(node, "Name")
                        for node in ui.a11y.children(ui.tree)
                    ]
                    error.add_note(f"Workbench status and controls: {labels}")
                    listing = cli("workspace", "list", "--json")
                    error.add_note(f"Workspaces: {listing.stdout or listing.stderr}")
                    recents = cli("workspace", "recent")
                    error.add_note(
                        f"Recent projects: {recents.stdout or recents.stderr}"
                    )
                except (OSError, subprocess.SubprocessError) as diagnostics:
                    error.add_note(
                        f"Could not collect reconnect diagnostics: {diagnostics}"
                    )
                raise
            assert not (project / "server-started").exists()
            ui.wait_absent(project_name_field)
            assert cli("workspace", "list").stdout.count("panes=") == 1
            # The toolbar can move while the workspace reopens.
            ui.activate_button("Launch and workspace actions")
            ui.wait_control("Launch or stop sessions")
            ui.activate_button("Launch or stop sessions")
            ui.wait_control("Workspace sessions")
            ui.key("Escape")
            ui.wait_control("Launch or stop sessions")
            ui.key("Escape")
            ui.wait_absent("Launch or stop sessions")
            exercise_workspace_status(ui, cli)
            exercise_agent_board(ui, cli, desktop_captures)
            exercise_runner_failure(ui, project)
            ui.close(client)

        listing = cli("workspace", "list", "--json")
        assert listing.returncode == 0, listing.stderr
        previous = json.loads(listing.stdout)[0]["id"]
        assert cli("workspace", "close", previous).returncode == 0
        with running(
            binaries / "daedalus-ui", ["--no-auto-spawn"], project, env
        ) as client:
            ui = Workbench(screen, client)
            ui.wait_control("Connected", prefix=True)
            ui.activate_button("Create only")
            ui.wait_control("Workspace orbit")
            listing = cli("workspace", "list", "--json")
            assert listing.returncode == 0, listing.stderr
            created = json.loads(listing.stdout)
            assert len(created) == 1
            assert created[0]["id"] != previous
            assert created[0]["root_dir"] == str(project)
            assert created[0]["pane_ids"] == []
            ui.close(client)


def exercise_keyboard(ui):
    terminal = "Coding agent, Agent pane in orbit"
    terminal_node = ui.wait_focus(terminal)
    ui.type_text("paritymarker")
    ui.key("Return")
    until(
        "terminal output exposed as accessible text",
        lambda: (
            "paritymarker"
            in ui.a11y.call(
                terminal_node, "org.a11y.atspi.Text.GetText", "int32:0", "int32:-1"
            )
        ),
    )

    ui.key("Control_L", "k")
    ui.wait_control("Command palette")
    ui.type_text("search term")
    ui.wait_control("Search terminal")
    ui.key("Return")
    ui.wait_absent("Command palette")
    query = ui.wait_focus("Search query")
    assert ui.a11y.center(query, button=False)
    ui.type_text("paritymarker")

    def previous_match():
        node = ui.find("Previous match")
        return node and ui.a11y.center(node, button=True)

    until("an enabled terminal search match", previous_match)
    query_x, query_y, _, query_height = ui.a11y.extents(query)
    ui.click(query_x + 4, query_y + query_height // 2)
    ui.type_text("x")
    until(
        "clicking the start of Find moves the insertion point",
        lambda: (
            '"xparitymarker"'
            in ui.a11y.call(query, "org.a11y.atspi.Text.GetText", "int32:0", "int32:-1")
        ),
    )
    original = ui.window.get_geometry()
    ui.window.configure(x=0, y=0, width=320, height=500)
    ui.screen.sync()
    ui.key("Shift_L", "Tab")
    close_find = ui.wait_focus("Close Find")

    def compact_close_bounds():
        bounds = ui.a11y.extents(close_find)
        return bounds if bounds and bounds[0] + bounds[2] <= 320 else None

    close_x, close_y, close_width, close_height = until(
        "Close Find inside the narrow window", compact_close_bounds
    )
    assert close_width >= 24 and close_height >= 24
    ui.click_control("Search query", button=False)
    ui.wait_focus("Search query")
    ui.key("Shift_L", "Tab")
    ui.wait_focus("Close Find")
    ui.click(close_x + close_width // 2, close_y + close_height // 2)
    ui.wait_absent("Search pane")
    ui.wait_focus(terminal)
    ui.shortcut("f")
    ui.wait_focus("Search query")
    ui.key("Shift_L", "Tab")
    ui.wait_focus("Close Find")
    ui.key("Return")
    ui.wait_absent("Search pane")
    ui.wait_focus(terminal)
    ui.window.configure(
        x=original.x, y=original.y, width=original.width, height=original.height
    )
    ui.screen.sync()

    if ui.find("Split terminals"):
        ui.shortcut("z")
    ui.wait_control("Focus terminal")
    divider = "Resize Agent and right terminals"
    ui.wait_control(divider)
    ui.key("F6")
    node = ui.wait_focus(divider)
    before = ui.a11y.center(node, button=False)
    assert before

    def divider_moved():
        after = ui.a11y.center(node, button=False)
        return after and after[0] > before[0]

    ui.key("Right")
    until("keyboard resize to move the column divider", divider_moved)
    ui.key("Escape")
    ui.wait_focus(terminal)


def exercise_runner_failure(ui, project):
    (project / "fail-tests").touch()
    ui.shortcut("t")
    ui.wait_control("Inspect runner failure in orbit")
    ui.shortcut("u")
    ui.click_control("View failure · ", prefix=True)
    ui.wait_control("Runner failure")
    ui.wait_control("Exit status · 9")
    ui.wait_control("Output")
    ui.wait_control("parity runner failure")
    ui.wait_control("Forward failure")
    ui.click_control("Close")
    ui.wait_absent("Runner failure")


def exercise_workspace_status(ui, cli):
    ui.shortcut("s")
    ui.click_control("Diagnostics")
    ui.click_control("Refresh diagnostics")
    status_center = until(
        "Workspace status at the top of Diagnostics",
        lambda: ui.control_center("Workspace status"),
    )

    def reveal_diagnostic(label, *, prefix=False):
        def visible():
            node = ui.find(label, prefix=prefix)
            if node is None:
                ui.key("Down")
            return node

        return until(f"scroll to {label}", visible)

    reveal_diagnostic("Daemon session")
    reveal_diagnostic("Session origin · Daemon RPC")
    session = reveal_diagnostic("Session ID · ", prefix=True)
    identity = ui.a11y.property(session, "Name")
    assert re.fullmatch(r"Session ID · [0-9a-f-]{36}", identity), identity
    reveal_diagnostic("Workbench revision · ", prefix=True)
    reveal_diagnostic("Agent board · 0 participants, 0 proposals, 0 tasks")
    ui.key("Home")
    # XSync confirms key delivery. Wait for the accessibility bounds to catch up.
    until(
        "Workspace status returned to the top of Diagnostics",
        lambda: ui.control_center("Workspace status") == status_center,
    )
    ui.click(*status_center)
    ui.wait_focus("Source")
    ui.click_control("Back")
    ui.wait_focus("Workspace status")
    ui.key("Return")
    ui.wait_focus("Source")
    ui.click_control("Label", button=False)
    ui.type_text("release ready")
    ui.click_control("Level · Info")
    ui.click_control("Warning")
    ui.wait_focus("Level · Warning")
    ui.click_control("Publish status")
    ui.wait_control("Status published.")
    ui.wait_focus("Source")

    def has_status(marker="desktop.manual:release ready"):
        result = cli("workspace", "list")
        assert result.returncode == 0, result.stderr
        return marker in result.stdout

    def reveal_status_action(label):
        # Agent choices and source actions can be below the Settings viewport.
        def visible():
            center = ui.control_center(label)
            if center is None:
                ui.key("Tab")
            return center

        return until(f"reach {label} by keyboard", visible)

    def click_status_action(label):
        ui.click(*reveal_status_action(label))

    until("published source on the workspace", has_status)
    click_status_action("Clear release ready · desktop.manual")
    ui.wait_control("Status cleared.")
    until("cleared listed source on the workspace", lambda: not has_status())
    click_status_action("Publish status")
    ui.wait_control("Status published.")
    until("published source before bulk clear", has_status)
    workspace = json.loads(cli("workspace", "list", "--json").stdout)[0]["id"]
    published = cli(
        "status",
        "publish",
        "--workspace",
        workspace,
        "--source",
        "secondary",
        "--label",
        "checks passed",
    )
    assert published.returncode == 0, published.stderr
    secondary = "secondary:checks passed"
    until("published a second source", lambda: has_status(secondary))
    reveal_status_action("Clear checks passed · secondary")
    click_status_action("Clear all external statuses")
    ui.wait_control("Status cleared.")
    until(
        "cleared all sources on the workspace",
        lambda: not has_status() and not has_status(secondary),
    )
    click_status_action("Agent state · Idle")
    ui.key("Tab")
    ui.wait_focus("Idle")
    ui.key("Down")
    ui.wait_focus("Thinking")
    ui.key("Return")
    ui.wait_focus("Agent state · Thinking")
    ui.click_control("Set agent state")
    ui.wait_control("Agent state updated.")
    ui.key("Escape")

    def agent_thinking():
        node = ui.find("Coding agent, Agent pane in orbit")
        return node and "Agent thinking" in ui.a11y.property(node, "Description")

    until("daemon agent status in the terminal accessibility tree", agent_thinking)


def board_mission_regions(ui, scenario):
    for region in scenario["regions"]:
        until(
            f"{region} region",
            lambda region=region: next(ui.a11y.find_all(ui.tree, region), None),
        )


def wait_goal_line_focus(ui):
    until(
        "keyboard focus on the goal line",
        lambda: next(
            (
                node
                for node in ui.a11y.find_all(ui.tree, "Goal · ", prefix=True)
                if ui.a11y.focused(node)
            ),
            None,
        ),
    )


def exercise_agent_board(ui, cli, desktop_captures):
    scenario = json.loads(
        (Path(__file__).parent / "fixtures" / "workbench-ux-scenarios.json").read_text(
            encoding="utf-8"
        )
    )["board_mission_regions"]
    listing = cli("workspace", "list", "--json")
    assert listing.returncode == 0, listing.stderr
    workspace = json.loads(listing.stdout)[0]["id"]

    def agent(*args):
        result = cli("agent", *args, "--workspace", workspace)
        assert result.returncode == 0, result.stderr
        return json.loads(result.stdout)

    def timeline_events():
        # The timeline comes in pages; read them all.
        events, after = [], 0
        while True:
            page = agent("timeline", "--after", str(after))["page"]
            events.extend(page["events"])
            if not page["events"] or page["cursor"] <= after:
                return events
            after = page["cursor"]

    def person_sent(to, text):
        return any(
            event["kind"] == "message"
            and event["from"] == "the person"
            and event["to"] == to
            and event["text"] == text
            for event in timeline_events()
        )

    def spawn_agent():
        result = cli(
            "pane", "spawn", workspace, "--role", "agent", "--shell", "/bin/sh"
        )
        assert result.returncode == 0, result.stderr
        return result.stdout.strip()

    spare = spawn_agent()
    terminal = "Coding agent, Agent pane in orbit"
    ui.wait_focus(terminal)
    # The fixture's desktop window: beside the workspace sidebar, Team, Work and
    # Conversation sit side by side with nothing to scroll.
    board_window = ui.window.get_geometry()
    wide = scenario["viewport"]["wide"]
    ui.window.configure(x=0, y=0, width=wide["width"], height=wide["height"])
    ui.screen.sync()
    ui.shortcut("g")
    # Under 1200 px the header's actions after its first two move into "More actions".
    ui.wait_focus("More actions")
    ui.wait_control("Workspaces")
    ui.wait_control("Workspace views")
    ui.wait_control("Workspace settings")
    ui.wait_control("New goal")
    ui.wait_control(scenario["goalLineEmpty"])
    # An empty board is the first-run panel: "More actions" ends the header, then come
    # its Start a team and the open Agent terminal to add.
    first_run = BOARD_COPY["first_run"]
    ui.wait_control(first_run["title"])
    ui.key("Tab")
    ui.wait_focus(first_run["start"])
    ui.key("Tab")
    ui.wait_focus(first_run["add_terminal"])
    ui.key("Return")
    ui.wait_focus("Name")

    def field_holds(label, value):
        # Return only submits once every typed key has reached the field.
        until(
            f"{label} holding {value!r}",
            lambda: any(
                ui.a11y.text(node) == value for node in ui.a11y.find_all(ui.tree, label)
            ),
        )

    def edit(label, value):
        def focus_field():
            for node in ui.a11y.find_all(ui.tree, label):
                if not ui.a11y.has_state(node, 7):  # ATSPI_STATE_EDITABLE
                    continue
                if ui.a11y.center(node, button=False):
                    reply = ui.a11y.call(node, "org.a11y.atspi.Component.GrabFocus")
                    if "boolean true" in reply:
                        return node
            return None

        # A successful request queues focus. Wait for that field before typing.
        field = until(f"focus request for {label}", focus_field)
        until(f"keyboard focus on {label}", lambda: ui.a11y.focused(field))
        ui.key("Control_L", "a")
        ui.type_text(value)
        field_holds(label, value)

    def click_in_drawer(label):
        # The drawer comes last in the tree, after a Team button with the same label.
        def center():
            centers = [
                value
                for value in (
                    ui.a11y.center(node, button=True)
                    for node in ui.a11y.find_all(ui.tree, label)
                )
                if value
            ]
            return centers[-1] if centers else None

        ui.click(*until(f"enabled, visible {label} in the drawer", center))

    for index, name in enumerate(scenario["seed"]["participants"]):
        if index:
            ui.click_control("Add an open terminal")
        edit("Name", "x" + name)
        ui.key("Home")
        ui.key("Delete")
        field_holds("Name", name)
        # A background board read hides Submit and disables Return while pending.
        ui.wait_control(BOARD_COPY["team_and_work_labels"]["add_to_board"])
        ui.key("Return")
        until(
            f"registered participant {name}",
            lambda name=name: any(
                member["name"] == name for member in agent("board")["participants"]
            ),
        )
    # With agents on the board, its regions replace the first-run panel.
    board_mission_regions(ui, scenario)
    participants = agent("board")["participants"]
    lead_index = next(
        i for i, member in enumerate(participants) if member["pane"] != spare
    )
    # An agent's Details opens its drawer; its "More actions" makes it the orchestrator.
    lead_name = participants[lead_index]["name"]
    ui.click_control("Details", description=lead_name)
    ui.click_control("More actions", description=lead_name)
    ui.click_control("Make orchestrator", description=lead_name)
    lead = until("orchestrator selected", lambda: agent("board")["orchestrator"])
    ui.key("Escape")
    ui.wait_absent("Close")
    worker = next(
        member for member in agent("board")["participants"] if member["name"] != lead
    )

    def dispatch(action, goal):
        ui.activate_button(action)
        ui.click_control("Recipient · ", prefix=True)
        ui.click_control(worker["name"])
        edit("Goal", goal)
        edit("Done when", "checks pass")
        edit("Artifact references, one per line", "report")
        ui.key("Shift_L", "Return")
        ui.type_text("notes")
        ui.click_control(action)
        return until(
            f"recorded task {goal}",
            lambda: next(
                (
                    task
                    for group in ("proposals", "tasks")
                    for task in agent("board")[group]
                    if task["goal"] == goal
                ),
                None,
            ),
        )

    result = cli("rpc", "events", "--v2")
    assert result.returncode == 0, result.stderr
    cursor = json.loads(result.stdout)["cursor"]

    first = dispatch("Propose task", "review workspace checks")
    second = dispatch("Propose task", "verify terminal output")

    def checked_dispatches():
        result = cli(
            "rpc",
            "events",
            "--epoch",
            cursor["epoch"],
            "--after",
            str(cursor["sequence"]),
        )
        assert result.returncode == 0, result.stderr
        return sum(
            event["action"] == "agent.dispatch_checked"
            and event["workspace_id"] == workspace
            for event in json.loads(result.stdout)["events"]
        )

    until("desktop checked both dispatches", lambda: checked_dispatches() == 2)
    assert first["from"] == lead and first["to"] == worker["name"]
    assert first["done_when"] == "checks pass"
    assert first["artifacts"] == ["report", "notes"]
    ui.wait_control("Needs you")

    def awaiting(task):
        # "{goal}. From {lead} → {worker} · proposed 3s ago"
        prefix = f"{task['goal']}. From {task['from']} → {task['to']} · proposed"
        return lambda text: text.startswith(prefix)

    review_description = awaiting(second)
    ui.click_control("Review task", description=review_description)
    ui.wait_control("Close")
    ui.key("Escape")
    ui.wait_absent("Close")
    ui.wait_focus("Review task", description=review_description)
    ui.wait_control("More actions")
    for task in (second, first):
        ui.click_control(
            "Review task",
            description=awaiting(task),
        )
        ui.wait_control("Done when")
        ui.wait_control("checks pass")
        ui.wait_control("Artifacts")
        ui.wait_control("report")
        ui.wait_control("notes")
        ui.click_control("Approve task")
        until(
            "approval adds the reviewed task to the queue",
            lambda task=task: any(
                entry["id"] == task["id"] for entry in agent("board")["tasks"]
            ),
        )
        ui.wait_absent("Close")

    def claim(task):
        # Claim next is in the agent's drawer, which its card's Details opens.
        ui.click_control("Details", description=task["to"])
        ui.click_control("Claim next")
        until(
            f"claimed task {task['goal']}",
            lambda: any(
                entry["id"] == task["id"] and entry["claimed"]
                for entry in agent("board")["tasks"]
            ),
        )

    def report(task, result, outcome, *, open_details=False):
        if open_details:
            # The daemon can confirm reconnect before the drawer updates. Wait for
            # either the restored task drawer or its clickable card in Work.
            goal = task["goal"]

            def ready_action():
                if ui.control_center("Report result"):
                    return "Report result"
                return ui.control_center(goal)

            center = until(f"Report result or task card for {goal}", ready_action)
            if center != "Report result":
                ui.click(*center)
        ui.click_control("Report result")
        edit("Result", result)
        ui.click_control(outcome)
        ui.click_control("Save task outcome")
        until(
            f"reported outcome for {task['goal']}",
            lambda: (
                not any(entry["id"] == task["id"] for entry in agent("board")["tasks"])
            ),
        )

    claim(second)
    assert cli("pane", "close", worker["pane"]).returncode == 0
    replacement = spawn_agent()
    # The offline agent's card offers Reconnect.
    ui.click_control("Reconnect")
    board = until(
        "Agent Board content",
        lambda: next(
            (
                node
                for node in ui.a11y.find_all(ui.tree, "Agent Board")
                if ui.a11y.children(node)
            ),
            None,
        ),
    )
    ui.click_control("Agent", prefix=True, within=board)
    click_in_drawer("Reconnect participant")
    until(
        "offline participant reconnected to the replacement terminal",
        lambda: any(
            member["name"] == worker["name"]
            and member["pane"] == replacement
            and member["online"]
            for member in agent("board")["participants"]
        ),
    )
    assert agent("board")["tasks"][0]["id"] == second["id"]
    assert agent("board")["tasks"][0]["claimed"]
    report(second, "output verified", "Completed", open_details=True)
    claim(first)
    report(first, "checks blocked", "Blocked")
    ui.click_control("Results")
    ui.click_control(CONVERSATION["agent_picker"])
    ui.click_control(worker["name"])
    ui.wait_control("checks blocked")
    ui.wait_control(result_card("Blocked", worker["name"], "review workspace checks"))
    ui.click_control(
        CONVERSATION["details"], description=result_owner("Blocked", worker["name"])
    )
    ui.wait_control("Close")
    if desktop_captures:
        capture_window(ui, desktop_captures, "desktop-agent-board-result-details.png")
    ui.click_control("Follow-up task")
    ui.wait_control("Goal")
    ui.wait_control("Done when")
    original_height = ui.window.get_geometry().height
    ui.window.configure(height=300)
    ui.screen.sync()

    until("the pinned proposal action", lambda: ui.control_center("Propose task"))
    artifacts_label = "Artifact references, one per line"
    ui.key("End")
    until(
        "visible artifact references",
        lambda: ui.control_center(artifacts_label, button=False),
    )
    until(
        "the proposal action after scrolling",
        lambda: ui.control_center("Propose task"),
    )
    ui.key("Escape")
    ui.window.configure(height=original_height)
    ui.screen.sync()
    # Close the result drawer so Needs you is in view again.
    ui.click_control("Close")
    ui.wait_absent("Close")

    rejected = dispatch("Propose task", "review rejected work")
    ui.click_control(
        "Review task",
        description=awaiting(rejected),
    )
    ui.click_control("Reject task")
    until("proposal removed after rejection", lambda: not agent("board")["proposals"])
    ui.click_control("All")
    ui.wait_control("Proposal rejected", prefix=True, timed=True)
    # The policy chip opens its popover; the choice waits for Save approval mode.
    ui.click_control("Approval required")
    ui.click_control("Direct dispatch")
    ui.wait_control("Save approval mode")
    assert agent("board")["mode"] == "require_approval"
    if desktop_captures:
        capture_window(ui, desktop_captures, "desktop-agent-board-policy-draft.png")
    ui.click_control("Save approval mode")
    ui.wait_absent("Save approval mode")
    until("direct dispatch mode", lambda: agent("board")["mode"] == "auto_start")
    cancelled = dispatch("Dispatch task", "review cancelled work")
    assert not cancelled["claimed"]
    ui.click_control(cancelled["goal"])
    ui.click_control("Cancel task")
    ui.click_control("Confirm cancellation")
    until("queued task removed after cancellation", lambda: not agent("board")["tasks"])
    ui.wait_control("Task cancelled", prefix=True, timed=True)

    # The person writes to one agent from the box under the conversation.
    edit(CONVERSATION["compose_label"], f"@{worker['name']} check the release notes")
    ui.click_control(CONVERSATION["send_message"])
    until(
        "the person's message to the worker",
        lambda: person_sent(worker["name"], "check the release notes"),
    )
    # The feed follows its newest entry, so the message shows without scrolling.
    ui.wait_control("check the release notes")
    # Back to everyone's messages, which the team message below joins.
    ui.click_control(CONVERSATION["agent_picker"])
    ui.click_control(CONVERSATION["everyone"])
    ui.wait_absent(CONVERSATION["everyone"])
    # The header's Refresh board, in "More actions" here, reads the board and team.
    ui.click_control("More actions")
    ui.click_control("Refresh board")
    ui.wait_control("Board refreshed.")
    # Removal sits in the agent drawer's "More actions".
    leaving = next(
        member["name"]
        for member in agent("board")["participants"]
        if member["name"] != lead
    )
    ui.click_control("Details", description=leaving)
    ui.click_control("More actions", description=leaving)
    ui.click_control("Remove from board", description=leaving)
    # Removal asks first: focus rests on Keep and nothing leaves until it is confirmed.
    ui.wait_focus("Keep")
    assert len(agent("board")["participants"]) == 2
    ui.click_control(f"Remove {leaving}")
    until(
        "participant left the board", lambda: len(agent("board")["participants"]) == 1
    )
    ui.wait_control("Task cancelled", prefix=True, timed=True)

    ui.activate_button("Terminals")
    ui.wait_focus(terminal)
    ui.shortcut("g")
    ui.wait_control("Task cancelled", prefix=True, timed=True)
    ui.click_control("New goal")
    edit("Goal", "review the workspace rollout")
    ui.click_control("Lead")
    ui.click_control(f"Lead · {lead}")
    ui.click_control("Add existing terminal")
    edit("Name", "reviewer")
    ui.wait_control(BOARD_COPY["team_and_work_labels"]["add_to_board"])
    ui.key("Return")
    until(
        "goal draft registered the existing terminal",
        lambda: any(
            member["name"] == "reviewer" and member["pane"] == replacement
            for member in agent("board")["participants"]
        ),
    )
    ui.click_control("Teammate · reviewer")
    # The draft may have opened before the plan roster reflected the earlier Leave.
    offline_teammate = f"Teammate · {worker['name']} · offline"
    if ui.find(offline_teammate):
        ui.click_control(offline_teammate)
    ui.click_control("Create goal")
    goal = until(
        "managed goal created", lambda: agent("plan", "status")["board"]["active"]
    )
    assert goal["goal"] == "review the workspace rollout"
    assert goal["lead"] == lead and goal["team"] == ["reviewer"]
    ui.wait_control("Open lead terminal")
    ui.wait_control("Copy lead brief")
    # Escape steps back to the goal history, where Close leaves the drawer.
    ui.key("Escape")
    ui.wait_focus("Close")
    ui.key("Escape")
    wait_goal_line_focus(ui)

    with TemporaryDirectory(prefix="dd-plan-") as directory:
        proposal = Path(directory) / "tasks.json"
        proposal.write_text(
            json.dumps(
                [
                    {
                        "id": "prepare",
                        "assignee": lead,
                        "goal": "Collect rollout evidence",
                        "done_when": "Record the checks",
                        "dependencies": [],
                        "access": "read",
                        "expected_outputs": ["Checks"],
                    },
                    {
                        "id": "review",
                        "assignee": "reviewer",
                        "goal": "Inspect rollout checks",
                        "done_when": "Record the verdict",
                        "dependencies": ["prepare"],
                        "access": "write",
                        "expected_outputs": ["Verdict"],
                    },
                ]
            ),
            encoding="utf-8",
        )
        agent("plan", "propose", goal["id"], "0", lead, "--file", proposal)
    original = ui.window.get_geometry()
    ui.window.configure(width=620, height=800)
    ui.screen.sync()
    ui.click_control(
        "Review",
        description=lambda text: (
            text.startswith("Plan revision 1 · ")
            and text.endswith(". review the workspace rollout")
        ),
    )
    # The plan reads as a table: the reviewer's write task runs after task 1.
    ui.wait_control("Inspect rollout checks")
    ui.wait_control("Write")
    if desktop_captures:
        capture_window(ui, desktop_captures, "desktop-agent-board-compact-revision.png")
    ui.click_control("Approve revision 1")
    approval = until(
        "approved the reviewed revision",
        lambda: agent("plan", "status")["board"]["active"]["approval"],
    )
    assert approval["revision"] == 1
    # The review opened from Needs you, so focus rests on the drawer's way back there.
    ui.wait_focus("Close")
    visit_label = "Teammate · reviewer · Open pane"
    visit_action = ui.wait_control(visit_label)
    visit_name = ui.a11y.property(visit_action, "Description")
    visit_terminal = f"{visit_name}, Agent pane in orbit"
    ui.click_control(visit_label)
    ui.wait_focus(visit_terminal)
    ui.shortcut("g")
    ui.wait_control("Teammate · reviewer · Open pane")
    ui.key("Escape")
    ui.wait_control("Open goal")
    ui.key("Escape")
    wait_goal_line_focus(ui)
    # The phone column ends with the conversation and its box; a plain message goes to
    # the whole team.
    ui.key("End")
    edit(CONVERSATION["compose_label"], "the approved revision is ready")
    # In the compact column the feed can move the composer during a refresh.
    # Address Send directly here. The earlier direct message exercises the mouse.
    ui.activate_button(CONVERSATION["send_message"])
    until(
        "the person's message to the team",
        lambda: person_sent("the team", "the approved revision is ready"),
    )
    ui.wait_control("the approved revision is ready")
    ui.key("Escape")
    ui.window.configure(width=original.width, height=original.height)
    ui.screen.sync()
    ui.wait_focus(visit_terminal)
    ui.window.configure(
        x=board_window.x,
        y=board_window.y,
        width=board_window.width,
        height=board_window.height,
    )
    ui.screen.sync()


def exercise_auto_spawn(binaries, scratch, screen):
    scratch.mkdir()
    project, env = fixture(scratch)
    location = scratch / "installed"
    location.mkdir()
    ui_bin = location / "daedalus-ui"
    shutil.copy2(binaries / "daedalus-ui", ui_bin)
    daemon = location / "daedalusd"
    daemon.write_text(
        '#!/bin/sh\n[ "$1" = --socket ] && [ "$2" = "$DAEDALUS_SOCKET" ] || exit 3\n'
        "touch daemon-spawned\n"
    )
    daemon.chmod(0o700)
    with running(ui_bin, [], project, env) as process:
        ui = Workbench(screen, process)
        until(
            "automatic launch of the sibling daemon",
            lambda: (project / "daemon-spawned").exists(),
        )
        ui.close(process)


def enable_accessibility():
    """Turn AT-SPI on so accesskit requests the tree, as a screen reader would."""

    def call(method, *args):
        return subprocess.run(
            [
                "dbus-send",
                "--session",
                "--print-reply",
                "--dest=org.a11y.Bus",
                "/org/a11y/bus",
                f"org.freedesktop.DBus.Properties.{method}",
                "string:org.a11y.Status",
                "string:IsEnabled",
                *args,
            ],
            check=True,
            capture_output=True,
            text=True,
            timeout=10,
        ).stdout

    call("Set", "variant:boolean:true")
    reply = call("Get")
    assert "boolean true" in reply, f"AT-SPI did not enable: {reply}"


if __name__ == "__main__":
    if "DBUS_SESSION_BUS_ADDRESS" not in os.environ:
        sys.exit("run under dbus-run-session so the accessibility tree is exercised")
    enable_accessibility()
    screen = display.Display()
    try:
        with TemporaryDirectory(prefix="daedalus-ui-") as folder:
            bins = Path(sys.argv[1]).resolve()
            exercise(bins, Path(folder), screen)
            exercise_auto_spawn(bins, Path(folder) / "auto-spawn", screen)
    finally:
        screen.close()
