#!/usr/bin/env bash
# Upstream stable LTS tree (gregkh/linux is the stable maintainer's GitHub mirror).
source "$(dirname "$0")/../builder/env.sh"
SHA=1b1d2a8beec3aa18b20a6ef60862e357ff329eb034d5ccb36167ca4745b8599b
F="$DL/linux.tgz"
if [ ! -f "$F" ] || [ "$(sha256sum "$F" | cut -d' ' -f1)" != "$SHA" ]; then
  say "downloading linux $KVER"
  curl -fSL --retry 3 -o "$F" "https://codeload.github.com/gregkh/linux/tar.gz/refs/tags/v$KVER"
fi
echo "$SHA  $F" | sha256sum -c --quiet || die "kernel tarball checksum mismatch"
[ -d "$SRC/linux-$KVER" ] || { say "extracting"; tar xzf "$F" -C "$SRC"; }
say "linux $KVER ready"
