#!/usr/bin/env bash
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export PATH="$tmp:$PATH" DAEDALUS_TEST_QUALITY_DIR="$tmp/reports" trace="$tmp/trace"
export header='warning: /tmp/run.profraw: invalid instrumentation profile data (file header is corrupt)'

cat >"$tmp/fake" <<'EOF'
#!/usr/bin/env bash
set -eu
case "${0##*/} $*" in
    "uname -s") echo Linux; exit ;;
    "xvfb-run -a "*) echo xvfb >>"$trace"; shift; exec "$@" ;;
    "cargo llvm-cov clean "*) step=clean ;;
    "cargo llvm-cov --workspace "*) step=workspace ;;
    "cargo llvm-cov "*"--test linux_desktop "*) step=desktop ;;
    "cargo llvm-cov "*"--bin daedalus-ui "*) step=clipboard ;;
    "cargo llvm-cov report --json "*) step=json ;;
    "cargo llvm-cov report --fail-under-lines "*) step=floors ;;
    "cargo mutants "*) step=mutants ;;
    "python3 scripts/check_path_coverage.py "*) step=paths ;;
    "python3 scripts/check_mutation_outcomes.py "*) step=outcomes ;;
    *) exit 99 ;;
esac
echo "$step" >>"$trace"
case "$scenario:$step" in
    once:json) [[ $(grep -c '^json$' "$trace") == 1 ]] || exit 0 ;;
    twice:json|tests:workspace|threshold:floors) ;;
    header_only:json) echo "$header" >&2; exit 23 ;;
    io_error:json) echo "cannot write file" >&2 ;;
    mixed:json) echo "error: permission denied" >&2 ;;
    warning:json) echo "$header" >&2; exit 0 ;;
    unrelated:json) echo "error: no profile can be merged" >&2; exit 23 ;;
    suffix:json) echo "$header extra" >&2; exit 23 ;;
    *) exit 0 ;;
esac
echo "$header" >&2
echo "error: no profile can be merged" >&2
echo "error: failed to merge profile data: llvm-profdata merge -sparse (exit status: 1)" >&2
exit 23
EOF
chmod +x "$tmp/fake"
for command in uname xvfb-run cargo python3; do
    ln -s fake "$tmp/$command"
done

check() {
    local status=0
    : >"$trace"
    scenario=$1 bash scripts/check-test-quality.sh 2>"$tmp/errors" || status=$?
    if [[ $status != "$2" || $(paste -sd ' ' "$trace") != "$3" ||
          $(grep -Fc "$header" "$tmp/errors") != "$4" ]]; then
        echo "$1 failed with status $status" >&2
        cat "$trace" "$tmp/errors" >&2
        exit 1
    fi
}

collection='clean workspace desktop xvfb clipboard json'
checks='floors paths mutants outcomes mutants outcomes mutants outcomes'
check once 0 "$collection $collection $checks" 1
check twice 23 "$collection $collection" 2
check tests 23 'clean workspace' 1
check warning 0 "$collection $checks" 1
check threshold 23 "$collection floors" 1
check unrelated 23 "$collection" 0
check suffix 23 "$collection" 1
check mixed 23 "$collection" 1
check header_only 23 "$collection" 1
check io_error 23 "$collection" 1
