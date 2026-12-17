#!/usr/bin/env bash
# Capture the current workspace and widget screens on the private display created by screenshots.sh.
set -euo pipefail

bin=$1
out=$2
test_helpers=$(cd -- "$(dirname -- "$0")/tests" && pwd)
docs_manifest="$test_helpers/../data/docs-screenshots.json"
export PYTHONPATH="$test_helpers${PYTHONPATH:+:$PYTHONPATH}"
width=2560
height=1440
scratch=$(mktemp -d)
daemon_pid=
ui_pid=
cleanup() {
    if [[ -n $ui_pid ]]; then kill "$ui_pid" 2>/dev/null || true; wait "$ui_pid" 2>/dev/null || true; fi
    if [[ -n $daemon_pid ]]; then
        kill -CONT "$daemon_pid" 2>/dev/null || true
        kill "$daemon_pid" 2>/dev/null || true
        wait "$daemon_pid" 2>/dev/null || true
    fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT
trap 'exit 1' INT TERM
export XDG_RUNTIME_DIR="$scratch/runtime" XDG_CONFIG_HOME="$scratch/config" XDG_STATE_HOME="$scratch/state"
# Team worktrees go under XDG_DATA_HOME, so keep them in the scratch directory too.
export XDG_DATA_HOME="$scratch/data"
export DAEDALUS_SOCKET="$scratch/daemon.sock" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export WINIT_X11_SCALE_FACTOR=1.5
unset WAYLAND_DISPLAY DAEDALUS_AUTH_TOKEN
mkdir -p "$out" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$scratch/orbit-services"
chmod 700 "$XDG_RUNTIME_DIR"
python3 -B -c 'from workbench import enable_accessibility; enable_accessibility()'
cd "$scratch/orbit-services"

git init -q -b feature/healthcheck
demo_port=$(python3 -c 'import socket; sock = socket.socket(); sock.bind(("127.0.0.1", 0)); print(sock.getsockname()[1])')
cat > validate-config.py <<'PY'
import json

details = [["Check", "Config paths"]]
details.extend([f"Reading {number:02}", f"Value {number:02}"] for number in range(1, 15))
details.append(["Reading 15", "Check the configured workspace. " * 18 + "End of the report."])
print(json.dumps({"label": "Configuration needs review", "level": "error", "details": details}))
PY
cat > service.py <<'PY'
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import sys
import time
from pathlib import Path


def health():
    return {
        "service": "orbit",
        "endpoint": "/health",
        "status": "starting",
    }


class HealthHandler(BaseHTTPRequestHandler):
    def do_GET(self):
        payload = json.dumps(health()).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


if __name__ == "__main__":
    port = int(sys.argv[1])
    server = HTTPServer(("127.0.0.1", port), HealthHandler)
    while not Path(".git/shot-ready").exists():
        time.sleep(.05)
    print("\033[2J\033[Horbit health API  ·  local development", flush=True)
    print(f"Listening on http://127.0.0.1:{port}", flush=True)
    print("GET /health → workspace readiness status\n", flush=True)
    server.serve_forever()
PY
cat > test_service.py <<'PY'
import unittest
from service import health


class HealthTests(unittest.TestCase):
    def test_name(self):
        self.assertEqual(health()["service"], "orbit")

    def test_address(self):
        self.assertEqual(health()["endpoint"], "/health")

    def test_readiness(self):
        self.assertEqual(health()["status"], "ok")
PY
cat > agent.sh <<'SH'
while [ ! -f .git/shot-ready ]; do sleep .05; done
printf '\033[2J\033[H'
printf '\033[1;36morbit\033[0m  local worktree  ·  readiness probe\n\n'
printf '\033[2m$\033[0m git status --short --branch\n'
git status --short --branch
printf '\n\033[2m$\033[0m git --no-pager log -1 --oneline\n'
git --no-pager log -1 --oneline
printf '\n\033[2m$\033[0m git diff -- service.py\n'
git --no-pager diff --color=always -- service.py
printf '\n\033[1;32m✓\033[0m  Review the readiness probe and rerun workspace checks.\n'
printf '\n\033[1;36morbit\033[0m %s ' '❯'
exec cat
SH
cat > agent-review.sh <<'SH'
while [ ! -f .git/shot-ready ]; do sleep .05; done
printf '\033[2J\033[H'
printf '\033[1;35mreview\033[0m  readiness probe\n\n'
printf '\033[2m$\033[0m git diff --stat\n'
git --no-pager diff --stat
printf '\n\033[1;32m✓\033[0m  Verify the local health endpoint and test results.\n'
printf '\n\033[1;35mreview\033[0m %s ' '❯'
exec cat
SH
cat > runner.sh <<'SH'
while [ ! -f .git/shot-ready ]; do sleep .05; done
printf '\033[2J\033[H'
printf '\033[2m$\033[0m python3 -B -m unittest -v\n'
python3 -B -m unittest -v
printf '\n\033[1;32m✓\033[0m  Workspace checks passed\n'
exec cat
SH
git add service.py test_service.py agent.sh agent-review.sh runner.sh validate-config.py
# Keep the demo log and diff readable in the narrower Agent pane beside the board.
git -c user.name=Example -c user.email=demo@example.invalid -c commit.gpgsign=false commit -qm 'Add health endpoint'
sed -i 's/"status": "starting"/"status": "ok"/' service.py
cat > "$scratch/ui.toml" <<'TOML'
theme = "daedalus-dark"
font_family = "DejaVu Sans Mono"
font_size = 14
reduced_motion = true
TOML
cat > "$scratch/workspace.toml" <<'TOML'
version = 1
name = "Orbit"

[[assignments]]
id = "reviewer"
name = "Reviewer"
role = "agent"
argv = ["codex"]

[[assignments]]
id = "unit-tests"
name = "Unit tests"
role = "runner"
argv = ["python3", "-B", "-m", "unittest", "-v", "-b", "-f", "--locals", "test_service.HealthTests.test_address"]

[layout]
split_view = true
[layout.splits]
column = 602
right_row = 512
[pane_widgets.service]
label = "Health API"
[pane_widgets.runner]
label = "Workspace checks"
show_duration = false

[[widgets]]
id = "worktree"
name = "Worktree"
pinned = true
[widgets.definition.display.appearance]
accent = "#88B8FF"
status = "light"
[[widgets.definition.sources]]
id = "git"
kind = "git"
[[widgets.definition.display.elements]]
kind = "label"
text = "Worktree"
[[widgets.definition.display.elements]]
kind = "status"
[[widgets.definition.display.elements]]
kind = "counter"
source = "git"
field = "changed_files"
label = "Changed"
[[widgets.definition.display.elements]]
kind = "button"
action = "diff"
[[widgets.definition.actions]]
id = "diff"
kind = "diff"
label = "View diff"
[[widgets.definition.rules]]
field = { source = "git", field = "changed_files" }
condition = { kind = "greater_than", value = 0 }
level = "warn"

[[widgets]]
id = "checks"
name = "Checks"
pinned = true
[widgets.definition.display]
icon = "✓"
[widgets.definition.display.appearance]
accent = "#B6A3F7"
status = "light"
[[widgets.definition.sources]]
id = "board"
kind = "command"
command = { argv = ["printf", '{"passed":3}'] }
output = { kind = "json" }
[[widgets.definition.display.elements]]
kind = "label"
text = "Checks"
[[widgets.definition.display.elements]]
kind = "status"
[[widgets.definition.display.elements]]
kind = "counter"
source = "board"
field = "json.passed"
label = "Passed"
[[widgets.definition.display.elements]]
kind = "button"
action = "test"
[[widgets.definition.actions]]
id = "test"
label = "Run tests"
kind = "command"
run_in_runner = true
command = { argv = ["sh", "runner.sh"] }

[[widgets]]
id = "service"
name = "Health API"
pinned = true
[widgets.definition.display]
style = "led"
primary_action = "open"
[widgets.definition.display.appearance]
accent = "#67D0AC"
surface = "automatic"
status = "light"
width = 164
[[widgets.definition.sources]]
id = "http"
kind = "port"
port = DEMO_PORT
[[widgets.definition.actions]]
id = "open"
kind = "logs"
role = "service"
label = "Health API"

[[widgets]]
id = "release"
name = "Release checklist"
pinned = true
[widgets.definition.display.appearance]
accent = "#F4C27C"
status = "light"
[[widgets.definition.sources]]
id = "checklist"
kind = "command"
command = { argv = ["printf", '{"verified":7.5,"pending":"0x10"}'] }
output = { kind = "json" }
[[widgets.definition.display.elements]]
kind = "label"
text = "Release checklist"
[[widgets.definition.display.elements]]
kind = "progress"
source = "checklist"
field = "json.verified"
label = "Verified"
max = 10
[[widgets.definition.display.elements]]
kind = "progress"
source = "checklist"
field = "json.pending"
label = "Pending"
max = 10

[[widgets]]
id = "validate"
name = "Validate config"
pinned = true
[widgets.definition.display]
style = "button"
primary_action = "validate"
[widgets.definition.display.appearance]
accent = "#70C9E3"
surface = "automatic"
width = 134
status = "text"
[[widgets.definition.sources]]
id = "config"
kind = "command"
command = { argv = ["python3", "-B", "validate-config.py"] }
output = { kind = "widget_result" }
[[widgets.definition.actions]]
id = "validate"
kind = "command"
label = "Validate config"
command = { argv = ["python3", "-B", "-m", "unittest", "-q"] }
TOML
for number in {01..12}; do
    cat >> "$scratch/workspace.toml" <<TOML
[[widgets.definition.actions]]
id = "inspect-$number"
kind = "diff"
label = "Inspect change $number"
TOML
done
for name in "Dependency audit" "Static analysis" "Deployment readiness"; do
    id=${name,,}
    cat >> "$scratch/workspace.toml" <<TOML

[[widgets]]
id = "${id// /-}"
name = "$name"
pinned = false
[widgets.definition.display]
style = "badge"
TOML
done
sed -i "s/DEMO_PORT/$demo_port/" "$scratch/workspace.toml"
# Fake agent clients for the Agent Board's team. Each prints a believable screen for its seat
# and waits; the Agy reviewer leaves once it has joined, so its terminal is gone.
mkdir -p "$scratch/agent-bin"
cat > "$scratch/agent-bin/agent-client" <<'SH'
#!/bin/sh
client=${0##*/}
model=
previous=
for argument do
    case $previous in --model|-m) model=$argument ;; esac
    previous=$argument
done
printf '\033[2J\033[H'
# Output keeps coming, so the board reads the agent as thinking.
working() {
    while :; do printf '\r\033[2K%s' "$1"; sleep .5; done
}
case $client:$model in
    claude:opus)
        printf '\033[38;5;173m✻ Claude Code\033[0m  opus · lead of Release crew\n\n'
        printf '> Goal: Ship 0.0.49\n\n'
        printf '● builder-1, builder-2 and reviewer are on the team.\n'
        printf '● Proposed revision 1 with three tasks.\n'
        printf '● Revision 1 came back: add the release notes.\n\n'
        working 'Revising the plan for Ship 0.0.49' ;;
    claude:sonnet)
        printf '\033[38;5;173m✻ Claude Code\033[0m  sonnet · builder-1\n\n'
        printf '> Fix selection on resize\n\n'
        printf '● The selection kept the old column count after a resize.\n'
        printf '● Updated agent_board::geometry and added a regression test.\n\n'
        printf '$ cargo test -p daedalus-ui agent_board\n'
        printf 'running 214 tests\n'
        printf 'test agent_board::geometry::selection_survives_resize ... ok\n\n'
        working 'Running the full suite' ;;
    codex:*)
        printf '\033[1mCodex\033[0m  builder-2\n\n'
        printf '> Check the Windows installer\n\n'
        printf '• The installer check needs the packaging script.\n\n'
        printf '  $ cargo xtask package --target x86_64-pc-windows-msvc\n\n'
        printf 'Allow this command? (y/n) '
        exec cat >/dev/null ;;
    *)
        # Stay long enough to join the board, then leave: the reviewer reads as offline.
        printf 'Agy  reviewer\n'
        sleep 2 ;;
esac
SH
chmod +x "$scratch/agent-bin/agent-client"
for client in claude codex agy; do ln -s agent-client "$scratch/agent-bin/$client"; done
PATH="$scratch/agent-bin:$PATH" "$bin/daedalusd" --runtime-dir "$scratch/daemon" --state-file "$scratch/state.json" \
    --events-socket "$scratch/events.sock" >"$scratch/daemon.log" 2>&1 &
daemon_pid=$!
for ((i=0; i<150; i++)); do
    if "$bin/daedalus-ctl" ping >/dev/null 2>&1; then break; fi
    if ! kill -0 "$daemon_pid" 2>/dev/null; then cat "$scratch/daemon.log" >&2; exit 1; fi
    sleep .1
done
workspace=$("$bin/daedalus-ctl" workspace import --new "$PWD" --file "$scratch/workspace.toml")
[[ "$workspace" =~ ^[[:xdigit:]-]{36}$ ]]
reviewer=$("$bin/daedalus-ctl" pane spawn "$workspace" --role agent --cols 120 --rows 48 -- sh agent-review.sh)
lead=$("$bin/daedalus-ctl" pane spawn "$workspace" --role agent --cols 120 --rows 48 -- sh agent.sh)
"$bin/daedalus-ctl" agent join reviewer "$reviewer" --workspace "$workspace"
"$bin/daedalus-ctl" agent join lead "$lead" --workspace "$workspace"
"$bin/daedalus-ctl" agent orchestrator lead --workspace "$workspace"
active=$("$bin/daedalus-ctl" agent dispatch lead reviewer "Review the readiness endpoint" \
    --done-when "Endpoint response and tests are confirmed" --workspace "$workspace")
active_id=$(jq -er '.task.id' <<<"$active")
"$bin/daedalus-ctl" agent approve "$active_id" --workspace "$workspace"
"$bin/daedalus-ctl" agent next reviewer --workspace "$workspace"
"$bin/daedalus-ctl" agent dispatch lead reviewer "Check service restart handling" \
    --done-when "The readiness check recovers after restart" --workspace "$workspace"
"$bin/daedalus-ctl" pane spawn "$workspace" --role service --cols 80 --rows 24 -- python3 -u service.py "$demo_port"
"$bin/daedalus-ctl" pane spawn "$workspace" --role runner --cols 80 --rows 24 -- sh runner.sh
for widget in checks release validate; do
    "$bin/daedalus-ctl" widget refresh "$widget" --workspace "$workspace" --json >"$scratch/$widget.json"
done
"$bin/daedalus-ui" --dir "$PWD" --config "$scratch/ui.toml" --no-auto-spawn >"$scratch/ui.log" 2>&1 &
ui_pid=$!

window=
for ((i=0; i<200; i++)); do
    window=$(xwininfo -name 'Daedalus Workbench' 2>/dev/null | awk '/Window id/{id=$4} /Map State: IsViewable/{print id}' || true)
    if [[ -n $window ]]; then break; fi
    if ! kill -0 "$ui_pid" 2>/dev/null; then break; fi
    sleep .1
done
if [[ -z $window ]]; then
    cat "$scratch/ui.log" "$scratch/daemon.log" >&2
    exit 1
fi
xdotool windowsize "$window" "$width" "$height"
xdotool windowfocus "$window"
sleep 1
touch .git/shot-ready
health_url="http://127.0.0.1:$demo_port/health"
for ((i=0; i<30; i++)); do
    if curl -fSs "$health_url" >/dev/null 2>&1; then break; fi
    sleep .1
done
for ((i=0; i<3; i++)); do
    curl -fSs "$health_url" >/dev/null
    sleep .12
done
for ((i=0; i<40; i++)); do
    "$bin/daedalus-ctl" widget results --workspace "$workspace" --json >"$scratch/results.json"
    if jq -e 'any(.[]; .id == "service" and .result.level == "ok")' "$scratch/results.json" >/dev/null; then break; fi
    sleep .25
done
if ! jq -e 'any(.[]; .id == "service" and .result.level == "ok")' "$scratch/results.json" >/dev/null; then
    jq -r 'map({id, level: .result.level, summary: .result.summary})' "$scratch/results.json" >&2
    cat "$scratch/daemon.log" "$scratch/ui.log" >&2
    exit 1
fi
# Allow the desktop's widget event and the board poll to render before the first capture.
sleep 2

capture() {
    local name="$1.png"
    local geometry=$2 previous_size=
    if [[ -n ${DAEDALUS_DOCS_CAPTURE_DIR:-} ]]; then
        name=$(jq -r --arg name "$name" '.desktop[$name] // empty' "$docs_manifest")
        [[ -n $name ]] || return 0
        previous_size=$(xdotool getwindowgeometry "$window" | awk '/Geometry:/ {print $2}')
        if [[ $previous_size != "${width}x${height}" ]]; then
            xdotool windowsize --sync "$window" "$width" "$height"
        fi
        geometry="${width}x${height}+0+0"
    fi
    local screenshot="$scratch/$name"
    local expected=${geometry%%+*}
    sleep .6
    import -window "$window" -crop "$geometry" +repage -strip "$screenshot"
    if [[ -n $previous_size && $previous_size != "$expected" ]]; then
        xdotool windowsize --sync "$window" "${previous_size%x*}" "${previous_size#*x}"
    fi
    if [[ $(identify -format '%wx%h' "$screenshot") != "$expected" ]]; then
        echo "Unexpected dimensions for $1, expected $expected." >&2
        exit 1
    fi
}
settings_control() {
    python3 -B - "$@" <<'PY_SETTINGS'
import re
import subprocess
import sys
from workbench import Accessibility, until

label, *actions = sys.argv[1:]
description = actions.pop() if len(actions) == 2 else None
a11y = Accessibility()
tree = until("accessible showcase window", a11y.window)
if actions == ["focus"]:
    def focus():
        for node in a11y.find_all(tree, label, description=description):
            if a11y.center(node, button=True):
                return "boolean true" in a11y.call(node, "org.a11y.atspi.Component.GrabFocus")
        return False

    until(f"focus {label}", focus)
    until(f"keyboard focus on {label}", lambda: any(a11y.focused(node) for node in a11y.find_all(tree, label, description=description)))
elif actions == ["focused"]:
    until(f"keyboard focus on {label}", lambda: any(a11y.focused(node) for node in a11y.find_all(tree, label, description=description)))
elif actions == ["disabled"]:
    def disabled(node):
        reply = a11y.call(node, "org.a11y.atspi.Accessible.GetState")
        words = re.findall(r"uint32 (\d+)", reply)
        # ATSPI_STATE_ENABLED and ATSPI_STATE_SENSITIVE must both be absent.
        return bool(words and not int(words[0]) & ((1 << 8) | (1 << 24)))

    until(f"disabled {label}", lambda: any(disabled(node) for node in a11y.find_all(tree, label)))
elif actions == ["enabled"]:
    until(f"enabled {label}", lambda: any(
        a11y.center(node, button=True) for node in a11y.find_all(tree, label)
    ))
elif actions == ["center"]:
    def center():
        for node in a11y.find_all(tree, label):
            point = a11y.center(node, button=True)
            if point:
                return point
        return None

    print(*until(f"position of {label}", center))
elif actions == ["scroll-rail"]:
    # Offscreen workspace options have names but acquire bounds only in view.
    first = until("first rail workspace", lambda: a11y.find(tree, "Rail workspace 01"))
    row = until(label, lambda: a11y.find(tree, label))

    def rewind():
        if a11y.center(first, button=True):
            return True
        subprocess.run(["xdotool", "click", "4"], check=True)
        return False

    def reveal_row():
        rect = a11y.extents(row)
        if rect:
            _, y, _, height = rect
            # A full workspace card is 64 logical pixels at the fixture's 1.5 scale.
            if height >= 96 and 300 <= y + height // 2 <= 600:
                return True
        subprocess.run(["xdotool", "click", "5"], check=True)
        return False

    until("first rail workspace in view after dragging", rewind)
    until(f"full {label} in the middle of the rail", reveal_row)
elif actions == ["pattern"]:
    # The label is a regular expression for text that changes, such as "active 4s ago".
    pattern = re.compile(label)

    def present():
        return any(
            pattern.fullmatch(a11y.property(node, "Name"))
            for node in a11y.find_all(tree, label.split(" ", 1)[0], prefix=True)
        )

    until(f"text matching {label}", present)
elif actions == ["hidden"]:
    until(f"hide {label}", lambda: not a11y.find(tree, label))
elif actions == ["dismiss-if-open"]:
    if a11y.find(tree, label):
        subprocess.run(["xdotool", "key", "Escape"], check=True)
elif actions in (["scroll"], ["end"]):
    key = "End" if actions == ["end"] else "Down"

    def reveal():
        if a11y.find(tree, label):
            return True
        subprocess.run(["xdotool", "key", key], check=True)
        return False

    until(f"scroll to {label}", reveal)
elif actions:
    # "activate-last" picks the last of several controls with one label, such as a row's field.
    last = actions == ["activate-last"]

    def activate():
        nodes = list(a11y.find_all(tree, label, description=description))
        for node in reversed(nodes) if last else nodes:
            if a11y.center(node, button=True):
                return "boolean true" in a11y.call(
                    node, "org.a11y.atspi.Action.DoAction", "int32:0"
                )
        return False

    until(f"activate {label}", activate)
else:
    try:
        until(label, lambda: a11y.find(tree, label))
    except AssertionError as error:
        error.add_note("Visible names: " + repr([
            a11y.property(node, "Name")
            for node in a11y.find_all(tree, "", prefix=True)
            if a11y.extents(node)
        ]))
        raise
PY_SETTINGS
}
capture_settings() {
    local settings_width=${3:-1224}
    local settings_height=$2
    local margin=18
    xdotool windowsize "$window" "$settings_width" "$settings_height"
    capture "$1" "$((settings_width - 2 * margin))x$((settings_height - 2 * margin))+${margin}+${margin}"
}

# Capture the full workbench before opening the Agent Board.
xdotool mousemove "$((width - 1))" "$((height - 1))"
capture workbench-2560 "${width}x${height}+0+0"
capture footer-widgets "${width}x60+0+$((height - 60))"
xdotool windowsize --sync "$window" 1440 900
capture desktop-terminal-capacity-wide 1440x900+0+0
xdotool windowsize --sync "$window" 1200 760
capture desktop-terminal-capacity-resized 1200x760+0+0
xdotool windowsize --sync "$window" 1920 1080
# Documentation captures skip the intermediate frames during the resize sequence.
settings_control "View diff" enabled
# Keep the fixture daemon's reply pending while the desktop renders the action state.
kill -STOP "$daemon_pid"
settings_control "View diff" activate
settings_control "Connected. Running widget action…"
settings_control "View diff" disabled
settings_control "Run tests" disabled
settings_control "Details for Worktree" enabled
capture widget-action-pending 1920x1080+0+0
kill -CONT "$daemon_pid"
settings_control "Connected. Running widget action…" hidden
settings_control "Widget output" dismiss-if-open
cp service.py "$scratch/service.py"
python3 - <<'PY_OUTPUT'
from pathlib import Path

with Path("service.py").open("a") as service:
    service.write("\n# " + "Verify the readiness endpoint and check the response status. " * 22 + "End of check.\n")
PY_OUTPUT
settings_control "View diff" activate
settings_control "Widget output"
xdotool windowsize --sync "$window" 960 720
xdotool key End
capture widget-output-scroll 960x720+0+0
settings_control "Widget output" dismiss-if-open
mv "$scratch/service.py" service.py
compact_width=1110
xdotool windowsize --sync "$window" "$compact_width" "$height"
capture compact-footer-widgets "${compact_width}x60+0+$((height - 60))"
xdotool windowsize --sync "$window" "$width" "$height"
settings_control "Details for Validate config" activate
settings_control "Refresh widget"
capture_settings footer-widget-details 740
xdotool windowsize --sync "$window" 600 480
settings_control "Close" focused
capture footer-widget-keyboard-home 600x480+0+0
xdotool key End
capture footer-widget-keyboard-end 600x480+0+0
xdotool windowsize --sync "$window" 960 720
settings_control "Inspect change 12" scroll
capture widget-action-list-scroll 960x720+0+0
xdotool key Escape
xdotool windowsize --sync "$window" "$width" "$height"
settings_control "Details for Release checklist" activate
settings_control "Refresh widget"
capture_settings footer-widget-readings 740
settings_control "Refresh widget" activate
settings_control "Widget result refreshed."
capture_settings footer-widget-refresh 740
xdotool key Escape
xdotool windowsize --sync "$window" "$width" "$height"
settings_control "Workspace details" activate
settings_control "Recent actions" activate
capture workspace-sidebar 880x780+0+0
settings_control "Recent actions" activate
settings_control "Workspace details" activate
xdotool windowsize --sync "$window" 1200 650
xdotool key ctrl+k
xdotool type "Workspace activity"
xdotool key Return
settings_control "Check for new activity"
capture desktop-workspace-activity 1200x650+0+0
xdotool key Escape
xdotool windowsize "$window" "$width" "$height"
xdotool key ctrl+shift+p
xdotool key Up
capture add-agent 570x328+995+556
xdotool key Escape
sleep .2
xdotool key ctrl+shift+s
# Verify each page through its accessible controls before taking the image.
settings_control "Save & launch Reviewer"
capture_settings workspace-settings 840
settings_control "Close" focus
capture_settings workspace-settings-close 960 1446
xdotool windowsize --sync "$window" 1440 900
settings_control "Unit tests · Runner" activate
settings_control "Save & launch Unit tests"
settings_control "Close" focus
xdotool key Page_Down
settings_control "Argument 8" scroll
capture launch-arguments-scroll 1440x900+0+0
settings_control "Preferences" activate
settings_control "Open recent actions by default"
capture_settings workspace-preferences 840
xdotool windowsize --sync "$window" 1224 740
settings_control "Diagnostics" activate
settings_control "Recent workspace activity" scroll
xdotool key Down
capture diagnostics-scroll 1224x740+0+0
xdotool windowsize --sync "$window" 1224 840
settings_control "Pane widgets" activate
settings_control "Save widgets"
capture_settings pane-widgets 720
settings_control "Templates" activate
settings_control "Git Worktree"
settings_control "Use template"
capture_settings widget-templates 852
settings_control "New template" activate
settings_control "Save template"
capture_settings template-editor 852
settings_control "Output · Exit status" activate
settings_control "Exit status"
capture_settings template-output-menu 852
settings_control "Output · Exit status" activate
settings_control "Back to Settings" activate
settings_control "Custom widgets" activate
xdotool windowsize --sync "$window" 1380 852
settings_control "+ New widget" activate
settings_control "Template" activate
settings_control "Git Worktree"
capture_settings widget-template-menu 852 1380
settings_control "Git Worktree" activate
settings_control "Load template"
capture_settings widget-template-choice 852 1380
settings_control "Back to Settings" activate
xdotool windowsize --sync "$window" 600 960
settings_control "Close" focus
settings_control "Deployment readiness" scroll
settings_control "Deployment readiness" activate
capture widget-chooser-scroll 600x960+0+0
xdotool windowsize --sync "$window" 1224 852
settings_control "Close" focus
xdotool key Home
settings_control "Worktree" activate
settings_control "Close" focus
settings_control "Edit widget" scroll
settings_control "View widget details" scroll
capture_settings custom-widgets 852
settings_control "Edit widget" activate
settings_control "Widget name"
capture_settings widget-editor 1020
settings_control "Appearance" activate
settings_control "Width (px)"
capture_settings widget-appearance 852
xdotool windowsize --sync "$window" 1380 852
settings_control "Elements" activate
settings_control "Show selected element" activate
settings_control "Go to element · Choose element" activate
settings_control "Element 4 · Button" activate
settings_control "Go to selected element" activate
settings_control "Action · View diff" focus
capture_settings widget-elements 852 1380
settings_control "Show all elements" activate
settings_control "Element 1"
settings_control "Element 2"
capture_settings widget-elements-all 852 1380
settings_control "Go to selected element" activate
settings_control "Action ID" focused
capture_settings widget-elements-scroll 852 1380
xdotool windowsize --sync "$window" 1224 852
settings_control "Back to Settings" activate
settings_control "Release checklist" activate
settings_control "Edit widget" activate
settings_control "Preview widget" activate
settings_control "Preview result"
capture_settings widget-live-preview 852
settings_control "Back to Settings" activate
settings_control "Health API" activate
settings_control "Edit widget" activate
settings_control "Preview widget" activate
settings_control "Preview result"
capture_settings widget-standalone-preview 852

settings_control "Back to Settings" activate
settings_control "Close" activate
# The Agent Board scenes run in a workspace of their own: a team of fake agent clients (the
# claude, codex and agy on the daemon's PATH) works on one goal there.
mkdir -p "$scratch/staging" "$scratch/release"
"$bin/daedalus-ctl" workspace create --dir "$scratch/staging" "Staging workspace" >/dev/null
git -C "$scratch/release" init -q -b main
git -C "$scratch/release" -c user.name=Example -c user.email=demo@example.invalid -c commit.gpgsign=false \
    commit -q --allow-empty -m 'Start the release'
release_workspace=$("$bin/daedalus-ctl" workspace create --dir "$scratch/release" "Release workspace")
board_copy="$test_helpers/fixtures/agent-board-copy.json"
team_copy="$test_helpers/fixtures/agent-team-copy.json"
shape_name=$(jq -r '.builtin_shapes[1].name' "$team_copy")
# The summary the Start dialog shows for the shape before anyone picks a worktree.
shape_summary=$(jq -r '[.start_summary[] | select((.agents | length) == 3 and all(.agents[]; .place == "shared"))][0].text' "$team_copy")
request_line=$(jq -r '.request_title[0].text' "$team_copy")
copy_path_label=$(jq -r .worktree_labels.copy_path "$team_copy")
agent() { "$bin/daedalus-ctl" agent "$@" --workspace "$release_workspace"; }
# Runs an agent command from the named agent's own terminal, as `dae` does there.
as_agent() {
    local pane
    pane=$(agent board | jq -er --arg name "$1" '.participants[] | select(.name == $name) | .pane')
    shift
    DAEDALUS_PANE_ID=$pane agent "$@"
}
# Waits until the control's centre lies inside the first `$2` pixels of the window, such as after a scroll.
in_view() {
    local position y attempt
    for ((attempt=0; attempt<100; attempt++)); do
        position=$(settings_control "$1" center)
        y=${position##* }
        if (( y > 0 && y < $2 )); then return 0; fi
        sleep .1
    done
    echo "$1 never came into view." >&2
    return 1
}
# Captures the board scene at 1440x900 and 2560x1440, then returns to 1440x900.
capture_board() {
    local size
    for size in 1440x900 2560x1440; do
        xdotool windowsize --sync "$window" "${size%x*}" "${size#*x}"
        capture "$1-${size%x*}" "$size+0+0"
    done
    xdotool windowsize --sync "$window" 1440 900
}
xdotool windowsize --sync "$window" 1440 900
xdotool key ctrl+shift+g
settings_control "Orbit · Switch workspace" activate
settings_control "Release workspace" activate
settings_control "Release workspace · Switch workspace" focused
settings_control "$(jq -r .first_run.title "$board_copy")"
capture_board agent-board-first-run
settings_control "$(jq -r .first_run.start "$board_copy")" activate
settings_control "$(jq -r .dialog_labels.shape "$team_copy")" activate
settings_control "$shape_name" activate
settings_control "$shape_summary"
# The builders' row is the last one: give each builder its own worktree.
settings_control "$(jq -r .dialog_labels.where "$team_copy")" activate-last
# At 1440 the dialog puts a role's fields two to a row: scroll its choices into view.
xdotool mousemove --window "$window" 1000 600 click --repeat 10 --delay 30 5
settings_control "$(jq -r .dialog_labels.own_worktree "$team_copy")" activate
settings_control "$(jq -r .dialog_labels.own_worktree "$team_copy")" hidden
capture_board agent-board-start-team
xdotool key Escape
settings_control "$(jq -r .first_run.title "$board_copy")"

# The team: a Claude lead, a Claude and a Codex builder in worktrees of their own and an Agy
# reviewer whose terminal is gone. `agent team start --file` names each agent from its role, so
# the builders' roles carry their numbers, as the browser scene's do.
cat >"$scratch/release-crew.json" <<'SHAPE'
{"name": "Release crew", "rows": [
  {"role": "Lead", "client": "claude", "model": "opus", "count": 1, "place": "shared", "orchestrator": true},
  {"role": "Builder 1", "client": "claude", "model": "sonnet", "count": 1, "place": "worktree"},
  {"role": "Builder 2", "client": "codex", "count": 1, "place": "worktree"},
  {"role": "Reviewer", "client": "agy", "count": 1, "place": "shared"}
]}
SHAPE
agent team start --file "$scratch/release-crew.json" --goal "Ship 0.0.49" --extra 2 >"$scratch/team-start.txt"
for ((i=0; i<100; i++)); do
    if agent board | jq -e '[.participants[] | select(.online)] | length == 3' >/dev/null; then break; fi
    sleep .1
done
# Earlier work: two results, then a task in progress, two queued and a proposal.
finished() {
    local id
    id=$(agent dispatch lead "$1" "$2" --done-when "The suite passes" | jq -er '.task.id')
    agent approve "$id" >/dev/null
    agent next "$1" >/dev/null
    agent finish "$1" "$id" completed "$3" >/dev/null
}
queued() {
    local id
    id=$(agent dispatch lead "$1" "$2" --done-when "The suite passes" | jq -er '.task.id')
    agent approve "$id" >/dev/null
}
finished builder-2 "Bump the version to 0.0.49" "Version set to 0.0.49 in Cargo.toml and the lock file."
finished builder-1 "Collect the failing tests" "Three tests fail in agent_board::geometry after a resize."
agent send lead builder-1 "Take the resize fix next. The failing tests are in geometry." >/dev/null
queued builder-1 "Fix selection on resize"
agent next builder-1 >/dev/null
queued builder-2 "Check the Windows installer"
# The lead plans the goal; the person sent revision 1 back, so revision 2 waits for approval.
plan=$(agent plan status | jq -er '.board.active.id')
task_spec() {
    jq -nc --arg id "$1" --arg assignee "$2" --arg goal "$3" --arg access "$4" --arg done_when "$5" \
        --argjson dependencies "$6" \
        '{id: $id, assignee: $assignee, goal: $goal, access: $access, done_when: $done_when,
          dependencies: $dependencies, expected_outputs: []}'
}
jq -s . <(task_spec 1 builder-1 "Fix selection on resize" write "The suite passes" '[]') \
    <(task_spec 2 builder-2 "Check the Windows installer" read "The suite passes" '[]') \
    <(task_spec 3 reviewer "Review the copy changes" read "The suite passes" '["1"]') >"$scratch/revision-1.json"
agent plan propose "$plan" 0 lead --file "$scratch/revision-1.json" >/dev/null
agent plan send-back "$plan" 1 "Add the release notes." >/dev/null
jq --argjson notes "$(task_spec 4 builder-2 "Write the release notes" write "The suite passes" '["1","3"]')" \
    '.[0].done_when = "The full suite passes on Linux and Windows" | . + [$notes]' \
    "$scratch/revision-1.json" >"$scratch/revision-2.json"
agent plan propose "$plan" 1 lead --file "$scratch/revision-2.json" >/dev/null
agent send person team "Ship 0.0.49 tonight if the suite is green." >/dev/null
# A question to the whole team, from a team pane: `dae ask team` reaches every other agent.
as_agent builder-2 ask team "Is anyone else touching the installer scripts?" >/dev/null
as_agent builder-1 ask lead "Selection survives the resize now. Running the full suite." >/dev/null
agent dispatch lead builder-2 "Update the changelog for 0.0.49" --done-when "The suite passes" >/dev/null
settings_control "Plan revision 2 · 4 tasks from lead"
settings_control "Update the changelog for 0.0.49"
capture_board agent-board-mission
xdotool windowsize --sync "$window" 390 780
capture agent-board-compact-390 390x780+0+0
xdotool windowsize --sync "$window" 1440 900

settings_control "Review task" activate
settings_control "Approve task"
capture_board agent-board-task-drawer
xdotool key Escape
settings_control "Goal · Ship 0.0.49 · 0 of 4 tasks done" activate
settings_control "Changed since revision 1: task 1 changed, task 4 added."
capture_board agent-board-goal-drawer
xdotool key Escape
# The compact board stacks the cards under Needs you: open the drawer on the wide one.
xdotool windowsize --sync "$window" 2560 1440
settings_control "Details" activate "builder-1"
settings_control "Running the full suite"
capture_board agent-board-agent-drawer
xdotool key Escape
settings_control "$(jq -r '.policy_chip[0].text' "$board_copy")" activate
settings_control "Require approval"
capture agent-board-policy-1440 1440x900+0+0
xdotool key Escape

# The lead asks for another agent from its terminal; it waits in Needs you.
as_agent lead request-agent --role docs --client claude --model haiku \
    --reason "The release notes need a writer while the builders finish." >/dev/null
settings_control "$request_line"
capture_board agent-board-request
# builder-1 has uncommitted work in its worktree, so the section opens by itself.
builder_worktree=$(agent team worktrees --json | jq -er '.worktrees[] | select(.agent == "builder-1") | .path')
printf '// Keep the selection across a resize.\n' >"$builder_worktree/geometry.rs"
printf '## 0.0.49\n' >"$builder_worktree/CHANGELOG.md"
# Refresh board sits in More actions on the compact board.
xdotool windowsize --sync "$window" 2560 1440
settings_control "Refresh board" activate
settings_control "Worktrees · 2"
capture agent-board-worktrees-2560 2560x1440+0+0
# The compact board stacks the Team column under Needs you: bring the worktrees into view.
xdotool windowsize --sync "$window" 1440 900
xdotool mousemove --window "$window" 940 600 click --repeat 12 --delay 50 5
# Wait for the scroll to bring the worktree rows into the window rather than for a fixed time.
in_view "$copy_path_label" 900
capture agent-board-worktrees-1440 1440x900+0+0
# Back to terminals sits in More actions on the compact board: leave from the wide one.
xdotool windowsize --sync "$window" 2560 1440
settings_control "Back to terminals" activate
xdotool windowsize --sync "$window" 1440 900
for number in {01..14}; do
    mkdir -p "$scratch/rail-$number"
    "$bin/daedalus-ctl" workspace create --dir "$scratch/rail-$number" "Rail workspace $number" >/dev/null
done
settings_control "Rail workspace 01" center >/dev/null
settings_control "Connected. Running widget preview…" hidden
# The task strip moves the Workspaces header. Start below its toggle so a
# scrollbar drag cannot collapse the very rail we are trying to scroll.
header=$(settings_control "Workspaces" center)
rail_y=${header##* }
xdotool mousemove --window "$window" 369 "$((rail_y + 42))" mousedown 1 sleep .1 \
    mousemove --window "$window" 369 "$((rail_y + 54))"
capture workspace-rail-scrollbar-partial 1440x900+0+0
# Agents and activity below the workspace list can push its last row off the
# top at maximum scroll. Start again from row 01 and advance one step at a time.
xdotool mouseup 1 mousemove --window "$window" 200 600
settings_control "Rail workspace 14" scroll-rail
settings_control "Rail workspace 14" center >/dev/null
capture workspace-rail-scrollbar 1440x900+0+0

install -m644 "$scratch/"*.png "$out/"
printf 'Captured the workbench and feature screenshots in %s\n' "$out"
