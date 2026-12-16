#!/usr/bin/env bash
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
git ls-files -z -- '*.md' | xargs -0 rumdl check
shell_sources=()
found_bash_init=false
while IFS= read -r -d '' path; do
    shell_sources+=("$path")
    if [[ "$path" == crates/daedalusd/src/shell_integration/bash-init.bash ]]; then
        found_bash_init=true
    fi
done < <(git ls-files -z -- '*.sh' '*.bash' '.githooks/*')
if [[ "$found_bash_init" != true ]]; then
    echo "ShellCheck selection must include the embedded Bash startup file" >&2
    exit 1
fi
shellcheck "${shell_sources[@]}"
bash scripts/tests/check-test-quality.sh
# makepkg consumes the metadata and supplies srcdir and pkgdir.
shellcheck -s bash -e SC2034,SC2154 packaging/arch/PKGBUILD.in
workbench_sources=()
found_workbench=false
while IFS= read -r -d '' path; do
    workbench_sources+=("$path")
    if [[ "$path" == crates/daedalusd/src/server/web/workbench-entry.js ]]; then
        found_workbench=true
    fi
done < <(git ls-files -z --cached --others --exclude-standard -- 'crates/daedalusd/src/server/web/*.js')
if [[ "$found_workbench" != true ]]; then
    echo "JavaScript source selection must include the browser workbench entry point" >&2
    exit 1
fi
eslint=scripts/source-quality/node_modules/.bin/eslint
if [[ ! -x "$eslint" ]]; then
    echo "Run npm ci --prefix scripts/source-quality to install the pinned JavaScript source checker" >&2
    exit 1
fi
"$eslint" --config scripts/source-quality/eslint.config.mjs --no-inline-config -- "${workbench_sources[@]}"
node scripts/source-quality/check-browser-imports.mjs "${workbench_sources[@]}"
while IFS= read -r -d '' path; do
    node --check "$path"
done < <(git ls-files -z -- 'scripts/tests/*.cjs')
python_sources=()
while IFS= read -r -d '' path; do
    python_sources+=("$path")
done < <(git ls-files -z -- '*.py' '*.pyi')
if ((${#python_sources[@]} == 0)); then
    echo "Ruff selection must include tracked Python sources" >&2
    exit 1
fi
ruff check -- "${python_sources[@]}"
ruff format --check -- "${python_sources[@]}"
python3 -B -m unittest discover -s scripts
actionlint
