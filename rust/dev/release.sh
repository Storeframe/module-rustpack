#!/bin/sh
# Release builds of the two binaries from this source and lock file, in the capped cargo container
# (dev/cargo.sh). Linked against glibc, not musl: musl's allocator is slow under many threads. The
# toolchain image is Debian 12 (glibc 2.36), but the newest glibc symbols the binaries ask for are
# those of 2.34, so they need glibc 2.34 or newer on the host. To check a built binary:
#   objdump -T <binary> | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1
# Writes <out>/rustpack-x86_64 and <out>/rustpack-aarch64, each with a .sha256.
# usage: dev/release.sh <out-dir>
set -eu
[ $# -eq 1 ] || { echo "usage: dev/release.sh <out-dir>" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
out=$1
mkdir -p "$out"
out=$(cd "$out" && pwd)
for pair in x86_64:x86_64-unknown-linux-gnu aarch64:aarch64-unknown-linux-gnu; do
  arch=${pair%%:*}; triple=${pair#*:}
  "$here/cargo.sh" release build --release --locked --target "$triple" >&2
  cache=${RUSTPACK_RS_CACHE:-$HOME/.cache/rustpack-rs}
  cp "$cache/target-release/$triple/release/rustpack" "$out/rustpack-$arch"
  (cd "$out" && sha256sum "rustpack-$arch" > "rustpack-$arch.sha256")
done
