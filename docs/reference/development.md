# Development

## Build from source

Use stable Rust with the 2024 edition. On Ubuntu, install
`pkg-config libxkbcommon-dev libwayland-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev`.
macOS builds use the Xcode command-line tools. Windows builds use the MSVC Rust toolchain and Visual
Studio C++ build tools.

```sh
cargo build --release --workspace --locked
```

Run the binaries from `target/release`. The default terminal backend is implemented in Rust.
To build the daemon with the native Ghostty terminal engine, install libghostty-vt from revision
`df28358dd4a228749a237ed031de2f8dde163d99`. Set `GHOSTTY_VT_DIR` to the installation prefix
or make `libghostty-vt.pc` available to pkg-config. Run
`cargo build --release --locked -p daedalusd --features ghostty-vt` and ensure the system loader
can find the shared library when starting the daemon. The native CI workflow builds the pinned
library and exercises both backends with terminal transcripts.

## Documentation and screenshots

Use Node.js 24 for the documentation site. From the repository root, run:

```sh
npm --prefix website ci
npm --prefix website run build
npm --prefix website run preview
```

The Linux parity job captures the screens used in the README and guides. The
[documentation screenshot manifest](https://github.com/AraneaDev/daedalus/blob/master/scripts/data/docs-screenshots.json)
maps each capture to its published filename. CI verifies that each image has a
documentation reference and is a desktop capture of at least 2560×1440, then
uploads the set as `docs-screenshots`. The documentation build uses that artifact
from the same commit. Builds from `master` publish the images to GitHub Pages.

The repository keeps copies in `docs/screenshots` for GitHub Markdown and local previews.
To update those copies from a CI run, download and validate its artifact before copying.

```sh
gh run download RUN_ID -n docs-screenshots -D dist/docs-screenshots
python3 scripts/check_docs_screenshots.py dist/docs-screenshots
install -m644 -- dist/docs-screenshots/*.png docs/screenshots/
```

For local captures, create an output directory and set `DAEDALUS_DOCS_CAPTURE_DIR`
to its absolute path. Run the Linux parity check and then the desktop showcase.

```sh
mkdir -p dist/docs-screenshots
export DAEDALUS_DOCS_CAPTURE_DIR="$PWD/dist/docs-screenshots"
scripts/check-workbench-parity.sh
scripts/screenshots.sh --showcase "$DAEDALUS_DOCS_CAPTURE_DIR"
python3 scripts/check_docs_screenshots.py "$DAEDALUS_DOCS_CAPTURE_DIR"
```

The showcase uses Xvfb, xauth, xdotool, ImageMagick, Python 3, Git, xwininfo, curl,
jq, D-Bus, AT-SPI, Python Xlib, and a working Mesa software renderer. For local
diagnostic captures, run the showcase without `DAEDALUS_DOCS_CAPTURE_DIR` and set
`DAEDALUS_BROWSER_CAPTURE_DIR` when running the browser tests.

## Checks

On Linux, build the debug binaries and install the Playwright version used in CI. These
commands install Chromium in Playwright's cache and keep the test dependency outside the checkout.

```sh
cargo build --workspace --locked
browser_tools=$(mktemp -d)
npm install --prefix "$browser_tools" playwright@1.62.1
"$browser_tools/node_modules/.bin/playwright" install --with-deps chromium
export DAEDALUS_PLAYWRIGHT_MODULE="$browser_tools/node_modules/playwright"
node --test scripts/tests/workbench_browser.cjs scripts/tests/workbench_browser_client_local.cjs
```

Each test starts a temporary daemon. Set `DAEDALUS_TEST_BIN_DIR` for a custom Cargo target
directory or `DAEDALUS_CHROMIUM` for an alternate Chromium executable.

Run `scripts/check-workbench-parity.sh` on Linux to verify daemon, native, and browser workflows
with the desktop and Playwright dependencies from CI. It builds into a temporary Cargo target
and removes its scratch directory when it exits. Set `CARGO_TARGET_DIR` to reuse an existing
build cache between runs. See the [Agent Board interaction contract](agent-board.md) for shared
coordination behaviors and fixture scenarios.

### Comparing Workbench clients

Put full workspace views in the shared **Workspace views** tabs and keep the header and
workspace rail available when switching. Use modal dialogs for transient workflows. Terminal
sessions and image previews use tabs within **Terminals**.

Use the same workspace state and scenario ID in browser and desktop tests. Shared scenario
fixtures live in `scripts/tests/fixtures/workbench-ux-scenarios.json`. Compare action labels and
order, focus return, status and recovery, and the typed action each control requests. Capture each
client in both themes and compare the amount of space given to decisions, details, and feedback.

The Agent Board switches to a side-by-side inspector at 860 logical pixels of available
Workbench width. Measure the main container content box in the browser and the Board bounds in
the native client. The browser has 8 px of main padding on each side and a 240 px rail when it is
expanded. The native Board also uses the area next to the 240 logical px workspace rail when it
is expanded. For a 980 px wide comparison with both rails open, use approximately 1236 CSS px
in the browser and 1220 logical px on desktop. For the compact
390 CSS px browser capture with the rail above the Board, compare about 374 logical px on desktop.
Measure the actual content width before recording captures, especially when zoom or scrollbars
affect the layout.

Use keyboard focus and the accessibility tree to compare interactions. Browser coarse-pointer
targets and desktop AccessKit actions are equivalent paths, with platform-specific rendering.
Keep local file picker and clipboard approval behavior within each platform's permission model
and compare the action and resulting state. Test browser forced colors separately from desktop
light and dark themes. Document other platform differences with the affected paired scenario.

After changing the typed action catalog, regenerate its reference from the current CLI build:

```sh
target/debug/daedalus-ctl rpc list --version 2 \
    | python3 scripts/generate_action_reference.py > docs/reference/actions.md
```

To check the published documentation locally, build it and validate its rendered links and
heading fragments:

```sh
npm --prefix website ci
npm --prefix website run build
python3 scripts/check_docs_links.py website/.vitepress/dist
```

CI checks the default Rust backend on Linux, macOS and Windows. From a checkout, run:

```sh
git config core.hooksPath .githooks
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --no-deps
cargo build --workspace --locked
```

Dependabot checks Cargo and GitHub Actions weekly. Run `cargo update --dry-run` to inspect
compatible lockfile updates. To run that same advisory check before each commit in this
checkout, enable the repository hook and set:

```sh
git config --local daedalus.checkDependencyUpdates true
```

The opt-in check contacts the registry and reports available updates. It leaves your lockfile
and commit untouched, including when the registry is unavailable.

Linux CI checks Markdown structure and local links, lint and formatting for tracked Python, browser
JavaScript syntax and undefined identifiers, packaging scripts, workflow definitions and the RustSec
advisory database. Install Node.js 24 and ShellCheck to run the same checks locally.

```sh
python3 -m venv /tmp/daedalus-quality
. /tmp/daedalus-quality/bin/activate
pip install -r scripts/quality-tools.txt
npm ci --prefix scripts/source-quality
scripts/check-sources.sh
cargo install cargo-audit --version 0.23.0 --locked
python3 scripts/check_audit.py
```

The audit fails on vulnerabilities, yanked dependencies and new advisory warnings. Five transitive
warnings from font rendering and Linux accessibility are printed on every run. Their exact versions
and advisory IDs are recorded in `scripts/check_audit.py` and need review at each version change.

To measure workspace coverage and test whether the suite detects mutations in framing, terminal
erasure, and workbench state, run on Linux:

```sh
rustup toolchain install 1.94.1 --profile minimal --component llvm-tools-preview
cargo install cargo-llvm-cov --version 0.9.2 --locked
cargo install cargo-mutants --version 27.1.0 --locked
RUSTUP_TOOLCHAIN=1.94.1 scripts/check-test-quality.sh
```

The workspace coverage floors are 92.9% for lines, 92.5% for functions, and 92.4% for regions. The
named launch, pointer, and terminal interaction modules each have an 85% line floor. The Linux gate
also runs clipboard and native desktop tests in Xvfb with Xauth, Mesa Vulkan, the system Python Xlib
package, and AT-SPI (`at-spi2-core`) on a private D-Bus session, so the accessibility tree is
covered. Set `DAEDALUS_TEST_PYTHON` to use a different Python interpreter with Xlib installed. The
mutation gate requires viable mutations in each scope and fails on survivors or timeouts. The
script writes per-file coverage and mutation reports under `target/quality/` by default. CI uploads
generated JSON reports as the
`test-quality-<commit-sha>` artifact, including when a gate fails. Native Ghostty checks require
the external Ghostty C library and headers.

Release Please synchronizes the release PR lockfile and verifies that GitHub attaches the
required `check` and `title` checks to the synchronized PR head. To trigger those checks
automatically, install a GitHub App on this repository with Contents and Pull requests write
permissions. Set the `RELEASE_APP_ID` repository variable and the
`RELEASE_APP_PRIVATE_KEY` repository secret. With the built-in workflow token, GitHub may ask
a maintainer to approve workflow runs from the release PR page.

Merging a release PR creates a tag and a draft release. The release goes public after the portable
archives, native installers, and their SHA-256 files have uploaded from successful build and test
jobs. If a job fails, rerun the failed jobs. To recover the same draft in a new run, run the
**Release Please** workflow on `master` and enter the existing version tag in `draft_tag`.

See [runtime behavior](runtime.md) for transport, persistence, and cache behavior.

## Retiring the Linux screen reader backport

The Linux desktop uses two D-Bus clients. Desktop preferences use zbus 6.9 or later. Screen readers
reach the desktop through AccessKit and AT-SPI. The current adapter still requires zbus 5.19.0. The
workspace patch in `Cargo.toml` selects a temporary MIT-licensed copy in `vendor/zbus` that accepts
unknown D-Bus header extensions while preserving validation of known fields. See
[RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html) and
`vendor/zbus/BACKPORT.txt` for the upstream checksum and local changes.

**When to remove it.** Check
[AccessKit’s migration](https://github.com/AccessKit/accesskit/issues/881),
[AT-SPI’s migration](https://github.com/odilia-app/atspi/pull/391) and the
[zbus 5 backport request](https://github.com/z-galaxy/zbus/issues/2264).
An AccessKit release alone is insufficient. Remove the local copy once the complete
Linux dependency tree resolves to official patched versions. This can be zbus 6.9+
or a future 5.x release explicitly listed as fixed by RustSec.

1. On a working branch, record the current Linux dependency tree with the commands below.
   Update `accesskit` and `accesskit_winit` in `crates/daedalus-ui/Cargo.toml` as needed.
   Keep the desktop preferences dependency on a patched release.
2. Remove the root `[patch.crates-io]` entry for zbus and the `vendor/zbus` workspace
   exclusion. Remove the Linux-only `accessibility_bus` development dependency and
   `crates/daedalus-ui/tests/accessibility_bus.rs`. That test dependency would otherwise
   keep zbus 5 in the lockfile. Regenerate the affected entries with
   `cargo update -p accesskit_winit` and review `Cargo.lock`.
3. Repeat the tree checks. Confirm the adapter is still present, every zbus entry has
   a patched registry release, and no local copy is selected. If an affected version
   remains, keep the backport and wait for the remaining upstream dependency.
4. Delete `vendor/zbus`. Remove only the supplemental upstream archive check
   (`audit_accessibility_source`, `matches_backport` and their call and imports) from
   `scripts/check_audit.py` and its matching test in `scripts/test_quality.py`.
   Keep the project audit and its failure policy. Retire reviewed transitive warnings
   only for packages that have actually left the lockfile.
5. On Linux, run the checks below. Confirm both desktop scenarios pass with AT-SPI
   enabled, including focus and control discovery. Verify a screen reader can navigate
   the workspace and settings, then remove this checklist in the same PR.

```sh
cargo tree --locked -p daedalus-ui --target x86_64-unknown-linux-gnu -e normal | grep -E 'accesskit_unix|atspi|zbus v'
cargo tree --locked --target all | grep 'zbus v' | sort -u
python3 scripts/check_audit.py
scripts/check-sources.sh
scripts/check-workbench-parity.sh
```
