#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0 OR GPL-2.0-or-later
#
# Oracle for the Rust IPF decoder: runs the real SPS libcapsimage (v5). Used only for local test
# verification — the library and .ipf images are never committed. Two modes, passed through to the
# compiled harness:
#
#   tools/caps-oracle.sh FILE.ipf [only_cyl]  > golden.jsonl   per-track JSON (golden vectors)
#   tools/caps-oracle.sh --checksum FILE.ipf                   one 64-bit disk fingerprint
#
# Builds a native dylib (macOS) / .so (Linux) from the spsdeclib_5.1 source on first use. Point
# CAPSIMG_SRC at the unpacked source; it defaults to the repo-local testdata/capsimg_source (kept
# out of git), then ~/Downloads/capsimg_source_linux_macosx.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC="${CAPSIMG_SRC:-}"
if [ -z "$SRC" ]; then
    if [ -d "$here/../testdata/capsimg_source" ]; then
        SRC="$here/../testdata/capsimg_source"
    else
        SRC="$HOME/Downloads/capsimg_source_linux_macosx"
    fi
fi

[ $# -ge 1 ] || { echo "usage: $0 [--checksum] FILE.ipf [only_cyl]" >&2; exit 2; }

lib="$(CAPSIMG_SRC="$SRC" "$here/build-capsimg.sh")"      # builds on first run, caches after
libdir="$(dirname "$lib")"
bin="$here/.caps_dump.$(uname -m)"                        # cached compiled harness

# Recompile the harness if the source is newer than the cached binary.
if [ ! -x "$bin" ] || [ "$here/caps_dump.c" -nt "$bin" ]; then
    cc -O2 "$here/caps_dump.c" -I"$SRC/LibIPF" -I"$SRC/Core" -I"$SRC/Codec" \
       "$lib" -Wl,-rpath,"$libdir" -o "$bin"
fi

exec "$bin" "$@"
