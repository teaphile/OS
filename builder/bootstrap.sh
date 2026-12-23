#!/usr/bin/env bash
# Fetches and builds every host tool from pinned, checksummed upstream sources.
# Needs only: gcc, make, perl, python3+pip, curl, xz, git. No root, no apt, nothing outside build/.
# Reaches only github.com / codeload / api.github.com / npm / PyPI.
source "$(dirname "$0")/env.sh"

sha(){ sha256sum "$1" | cut -d' ' -f1; }
fetch(){ # name url sha256
  local f="$DL/$1"
  [ -f "$f" ] && [ "$(sha "$f")" = "$3" ] && return
  say "fetch $1"; curl -fsSL --retry 3 -o "$f.part" "$2"
  [ "$(sha "$f.part")" = "$3" ] || die "checksum mismatch for $1: got $(sha "$f.part")"
  mv "$f.part" "$f"
}
gh_src(){ # name owner/repo ref sha256
  fetch "$1.tgz" "https://codeload.github.com/$2/tar.gz/$3" "$4"
  [ -d "$SRC/$1" ] || { mkdir -p "$SRC/$1.tmp"; tar xzf "$DL/$1.tgz" -C "$SRC/$1.tmp" --strip-components=1; mv "$SRC/$1.tmp" "$SRC/$1"; }
}

say "1/6 Rust toolchain (official 1.88.0 components, repackaged on npm)"
npm_rust(){ fetch "$1.tgz" "https://registry.npmjs.org/@rustbin/$1/-/$1-$2.tgz" "$3"; }
while read -r n v h d; do
  npm_rust "$n" "$v" "$h"
  [ -f "$B/rust/.ok-$n" ] || { mkdir -p "$B/rust"; tar xzf "$DL/$n.tgz" -C "$B/rust" --strip-components=2 "package/$d"; touch "$B/rust/.ok-$n"; }
done < "$ROOT/builder/pins/rust.txt"
chmod +x "$B"/rust/bin/* "$B"/rust/lib/rustlib/*/bin/* "$B"/rust/lib/rustlib/*/bin/gcc-ld/* 2>/dev/null || true
# Independent cross-check: these hashes come from an unrelated project's manifest of a rustup install.
( cd "$B/rust" && sha256sum -c --quiet "$ROOT/builder/pins/rust-crosscheck.sha256" ) || die "toolchain cross-check failed"

say "2/6 Python-packaged host tools"
[ -f "$B/pytools/.ok" ] || { pip install -q --target "$B/pytools" -r "$ROOT/builder/pins/requirements.txt" $(pip install --help | grep -q break-system && echo --break-system-packages); touch "$B/pytools/.ok"; }
cat > "$HOST/bin/muslcc" <<S
#!/bin/sh
exec python3 -m ziglang cc -target x86_64-linux-musl "\$@"
S
cat > "$HOST/bin/muslar" <<S
#!/bin/sh
exec python3 -m ziglang ar "\$@"
S
for t in flex bison meson ninja cmake; do [ -e "$B/pytools/bin/$t" ] || [ -e "$HOST/bin/$t" ] || printf '#!/bin/sh\nexec python3 -m %s "$@"\n' "$t" > "$HOST/bin/$t"; done
printf '#!/bin/sh\nexec python3 -m mesonbuild.mesonmain "$@"\n' > "$HOST/bin/meson"
chmod +x "$HOST"/bin/*

say "3/6 C host tools"
while read -r n r ref h; do gh_src "$n" "$r" "$ref" "$h"; done < "$ROOT/builder/pins/sources.txt"
# GNU m4 (flex/bison need it). Two gnulib fixes for glibc >= 2.28/2.34; timestamps touched so autotools never re-run.
[ -x "$HOST/bin/m4" ] || ( cd "$SRC/m4" && sed -i 's/_IO_ftrylockfile/_IO_EOF_SEEN/' lib/*.c && sed -i 's/SIGSTKSZ < 16384/0/' lib/c-stack.c \
  && touch aclocal.m4 && sleep 1 && touch configure && find . -name Makefile.in -exec touch {} + && ./configure -q --disable-dependency-tracking >/dev/null 2>&1 && make -j"$JOBS" AUTOMAKE=: AUTOCONF=: AUTOHEADER=: ACLOCAL=: MAKEINFO=: CPPFLAGS=-D_IO_IN_BACKUP=0x100 >/dev/null 2>&1 && cp src/m4 "$HOST/bin/" )
[ -x "$HOST/bin/bc" ] || ( cd "$SRC/bc" && ./configure.sh -O2 -E -H -N -P >/dev/null && make -j"$JOBS" >/dev/null && cp -L bin/bc "$HOST/bin/" )
[ -f "$HOST/lib/libz.a" ] || ( cd "$SRC/zlib" && ./configure --static --prefix="$HOST" >/dev/null && make -j"$JOBS" install >/dev/null )
[ -f "$HOST/lib/libzstd.a" ] || ( cd "$SRC/zstd" && make -j"$JOBS" -C lib libzstd.a >/dev/null && make -j"$JOBS" -C programs zstd >/dev/null 2>&1 && cp lib/libzstd.a "$HOST/lib/" && cp lib/zstd.h lib/zdict.h lib/zstd_errors.h "$HOST/include/" && cp programs/zstd "$HOST/bin/" )
[ -f "$HOST/lib/libelf.a" ] || ( cd "$SRC/libelf" && make -j"$JOBS" CC="gcc -I$HOST/include" libelf.a >/dev/null && cp libelf.a "$HOST/lib/" && cp -r include/. "$HOST/include/" )
[ -x "$HOST/bin/mksquashfs" ] || ( cd "$SRC/squashfs-tools/squashfs-tools" && make -j"$JOBS" GZIP_SUPPORT=1 ZSTD_SUPPORT=1 XATTR_SUPPORT=0 EXTRA_CFLAGS="-I$HOST/include" EXTRA_LDFLAGS="-L$HOST/lib" >/dev/null 2>&1 && cp mksquashfs unsquashfs "$HOST/bin/" )
[ -x "$HOST/bin/mke2fs" ] || ( cd "$SRC/e2fsprogs" && mkdir -p b && cd b && ../configure --disable-nls --disable-fuse2fs --without-libarchive -q >/dev/null 2>&1 && make -j"$JOBS" libs >/dev/null 2>&1 && make -j"$JOBS" -C misc mke2fs >/dev/null 2>&1 && make -C e2fsck e2fsck >/dev/null 2>&1; make -C debugfs debugfs >/dev/null 2>&1; cp misc/mke2fs e2fsck/e2fsck debugfs/debugfs "$HOST/bin/" )
# The same two tools, static, for the installer inside the image.
mkdir -p "$HOST/static"
[ -x "$HOST/static/mke2fs" ] || ( cd "$SRC/e2fsprogs" && rm -rf bs && mkdir bs && cd bs && CC=muslcc AR=muslar RANLIB="muslar s" CFLAGS="-Os -march=x86_64" LDFLAGS=-static ../configure --disable-nls --disable-fuse2fs --without-libarchive --disable-tls -q >configure.log 2>&1 && make -j"$JOBS" libs >make.log 2>&1 && make -j"$JOBS" -C misc mke2fs >>make.log 2>&1 && strip -o "$HOST/static/mke2fs" misc/mke2fs ) || die "static mke2fs"
[ -x "$HOST/static/limine" ] || muslcc -Os -march=x86_64 -static -s -o "$HOST/static/limine" "$SRC/limine/limine.c" || die "static limine"
[ -x "$HOST/bin/limine" ] || gcc -O2 -o "$HOST/bin/limine" "$SRC/limine/limine.c"

say "4/6 Static musl libxkbcommon + keyboard data"
[ -f "$HOST/musl/lib/libxkbcommon.a" ] || ( cd "$SRC/libxkbcommon" && rm -rf b && CC="$HOST/bin/muslcc" AR="$HOST/bin/muslar" meson setup b --buildtype=release --default-library=static \
   -Denable-x11=false -Denable-wayland=false -Denable-docs=false -Denable-xkbregistry=false -Denable-tools=false -Denable-bash-completion=false \
   -Dxkb-config-root=/usr/share/X11/xkb -Dx-locale-root=/usr/share/X11/locale -Dxkb-config-extra-path=/etc/xkb >/dev/null && ninja -C b libxkbcommon.a && mkdir -p "$HOST/musl/lib" && cp b/libxkbcommon.a "$HOST/musl/lib/" )
[ -d "$HOST/xkb/rules" ] || ( cd "$SRC/xkeyboard-config" && rm -rf b && meson setup b --prefix="$B/xkbinst" -Dxkb-base=share/X11/xkb -Dcompat-rules=true -Dnls=false >/dev/null 2>&1 || meson setup b --prefix="$B/xkbinst" >/dev/null; ninja -C b install >/dev/null 2>&1; D="$(dirname "$(find "$B/xkbinst" -name evdev -path '*rules*' | head -1)")/.."; cp -rL "$D" "$HOST/xkb" )

say "5/6 QEMU 11.0.2 (SLSA-attested build) + Debian trixie loader"
fetch qemu.tgz https://registry.npmjs.org/qemu-portable-linux-x64/-/qemu-portable-linux-x64-0.2.1.tgz "$(cat "$ROOT/builder/pins/qemu.sha256")"
[ -d "$B/qemu" ] || { mkdir -p "$B/qemu"; tar xzf "$DL/qemu.tgz" -C "$B/qemu" --strip-components=1; }
if [ ! -d "$B/trixie/usr" ]; then
  curl -fsSL -H 'Accept: application/vnd.github.raw' ${GH_TOKEN:+-H "Authorization: Bearer $GH_TOKEN"} -o "$DL/trixie.tgz" https://api.github.com/repos/debuerreotype/docker-debian-artifacts/git/blobs/92888f2f4c5fa5d334b8b34835218ad840122a64
  [ "$(git hash-object "$DL/trixie.tgz")" = 92888f2f4c5fa5d334b8b34835218ad840122a64 ] || die "trixie blob hash"
  mkdir -p "$B/trixie"; tar xzf "$DL/trixie.tgz" -C "$B/trixie" --exclude='./dev/*' --exclude='dev/*'
fi
cat > "$HOST/bin/qemu" <<S
#!/bin/sh
L="$B/trixie/usr/lib/x86_64-linux-gnu"
exec "\$L/ld-linux-x86-64.so.2" --library-path "$B/qemu/lib:\$L" "$B/qemu/bin/qemu-system-x86_64" -L "$B/qemu/share/qemu" "\$@"
S
chmod +x "$HOST/bin/qemu"; qemu --version | head -1

say "6/6 Vendored crates"
"$ROOT/builder/vendor_crates.sh"
say "bootstrap complete"
