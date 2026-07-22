#!/usr/bin/env bash
# SPDX-License-Identifier: BSD-3-Clause
#
# Scan a folder of zipped Amiga IPF images and record each disk's format to a CSV, flagging the
# unsupported timing types, out-of-range gap types, or malformed tracks — the cases worth keeping
# as test samples. Standard variable-density timing types 3–9 decode normally.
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

# Count disks with an unsupported or malformed track. A proper CSV parse is required — archive and file
# names contain commas, so a naive `awk -F,` miscounts (the quoted fields shift the columns).
flagged=$(python3 - "$CSV" <<'PY' 2>/dev/null || echo '?'
import csv, sys
rows = csv.DictReader(open(sys.argv[1], newline=""))
print(sum(1 for r in rows if r["unsupported_timing"] or r["gap_type"] or r["malformed"]))
PY
)

printf '\n' >&2
echo "scanned $n archive(s) → $rows IPF row(s), $flagged with unsupported/malformed tracks" >&2
echo "wrote $CSV" >&2
