#!/usr/bin/env bash
# Hybrid BIOS+UEFI live image; the same file works as a CD and dd'ed to USB. EXTRA_CMDLINE is appended to every entry.
source "$(dirname "$0")/env.sh"; cd "$ROOT"
O="${1:-$OUT/$OS_ID-$OS_VERSION-x86_64.iso}"; L="$SRC/limine"; C="$B/limine-iso.conf"
sed -e "s|@NAME@|$OS_NAME|; s|@ROOT@|root=LABEL=OS_LIVE|; s|@EXTRA@|${EXTRA_CMDLINE:-}|; /@PREVIOUS@/d" rootfs-overlay/boot/limine.conf > "$C"
rm -f "$O"
python3 builder/image.py iso "$O" OS_LIVE boot/vmlinuz="$OUT/vmlinuz" boot/initrd.img="$OUT/initrd.img" boot/limine/limine.conf="$C" boot/limine/limine-bios.sys="$L/limine-bios.sys" \
  boot/limine/limine-bios-cd.bin="$L/limine-bios-cd.bin" boot/limine/limine-uefi-cd.bin="$L/limine-uefi-cd.bin" EFI/BOOT/BOOTX64.EFI="$L/BOOTX64.EFI" EFI/BOOT/BOOTIA32.EFI="$L/BOOTIA32.EFI" live/root.squashfs="$OUT/root.squashfs"
limine bios-install "$O" 2>&1 | tail -1
( cd "$(dirname "$O")" && sha256sum "$(basename "$O")" > "$(basename "$O").sha256" )
say "$(du -h "$O" | cut -f1) $O"
