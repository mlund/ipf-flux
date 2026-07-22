#!/usr/bin/env bash
# SPDX-License-Identifier: BSD-3-Clause
#
# Scan a folder of zipped Amiga IPF images and record each disk's format to a CSV, flagging the
# rare/undecodable tracks (variable-density timing, out-of-range gap types, malformed) the decoder
# can't yet reproduce — the ones worth keeping as test samples.
#
# Each archive is unpacked to a temp dir ONE AT A TIME and deleted right after scanning, so the
# scan never needs more than one disk's worth of extra space. Original .zip files are never
# touched. Uses the crate's `ipf-info` example (offline; no drive or libcapsimage needed).
#
# Usage:  tools/scan-ipf-archives.sh [SOURCE_DIR]
#   SOURCE_DIR defaults to ~/syncthing/amiga; the CSV is written to <SOURCE_DIR>/ipf-format.csv.

set -euo pipefail

SRC="${1:-$HOME/syncthing/amiga}"
CSV="$SRC/ipf-format.csv"
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${IPF_INFO_BIN:-$REPO/target/release/examples/ipf-info}"

[ -d "$SRC" ] || { echo "source dir not found: $SRC" >&2; exit 1; }

# Build the example once if it isn't already present.
if [ ! -x "$BIN" ]; then
    echo "building ipf-info (release)…" >&2
    ( cd "$REPO" && cargo build --release --example ipf-info )
fi

# CSV-quote a field: wrap in quotes, double any embedded quotes.
csv() { printf '"%s"' "${1//\"/\"\"}"; }

# Header: our archive column + the example's own columns.
{ printf 'archive,'; "$BIN" --header; } > "$CSV"

total=$(find "$SRC" -type f -iname '*.zip' | wc -l | tr -d ' ')
n=0 rows=0
tmp=""
cleanup() { [ -n "$tmp" ] && rm -rf "$tmp"; }
trap cleanup EXIT INT TERM

while IFS= read -r zip; do
    n=$((n + 1))
    printf '\r[%d/%d] %-60.60s' "$n" "$total" "$(basename "$zip")" >&2

    tmp="$(mktemp -d)"
    # Extract only IPF entries; a no-match or corrupt archive is fine.
    unzip -o -qq -d "$tmp" "$zip" '*.ipf' '*.IPF' >/dev/null 2>&1 || true

    while IFS= read -r ipf; do
        [ -n "$ipf" ] || continue
        # Run from the file's dir so the example's `file` column is just the basename.
        row="$(cd "$(dirname "$ipf")" && "$BIN" --no-header "$(basename "$ipf")")"
        printf '%s,%s\n' "$(csv "$(basename "$zip")")" "$row" >> "$CSV"
        rows=$((rows + 1))
    done < <(find "$tmp" -type f -iname '*.ipf' | sort)

    rm -rf "$tmp"; tmp=""
done < <(find "$SRC" -type f -iname '*.zip' | sort)

# variable_density, gap_type, malformed are CSV columns 6-8 (space-separated, never quoted).
rare=$(awk -F, 'NR>1 && ($6 != "" || $7 != "" || $8 != "")' "$CSV" | wc -l | tr -d ' ')

printf '\n' >&2
echo "scanned $n archive(s) → $rows IPF row(s), $rare with rare/undecodable tracks" >&2
echo "wrote $CSV" >&2
