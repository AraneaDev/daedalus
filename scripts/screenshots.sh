#!/usr/bin/env bash
# Capture the actual Linux workbench on a private X display using a disposable project.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
width=2560
height=1440
workbench_width=2304
workbench_height=1120
preview_width=1728
preview_height=920
# Keep the display ready between short-lived X clients during setup.
screen="-screen 0 ${width}x${height}x24 -nolisten tcp -noreset"
showcase_out=
if [[ ${1:-} == --showcase ]]; then
    if (( $# > 2 )); then
        echo 'Usage: scripts/screenshots.sh --showcase [output-dir]' >&2
        exit 2
    fi
    mkdir -p -- "${2:-$root/dist/screenshots}"
    showcase_out=$(cd -- "${2:-$root/dist/screenshots}" && pwd)
fi
cd "$root"
if [[ ${1:-} != --capture ]]; then
    dependencies=(xvfb-run xauth xdotool import identify python3)
    if [[ -n $showcase_out ]]; then
        dependencies+=(xwininfo curl jq dbus-run-session dbus-send)
    else
        dependencies+=(convert)
    fi
    for tool in "${dependencies[@]}"; do
        if ! command -v "$tool" >/dev/null; then
            echo "Screenshot capture requires $tool." >&2
            exit 1
        fi
    done
    cargo build --locked --workspace
    if [[ -n $showcase_out ]]; then
        bin=$(cargo metadata --format-version 1 --no-deps --locked | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"] + "/debug")')
        exec xvfb-run -a -e /dev/stderr -s "$screen" dbus-run-session -- \
            bash "$root/scripts/screenshot-showcase.sh" "$bin" "$showcase_out"
    fi
    exec xvfb-run -a -e /dev/stderr -s "$screen" "$root/scripts/screenshots.sh" --capture
fi

out="$root/dist/screenshots"
scratch=$(mktemp -d)
daemon_pid=
ui_pid=
cleanup() {
    if [[ -n $ui_pid ]]; then kill "$ui_pid" 2>/dev/null || true; wait "$ui_pid" 2>/dev/null || true; fi
    if [[ -n $daemon_pid ]]; then kill "$daemon_pid" 2>/dev/null || true; wait "$daemon_pid" 2>/dev/null || true; fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT
trap 'exit 1' INT TERM
export XDG_RUNTIME_DIR="$scratch/runtime" XDG_CONFIG_HOME="$scratch/config" XDG_STATE_HOME="$scratch/state"
export DAEDALUS_SOCKET="$scratch/daemon.sock" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
# Keep the window layout readable at README display sizes while rendering at native resolution.
export WINIT_X11_SCALE_FACTOR=2.5
unset WAYLAND_DISPLAY DAEDALUS_AUTH_TOKEN
project="$scratch/orbit"
mkdir -p "$project" "$out" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME"
chmod 700 "$XDG_RUNTIME_DIR"
bin=$(cargo metadata --format-version 1 --no-deps --locked | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"] + "/debug")')
cd "$project"
git init -q -b feature/healthcheck
cat > health.py <<'PY'
def health():
    return {"status": "ok"}
PY
cat > check_health.py <<'PY'
import json
import sys
from pathlib import Path

response = json.loads(Path(sys.argv[1]).read_text())
checks = [
    ("Service name", response["service"], "orbit"),
    ("Request path", response["endpoint"], "/health"),
    ("Content type", response["content_type"], "application/json"),
    ("HTTP status", response["status_code"], 200),
]

print("\033[1mGET /health  ·  readiness checks\033[0m\n")
failed = 0
for name, actual, expected in checks:
    if actual == expected:
        print(f"\033[32mPASS\033[0m  {name:<14} {actual}")
    else:
        failed += 1
        print(f"\033[31mFAIL\033[0m  {name:<14} expected {expected}, got {actual}")
if failed:
    print(f"\nResponse: {response['detail']}")
print(f"\n{len(checks) - failed} passed, {failed} failed")
sys.exit(bool(failed))
PY
cat > agent.sh <<'SH'
while [ ! -f .git/capture ]; do sleep .1; done
printf '$ git status --short --branch\n'
git status --short --branch
printf '\n$ git diff -- health.py\n'
git --no-pager diff --color=always -- health.py
touch .git/agent-ready
while [ ! -f .git/worktree ]; do sleep .1; done
printf '\033[2J\033[HReady to branch from feature/healthcheck\n'
while [ ! -f .git/preview ]; do sleep .1; done
printf '\033[2J\033[H\033[1mGET /health\033[0m\n12 checks passed\n\nSaved readiness report\nhealth-report.png\n'
exec cat
SH
cat > runner.sh <<'SH'
while [ ! -f .git/capture ]; do sleep .1; done
printf '$ python3 check_health.py response.json\n\n'
python3 check_health.py response.json || exit "$?"
touch .git/runner-ready
while [ ! -f .git/fail ]; do sleep .1; done
printf '\033[2J\033[H$ python3 check_health.py response-degraded.json\n\n'
python3 check_health.py response-degraded.json
status=$?
# Let the visible Runner paint the test output before the exit event.
sleep .5
exit "$status"
SH
cat > response.json <<'JSON'
{"service":"orbit","endpoint":"/health","content_type":"application/json","status_code":200}
JSON
cat > response-degraded.json <<'JSON'
{"service":"orbit","endpoint":"/health","content_type":"application/json","status_code":503,"detail":"Cache dependency unavailable"}
JSON
cat > .daedalus.toml <<'TOML'
[agent]
command = ["sh", "agent.sh"]
[service]
command = ["sh", "-c", "while [ ! -f .git/capture ]; do sleep .1; done; printf '$ python3 -m json.tool response.json\n'; python3 -m json.tool response.json; touch .git/service-ready; exec cat"]
[service.widget]
label = "Health endpoint"
[runner]
command = ["sh", "runner.sh"]
[runner.widget]
preset = "command"
label = "Health checks"
show_duration = false
[[actions]]
id = "test"
label = "Run health checks"
target = "runner"
command = "python3 check_health.py response.json"
TOML
git add .
git -c user.name=Example -c user.email=demo@example.invalid -c commit.gpgsign=false commit -qm 'Add health endpoint'
echo '# Readiness probe for the service.' >> health.py
cat > "$scratch/ui.toml" <<'TOML'
theme = "daedalus-dark"
font_family = "DejaVu Sans Mono"
reduced_motion = true
TOML
# Use a deterministic host tool inventory for the environment review.
mkdir -p "$scratch/bin"
for tool in sh git python3 cat sleep touch uname env; do ln -s "$(command -v "$tool")" "$scratch/bin/$tool"; done
ln -s /bin/true "$scratch/bin/npm"
PATH="$scratch/bin" "$bin/daedalusd" --runtime-dir "$scratch/daemon" --state-file "$scratch/state.json" \
    --events-socket "$scratch/events.sock" >"$scratch/daemon.log" 2>&1 &
daemon_pid=$!
for ((i=0; i<100; i++)); do
    if "$bin/daedalus-ctl" ping >/dev/null 2>&1; then break; fi
    if ! kill -0 "$daemon_pid" 2>/dev/null; then cat "$scratch/daemon.log" >&2; exit 1; fi
    sleep .1
done
wait_for_window() {
    local log=$1
    for ((i=0; i<150; i++)); do
        if window=$(xdotool search --onlyvisible --name '^Daedalus Workbench$' 2>/dev/null); then
            window=${window%%$'\n'*}
            return
        fi
        if ! kill -0 "$ui_pid" 2>/dev/null; then break; fi
        sleep .1
    done
    echo 'The Daedalus Workbench window did not open.' >&2
    cat "$log" "$scratch/daemon.log" >&2
    return 1
}
park_pointer() {
    xdotool mousemove "$((width - 1))" "$((height - 1))"
}
capture() {
    local file="$scratch/$1.png"
    local geometry=$2
    sleep 1
    import -window "$window" -strip "$file"
    convert "$file" -crop "$geometry" +repage "$file"
    if [[ $(identify -format '%wx%h' "$file") != "${geometry%%+*}" ]]; then
        echo "Unexpected resolution for $1." >&2
        exit 1
    fi
}

# Capture onboarding before opening a workspace in the disposable daemon.
mkdir -p "$scratch/example/orbit"
cd "$scratch/example/orbit"
echo '{"scripts":{"dev":"vite","test":"vitest"}}' > package.json
echo '{}' > package-lock.json
printf '[agent]\ncommand = ["codex"]\n' > .daedalus.toml
"$bin/daedalus-ui" --config "$scratch/ui.toml" --no-auto-spawn >"$scratch/review.log" 2>&1 &
ui_pid=$!
wait_for_window "$scratch/review.log"
xdotool windowsize --sync "$window" "$width" "$height"
xdotool windowfocus --sync "$window"
park_pointer
sleep 1
xdotool key Escape ctrl+shift+n
sleep .4
xdotool key ctrl+a
xdotool type --delay 2 "$PWD"
xdotool key Return
capture environment-setup 1880x1330+340+55
kill "$ui_pid"
wait "$ui_pid" || true
ui_pid=

cd "$project"
"$bin/daedalus-ui" --dir "$project" --config "$scratch/ui.toml" --agent shell --no-auto-spawn >"$scratch/ui.log" 2>&1 &
ui_pid=$!
wait_for_window "$scratch/ui.log"
# Wait for all three PTYs before printing. Their initial fit to the window can
# move early output into scrollback, particularly in the two shorter panes.
for ((i=0; i<150; i++)); do
    listing=$("$bin/daedalus-ctl" workspace list 2>/dev/null || true)
    if [[ $listing == *panes=3* ]]; then break; fi
    sleep .1
done
xdotool windowsize --sync "$window" "$workbench_width" "$workbench_height"
xdotool windowfocus --sync "$window"
# Open the workspace list, which the shorter window would otherwise collapse.
xdotool mousemove --window "$window" 20 145 click 1
sleep 1
touch .git/capture
for ((i=0; i<200; i++)); do
    window=$(xdotool search --onlyvisible --name '^Daedalus Workbench$' 2>/dev/null | head -1 || true)
    if [[ -n $window && -f .git/agent-ready && -f .git/service-ready && -f .git/runner-ready ]]; then break; fi
    if ! kill -0 "$ui_pid" 2>/dev/null; then break; fi
    sleep .1
done
if [[ -z $window || ! -f .git/agent-ready || ! -f .git/service-ready || ! -f .git/runner-ready ]]; then
    cat "$scratch/ui.log" "$scratch/daemon.log" >&2
    exit 1
fi
xdotool windowfocus --sync "$window"
park_pointer
capture focused-workbench "${workbench_width}x${workbench_height}+0+0"
touch .git/worktree
xdotool key ctrl+shift+w
xdotool type --delay 30 'feature/add-metrics'
capture new-worktree 1090x530+607+295
xdotool key Escape

# Draw a report with bold type and marks that survive the daemon's 192-pixel thumbnail.
report=$(cat <<'MVG'
fill '#f4f6fc' stroke none
rectangle 0,0 639,515
fill '#e8edf9'
roundrectangle 28,103 307,196 13,13
roundrectangle 331,103 612,196 13,13
fill '#d8f0e2'
roundrectangle 455,33 612,74 20,20
fill '#145c38' font DejaVu-Sans-Bold font-size 25
text 469,63 'HEALTHY'
fill '#20263e' font-size 43
text 28,69 'Readiness report'
fill '#404a65' font-size 25
text 46,139 'P95 latency'
text 349,139 'Checks passed'
fill '#25244d' font-size 37
text 46,179 '48 ms'
text 349,179 '12 / 12'
fill '#272d48' font-size 31
text 28,246 'GET /health latency'
fill '#404a65' font-size 24
text 22,295 '60 ms'
text 22,348 '40 ms'
text 22,401 '20 ms'
text 106,479 '-10 min'
text 324,479 '-5 min'
text 558,479 'Now'
stroke '#bac4dd' stroke-width 3
line 111,339 609,339
line 111,392 609,392
line 111,435 609,435
stroke '#727c9b' stroke-width 3 stroke-dasharray 8,7
line 111,286 493,286
stroke none stroke-dasharray none
fill '#404a65' font-size 23
text 502,294 'Target'
fill '#e3e4fe'
polygon 111,435 111,366 156,373 201,344 246,355 291,331 337,318 382,344 427,334 472,352 517,323 562,347 608,334 608,435
fill none stroke '#4943cf' stroke-width 9 stroke-linejoin round
polyline 111,366 156,373 201,344 246,355 291,331 337,318 382,344 427,334 472,352 517,323 562,347 608,334
fill '#4943cf' stroke '#f4f6fc' stroke-width 4
circle 337,318 349,318
circle 608,334 620,334
MVG
)
convert -size 640x516 xc:'#f4f6fc' -draw "$report" PNG32:health-report.png
# Collapse the sidebar so the path and report get the full terminal width.
xdotool mousemove --window "$window" "$((workbench_width - 560))" 145 click 1
xdotool windowsize --sync "$window" "$preview_width" "$preview_height"
touch .git/preview
sleep .6
# Select the report filename beneath the collapsed workspace strip.
xdotool mousemove --window "$window" 16 494 mousedown 1 mousemove --window "$window" 384 494 mouseup 1
xdotool key ctrl+shift+i
park_pointer
capture image-preview "${preview_width}x850+0+0"
# Check for the light report background in the preview area.
if ! convert "$scratch/image-preview.png" -crop '700x560+900+200' +repage -format %c histogram:info:- | \
    awk 'toupper($0) ~ /#F4F6FC/ && $1 + 0 >= 5000 { found = 1 } END { exit !found }'; then
    echo 'The image preview did not display the health report.' >&2
    exit 1
fi
xdotool key ctrl+shift+i
xdotool windowsize --sync "$window" "$workbench_width" "$workbench_height"
xdotool mousemove --window "$window" 20 145 click 1
park_pointer
xdotool key alt+3
sleep .4
touch .git/fail
sleep 1
xdotool key ctrl+shift+r
capture failed-run "${workbench_width}x960+0+0"

for name in focused-workbench image-preview new-worktree environment-setup failed-run; do
    install -m644 "$scratch/$name.png" "$out/$name.png"
done
