# ipf-flux

[![CI](https://github.com/mlund/ipf-flux/actions/workflows/ci.yml/badge.svg)](https://github.com/mlund/ipf-flux/actions/workflows/ci.yml)

`ipf-flux` is a native, safe Rust decoder for CAPS (Classic Amiga Preservation Society) / SPS
(Software Preservation Society) `.ipf` (Interchangeable Preservation Format) floppy images.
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
- Validates CAPS record structure and CRC (Cyclic Redundancy Check)-32 checksums.
- Reads `INFO`, `IMGE`, and `DATA` records.
- Handles standard timing types 2–9, including variable-density and circular timing regions.
- Handles gap types 0–3, including asymmetric slack patterns and index-aligned write splices.
- Decodes track data into:
  - packed MSB-first cell bytes,
  - track length in bits,
  - write-splice / overlap position,
  - per-byte cell timing,
  - weak-cell spans.
- Distinguishes unformatted tracks from missing tracks.
- Classifies tracks as:
  - unformatted,
  - decoded,
  - unsupported-timing,
  - unsupported-gap,
  - malformed.
- `forbid(unsafe_code)` enabled

## Usage

```rust
use ipf_flux::Image;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let image = Image::open("disk.ipf")?;
    let info = image.info();
    if let Some(track) = image.decode_track(info.min_cyl, info.min_head)? {
        println!("{} cells", track.len_bits());
    }
    Ok(())
}
```

With `default-features = false`, use the same API with in-memory data via
`Image::from_bytes(&bytes)` instead of `Image::open`.


## Verification

The decoder is checked in two complementary ways against a 5,569-image IPF corpus:

- [`tools/scan-ipf-archives.sh`](tools/scan-ipf-archives.sh) generated the tracked
  [`tools/ipf-database.csv`](tools/ipf-database.csv). All 5,569 images decode without errors.
- [`tools/checksum-sweep.sh`](tools/checksum-sweep.sh) compares each decoded disk with the real
  `libcapsimage`. Its whole-disk fingerprint covers geometry, track length, write splice, per-byte
  cell timing, and weak-masked magnetic cells. Per-track golden tests separately compare weak
  span metadata.
- All 5,569 whole-disk fingerprints match exactly, including CAPS's byte-granular timing data,
  write-splice placement, gap decoding, and weak-masked magnetic cells. Every locally available
  golden fixture also matches its weak spans exactly.

The libcapsimage comparison is a local clean-room verification step; copyrighted IPF images and
oracle output are not tracked.

## Unit tests

`cargo test` runs the crate's in-module unit tests. They cover the low-level pieces:

- CRC-32 validation,
- MFM/raw cell encoding,
- track-size and gap handling,
- record parsing and corruption checks,
- track inspection and decode paths.

The current suite includes unit tests plus a compiling public-API doctest.

## Current limitations

This crate is intentionally narrower than the full CAPS/SPS feature set.

- Only the IPF container path is implemented.
- KryoFlux stream support is not yet implemented.
- No multi-revolution track data support.
- No sector/revolution metadata API.
- Only the record and track formats currently exercised by the decoder are handled.
- Compatibility is verified for every format construct present in the corpus; unobserved CAPS
  constructs may still require additional implementation.

## Notes

- The crate is licensed `BSD-3-Clause`.
- The public API is documented in the source.
