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
# makepkg consumes the metadata and supplies srcdir and pkgdir.
shellcheck -s bash -e SC2034,SC2154 packaging/arch/PKGBUILD.in
found_workbench=false
while IFS= read -r -d '' path; do
    if [[ "$path" == crates/daedalusd/src/server/web/workbench.js ]]; then
        found_workbench=true
    fi
    if [[ "$path" == *.js ]]; then
        node --input-type=commonjs -e '
const { readFileSync } = require("node:fs");
const { Script } = require("node:vm");
const filename = process.argv[1];
new Script(readFileSync(filename, "utf8"), { filename });
' "$path"
    else
        node --check "$path"
    fi
done < <(git ls-files -z -- 'crates/daedalusd/src/server/web/*.js' 'scripts/tests/*.cjs')
if [[ "$found_workbench" != true ]]; then
    echo "JavaScript syntax selection must include the browser workbench entry point" >&2
    exit 1
fi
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
