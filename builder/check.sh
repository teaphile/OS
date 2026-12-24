#!/usr/bin/env bash
# Host checks that need no virtual machine: script and Python syntax, unit tests, and clippy.
# Needs builder/bootstrap.sh to have run once (it provides the pinned toolchain and vendored crates).
source "$(dirname "$0")/env.sh"; cd "$ROOT"
[ -x "$B/rust/bin/cargo" ] || die "run builder/bootstrap.sh first"
export PATH="$B/rust/bin:$PATH"

say "1/4 shell syntax"
for f in builder/*.sh kernel/*.sh tests/*.sh; do bash -n "$f" || die "syntax error in $f"; done

say "2/4 Python syntax"
for f in builder/*.py tests/*.py tests/lib/*.py; do
  python3 -c 'import ast, sys; ast.parse(open(sys.argv[1], encoding="utf-8").read(), sys.argv[1])' "$f" || die "syntax error in $f"
done

say "3/4 unit tests"
cargo test --workspace --offline

# Bug-finding lints fail the check. Style lints (about 60 today, mostly from the compact code style) are
# printed by `cargo clippy` but not enforced yet; see docs/KNOWN_ISSUES.md.
say "4/4 clippy (correctness lints)"
cargo clippy --workspace --all-targets --offline -- -D clippy::correctness

say "all host checks passed"
