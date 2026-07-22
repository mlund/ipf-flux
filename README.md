# ipf-flux

`ipf-flux` is a native Rust decoder for CAPS/SPS `.ipf` floppy images.
It parses the container, validates record CRCs, and decodes individual tracks into magnetic
cell data without relying on `libcapsimage`.

Its track-decoding logic is a clean-room Rust port informed by MAME's `ipf_dsk.cpp` format
model.

The crate is designed as a small, deep API:

- `Image` parses an image and exposes its declared disk geometry.
- `Image::decode_track()` returns one decoded track at a time.
- `Image::inspect()` classifies all present tracks without failing the whole image on rare or
  unsupported formats.

## Features

- Pure Rust IPF parsing and decoding.
- `no_std`-friendly core; the default `std` feature adds filesystem loading and I/O errors.
- Validates CAPS record structure and CRC-32 checksums.
- Reads `INFO`, `IMGE`, and `DATA` records.
- Decodes track data into:
  - packed MSB-first cell bytes,
  - track length in bits,
  - write-splice / overlap position,
  - per-byte timing density,
  - weak-cell spans.
- Distinguishes unformatted tracks from missing tracks.
- Classifies tracks as:
  - unformatted,
  - decoded,
  - variable-density,
  - unsupported-gap,
  - malformed.

## Current limitations

This crate is intentionally narrower than the full CAPS/SPS feature set.

- Only the IPF container path is implemented.
- KryoFlux stream support is not implemented.
- No C-ABI wrapper or `libcapsimage` compatibility layer is provided.
- No track-writing, formatting, or emulator/FDC API is included.
- No multi-revolution track data support.
- No sector/revolution metadata API.
- Only the record and track formats currently exercised by the decoder are handled.
- Variable-density and gap handling are partial rather than a full CAPS implementation.

## Usage

```rust
use ipf_flux::Image;

let image = Image::open("disk.ipf")?;
let info = image.info();
let track = image.decode_track(info.min_cyl, info.min_head)?;
```

With `default-features = false`, construct images from memory:

```rust
let image = Image::from_bytes(&bytes)?;
```

## Repository layout

- `src/` — decoder implementation.
- `testdata/` — local fixtures only; intentionally not tracked in git.
- `docs/` — legacy planning notes; slated for removal.

## Notes

- The crate is licensed `BSD-3-Clause`.
- The public API is documented in the source.
