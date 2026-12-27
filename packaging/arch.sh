#!/usr/bin/env bash
set -euo pipefail
version=${1:?supply the package version}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
binaries=${2:-target/release}
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp "$binaries"/{daedalus-ui,daedalus-ctl,daedalusd} LICENSE packaging/daedalus.desktop packaging/daedalus.png "$stage/"
cp "$binaries/daedalus-ctl" "$stage/dae"
sed "s/@VERSION@/$version/" packaging/arch/PKGBUILD.in > "$stage/PKGBUILD"
mkdir -p dist
docker run --rm --platform linux/amd64 -v "$stage:/input:ro" -v "$PWD/dist:/output" archlinux:base bash -euc '
    pacman -Syu --needed --noconfirm base-devel
    useradd -m builder
    cp /input/* /home/builder/
    cd /home/builder
    chown builder:builder ./*
    # Package prebuilt binaries, then let pacman resolve and install their runtime dependencies.
    runuser -u builder -- makepkg -g >> PKGBUILD
    runuser -u builder -- makepkg --nodeps
    pkg="daedalus-$1-1-x86_64.pkg.tar.zst"
    pacman -U --noconfirm "./$pkg"
    cmp /input/daedalusd /usr/bin/daedalusd
    # Exercise same-version recovery inside this disposable Arch container.
    mv /usr/bin/daedalusd ./daemon.before-repair
    test ! -e /usr/bin/daedalusd
    pacman -U --noconfirm "./$pkg"
    cmp /input/daedalusd /usr/bin/daedalusd
    grep -qx "Icon=daedalus" /usr/share/applications/daedalus.desktop
    cmp /input/daedalus.png /usr/share/icons/hicolor/256x256/apps/daedalus.png
    for program in daedalus-ui daedalus-ctl daedalusd; do "/usr/bin/$program" --help >/dev/null; done
    /usr/bin/dae --help | grep -q "Usage: dae agent"
    pacman -Qk daedalus
    pacman -R --noconfirm daedalus
    install -m644 "$pkg" /output/
' bash "$version"
