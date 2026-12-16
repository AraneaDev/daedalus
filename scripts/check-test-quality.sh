#!/usr/bin/env bash
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
report_dir=${DAEDALUS_TEST_QUALITY_DIR:-target/quality}

collect_coverage() {
    cargo llvm-cov clean --workspace
    cargo llvm-cov --workspace --locked --no-report
    if [[ $(uname -s) == Linux ]]; then
        cargo llvm-cov --locked -p daedalus-ui --test linux_desktop --no-report -- --ignored
        xvfb-run -a env -u WAYLAND_DISPLAY cargo llvm-cov --locked -p daedalus-ui --bin daedalus-ui \
            --no-report -- --ignored controller_tests::coverage_paths::terminal_copy_and_paste_use_the_real_clipboard_and_focused_pane
    fi
}

report_json() {
    cargo llvm-cov report --json --summary-only --output-path "$report_dir/coverage.json"
}

collect_coverage
mkdir -p -- "$report_dir"
diagnostics="$report_dir/coverage-report.stderr"
status=0
{ report_json || status=$?; } 2>"$diagnostics"
cat "$diagnostics" >&2
if (( status != 0 )); then
    if ! awk '
        /^warning: .+\.profraw: invalid instrumentation profile data \(file header is corrupt\)$/ { corrupt = 1; next }
        /^error: no profile can be merged$/ { empty = 1; next }
        /^error: failed to merge profile data: .*llvm-profdata merge .*\(exit status: 1\)$/ { failed = 1; next }
        NF { other = 1 }
        END { exit !(corrupt && empty && failed && !other) }
    ' "$diagnostics"; then
        exit "$status"
    fi
    echo "Corrupt LLVM profile header. Cleaning and collecting all coverage once more." >&2
    collect_coverage
    report_json
fi
cargo llvm-cov report --fail-under-lines 92.9 --fail-under-functions 92.5 --fail-under-regions 92.4
if [[ $(uname -s) == Linux ]]; then
    python3 scripts/check_path_coverage.py "$report_dir/coverage.json" scripts/coverage-floors.json
fi
cargo mutants --file crates/daedalus-proto/src/codec.rs --output "$report_dir/frames" --cargo-arg=--locked -- frame_
python3 scripts/check_mutation_outcomes.py "$report_dir/frames/mutants.out/outcomes.json"
cargo mutants -p daedalus-vt --re 'Grid::erase_in_line' --output "$report_dir/erase" --cargo-arg=--locked
python3 scripts/check_mutation_outcomes.py "$report_dir/erase/mutants.out/outcomes.json"

# Exercise managed state and setup revision handling with production mutants.
cargo mutants -j 1 --file crates/daedalusd/src/workbench/store.rs \
    --re 'WorkbenchStore::read_workspace|next_revision' \
    --exclude-re 'replace \+= with ([-*])= in WorkbenchStore::read_workspace' \
    --output "$report_dir/workbench" --cargo-arg=--locked -- --lib workbench::store::tests
python3 scripts/check_mutation_outcomes.py "$report_dir/workbench/mutants.out/outcomes.json"
