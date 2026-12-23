#!/usr/bin/env bash
# Installed-system image: GPT with BIOS boot partition, ESP, and an ext4 state partition holding atomic deployments.
source "$(dirname "$0")/env.sh"; cd "$ROOT"
O="${1:-$OUT/$OS_ID-$OS_VERSION-x86_64.img}"; SIZE_MB="${STATE_MB:-1500}"; L="$SRC/limine"; C="$B/limine-disk.conf"
ID="$OS_VERSION-$(sha256sum "$OUT/root.squashfs" | cut -c1-8)"
python3 - "$C" "$OS_NAME" "${EXTRA_CMDLINE:-}" <<'P'
import sys; o, n, x = sys.argv[1:]; s = open("rootfs-overlay/boot/limine.conf").read()
s = s.replace("@PREVIOUS@", "\n/@NAME@ (previous deployment)\n    protocol: linux\n    path: boot():/boot/vmlinuz\n    module_path: boot():/boot/initrd.img\n    cmdline: @ROOT@ deployment=previous quiet loglevel=3 @EXTRA@\n")
open(o, "w").write(s.replace("@NAME@", n).replace("@ROOT@", "root=LABEL=OS_STATE").replace("@EXTRA@", x))
P
S="$B/state"; rm -rf "$S"; mkdir -p "$S/deployments/$ID"; cp --reflink=auto "$OUT/root.squashfs" "$S/deployments/$ID/"; ln -s "$ID" "$S/deployments/current"
rm -f "$B/state.ext4"; truncate -s "${SIZE_MB}M" "$B/state.ext4"
printf "[defaults]\n\tblocksize = 4096\n\tinode_size = 256\n\tinode_ratio = 16384\n[fs_types]\n\text4 = {\n\t\tfeatures = has_journal,extent\n\t}\n" > "$B/mke2fs.conf"
MKE2FS_CONFIG="$B/mke2fs.conf" mke2fs -q -t ext4 -L OS_STATE -O 64bit,metadata_csum,extent,has_journal,dir_index,filetype,sparse_super,large_file,huge_file,flex_bg,extra_isize -E root_owner=0:0 -d "$S" "$B/state.ext4"
# mke2fs copies the builder's uid; everything on this partition must belong to root.
for p in /deployments "/deployments/$ID" "/deployments/$ID/root.squashfs" /deployments/current; do printf 'set_inode_field "%s" uid 0\nset_inode_field "%s" gid 0\n' "$p" "$p"; done | debugfs -w -f - "$B/state.ext4" >/dev/null 2>&1
e2fsck -fn "$B/state.ext4" >/dev/null 2>&1 || die "state filesystem failed fsck"
python3 builder/image.py fat "$B/esp.img" 64 EFI/BOOT/BOOTX64.EFI="$L/BOOTX64.EFI" EFI/BOOT/BOOTIA32.EFI="$L/BOOTIA32.EFI" boot/vmlinuz="$OUT/vmlinuz" boot/initrd.img="$OUT/initrd.img" boot/limine/limine.conf="$C" boot/limine/limine-bios.sys="$L/limine-bios.sys"
python3 builder/image.py gpt "$O" biosboot,21686148-6449-6E6F-744E-656564454649,1 ESP,C12A7328-F81F-11D2-BA4B-00A0C93EC93B,"$B/esp.img" state,0FC63DAF-8483-4772-8E79-3D69D8477DE4,"$B/state.ext4"
limine bios-install "$O" 1 2>&1 | tail -1
say "$(du -h "$O" | cut -f1) used of $(du -h --apparent-size "$O" | cut -f1): $O (deployment $ID)"
