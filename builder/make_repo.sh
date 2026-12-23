#!/usr/bin/env bash
# Builds the package repository shipped in the image. One directory per package here; add more by copying the pattern.
source "$(dirname "$0")/env.sh"; cd "$ROOT"
O="${1:-$OUT/repo}"; P="target/$MUSL/release/pkg"; W="$B/pkgs"; rm -rf "$W" "$O"; mkdir -p "$O" "$W"/hello/{bin,share/applications} "$W"/sysinfo/bin
printf '#!/usr/bin/sh\necho "Hello from a Ferrite package."\n' > "$W/hello/bin/hello"
printf '[Desktop Entry]\nType=Application\nName=Hello\nComment=Example package\nExec=sh -c "hello; echo; echo Press Enter to close.; head -n 1 > /dev/null"\nTerminal=true\n' > "$W/hello/share/applications/hello.desktop"
printf '#!/usr/bin/sh\nhello\nuname -a\nfree -m\ndf\nosctl status\n' > "$W/sysinfo/bin/sysinfo"
chmod 755 "$W"/*/bin/*
"$P" build "$W/hello" hello 1.0 "$O" "Prints a greeting" >/dev/null
"$P" build "$W/sysinfo" sysinfo 1.0 "$O" "System summary in the terminal" hello >/dev/null
"$P" index "$O"
