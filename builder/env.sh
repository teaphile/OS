# Sourced by every build script. Everything lives under $ROOT/build; the host is never touched.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
B="$ROOT/build"; DL="$B/dl"; SRC="$B/src"; HOST="$B/host"; OUT="$B/out"; JOBS="${JOBS:-$(nproc)}"
OS_ID="$(sed -n 's/^ID=//p' "$ROOT/rootfs-overlay/etc/os-release")"
OS_NAME="$(sed -n 's/^NAME="\(.*\)"/\1/p' "$ROOT/rootfs-overlay/etc/os-release")"
OS_VERSION="$(sed -n 's/^VERSION_ID=//p' "$ROOT/rootfs-overlay/etc/os-release")"
MUSL=x86_64-unknown-linux-musl
KVER=6.18.70
mkdir -p "$DL" "$SRC" "$HOST/bin" "$OUT"
export PATH="$HOST/bin:$B/rust/bin:$B/pytools/bin:$PATH"
export PYTHONPATH="$B/pytools${PYTHONPATH:+:$PYTHONPATH}"
export M4="$HOST/bin/m4"
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-1766448000}"
say(){ printf '\033[1;35m==>\033[0m %s\n' "$*"; }
die(){ printf '\033[1;31mERROR:\033[0m %s\n' "$*" >&2; exit 1; }
