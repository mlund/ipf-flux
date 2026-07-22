<!-- SPDX-License-Identifier: BSD-3-Clause -->
# Per-byte density (`timebuf`) vs. libcapsimage — investigation

## TL;DR

A corpus-wide cross-check (`tools/checksum-sweep.sh`) fingerprints every decoded disk
with both `ipf-flux` and the real `libcapsimage` and compares. The result:

- **Magnetic cells are bit-exact across the whole corpus** (5569 disks). Every mismatch
  is *timing-only* — track length, write-splice/overlap, weak spans and cell data all agree.
- The **only** divergence is the per-byte **density** array (`timing()` / CAPS `timebuf`):
  on ~10–15 % of disks, exactly one variable-density track differs by **1–3 bytes**, always
  at a **density-region boundary**.
- The difference is **not** in the decoded data. It is how libcapsimage **quantizes a
  per-cell density to one value per byte** at a byte that straddles a boundary.

**MAME does not define this rule** — MAME keeps density strictly per *cell* and never reduces
it to per byte (see below). The per-byte `timebuf` is a libcapsimage-only output format, and
its byte-quantization rule lives only in the (proprietary, non-BSD) capsimg source. We therefore
**do not** reproduce it exactly, because porting from capsimg would break the BSD/clean-room
provenance this crate relies on (see `NOTICE`).

**Consequence:** the corpus checksum should verify *cells* (bit-exact, provable from MAME), and
treat the per-byte density boundary as a documented, physically-negligible parity gap.

## Background: where density comes from

An IPF variable-density track (`IMGE` timing types 3–9) records some blocks slightly faster or
slower than nominal. `NOMINAL_NS = 2000` ns per cell pair; CAPS reports **density = ns / 2**, so
`1000` is nominal. The densities seen in practice:

| ns   | density | meaning              |
|------|---------|----------------------|
| 1890 | 945     | fast region          |
| 1990 | 995     | fast region          |
| 2000 | 1000    | **nominal**          |
| 2090 | 1045    | slow region          |

`src/timing.rs::per_cell_ns` builds a **per-cell** ns array (a faithful port of MAME's
`generate_timings`), overlaying each timing type's fast/slow spans onto a nominal baseline.
`src/timing.rs::per_byte_density` then reduces that to **one density per byte** (`ns / 2`), which is
the granularity of the CAPS `timebuf` the write path consumes. **This reduction is the entire
problem** — a byte spanning a density boundary contains cells of two densities, and libcapsimage
picks one in a way we cannot derive.

## What MAME does

MAME (`src/lib/formats/ipf_dsk.cpp`, BSD-3-Clause) stores timing **per cell** and never aggregates:

```cpp
void timing_set(std::vector<uint32_t> &track, uint32_t start, uint32_t end, uint32_t time)
{
    for(uint32_t i=start; i != end; i++)
        track[i] = (track[i] & floppy_image::MG_MASK) | time;   // one time per cell
}
```

`generate_timings` calls `timing_set` over cell ranges, and `generate_track_from_levels` writes the
track with that per-cell timing intact. There is **no byte reduction anywhere in MAME**. So MAME
cannot tell us the per-byte rule — it doesn't have one. Our `per_cell_ns` matches MAME exactly; only
the `per_byte_density` step is an `ipf-flux` invention to match libcapsimage's `timebuf` format.

## Evidence: no rule fits the byte's own cells

For each boundary byte below, the row shows the eight per-cell ns values our (correct, MAME-matching)
`per_cell_ns` produces, and the single density libcapsimage reports for that byte in `timebuf`.

| Disk (track c0h1) | byte  | per-cell ns (our decode)                     | libcapsimage picks |
|-------------------|-------|----------------------------------------------|--------------------|
| Xenon2            | 4522  | `2000 2000 2000 1890 1890 1890 1890 1890`     | **1890** (945)     |
| 3D Pool           | 6785  | `1990 1990 2090 2090 2090 2090 2090 2090`     | **1990** (995)     |
| 3D Pool           | 7912  | `2090 2000 2000 2000 2000 2000 2000 2000`     | **2090** (1045)    |
| APB               | 5673  | `1890 1890 1890 1990 1990 1990 1990 1990`     | **1990** (995)     |
| Advanced Ski      | 5666  | `1890 1890 1890 1890 1990 1990 1990 1990`     | **1990** (995)     |
| Advanced Ski      | 6790  | `1990 1990 1990 2090 2090 2090 2090 2090`     | **2090** (1045)    |
| Advanced Ski      | 7917  | `2090 2090 2000 2000 2000 2000 2000 2000`     | **2000** (1000)    |

Candidate rules and why each fails:

- **Majority cell** (the original `per_byte_density`): fails 3D Pool 6785 (majority 2090, want 1990)
  and 3D Pool 7912 (majority 2000, want 2090).
- **First cell**: fails Xenon2 4522 (first 2000, want 1890).
- **First *non-nominal* cell**: fits Xenon2 + both 3D Pool bytes and *passes all 13 golden disks*, but
  fails APB 5673 (first non-nominal 1890, want 1990) and Advanced Ski 7917 (first non-nominal 2090,
  want 2000).

The decisive contradiction — **same transition, opposite winner**:

| Disk         | byte cells                | libcapsimage picks |
|--------------|---------------------------|--------------------|
| 3D Pool 6785 | `1990×2  2090×6`          | **1990** (the *old* region) |
| Advanced Ski 6790 | `1990×3  2090×5`     | **2090** (the *new* region) |

Both are a `1990 → 2090` boundary at a similar in-byte offset, yet libcapsimage assigns the straddling
byte to opposite regions. The choice depends on something **not present in that byte's cells** — i.e.
libcapsimage's internal byte-granular density bookkeeping. Cells are bit-exact in every case, so our
block layout (`data_pos`/`gap_pos`, hence the true boundary positions) is correct; only the byte
quantization differs.

## Conclusion

- The per-byte density boundary rule is **libcapsimage-internal** and not derivable from black-box
  samples. It is **not** in MAME (no byte reduction) and we will **not** read the capsimg source
  (licensing / provenance).
- It is physically negligible: 1–3 bytes per affected track, ±5 % write pre-compensation over one
  byte, well within write tolerance. The decoded **cells** — what actually gets written to a floppy —
  are bit-exact.

**Recommendation:** exclude `timing()` from the corpus checksum so the cross-check is a clean,
all-green, bit-exact **cell** oracle over the whole corpus, and keep `timebuf` verified bit-exact on
the 13 golden fixtures (where our reduction happens to match). Optionally adopt the *first non-nominal*
reduction — it is strictly closer to libcapsimage than the majority rule and keeps all 13 golden disks
bit-exact — as a best effort, without gating the corpus check on it.

## Reproducing the results

Prerequisites: a local build of libcapsimage. Point `CAPSIMG_SRC` at the unpacked
`capsimg_source_linux_macosx`; it defaults to the repo-local `testdata/capsimg_source` (git-ignored,
never committed). See `tools/caps-oracle.sh` / `tools/build-capsimg.sh`.

```sh
export CAPSIMG_SRC=$PWD/testdata/capsimg_source
cargo build --release --example ipf-info
```

### 1. Confirm a whole-disk mismatch

Both fingerprints hash geometry + splice + density + weak-masked cells (identical byte layout on both
sides; see `ipf-info --checksum` and `caps_dump --checksum`). A difference means *some* track differs.

```sh
FLUX=$(target/release/examples/ipf-info --checksum 3DPool.ipf)
CAPS=$(tools/caps-oracle.sh --checksum 3DPool.ipf)
echo "$FLUX vs $CAPS"     # differs before the density work; equal after excluding timing
```

### 2. Localise it to timing (cells bit-exact)

Dump libcapsimage's per-track golden vectors, then compare field by field:

```sh
tools/caps-oracle.sh 3DPool.ipf > 3DPool.jsonl      # per-track JSON: tracklen, overlap, trackbuf, timebuf, weak
```

Decode each track with `ipf_flux::Image::decode_track` and compare `len_bits`, `overlap_bits`,
`cells()` (mask the golden `weak` spans on both sides), `weak()`, and `timing()` against the JSON.
Across the corpus, only `timing()` ever differs, and only at a couple of bytes.

### 3. Inspect the boundary byte's per-cell densities

Temporarily instrument the reduction to print any byte whose cells are not uniform, then decode the
offending track (usually `c0h1`):

```rust
// src/timing.rs, inside per_byte_density's .map(|byte| { ... })
if std::env::var("DBG").is_ok() && byte.iter().any(|&v| v != byte[0]) {
    eprintln!("byte {idx}: {byte:?}");
}
```

```sh
DBG=1 cargo run --example ... 2>&1 | grep '^byte'
```

Cross-referencing the printed cells with `timebuf` in the golden `.jsonl` at the same byte index gives
the evidence table above.

## Affected files

All are variable-density disks from the SPS/IPF collection (Amiga). The archive tag `[NNNN]` is the
SPS release number. Each mismatch is a **single track** (`c0h1` in every case observed), **timing-only**,
1–3 bytes. `.ipf` images are copyrighted and never committed; fetch from the SPS archive.

| Disk (archive tag)                                             | Status with *first non-nominal* rule |
|---------------------------------------------------------------|--------------------------------------|
| 3D Pool `[0621]`                                              | fixed                                |
| Altered Beast `[0819]` (Disk A, Disk B)                       | fixed                                |
| Advanced Fruit Machine Simulator `[0622]`                     | fixed                                |
| Alien Breed – Special Edition 92 `[0615]` (Boot, Disk 2)      | fixed                                |
| 'Nam 1965–1975 `[0249]` (Disk 1, Disk 2)                      | still differs                        |
| APB – All Points Bulletin `[1240]`                            | still differs                        |
| Alien 3 `[0261]` (Disk 1, Disk 2)                             | still differs                        |
| Advanced Ski Simulator `[0094]`                               | still differs                        |

A partial sweep flagged ~20 such disks in the first 191 archives (~10–15 %); every one is timing-only.

### Fixtures kept for regression

Two disks that exercise the *decoded-cell* edge cases this crate does reproduce (unrelated to the timing
gap) are checked into the oracle sweep (`ORACLE_DISKS` in `src/lib.rs`, images git-ignored):

- **StoneAge `[3033]`** — forward gaps with a reserved run + a separate slack pattern (whole disk).
- **Monster Business `[3032]`** — the same construct on one protection track (`c79h0`).

Both decode bit-exact including their `timebuf`; they are unrelated to the density-boundary quantization
described here but are the reason the gap decoder diverges from MAME (see `NOTICE` / `src/block.rs`).
