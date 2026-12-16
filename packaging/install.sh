#!/usr/bin/env bash
# Keep the entry point last so a truncated script cannot start an install.
set -euo pipefail

fail() { printf 'Daedalus: %s\n' "$*" >&2; exit 1; }

download() {
    curl -q --proto '=https' --proto-redir '=https' -fsSL "$@"
}

install_portable() {
    local dir="$HOME/.local/share/daedalus/portable" parent path
    local binary=$1 marker=$2 source=$3
    for parent in "$HOME/.local" "$HOME/.local/share" "$HOME/.local/share/daedalus" "$dir"; do
        [[ ! -L "$parent" ]] || fail "Refusing symlink: $parent"
        mkdir -p "$parent"
        [[ -O "$parent" ]] || fail "Not owned by current user: $parent"
    done
    chmod 700 "$dir"
    printf '%s-v1\n' "$binary" > "$tmp/$marker"
    for path in "$dir/$marker" "$dir/$binary"; do
        [[ ! -L "$path" ]] || fail "Refusing symlink: $path"
        if [[ -e "$path" ]]; then
            [[ -f "$path" && -O "$path" ]] || fail "Unsafe file: $path"
            [[ $binary != daedalusd ]] || fail 'Portable daemon already present. Use the desktop updater.'
            cmp -s "$tmp/$marker" "$dir/$marker" ||
                fail "Refusing to overwrite unmanaged installation in $dir"
        fi
    done
    # Publish complete files from the destination filesystem.
    stage=$(mktemp -d "$dir/.install.XXXXXXXX")
    trap 'rm -rf "$stage" "$tmp"' EXIT
    install -m 700 "$source" "$stage/$binary"
    install -m 600 "$tmp/$marker" "$stage/$marker"
    if [[ $binary == daedalusd ]]; then
        # A first install must never replace a daemon or bypass update approval.
        ln -T "$stage/$binary" "$dir/$binary"
        if ! ln -T "$stage/$marker" "$dir/$marker"; then
            if [[ "$stage/$binary" -ef "$dir/$binary" ]]; then rm "$dir/$binary"; fi
            fail 'Could not install the portable daemon marker.'
        fi
    else
        mv -f "$stage/$binary" "$dir/$binary"
        mv -f "$stage/$marker" "$dir/$marker"
    fi
    printf 'Installed %s\n' "$dir/$binary"
}

main() {
    local portable=false daemon=false target package releases latest version asset url digest
    local bundle arch=x86_64
    case ${1:-} in
        --portable) portable=true; shift ;;
        --portable-daemon) portable=true; daemon=true; shift ;;
    esac
    [[ $# == 0 ]] || fail 'Usage: install.sh [--portable | --portable-daemon]'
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
    if "$daemon"; then
        [[ $target == linux-* ]] || fail 'Portable daemon installation requires Linux.'
        [[ $HOME == /* && $EUID != 0 ]] || fail 'Install the portable daemon as a regular user with an absolute HOME.'
        [[ $target != linux-arm64 ]] || arch=aarch64
    fi
    releases=https://github.com/AraneaDev/daedalus/releases
    latest=$(download -o /dev/null -w '%{url_effective}' "$releases/latest")
    version=${latest##*/v}
    [[ "$latest" == "$releases/tag/v$version" && "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
        fail 'Invalid release tag'
    if "$daemon"; then
        bundle=daedalus-v$version-$arch-unknown-linux-gnu
        asset=$bundle.tar.gz
    elif "$portable"; then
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
        local source="$tmp/$asset" binary=daedalus-ui marker=managed-v1
        if "$daemon"; then
            binary=daedalusd
            marker="daemon-managed-v1"
            source="$tmp/$binary"
            # Match the desktop updater's 256 MiB image limit.
            (ulimit -f 262144 && env -i /usr/bin/tar -xzOf "$tmp/$asset" -- "$bundle/daedalusd") > "$source"
            [[ $(stat -c %s "$source") -ge 64 ]] || fail 'Incomplete daemon image'
        fi
        if [[ $target == linux-* ]]; then
            local header machine=3e00
            [[ $target != linux-arm64 ]] || machine=b700
            header=$(od -An -tx1 -N20 "$source" | tr -d '[:space:]')
            if "$daemon"; then
                [[ ${header:12:2} == 01 && ${header:32:4} =~ ^0[23]00$ ]] ||
                    fail 'Invalid daemon executable'
            fi
            [[ ${header:0:12} == 7f454c460201 && ${header:36:4} == "$machine" ]] ||
                fail "Expected a 64-bit executable for $target"
        fi
        install_portable "$binary" "$marker" "$source"
    else
        case "$asset" in
            *.deb) sudo apt-get install -y "$tmp/$asset" ;;
            *.pkg.tar.zst) sudo pacman -U "$tmp/$asset" ;;
            *.pkg) sudo installer -pkg "$tmp/$asset" -target / ;;
        esac
    fi
}

main "$@"
