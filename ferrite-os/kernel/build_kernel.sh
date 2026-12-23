#!/usr/bin/env bash
# Out-of-tree reproducible kernel build -> build/out/vmlinuz
source "$(dirname "$0")/../builder/env.sh"
"$ROOT/kernel/fetch_kernel.sh"
O="$B/kernel"; K="$SRC/linux-$KVER"; C="$ROOT/kernel/configs"; mkdir -p "$O"
export KBUILD_BUILD_USER=ferrite KBUILD_BUILD_HOST=builder KBUILD_BUILD_TIMESTAMP="@$SOURCE_DATE_EPOCH"
export HOSTCFLAGS="-I$HOST/include" HOSTLDFLAGS="-L$HOST/lib" HOSTPKG_CONFIG=false
MK=(make -C "$K" O="$O" ARCH=x86_64 -j"$JOBS" HOSTCFLAGS="$HOSTCFLAGS" HOSTLDFLAGS="$HOSTLDFLAGS" HOSTPKG_CONFIG=false LIBELF_LIBS="-lelf -lz -lzstd")
cat "$C/base.config" "$C/qemu.fragment" ${EXTRA_FRAGMENTS:+$(for f in $EXTRA_FRAGMENTS; do echo "$ROOT/kernel/$f"; done)} > "$O/seed.config"
KCONFIG_ALLCONFIG="$O/seed.config" "${MK[@]}" allnoconfig >/dev/null
# Fail loudly if Kconfig silently dropped anything we asked for.
missing=0
while IFS= read -r l; do
  case "$l" in CONFIG_*=n) grep -q "^${l%=n}=" "$O/.config" && { echo "unwanted: $l"; missing=1; } ;;
    CONFIG_*) grep -qxF "$l" "$O/.config" || { echo "dropped by Kconfig: $l"; missing=1; } ;; esac
done < "$O/seed.config"
[ "$missing" = 0 ] || [ "${ALLOW_DROPPED:-0}" = 1 ] || die "config not honoured"
[ "${CONFIG_ONLY:-0}" = 1 ] && exit 0
say "building bzImage ($JOBS jobs)"
"${MK[@]}" bzImage
cp "$O/arch/x86/boot/bzImage" "$OUT/vmlinuz"
cp "$O/.config" "$OUT/kernel.config"
say "vmlinuz $(du -h "$OUT/vmlinuz" | cut -f1)"
