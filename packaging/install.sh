#!/usr/bin/env bash
# Keep the entry point last so a truncated script cannot start an install.
set -euo pipefail

fail() { printf 'Daedalus: %s\n' "$*" >&2; exit 1; }

download() {
    curl -q --proto '=https' --proto-redir '=https' -fsSL "$@"
}

install_portable() {
    local dir="$HOME/.local/share/daedalus/portable" parent path
    for parent in "$HOME/.local" "$HOME/.local/share" "$HOME/.local/share/daedalus" "$dir"; do
        [[ ! -L "$parent" ]] || fail "Refusing symlink: $parent"
        mkdir -p "$parent"
        [[ -O "$parent" ]] || fail "Not owned by current user: $parent"
    done
    chmod 700 "$dir"
    printf 'daedalus-ui-v1\n' > "$tmp/managed-v1"
    for path in "$dir/managed-v1" "$dir/daedalus-ui"; do
        [[ ! -L "$path" ]] || fail "Refusing symlink: $path"
        if [[ -e "$path" ]]; then
            [[ -f "$path" && -O "$path" ]] || fail "Unsafe file: $path"
            cmp -s "$tmp/managed-v1" "$dir/managed-v1" ||
                fail "Refusing to overwrite unmanaged installation in $dir"
        fi
    done
    # Stage on the destination filesystem so replacement is a rename.
    stage=$(mktemp -d "$dir/.install.XXXXXXXX")
    trap 'rm -rf "$stage" "$tmp"' EXIT
    install -m 700 "$tmp/$asset" "$stage/daedalus-ui"
    install -m 600 "$tmp/managed-v1" "$stage/managed-v1"
    mv -f "$stage/daedalus-ui" "$dir/daedalus-ui"
    mv -f "$stage/managed-v1" "$dir/managed-v1"
    printf 'Installed %s\n' "$dir/daedalus-ui"
}

main() {
    local portable=false target package releases latest version asset url digest
    if [[ ${1:-} == --portable ]]; then portable=true; shift; fi
    [[ $# == 0 ]] || fail 'Usage: install.sh [--portable]'
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64)
            target=linux-x86_64
            if ! "$portable"; then
                if [[ -f /etc/arch-release ]] && command -v pacman >/dev/null; then
                    package=1-x86_64.pkg.tar.zst
                elif [[ -f /etc/debian_version ]] && command -v apt-get >/dev/null; then
                    package=amd64.deb
                else
                    fail 'No supported package manager. Try --portable for the desktop client.'
                fi
            fi ;;
        Linux-aarch64|Linux-arm64)
            target=linux-arm64
            package=arm64.deb
            if ! "$portable" && { [[ ! -f /etc/debian_version ]] || ! command -v apt-get >/dev/null; }; then
                fail 'No supported package manager. Try --portable for the desktop client.'
            fi ;;
        Darwin-arm64) target=macos-arm64; package=arm64.pkg ;;
        Darwin-x86_64) target=macos-x86_64; package=x86_64.pkg ;;
        *) fail 'Unsupported operating system or architecture' ;;
    esac
    releases=https://github.com/AraneaDev/daedalus/releases
    latest=$(download -o /dev/null -w '%{url_effective}' "$releases/latest")
    version=${latest##*/v}
    [[ "$latest" == "$releases/tag/v$version" && "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
        fail 'Invalid release tag'
    if "$portable"; then
        asset=daedalus-ui-$version-$target
    else
        asset=daedalus-$version-$package
    fi

    if "$portable"; then umask 077; fi
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    url=$releases/download/v$version/$asset
    download -o "$tmp/$asset.sha256" "$url.sha256"
    download -o "$tmp/$asset" "$url"
    [[ -s "$tmp/$asset" ]] || fail "Empty download: $asset"
    if command -v sha256sum >/dev/null; then
        digest=$(sha256sum < "$tmp/$asset")
    else
        digest=$(shasum -a 256 < "$tmp/$asset")
    fi
    printf '%s  %s\n' "${digest%% *}" "$asset" | cmp -s - "$tmp/$asset.sha256" ||
        fail "SHA-256 verification failed for $asset"

    if "$portable"; then
        if [[ $target == linux-* ]]; then
            local header machine=3e00
            [[ $target != linux-arm64 ]] || machine=b700
            header=$(od -An -tx1 -N20 "$tmp/$asset" | tr -d '[:space:]')
            [[ ${header:0:12} == 7f454c460201 && ${header:36:4} == "$machine" ]] ||
                fail "Expected a 64-bit executable for $target"
        fi
        install_portable
    else
        case "$asset" in
            *.deb) sudo apt-get install -y "$tmp/$asset" ;;
            *.pkg.tar.zst) sudo pacman -U "$tmp/$asset" ;;
            *.pkg) sudo installer -pkg "$tmp/$asset" -target / ;;
        esac
    fi
}

main "$@"
