#!/usr/bin/env bash
# SPDX-License-Identifier: BSD-3-Clause
#
# Corpus-wide oracle cross-check: for every zipped IPF under SOURCE_DIR, fingerprint the disk with
# BOTH our decoder (`ipf-info --checksum`) and the real libcapsimage (`caps-oracle.sh --checksum`),
# and record both plus a match flag to a CSV. Any `match=MISMATCH` row is a disk our decoder gets
# wrong — turning the whole collection into an oracle test, not just the golden fixtures.
#
# Unlike the offline `scan-ipf-archives.sh`, this REQUIRES the proprietary libcapsimage (built from
# CAPSIMG_SRC; see caps-oracle.sh). It is a local verification tool; nothing here is committed.
#
# Usage:  tools/checksum-sweep.sh [SOURCE_DIR]
#   SOURCE_DIR defaults to ~/syncthing/amiga; the CSV is written to <SOURCE_DIR>/ipf-checksums.csv,
#   or to CHECKSUM_CSV when set.

set -euo pipefail

SRC="${1:-$HOME/syncthing/amiga}"
CSV="${CHECKSUM_CSV:-$SRC/ipf-checksums.csv}"
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FLUX="${IPF_INFO_BIN:-$REPO/target/release/examples/ipf-info}"
CAPS="$REPO/tools/caps-oracle.sh"

[ -d "$SRC" ] || { echo "source dir not found: $SRC" >&2; exit 1; }

# Build our decoder once; build the libcapsimage harness once (a dummy call triggers it).
[ -x "$FLUX" ] || ( cd "$REPO" && cargo build --release --example ipf-info )
"$CAPS" --checksum /dev/null >/dev/null 2>&1 || true # warm the build (a bogus file is fine)

# CSV-quote a field: wrap in quotes, double any embedded quotes.
csv() { printf '"%s"' "${1//\"/\"\"}"; }

printf 'archive,file,ipf_flux,caps,match\n' > "$CSV"

total=$(find "$SRC" -type f -iname '*.zip' | wc -l | tr -d ' ')
n=0 rows=0 mism=0
tmp=""
cleanup() { [ -n "$tmp" ] && rm -rf "$tmp"; }
trap cleanup EXIT INT TERM

while IFS= read -r zip; do
    n=$((n + 1))
    printf '\r[%d/%d] mism=%d %-48.48s' "$n" "$total" "$mism" "$(basename "$zip")" >&2

    tmp="$(mktemp -d)"
    unzip -o -qq -d "$tmp" "$zip" '*.ipf' '*.IPF' >/dev/null 2>&1 || true

    while IFS= read -r ipf; do
        [ -n "$ipf" ] || continue
        flux="$("$FLUX" --checksum "$ipf" 2>/dev/null || echo error)"
        caps="$("$CAPS" --checksum "$ipf" 2>/dev/null || echo error)"
        if [ "$flux" = "$caps" ] && [ "$flux" != error ]; then
            match=ok
        else
            match=MISMATCH
            mism=$((mism + 1))
        fi
        printf '%s,%s,%s,%s,%s\n' \
            "$(csv "$(basename "$zip")")" "$(csv "$(basename "$ipf")")" \
            "$flux" "$caps" "$match" >> "$CSV"
        rows=$((rows + 1))
    done < <(find "$tmp" -type f -iname '*.ipf' | sort)

    rm -rf "$tmp"; tmp=""
done < <(find "$SRC" -type f -iname '*.zip' | sort)

printf '\n' >&2
echo "checked $n archive(s) → $rows IPF fingerprint(s), $mism mismatch(es) vs libcapsimage" >&2
echo "wrote $CSV" >&2
[ "$mism" -eq 0 ] || echo "  → inspect: awk -F, 'NR==1||\$5==\"MISMATCH\"' \"$CSV\"" >&2
