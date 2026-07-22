#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0 OR GPL-2.0-or-later
#
# Build the SPS v5 libcapsimage as a native macOS dylib (or Linux .so) from the official
# spsdeclib_5.1 source. The library is free for non-commercial use only and is NEVER committed;
# this just compiles a local copy for the golden-vector oracle (tools/caps-oracle.sh).
#
# Point CAPSIMG_SRC at the unpacked capsimg_source_linux_macosx (default: ~/Downloads/...).
# Prints the built library path on stdout.
set -euo pipefail

SRC="${CAPSIMG_SRC:-$HOME/Downloads/capsimg_source_linux_macosx}"
[ -d "$SRC/CAPSImg" ] || { echo "capsimg source not found at CAPSIMG_SRC=$SRC" >&2; exit 2; }

case "$(uname -s)" in
    Darwin) lib="$SRC/CAPSImg/libcapsimage.5.dylib" ;;
    *)      lib="$SRC/CAPSImg/libcapsimage.so.5.1" ;;
esac
if [ -f "$lib" ]; then echo "$lib"; exit 0; fi

cd "$SRC/CAPSImg"
[ -f Makefile ] || sh ./configure >/dev/null
# The 2014 Makefile passes a GCC-only flag clang rejects; harmless to strip everywhere.
sed -i.bak 's/-fconserve-space//g' Makefile && rm -f Makefile.bak

if [ "$(uname -s)" = "Darwin" ]; then
    # Build objects via make (the compile rules are fine); the link rule uses GNU-ld options
    # Apple's ld rejects, so make the objects, then link the dylib ourselves.
    make $(sed -n 's/^OBJS *= *//p' Makefile) >/dev/null 2>&1 || make >/dev/null 2>&1 || true
    objs=$(find . ../Codec ../Core -maxdepth 1 -name '*.o')
    [ -n "$objs" ] || { echo "no objects built" >&2; exit 1; }
    # shellcheck disable=SC2086
    g++ -dynamiclib -install_name @rpath/libcapsimage.5.dylib -o "$lib" $objs
else
    make >/dev/null
fi
echo "$lib"
