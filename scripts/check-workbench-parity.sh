#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname -- "$0")/.."

scratch=$(mktemp -d "${TMPDIR:-/tmp}/dd-parity.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

scratch=$(cd -- "$scratch" && pwd -P)
export TMPDIR="$scratch"
export CARGO_INCREMENTAL=${CARGO_INCREMENTAL:-0}
target=${CARGO_TARGET_DIR:-"$scratch/target"}
mkdir -p -- "$target"
CARGO_TARGET_DIR=$(cd -- "$target" && pwd -P)
export CARGO_TARGET_DIR
export DAEDALUS_TEST_BIN_DIR="$CARGO_TARGET_DIR/debug"

mkdir -- "$scratch/typed-actions"
DAEDALUS_TYPED_PARITY_DIR="$scratch/typed-actions" \
    cargo test --workspace --exclude daedalus-ui --locked -- --format pretty | tee "$scratch/typed.log"
cargo test --locked -p daedalus-ui -- --format pretty | tee "$scratch/native.log"
cargo test --locked -p daedalus-ui --test linux_desktop -- --ignored --format pretty | tee "$scratch/desktop.log"
cargo build --locked -p daedalusd -p daedalus-ctl
node --test --test-reporter=tap scripts/tests/workbench_browser*.cjs | tee "$scratch/browser.log"

"$DAEDALUS_TEST_BIN_DIR/daedalus-ctl" rpc list --version 2 > "$scratch/actions.json"
python3 scripts/generate_action_reference.py --check docs/reference/actions.md < "$scratch/actions.json"
python3 scripts/check_workbench_parity.py "$scratch/actions.json" scripts/data/workbench-action-inventory.tsv \
    --typed-evidence "$scratch/typed-actions" \
    --native "$scratch/native.log" "$scratch/desktop.log" \
    --browser "$scratch/browser.log" --typed "$scratch/typed.log"
