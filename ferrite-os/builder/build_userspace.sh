#!/usr/bin/env bash
# Release build of every crate, static musl, baseline x86-64.
source "$(dirname "$0")/env.sh"; cd "$ROOT"
[ -f .cargo/config.toml ] || "$ROOT/builder/vendor_crates.sh"
cargo build --release --workspace
R="target/$MUSL/release"
say "ABI check: static, no interpreter, no target-cpu"
! grep -Eq "^[^#]*target-cpu" .cargo/config.toml || die "target-cpu must not be set for release artifacts"
for b in initramfs-init os-init recovery-shell hwctl hwprobe netd theme-engine compositor shell terminal settings-app pkg osctl sudo; do
  [ -x "$R/$b" ] || die "missing binary $b"
  python3 - "$R/$b" <<'P' || die "$b is not a static executable"
import sys, struct
d = open(sys.argv[1], 'rb').read(); off, = struct.unpack_from('<Q', d, 32); n, = struct.unpack_from('<H', d, 56)
sys.exit(any(struct.unpack_from('<I', d, off + 56 * i)[0] == 3 for i in range(n)))
P
done
say "binaries: $(du -ch $(for b in compositor shell terminal settings-app os-init hwctl netd theme-engine pkg osctl recovery-shell; do echo "$R/$b"; done) | tail -1 | cut -f1)"
