#!/usr/bin/env bash
# Assembles the FHS root, packs it as squashfs, and builds the initramfs. Rootless: ownership is set inside squashfs.
source "$(dirname "$0")/env.sh"; cd "$ROOT"
R="target/$MUSL/release"; T="$B/rootfs"; rm -rf "$T"
mkdir -p "$T"/{usr/{bin,lib/os,lib64,share/X11},etc/os/services,home/user,root,var/{lib/pkg/store,cache,tmp},proc,sys,dev,run,tmp,mnt,boot,opt}
cp -r rootfs-overlay/usr rootfs-overlay/etc "$T/"
for l in bin:usr/bin sbin:usr/bin lib:usr/lib lib64:usr/lib64 usr/sbin:bin; do ln -s "${l#*:}" "$T/${l%%:*}"; done
for b in os-init hwctl netd theme-engine compositor shell; do cp "$R/$b" "$T/usr/lib/os/"; done
for b in terminal settings-app pkg osctl hwprobe sudo; do cp "$R/$b" "$T/usr/bin/"; done
cp "$R/recovery-shell" "$T/usr/bin/rsh"; ln -s ../lib/os/os-init "$T/usr/bin/init"
for a in sh $("$R/recovery-shell" -c help | sed -n 's/^Tools: *//p'); do ln -sf rsh "$T/usr/bin/$a"; done
cp -r "$HOST/xkb" "$T/usr/share/X11/xkb"; rm -rf "$T/usr/share/X11/xkb/geometry"
# glibc compatibility runtime (Debian trixie) so ordinary dynamically linked programs run. The OS itself never uses it.
L="$B/trixie/usr/lib/x86_64-linux-gnu"; D="$T/usr/lib/x86_64-linux-gnu"; mkdir -p "$D"
for f in ld-linux-x86-64.so.2 libc.so.6 libm.so.6 libdl.so.2 libpthread.so.0 librt.so.1 libresolv.so.2 libnss_files.so.2 libnss_dns.so.2 libgcc_s.so.1 libstdc++.so.6; do [ -e "$L/$f" ] && cp -L "$L/$f" "$D/"; done
ln -s ../lib/x86_64-linux-gnu/ld-linux-x86-64.so.2 "$T/usr/lib64/ld-linux-x86-64.so.2"
# What the installer writes to a disk: its boot menu, plus static mke2fs and limine.
cp "$HOST/static/mke2fs" "$HOST/static/limine" "$T/usr/lib/os/"; mkdir -p "$T/usr/share/os"
python3 - "$T/usr/share/os/limine-disk.conf" "$OS_NAME" <<'P'
import sys; o, n = sys.argv[1:]; s = open("rootfs-overlay/boot/limine.conf").read()
s = s.replace("@PREVIOUS@", "\n/@NAME@ (previous deployment)\n    protocol: linux\n    path: boot():/boot/vmlinuz\n    module_path: boot():/boot/initrd.img\n    cmdline: @ROOT@ deployment=previous quiet loglevel=3 @EXTRA@\n")
open(o, "w").write(s.replace("@NAME@", n).replace("@ROOT@", "root=LABEL=@LABEL@"))
P
echo "VARIANT_ID=${SOURCE_DATE_EPOCH}" >> "$T/etc/os-release"
[ -x builder/make_repo.sh ] && builder/make_repo.sh "$T/usr/share/pkg/repo"
find "$T" -type d -exec chmod 755 {} +; find "$T/etc" -type f -exec chmod 644 {} +
say "squashfs"
rm -f "$OUT/root.squashfs"
mksquashfs "$T" "$OUT/root.squashfs" -comp zstd -Xcompression-level 19 -b 256K -noappend -all-root -pseudo-override -no-progress -quiet \
  -p "home/user m 700 1000 1000" -p "root m 700 0 0" -p "etc/shadow m 600 0 0" -p "var/tmp m 1777 0 0" -p "usr/bin/sudo m 4755 0 0"
say "initramfs"
I="$B/initrd"; rm -rf "$I"; mkdir -p "$I"/{bin,dev,proc,sys,run,new}
cp "$R/initramfs-init" "$I/init"; cp "$R/recovery-shell" "$I/bin/rsh"; cp "$R/hwprobe" "$I/bin/hwprobe"
for a in sh $("$R/recovery-shell" -c help | sed -n 's/^Tools: *//p'); do ln -sf rsh "$I/bin/$a"; done
python3 builder/image.py cpio "$I" "$OUT/initrd.cpio"; zstd -q -19 -f "$OUT/initrd.cpio" -o "$OUT/initrd.img"; rm "$OUT/initrd.cpio"
say "root $(du -h "$OUT/root.squashfs" | cut -f1), initrd $(du -h "$OUT/initrd.img" | cut -f1), kernel $(du -h "$OUT/vmlinuz" | cut -f1)"
