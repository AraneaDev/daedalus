#!/usr/bin/env bash
# Sent to bash over SSH. One argument probes, five apply a reviewed release.
set -euo pipefail
export LC_ALL=C
version=$1
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
[[ $(uname -s) == Linux ]]
command -v sudo >/dev/null || exit 25
arch=$(dpkg --print-architecture)
[[ $arch == amd64 || $arch == arm64 ]]
for tool in apt-get curl dpkg-query dpkg-deb sha256sum; do
    command -v "$tool" >/dev/null
done
# Bind the review to this host and login without returning its raw machine ID.
read -r machine </etc/machine-id || exit 26
[[ $machine =~ ^[0-9a-f]{32}$ ]] || exit 26
fingerprint=$(printf 'daedalus-package/%s/%s' "$machine" "$EUID" | sha256sum)
fingerprint=${fingerprint%% *}
installed() {
    dpkg-query -W -f='${db:Status-Status} ${Version}' daedalus 2>/dev/null
}
if state=$(installed); then
    [[ $state == "installed "* ]]
    old=${state#installed }
    dpkg --compare-versions "$old" lt "$version" || exit 20
else
    [[ $? == 1 ]]
    old=absent
fi
asset=daedalus-$version-$arch.deb
url=https://github.com/AraneaDev/daedalus/releases/download/v$version/$asset
download() {
    curl -q --proto '=https' --proto-redir '=https' --max-time 90 -fsSL "$@"
}
if [[ $# == 1 ]]; then
    line=$(download --max-filesize 512 "$url.sha256") || exit 21
    digest=${line%% *}
    [[ $digest =~ ^[0-9a-f]{64}$ && $line == "$digest  $asset" ]] || exit 21
    printf '%s %s %s %s\n' "$old" "$arch" "$digest" "$fingerprint"
    exit 0
fi
[[ $# == 5 && $5 == "$fingerprint" && $2 == "$old" && $3 == "$arch" && $4 =~ ^[0-9a-f]{64}$ ]] || exit 22
umask 077
stage=$(mktemp -d /tmp/daedalus.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
file=$stage/$asset
download -o "$file" "$url" || exit 21
[[ $(sha256sum < "$file") == "$4  -" ]] || exit 21
[[ $(dpkg-deb -f "$file" Package) == daedalus &&
   $(dpkg-deb -f "$file" Version) == "$version" &&
   $(dpkg-deb -f "$file" Architecture) == "$arch" ]] || exit 21
sudo -n apt-get -y --no-remove --no-install-recommends install "$file" </dev/null >/dev/null || exit 23
[[ $(installed) == "installed $version" ]] || exit 24
printf 'installed\n'
