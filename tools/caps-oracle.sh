#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0 OR GPL-2.0-or-later
#
# Golden-vector oracle for the Rust IPF decoder: runs the real SPS libcapsimage (v5) and dumps
# each track's decoded cells/timing/overlap/weak spans as JSON lines. Used only for local test
# verification — the library and .ipf images are never committed.
#
#   tools/caps-oracle.sh FILE.ipf [only_cyl]  > golden.jsonl
#
# Builds a native dylib (macOS) / .so (Linux) from the spsdeclib_5.1 source on first use.
# Point CAPSIMG_SRC at the unpacked source (default: ~/Downloads/capsimg_source_linux_macosx).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC="${CAPSIMG_SRC:-$HOME/Downloads/capsimg_source_linux_macosx}"

[ $# -ge 1 ] || { echo "usage: $0 FILE.ipf [only_cyl]" >&2; exit 2; }
ipf="$1"; only_cyl="${2:-}"
[ -f "$ipf" ] || { echo "no such file: $ipf" >&2; exit 2; }

lib="$(CAPSIMG_SRC="$SRC" "$here/build-capsimg.sh")"      # builds on first run, caches after
libdir="$(dirname "$lib")"
bin="$here/.caps_dump.$(uname -m)"                        # cached compiled harness

# Recompile the harness if the source is newer than the cached binary.
if [ ! -x "$bin" ] || [ "$here/caps_dump.c" -nt "$bin" ]; then
    cc "$here/caps_dump.c" -I"$SRC/LibIPF" -I"$SRC/Core" -I"$SRC/Codec" \
       "$lib" -Wl,-rpath,"$libdir" -o "$bin"
fi

if [ -n "$only_cyl" ]; then exec "$bin" "$ipf" "$only_cyl"; else exec "$bin" "$ipf"; fi
