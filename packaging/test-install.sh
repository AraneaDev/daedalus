#!/usr/bin/env bash
# Offline. Only --ci-native invokes the real system installer on a CI runner.
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export HOME="$root/test home" TMPDIR="$root" PATH="$root:$PATH"
mkdir "$HOME"
export release=1.2.3 fixture="$root/files" mode=ok
mkdir "$fixture"
cat > "$root/curl" <<'STUB'
#!/usr/bin/env bash
set -eu
while [[ $1 != -o ]]; do shift; done
dest=$2
url=${!#}
base=https://github.com/AraneaDev/daedalus/releases
if [[ $url == "$base/latest" ]]; then
    echo "$base/tag/v$release"
    exit
fi
[[ $url == "$base/download/v$release/"* ]]
name=${url##*/}
case "$mode:$name" in
    wrong:*.sha256) sed 's/  /  other/' "$fixture/$name" > "$dest" ;;
    *:*.sha256) cp "$fixture/$name" "$dest" ;;
    corrupt:*) printf 'bad' > "$dest" ;;
    partial:*) cp "$fixture/$name" "$dest"; exit 18 ;;
    *) cp "$fixture/$name" "$dest" ;;
esac
STUB
cat > "$root/sudo" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "$TMPDIR/called"
STUB
chmod +x "$root/curl" "$root/sudo"
installer="$(dirname "$0")/install.sh"
dir="$HOME/.local/share/daedalus/portable"
case "$(uname -s)" in
    Darwin) target="macos-$(uname -m)"; package="$(uname -m).pkg" ;;
    Linux) target=linux-x86_64; package=amd64.deb
        if [[ $(uname -m) == aarch64 || $(uname -m) == arm64 ]]; then
            target=linux-arm64; package=arm64.deb
        fi
        if [[ $target == linux-x86_64 && -f /etc/arch-release ]]; then package=1-x86_64.pkg.tar.zst; fi ;;
    *) exit 1 ;;
esac
native=daedalus-$release-$package
portable=daedalus-ui-$release-$target
for asset in "$native" "$portable"; do
    if [[ $asset == "$portable" && $target == linux-* ]]; then
        cp /bin/bash "$fixture/$asset"
    else
        printf '%s' "$asset" > "$fixture/$asset"
    fi
    (cd "$fixture" && shasum -a 256 "$asset" > "$asset.sha256")
done
reject() {
    if bash "$installer" "$@"; then echo 'Expected failure' >&2; exit 1; fi
}
for mode in corrupt partial wrong; do
    reject
    reject --portable
    [[ ! -e "$root/called" && ! -e "$dir" ]]
done
mode=ok
if [[ $target == linux-* ]]; then
    # A correct download hash cannot establish the executable architecture.
    cp "$fixture/$portable" "$fixture/original"
    printf '\000\000' | dd of="$fixture/$portable" bs=1 seek=18 conv=notrunc status=none
    (cd "$fixture" && shasum -a 256 "$portable" > "$portable.sha256")
    reject --portable
    [[ ! -e "$dir" ]]
    mv "$fixture/original" "$fixture/$portable"
    (cd "$fixture" && shasum -a 256 "$portable" > "$portable.sha256")
fi
bash "$installer"
grep -Fq "/$native" "$root/called"
bash "$installer" --portable
[[ -x "$dir/daedalus-ui" ]]
cmp "$fixture/$portable" "$dir/daedalus-ui"
printf 'daedalus-ui-v1\n' | cmp - "$dir/managed-v1"
printf old > "$dir/daedalus-ui"
mode=corrupt reject --portable
[[ $(cat "$dir/daedalus-ui") == old ]]
bash "$installer" --portable
cmp "$fixture/$portable" "$dir/daedalus-ui"
if [[ $target == linux-* && $EUID != 0 ]]; then
    arch=x86_64
    [[ $target != linux-arm64 ]] || arch=aarch64
    bundle=daedalus-v$release-$arch-unknown-linux-gnu
    mkdir "$fixture/$bundle"
    pack_daemon() (
        cd "$fixture"
        tar -czf "$bundle.tar.gz" "$bundle"
        shasum -a 256 "$bundle.tar.gz" > "$bundle.tar.gz.sha256"
    )
    pack_daemon
    reject --portable-daemon
    cp /bin/bash "$fixture/$bundle/daedalusd"
    printf '\000\000' | dd of="$fixture/$bundle/daedalusd" bs=1 seek=18 conv=notrunc status=none
    pack_daemon
    reject --portable-daemon
    cp /bin/bash "$fixture/$bundle/daedalusd"
    pack_daemon
    for mode in corrupt partial wrong; do
        reject --portable-daemon
    done
    mode=ok
    [[ ! -e "$dir/daedalusd" && ! -e "$dir/daemon-managed-v1" ]]
    printf unmanaged > "$dir/daedalusd"
    reject --portable-daemon
    [[ $(cat "$dir/daedalusd") == unmanaged && ! -e "$dir/daemon-managed-v1" ]]
    rm "$dir/daedalusd"
    ln -s "$root/unused" "$dir/daemon-managed-v1"
    reject --portable-daemon
    [[ ! -e "$dir/daedalusd" && ! -e "$root/unused" ]]
    rm "$dir/daemon-managed-v1"
    bash "$installer" --portable-daemon
    cmp /bin/bash "$dir/daedalusd"
    printf 'daedalusd-v1\n' | cmp - "$dir/daemon-managed-v1"
    [[ $(stat -c %a "$dir") == 700 && $(stat -c %a "$dir/daedalusd") == 700 ]]
    [[ $(stat -c %a "$dir/daemon-managed-v1") == 600 ]]
    reject --portable-daemon
    cmp "$fixture/$portable" "$dir/daedalus-ui"
    printf 'daedalus-ui-v1\n' | cmp - "$dir/managed-v1"
    [[ $(wc -l < "$root/called") == 1 ]]
else
    reject --portable-daemon
fi
printf other > "$dir/managed-v1"
reject --portable
printf '#!/bin/sh\necho unsupported\n' > "$root/uname"
chmod +x "$root/uname"
reject
if [[ ${1:-} == --ci-native && ${GITHUB_ACTIONS:-} == true ]]; then
    rm "$root/sudo" "$root/uname"
    release=${VERSION:?}
    fixture="$PWD/dist"
    rm "$dir/managed-v1" "$dir/daedalus-ui"
    bash "$installer" --portable
    cmp "$fixture/daedalus-ui-$release-$target" "$dir/daedalus-ui"
    bash "$installer"
    # Repair through the original package channel on this disposable runner.
    [[ ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
    daemon=/usr/bin/daedalusd
    [[ $target != macos-* ]] || daemon=/Applications/Daedalus.app/Contents/MacOS/daedalusd
    cmp target/release/daedalusd "$daemon"
    sudo mv "$daemon" "$root/daemon.before-repair"
    [[ ! -e $daemon ]]
    if [[ $package == *.deb ]]; then
        sudo apt-get install -y --reinstall "$fixture/daedalus-$release-$package"
    else
        bash "$installer"
    fi
    cmp target/release/daedalusd "$daemon"
    cmp "$fixture/daedalus-ui-$release-$target" "$dir/daedalus-ui"
fi
