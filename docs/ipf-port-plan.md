<!--
SPDX-License-Identifier: MPL-2.0 OR GPL-2.0-or-later
-->
# Pure-Rust IPF (+ KryoFlux) decoder for drawbridge

Status: **planning**. Adds native `.ipf` (and KryoFlux stream) reading so the IPF
write-to-disk path needs no proprietary `libcapsimage.so`. Fits the existing single crate
as a feature-gated module set — **not** a new workspace crate.

## Context

The C++ original (`ArduinoFloppyReader/lib/ADFWriter.cpp`) `dlopen`s `libcapsimage.so.5`
(the closed SPS/KryoFlux library) in `writeIPF` to turn a `.ipf` into flux written to a
real Amiga disk. To keep this Rust port self-contained, cross-platform, and blob-free, we
implement a native decoder. Scope is defined by what that one consumer actually uses — a
thin slice of the CAPS v5 API — plus KryoFlux stream input.

**License fit.** This crate is `MPL-2.0 OR GPL-2.0-or-later`. Compatible references we may
use: **MAME `ipf_dsk.cpp`** (BSD-3-Clause) as the clean-room IPF format spec, and
**fluxfox** (MIT) as reusable code/prior art. **Excluded:** capsimg / simonowen/capsimage —
both are the *same* non-commercial SPS/KryoFlux-licensed source; do **not** read or port
`CapsImage.cpp` / `CapsFormatMFM.cpp` / `CapsLoader.cpp`. Mirror only the public `CapsAPI.h`
interface contract (struct fields, flag/enum meanings), which is fair-use interface data.

## Methodology references (read before coding)

- TDD skill (red-green, vertical slices, test at seams):
  https://raw.githubusercontent.com/mattpocock/skills/refs/heads/main/skills/engineering/tdd/SKILL.md
- Designing deep modules (narrow interface, deep implementation, earn every seam):
  https://deepwiki.com/mattpocock/skills/4.1.4-designing-deep-modules
- Rust API Guidelines: https://rust-lang.github.io/api-guidelines/

## Existing frameworks & prior art (evaluate before building)

**Reusable (permissive) Rust:**
- **fluxfox** — MIT, pure-Rust floppy-image library; parses IPF (behind `amiga`/`atarist`
  features), KryoFlux `.raw` streams, and MFM bitstreams; exposes `DiskImage`/`ImageBuilder`
  with `bitstream`/`flux` modules.
  https://github.com/dbalsom/fluxfox · https://docs.rs/fluxfox · https://lib.rs/crates/fluxfox
  **Caveat:** PC/emulator-oriented; its docs say custom copy-protected Amiga track formats
  are "not attempted to be detected or decoded," and it *rejects* non-conformant IPFs — yet
  reproducing protection cells (weak / variable-density / splice) is the entire point of the
  write path. MIT ⇒ we may depend on it **or** port pieces of it into this MPL/GPL crate.

**Format references (read/learn — not dependencies):**
- MAME `ipf_dsk.cpp` — BSD-3, the clean-room IPF spec we follow:
  https://github.com/mamedev/mame/blob/master/src/lib/formats/ipf_dsk.cpp
- greaseweazle (keirf) — KryoFlux/flux format reference:
  https://github.com/keirf/greaseweazle ·
  https://github.com/keirf/greaseweazle/wiki/Supported-Image-Types
- FluxEngine — flux decoding reference: https://github.com/davidgiven/fluxengine

**Utility crates:** `thiserror`, `log` (already deps) · `bitvec`
https://crates.io/crates/bitvec (packed cell buffers) · `binrw`
https://crates.io/crates/binrw (declarative big-endian record parsing; alt `nom`
https://crates.io/crates/nom). Add the IPF-only ones under `feature = "ipf"`.

**Build-vs-reuse decision (P0 spike):** if fluxfox can yield, for a *copy-protected* Amiga
`.ipf`, the exact `{bit-cell trackbuf, overlap/splice, per-byte density, weak spans}` the
write path needs, wrap it behind our `Track` type and skip the hand-written decoder. If it
drops protection detail (likely), build the IPF decoder per this plan and reuse fluxfox's
MIT flux/KryoFlux code for the stream path.

## Feature set actually required (the answer to "what do I need?")

From `ADFWriter.cpp:2648-2810` + `capsapi/CapsPlug.cpp` + `CapsAPI.h`, the only CAPS usage:

| CAPS call used | Rust equivalent | Notes |
|---|---|---|
| `CAPSInit` / `CAPSExit` | (implicit) | no-ops in the C lib; drop |
| `CAPSAddImage` / `CAPSRemImage` | `Image` value + `Drop` | no global handle registry |
| `CAPSLockImage(id, path)` | `Image::open(path)` | open + sniff format |
| `CAPSLoadImage(id, flags)` | folded into `open` / lazy | parse chunks → descriptors |
| `CAPSGetImageInfo` | `Image::info() -> ImageInfo` | **only** min/max cyl+head consumed |
| `CAPSLockTrack(&T2, cyl, head, flags)` | `Image::lock_track(cyl,head) -> Option<Track>` | core decode |
| `CAPSGetInfo(cgiitWeak, i)` | `Track::weak` field | weak-bit spans |
| `CAPSUnlockTrack` / `UnlockImage` | `Drop` / cache eviction | RAII |

Never called by the consumer (so not built): `CAPSGetVersionInfo`, `CAPSGetPlatformName`,
`LockImageMemory` (we still offer `from_bytes`), `UnlockAllTracks`, and the whole FDC/Form
API. **Non-goals:** CT Raw, Draft, WD177x emulator, `FormatDataToMFM`, multi-revolution
`trackdata[]`, sector/revolution info, a C-ABI `.so`, KryoFlux write.

**Flags the consumer always passes** (`DENVAR|UPDATEFD|TYPE|OVLBIT|TRKBIT`) fix the output
shape: bit-granular `len_bits`/`overlap_bits`, MSB-first packed `cells`, per-byte `timing`,
computed `weak`. No flag plumbing in the public API — this shape is always produced.

## Integration into the existing crate (single crate, feature-gated)

drawbridge is one crate (`edition = "2024"`, `rust-version = "1.85"`). Add IPF as modules
that **reuse existing code**, gated by a new `ipf` feature:

```toml
# Cargo.toml
[features]
ipf = ["dep:bitvec", "dep:binrw"]   # native IPF + KryoFlux reading
[dependencies]
bitvec = { version = "1", optional = true }
binrw  = { version = "0.14", optional = true }
```

```
src/
  lib.rs         // add `#[cfg(feature="ipf")] pub mod ipf; pub mod kryoflux;`
  reader.rs      // EXTEND: add BE variable-width rb()/get_u32be helpers (or reuse)
  format.rs      // EXTEND: sniff CAPS-record signature -> Ipf; KryoFlux magic -> KfStream
  error.rs       // EXTEND: add IpfError (imge* -> idiomatic variants)
  codec.rs       // REUSE: MFM encode/decode primitives if applicable
  pll.rs         // REUSE: flux -> cells for the KryoFlux path
  writer.rs      // the ADFWriter facade: wire writeIPF here (see below)
  ipf/
    mod.rs       // pub Image, Track, ImageInfo, WeakRegion
    chunk.rs     // 12B record header {id,tsize,crc}; scan_all_tags; INFO/IMGE/DATA parse
    crc.rs       // reflected CRC-32 (0xEDB88320, init/final 0xFFFFFFFF): record + payload
    block.rs     // DATA payload: 32B block descriptors + data/gap stream elements
    mfm.rs       // track_write_raw/_mfm/_weak; `context` threading; splice mark
    timing.rs    // per-IMGE-type (2..9) density tables -> CAPS per-byte density
    track.rs     // generate_track: assemble cells, size check, rotate to index, weak scan
  kryoflux/
    mod.rs
    stream.rs    // KryoFlux STREAM (.raw) OOB/flux block parser -> flux deltas
    cue.rs       // .cue multi-file assembly
    decode.rs    // flux -> cells via src/pll.rs -> same Track
tests/           // golden vectors, round-trip, differential (vs real .so when sourced)
testdata/        // fetch.sh downloads sample .ipf + KryoFlux; NOT vendored/committed
```

## Public API (idiomatic, what `writer.rs` calls)

```rust
pub struct Image { /* parsed descriptors + track cache */ }

pub struct ImageInfo { pub min_cyl: u32, pub max_cyl: u32, pub min_head: u32, pub max_head: u32 }

pub struct Track {
    pub cells: Vec<u8>,       // packed bits, MSB-first; len_bits authoritative
    pub len_bits: u32,        // OVLBIT/TRKBIT: everything in bits
    pub overlap_bits: i32,    // write-splice position
    pub timing: Vec<u16>,     // per-byte density (1000 = nominal); empty => uniform
    pub weak: Vec<WeakRegion>,
}

pub struct WeakRegion { pub start_bit: u32, pub size_bits: u32 }

impl Image {
    pub fn open(path: impl AsRef<Path>) -> Result<Image, IpfError>;
    pub fn from_bytes(buf: &[u8]) -> Result<Image, IpfError>;         // = LockImageMemory
    pub fn info(&self) -> ImageInfo;
    pub fn lock_track(&mut self, cyl: u32, head: u32)
        -> Result<Option<Track>, IpfError>;                          // None = unformatted
}
```

`IpfError` (`thiserror`, `#[non_exhaustive]`) mirrors meaningful `imge*` cases — `Generic`,
`OutOfRange`, `Short`, `TrackHeader/Stream/Data`, `DensityHeader/Stream/Data`,
`Incompatible`, `BadBlockType/Size`, `BadDataStart` — so `!= imgeOk` decisions match the
reference. Fold into existing `src/error.rs`.

### Facade wiring (`src/writer.rs`)

Port `writeIPF`: iterate `info().min..=max` cyl/head; `lock_track`; for each of `len_bits`
bits read `cells` MSB-first at `(i + overlap_bits).rem_euclid(len_bits)`, density from
`timing[bit/8]` (default 1000); apply the C weak-bit edge fixups
(`ADFWriter.cpp:2755-2774`); then the existing `DensityToNS` → flux logic (unchanged — that
is consumer code, not CAPS).

## IPF decode pipeline (clean-room from MAME `ipf_dsk.cpp`)

All fields big-endian; `rb()` = big-endian variable-width (0-7 bytes).

1. **Container** — must start with the canonical `CAPS` record
   (`43 41 50 53 00 00 00 0C 1C D5 73 BA`). Record = 12B header `{id, tsize, crc}`;
   validate `crc32r(record with CRC bytes +8..11 zeroed) == crc`. Dispatch 4CC: `INFO`(96B),
   `IMGE`(80B), `DATA`(28B header + payload); unknown ⇒ fail.
2. **INFO** — enforce `type==1`; capture encoder (1=CAPS/2=SPS), min/max cyl+head, platforms.
3. **IMGE** — track descriptor: `cylinder, head, type(2..9 timing scheme), sigtype,
   size_cells, index_cells (splice), datasize/gapsize cells, block_count, weak_bits`; slot key +64.
4. **DATA** — `data_size(bytes), data_size_bits, crc`; payload = header+28; verify payload
   CRC-32; slot key +24. Pair IMGE↔DATA by slot.
5. **Block/stream expansion** (`block.rs`) — payload starts with `block_count` × 32B
   descriptors `{data_cells@0, gap_cells@4 (<8⇒0), gap_off@8, gap_type@20, pattern@24,
   data_off@28}`. Data elements: lead `val`, `param = rb(val>>5)`, `val&0x1f`: 0=end,
   1=raw(8·param cells), 2/3=MFM(16·param cells), 5=weak(16·param cells, **no bytes**). Gap
   elements: 0=end, 1=size(param·2), 2=pattern(param bits); gap dispatch by `gap_type` 0..3
   with splice-window guard `16 ≤ ipos < gap_cells-16`.
6. **Cell writers** (`mfm.rs`) — `track_write_raw` (1 bit→1 cell), `track_write_mfm` (MFM
   clock rule: even cell `=(prev||bit)?0:1`, odd cell `=bit`), `track_write_weak`. Thread
   `context` (previous data bit) **across elements and blocks**; weak resets it.
7. **Assemble** (`track.rs`) — recompute `size_cells` from descriptors, allocate, generate
   each block, assert `pos==size_cells`, `mark_track_splice` (flip 3 cells), apply timings,
   rotate by `size_cells-index_cells` (index→0), scan weak runs into `weak[]`, pack cells→bits.
8. **Timing** (`timing.rs`) — nominal density; per-IMGE-`type` overrides (tables 2..9, incl.
   type-9 bitmask at `data+32*block_count+12`). **Fidelity note:** MAME emits per-cell *ns*
   (2000 nominal); the CAPS API the consumer reads uses per-byte *density* (1000 nominal,
   indexed `bit/8`). We emit the **CAPS density representation** (the consumer's contract),
   using MAME only for *which* blocks get scaled; exact values pinned by differential testing.

## KryoFlux stream support (`src/kryoflux/`)

Parse KryoFlux STREAM `.raw` (flux/OOB blocks → flux deltas), assemble multi-file sets via
`.cue`, then flux→cells through the existing `src/pll.rs`, producing the **same `Track`**.
Reuses existing codec/PLL so the facade stays format-agnostic. Build after IPF is solid.

## Methodology — TDD + deep modules (applied here)

**TDD loop.** Red before green; one vertical slice per cycle; test *behavior* at the public
boundary, never private fns; expected values from an **independent oracle** (real `.so`
golden vectors, hand-computed CRC vectors, or the format spec) — never recomputed the way
the code computes them; refactor is review-time, not part of the loop. Test seams:
`Image::open`/`from_bytes`, `Image::info`, `Image::lock_track` (+ `Track` fields), and pure
helpers `crc::crc32r`, `reader::rb`. Do **not** assert on internal descriptor structs.

**Deep modules.** `ipf` is one deep module: a ~4-method interface hiding chunk-parse →
block-expand → MFM → timing → weak-scan. (1) *accept dependencies* — core takes `&[u8]`;
only `open` touches the filesystem, as a thin shell over `from_bytes`; (2) *return results,
no side effects* — the pipeline is pure `bytes -> Track`; (3) *no seam without variation* —
IPF vs KryoFlux are two real adapters behind the shared `Track`, so the `format` seam is
earned; CRC/reader stay internal, not public traits; (4) *deletion test* — each submodule
must remove real complexity from `track.rs`, else fold it in. `Track` stays a plain data
struct (leverage for `writer.rs`), not a trait zoo.

## Idiomatic Rust naming & conventions

- Rust API Guidelines casing (`snake_case` fns/fields/modules, `UpperCamelCase` types,
  `SCREAMING_SNAKE_CASE` consts). Drop C `CAPS`/`imge`/`ciit` prefixes: `Image`, `Track`,
  `WeakRegion`, `IpfError::OutOfRange`, `Platform::Amiga` (not `ciipAmiga`).
- Errors via `thiserror`; `Result<T, IpfError>`; `Option`/`None` for legitimate absence
  (unformatted track), not an error. No `getLastError()` side channels.
- Constructors `open`/`from_bytes`; accessor `info()`; no `get_` prefix. Units in names
  (`len_bits`, `overlap_bits`, `start_bit`, `size_bits`).
- Borrow in the hot path (`&[u8]`, iterators); `#![forbid(unsafe_code)]` (pure decoder, no
  FFI). Derive `Debug`/`Clone` on public data; `#[non_exhaustive]` on public enums.
- `///` docs on public items; `#![warn(missing_docs)]`; CI runs
  `cargo clippy -- -D warnings` and `cargo fmt --check`.

## Verification (oracle is set up — see `tools/caps-oracle.sh`)

**Oracle status (done — real SPS lib v5, native).** The `spsdeclib_5.1` source
(`~/Downloads/capsimg_source_linux_macosx`) builds to a **native arm64 `libcapsimage.5.dylib`**
(`tools/build-capsimg.sh`: 2014 autotools; strip GCC-only `-fconserve-space`, and on macOS link
the objects into a dylib ourselves since the Makefile's link rule uses GNU-ld options Apple's
`ld` rejects). `tools/caps_dump.c` links it and dumps, per `(cyl,head)`,
`{tracklen_bits, overlap_bits, startbit, wseed, weakcnt, timebuf, trackbuf, weak[]}` as JSON;
`tools/caps-oracle.sh FILE.ipf [cyl]` builds+caches+runs it. **No Docker/emulation** — a full
84-cyl disk dumps in ~0.2 s.

**This is v5, matching the C++ consumer's assumptions.** `CapsTrackInfoT2` + lock flags
`INDEX|DENVAR|DENAUTO|DENNOISE|UPDATEFD|TYPE|OVLBIT|TRKBIT` (0x1B1D): `OVLBIT`/`TRKBIT` report
`overlap`/`tracklen` **in bits** (the `overlap_bits`/`len_bits` targets); `weakcnt` + per-area
`CAPSGetInfo(cgiitWeak, i)` give weak spans; `timebuf` is per-byte density, **1000 = nominal**
(density flags required or it's empty). Verified: cyl 0 → `tracklen_bits=100448` (= 12556 B×8),
`overlap_bits=98096`, `weakcnt=0`. (A v2.0 i686 lib + its Ghidra decompile
`ipfdevlib_linux/disasm/caps_i686_decompiled.c` remain as a secondary, source-aligned reference
for error codes / CRC init / date decode.)

**Fixtures on hand:** three copy-protected `Alien Breed (1991)(Team 17)[0998]/*.ipf` (84-cyl:
1 CAPS + 1 INFO + 168 IMGE + 168 DATA, all CRCs valid; cyl 80–83 unformatted). Gitignored
(`*.ipf`, `/testdata`) — never vendored. Full golden set: `testdata/golden/GameDisk1.jsonl`.

1. ~~**Source fixtures (do first).**~~ Done, as above. (A v5 `.so` and more images would broaden
   coverage but are not needed to start.)
2. **Golden vectors.** Tiny harness links the real `.so`, dumps `(cyl,head) → {cells,
   len_bits, overlap, timing, weak}` to JSON; Rust asserts bit-exact equality. Primary oracle.
3. **Differential sweep.** Whole `.ipf` corpus through both real lib and Rust; diff every
   track bit-for-bit and every weak span. Pins the timing/density representation.
4. **Round-trip identity (no oracle).** Encode a known bit pattern → IPF, decode with Rust,
   assert recovered cells match — catches parser/MFM bugs without the `.so`.
5. **End-to-end.** `SimulatedDevice` (virtual disk): `.ipf → lock_track → flux → sim`; check
   flux matches the real-lib path on the same image.

## Phasing (TDD vertical slices)

- **P0** — spike: evaluate fluxfox on a copy-protected Amiga `.ipf` (can it return bit-cell
  trackbuf + splice/overlap + per-byte density + weak spans?); decide reuse vs build. Then
  add the `ipf` feature, extend `reader.rs`/`format.rs`/`error.rs`, add `ipf/crc.rs`
  (CRC vector tests). Source fixtures.
- **P1** — chunk parser (`ipf/chunk.rs`) + `ImageInfo`; assert min/max cyl/head vs real lib.
- **P2** — block/stream + MFM + assembly: first bit-exact `cells` on a simple formatted
  Amiga track (golden-vector driven).
- **P3** — timing + weak bits: `timing` + `weak` bit-exact; full differential sweep green.
- **P4** — `writer.rs` `writeIPF` port + end-to-end flux test; wire `feature = "ipf"`.
- **P5** — KryoFlux stream/cue via `src/pll.rs` (or reuse fluxfox MIT code) behind `Track`.

## Critical files

- New: `src/ipf/**`, `src/kryoflux/**`, `testdata/fetch.sh`, `tests/ipf_*.rs`.
- Modify: `Cargo.toml` (`ipf` feature + `bitvec`/`binrw`); `src/lib.rs` (module decls);
  extend `src/reader.rs`, `src/format.rs`, `src/error.rs`; wire `src/writer.rs` writeIPF.
- Reference only (read, don't copy): MAME `ipf_dsk.cpp` (BSD); `capsapi/CapsAPI.h` (ABI
  contract); the Ghidra `caps_i686_decompiled.c` (behavior oracle: error codes, date decode,
  CRC init, reported version). **Do not** read/port SPS capsimg `.cpp`.

## Verification checklist

- `cargo test --features ipf` green: CRC vectors, round-trip identity, golden vectors.
- Differential sweep over the `.ipf` corpus: 100% bit-exact `cells`/`timing`/`weak` vs
  `libcapsimage.so.5`.
- End-to-end: flux for a real `.ipf` matches the real-lib path.
- `cargo clippy --features ipf -- -D warnings` and `cargo fmt --check` clean;
  `#![forbid(unsafe_code)]`, `#![warn(missing_docs)]` honored; no `CAPS`/`imge` prefixes.
- Tests assert only at public seams against an independent oracle (TDD compliance).
- No SPS-licensed source in the tree; `.so`/copyrighted images fetched, not committed.
