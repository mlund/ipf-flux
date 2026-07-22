// SPDX-License-Identifier: BSD-3-Clause
#![cfg_attr(not(feature = "std"), no_std)]
#![warn(missing_docs)]
#![forbid(unsafe_code)]
//! Native IPF (SPS/CAPS) image decoding — a blob-free replacement for `libcapsimage`, letting
//! the write path turn a `.ipf` into flux without the proprietary library.
//!
//! The module is one deep interface: [`Image`] parses the container and, track by track, yields
//! decoded cells. Callers and tests cross only that seam; the CRC, record walk, block expansion,
//! and MFM decode stay internal. Verified against the real `libcapsimage` via
//! `tools/caps-oracle.sh`.
//!
//! ```no_run
//! use ipf_flux::Image;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let image = Image::open("disk.ipf")?;
//! let info = image.info();
//! if let Some(track) = image.decode_track(info.min_cyl, info.min_head)? {
//!     println!("{} cells", track.len_bits());
//! }
//! # Ok(())
//! # }
//! ```

mod block;
mod chunk;
mod crc;
mod mfm;
mod timing;
mod track;

extern crate alloc;

#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
#[cfg(feature = "std")]
use std::path::Path;
use thiserror::Error;

/// The disk geometry declared by an IPF image's `INFO` record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    /// Lowest cylinder number present.
    pub min_cyl: u32,
    /// Highest cylinder number present.
    pub max_cyl: u32,
    /// Lowest head number present.
    pub min_head: u32,
    /// Highest head number present.
    pub max_head: u32,
}

/// Why an IPF image could not be parsed or decoded. The enum is non-exhaustive so callers remain
/// compatible with additional validation errors in future releases.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum IpfError {
    /// The data does not begin with the canonical `CAPS` record.
    #[error("not an IPF image (missing CAPS signature)")]
    BadSignature,
    /// A record's declared length runs past the end of the data.
    #[error("IPF data truncated or record length out of range")]
    Truncated,
    /// A record body is shorter than the fields it must contain.
    #[error("IPF record body too short")]
    Short,
    /// A record header or DATA payload failed its CRC-32 check.
    #[error("IPF CRC mismatch")]
    BadCrc,
    /// A record with an unrecognized four-character tag was encountered.
    #[error("unexpected IPF record {0:?}")]
    UnknownRecord([u8; 4]),
    /// The container has no `INFO` record, so geometry is unknown.
    #[error("IPF has no INFO record")]
    MissingInfo,
    /// A track's data/gap stream is malformed or does not fill its block.
    #[error("malformed IPF track stream")]
    MalformedStream,
    /// A timing type outside the standard range 2–9 (carrying the offending type).
    #[error("unsupported IPF timing type {0}")]
    UnsupportedTimingType(u32),
    /// A gap type outside the standard range 0–3 (carrying the offending type).
    #[error("unsupported IPF gap type {0}")]
    UnsupportedGapType(u32),
    /// An I/O error reading the image file. Only present with the `std` feature.
    #[cfg(feature = "std")]
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A span of weak (unformatted, non-deterministic) cells within a track, in cell coordinates.
/// The bits inside are not reproducible — each read of the physical disk yields different data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeakRegion {
    /// First weak cell.
    pub start_bit: u32,
    /// Number of weak cells.
    pub size_bits: u32,
}

/// One decoded track: cells, write-splice position, per-byte timing, and weak spans.
///
/// Cells are packed MSB-first in CAPS `trackbuf` order. Variable-density tracks are index-rotated
/// into the same order reported by CAPS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    len_bits: u32,
    overlap_bits: u32,
    cells: Vec<u8>,
    timing: Vec<u16>,
    weak: Vec<WeakRegion>,
}

impl Track {
    /// The track length in bit-cells.
    #[must_use]
    pub const fn len_bits(&self) -> u32 {
        self.len_bits
    }

    /// The write-splice (overlap) position, in cells — where the track's write wrapped.
    #[must_use]
    pub const fn overlap_bits(&self) -> u32 {
        self.overlap_bits
    }

    /// The decoded cells packed MSB-first, `⌈len_bits / 8⌉` bytes. Bits inside [`weak`](Self::weak)
    /// spans are not meaningful (the physical data is non-deterministic).
    #[must_use]
    pub fn cells(&self) -> &[u8] {
        &self.cells
    }

    /// [`cells`](Self::cells) with every [`weak`](Self::weak) span zeroed — deterministic and
    /// reproducible, unlike the raw bits which vary on every read of the physical disk.
    #[must_use]
    pub fn cells_masked(&self) -> Vec<u8> {
        let mut cells = self.cells.clone();
        for w in &self.weak {
            for bit in w.start_bit..w.start_bit + w.size_bits {
                let i = bit as usize;
                cells[i >> 3] &= !(0x80 >> (i & 7));
            }
        }
        cells
    }

    /// Per-byte cell timing, one entry per cell byte (`1000` = nominal). Values are proportional
    /// to cell duration, so higher values mean longer/slower cells.
    #[must_use]
    pub fn timing(&self) -> &[u16] {
        &self.timing
    }

    /// The track's weak (non-deterministic) cell spans, if any.
    #[must_use]
    pub fn weak(&self) -> &[WeakRegion] {
        &self.weak
    }
}

/// The decode status of one track, from [`Image::inspect`].
///
/// Standard timing types 2–9 and gap types 0–3 produce [`Decoded`](Self::Decoded); unsupported
/// values and malformed streams are reported without aborting the rest of the image survey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackClass {
    /// The track carries no cells (a blank/unformatted track).
    Unformatted,
    /// A track that decodes cleanly — any of the standard timing types 2–9 (uniform or
    /// variable density) with gap types 0–3.
    Decoded {
        /// Number of weak-bit spans.
        weak_regions: usize,
        /// Whether the track records a write-splice/overlap position.
        has_splice: bool,
    },
    /// A timing type outside the handled range (the standard types 2–9 all decode).
    UnsupportedTiming(u32),
    /// A gap type outside the handled range (the standard types 0–3 all decode).
    UnsupportedGap(u32),
    /// The track's stream is malformed (or fails to fill its declared length).
    Malformed,
}

/// The classification of one present track, from [`Image::inspect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackReport {
    /// Cylinder number.
    pub cylinder: u32,
    /// Head number.
    pub head: u32,
    /// How the track is encoded / whether it decodes.
    pub class: TrackClass,
}

/// A parsed IPF disk image.
pub struct Image {
    info: ImageInfo,
    tracks: Vec<chunk::TrackDesc>,
    bytes: Vec<u8>,
}

impl core::fmt::Debug for Image {
    /// Reports [`info`](Self::info) and track count; elides the raw file bytes, which can run to
    /// megabytes.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Image")
            .field("info", &self.info)
            .field("tracks", &self.tracks.len())
            .finish_non_exhaustive()
    }
}

impl Image {
    /// Parse an IPF image from its raw bytes, validating every record CRC.
    ///
    /// # Errors
    ///
    /// Returns an error if the data isn't a valid IPF container: a bad signature, a truncated or
    /// malformed record, a CRC mismatch, or a missing `INFO` record.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, IpfError> {
        Self::from_vec(bytes.to_vec())
    }

    /// Parse an IPF image from a file. Requires the `std` feature.
    ///
    /// # Errors
    ///
    /// Returns [`IpfError::Io`] if the file can't be read, or any [`from_bytes`](Self::from_bytes)
    /// error if its contents aren't a valid IPF container.
    #[cfg(feature = "std")]
    pub fn open(path: impl AsRef<Path>) -> Result<Self, IpfError> {
        Self::from_vec(std::fs::read(path)?)
    }

    /// Parse an IPF image from an owned byte buffer (the image keeps it for lazy track decoding).
    fn from_vec(bytes: Vec<u8>) -> Result<Self, IpfError> {
        let scanned = chunk::scan(&bytes)?;
        Ok(Self {
            info: scanned.info,
            tracks: scanned.tracks,
            bytes,
        })
    }

    /// The disk geometry declared by the image.
    #[must_use]
    pub const fn info(&self) -> ImageInfo {
        self.info
    }

    /// Decode a track descriptor. `None` if the track is unformatted (has no cells).
    fn decode_desc(&self, desc: &chunk::TrackDesc) -> Result<Option<Track>, IpfError> {
        if desc.size_cells == 0 {
            return Ok(None); // unformatted
        }
        let payload = &self.bytes[desc.payload.clone()];
        Ok(Some(track::generate(
            payload,
            desc.block_count,
            desc.timing_type,
            desc.index_cells,
        )?))
    }

    /// Decode the track at (`cyl`, `head`). Returns `None` if that track is absent from the image
    /// or is unformatted (has no cells).
    ///
    /// # Errors
    ///
    /// Returns an error if the track's data/gap stream is malformed, or uses a timing or gap type
    /// this decoder doesn't support.
    pub fn decode_track(&self, cyl: u32, head: u32) -> Result<Option<Track>, IpfError> {
        let Some(desc) = self.tracks.iter().find(|t| t.cyl == cyl && t.head == head) else {
            return Ok(None);
        };
        self.decode_desc(desc)
    }

    /// Classify every present track without failing the whole survey on an unsupported or malformed
    /// track. Any per-track decoding error is represented by a [`TrackClass`].
    ///
    /// [`decode_track`]: Self::decode_track
    #[must_use]
    pub fn inspect(&self) -> Vec<TrackReport> {
        self.tracks
            .iter()
            .map(|desc| {
                let class = match self.decode_desc(desc) {
                    Ok(Some(track)) => TrackClass::Decoded {
                        weak_regions: track.weak().len(),
                        has_splice: track.overlap_bits() != 0,
                    },
                    Ok(None) => TrackClass::Unformatted,
                    Err(IpfError::UnsupportedTimingType(t)) => TrackClass::UnsupportedTiming(t),
                    Err(IpfError::UnsupportedGapType(g)) => TrackClass::UnsupportedGap(g),
                    Err(_) => TrackClass::Malformed,
                };
                TrackReport {
                    cylinder: desc.cyl,
                    head: desc.head,
                    class,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crc::crc32;

    // --- synthetic IPF fixtures, built from the CAPS record spec (independent of our parser) ---

    /// Wrap `body` in a `{id, len, crc}` record with a correct header CRC.
    fn record(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let len = (12 + body.len()) as u32;
        let mut r = Vec::with_capacity(len as usize);
        r.extend_from_slice(id);
        r.extend_from_slice(&len.to_be_bytes());
        r.extend_from_slice(&[0; 4]); // CRC field zeroed while hashing
        r.extend_from_slice(body);
        let crc = crc32(&r);
        r[8..12].copy_from_slice(&crc.to_be_bytes());
        r
    }

    fn caps() -> Vec<u8> {
        record(b"CAPS", &[])
    }

    fn info_record(min_cyl: u32, max_cyl: u32, min_head: u32, max_head: u32) -> Vec<u8> {
        let mut b = vec![0u8; 84];
        b[0..4].copy_from_slice(&1u32.to_be_bytes()); // type = 1
        b[24..28].copy_from_slice(&min_cyl.to_be_bytes());
        b[28..32].copy_from_slice(&max_cyl.to_be_bytes());
        b[32..36].copy_from_slice(&min_head.to_be_bytes());
        b[36..40].copy_from_slice(&max_head.to_be_bytes());
        record(b"INFO", &b)
    }

    /// A `DATA` record carrying `payload` (keyed to its IMGE, with the payload's own CRC).
    fn data_record(key: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = vec![0u8; 16];
        body[0..4].copy_from_slice(&(payload.len() as u32).to_be_bytes()); // data_size
        body[8..12].copy_from_slice(&crc32(payload).to_be_bytes()); // payload CRC
        body[12..16].copy_from_slice(&key.to_be_bytes()); // pairing key
        let mut r = record(b"DATA", &body);
        r.extend_from_slice(payload);
        r
    }

    fn imge_record(
        cyl: u32,
        head: u32,
        size_cells: u32,
        block_count: u32,
        data_key: u32,
    ) -> Vec<u8> {
        imge_timing(cyl, head, size_cells, block_count, data_key, 2) // uniform
    }

    /// An `IMGE` record with an explicit `timing_type` (2 = uniform, 3–9 = variable-density).
    fn imge_timing(
        cyl: u32,
        head: u32,
        size_cells: u32,
        block_count: u32,
        data_key: u32,
        timing_type: u32,
    ) -> Vec<u8> {
        let mut b = vec![0u8; 68];
        b[0..4].copy_from_slice(&cyl.to_be_bytes());
        b[4..8].copy_from_slice(&head.to_be_bytes());
        b[8..12].copy_from_slice(&timing_type.to_be_bytes());
        b[36..40].copy_from_slice(&size_cells.to_be_bytes());
        b[40..44].copy_from_slice(&block_count.to_be_bytes());
        b[52..56].copy_from_slice(&data_key.to_be_bytes());
        record(b"IMGE", &b)
    }

    /// A one-block DATA payload: a 32-byte descriptor whose data stream MFM-encodes `data_bytes`,
    /// no gap. The data stream is one MFM element (type 2) followed by the end marker.
    fn one_block_payload(data_bytes: &[u8]) -> Vec<u8> {
        let data_cells = 16 * data_bytes.len() as u32; // MFM: 16 cells per source byte
        let mut desc = [0u8; 32];
        desc[0..4].copy_from_slice(&data_cells.to_be_bytes()); // data_cells
        desc[28..32].copy_from_slice(&32u32.to_be_bytes()); // data stream offset (after descriptor)
        let mut payload = desc.to_vec();
        payload.push((1 << 5) | 2); // one param byte, element type 2 (MFM)
        payload.push(data_bytes.len() as u8);
        payload.extend_from_slice(data_bytes);
        payload.push(0); // end of stream
        payload
    }

    /// Extract an unsigned integer JSON field from one golden line (avoids a JSON dependency).
    fn json_u32(line: &str, key: &str) -> Option<u32> {
        let at = line.find(&format!("\"{key}\":"))? + key.len() + 3;
        let rest = &line[at..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    }

    /// Extract a hex-string JSON field from one golden line, decoded to bytes.
    fn json_hex(line: &str, key: &str) -> Option<Vec<u8>> {
        let at = line.find(&format!("\"{key}\":\""))? + key.len() + 4;
        let rest = &line[at..];
        let end = rest.find('"')?;
        let hex = &rest[..end];
        Some(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect(),
        )
    }

    #[test]
    fn from_bytes_reads_geometry_skipping_data_payload() {
        // The DATA payload must be skipped for the walk to reach the trailing IMGE and finish.
        let mut img = caps();
        img.extend(info_record(0, 83, 0, 1));
        img.extend(data_record(0, &[0xde, 0xad, 0xbe, 0xef, 0x55, 0x55]));
        img.extend(imge_record(0, 0, 0, 0, 0));
        let info = Image::from_bytes(&img).unwrap().info();
        assert_eq!(
            info,
            ImageInfo {
                min_cyl: 0,
                max_cyl: 83,
                min_head: 0,
                max_head: 1
            }
        );
    }

    #[test]
    fn lock_track_decodes_a_single_block() {
        let mut img = caps();
        img.extend(info_record(0, 1, 0, 0));
        // Formatted track (0,0): one block, two MFM-encoded source bytes → 32 cells, no gap.
        let payload = one_block_payload(&[0x00, 0xFF]);
        img.extend(imge_record(0, 0, 32, 1, 1));
        img.extend(imge_record(1, 0, 0, 0, 0)); // unformatted (size_cells 0)
        img.extend(data_record(1, &payload));
        let image = Image::from_bytes(&img).unwrap();

        // The full decode path runs; exact cells are checked against the real oracle below and in
        // the MFM writer's own tests. Here we pin length and unformatted/absent handling.
        let track = image.decode_track(0, 0).unwrap().unwrap();
        assert_eq!(track.len_bits(), 32);
        assert_eq!(track.cells().len(), 4);
        assert!(image.decode_track(1, 0).unwrap().is_none()); // unformatted
        assert!(image.decode_track(7, 0).unwrap().is_none()); // absent
    }

    /// A one-block payload with no data and a 16-cell gap of the given gap type (`>= 8` cells so
    /// the gap is kept). Types 0–3 decode; a higher type is rejected as unsupported.
    fn gap_block_payload(gap_type: u32) -> Vec<u8> {
        let mut desc = [0u8; 32];
        desc[4..8].copy_from_slice(&16u32.to_be_bytes()); // gap_cells
        desc[20..24].copy_from_slice(&gap_type.to_be_bytes()); // gap_type
        desc[28..32].copy_from_slice(&32u32.to_be_bytes()); // data stream offset (after descriptor)
        let mut payload = desc.to_vec();
        payload.push(0); // data stream: end marker (no data cells)
        payload
    }

    #[test]
    fn inspect_classifies_each_track_kind() {
        let mut img = caps();
        img.extend(info_record(0, 4, 0, 0));
        let block = one_block_payload(&[0x00, 0xFF]); // decodes to 32 cells
                                                      // A one-block payload whose data-stream element type (5 low bits) is 4 — not a valid type
                                                      // {0,1,2,3,5} — so the decoder rejects the stream.
        let mut bad = one_block_payload(&[0x00, 0xFF]);
        bad[32] = (1 << 5) | 4; // element header at the stream start: 1 length byte, type 4
        let gap = gap_block_payload(4); // gap type 4 (out of range; types 0–3 decode)
        img.extend(imge_record(0, 0, 32, 1, 1)); // uniform, matches its 32-cell block
        img.extend(imge_record(1, 0, 0, 0, 0)); // unformatted (size_cells 0)
        img.extend(imge_timing(2, 0, 32, 1, 2, 10)); // timing type 10 (out of range 2–9)
        img.extend(imge_record(3, 0, 32, 1, 3)); // malformed data stream
        img.extend(imge_record(4, 0, 16, 1, 4)); // unsupported gap type
        img.extend(data_record(1, &block));
        img.extend(data_record(2, &block)); // timing type 10 fails in per-cell timing, not decoding
        img.extend(data_record(3, &bad));
        img.extend(data_record(4, &gap));
        let image = Image::from_bytes(&img).unwrap();

        let class = |cyl, head| {
            image
                .inspect()
                .into_iter()
                .find(|r| r.cylinder == cyl && r.head == head)
                .unwrap()
                .class
        };
        assert!(matches!(
            class(0, 0),
            TrackClass::Decoded {
                weak_regions: 0,
                ..
            }
        ));
        assert_eq!(class(1, 0), TrackClass::Unformatted);
        assert_eq!(class(2, 0), TrackClass::UnsupportedTiming(10));
        assert_eq!(class(3, 0), TrackClass::Malformed);
        assert_eq!(class(4, 0), TrackClass::UnsupportedGap(4));
    }

    #[test]
    fn gap_decode_rejects_malformed_stream_without_panicking() {
        // A gap-type-1 block whose gap description reserves ~2^32 cells (a run with a huge param)
        // must be rejected as malformed, not overflow into an out-of-bounds write.
        let mut desc = [0u8; 32];
        desc[4..8].copy_from_slice(&16u32.to_be_bytes()); // gap_cells
        desc[8..12].copy_from_slice(&33u32.to_be_bytes()); // gap description offset
        desc[20..24].copy_from_slice(&1u32.to_be_bytes()); // gap type 1
        desc[28..32].copy_from_slice(&32u32.to_be_bytes()); // data stream offset
        let mut payload = desc.to_vec();
        payload.push(0); // data stream: end marker (no data cells)
        payload.push((4 << 5) | 1); // gap description: element type 1, 4-byte param…
        payload.extend_from_slice(&0x8000_0000u32.to_be_bytes()); // …reserving 2^32 cells
        payload.push(0); // end marker

        let mut img = caps();
        img.extend(info_record(0, 0, 0, 0));
        img.extend(imge_record(0, 0, 16, 1, 1));
        img.extend(data_record(1, &payload));
        let image = Image::from_bytes(&img).unwrap();
        assert!(matches!(
            image.decode_track(0, 0),
            Err(IpfError::MalformedStream)
        ));
    }

    #[test]
    fn inspect_decodes_variable_density_disk() {
        // Xenon2 (if present) carries a real type-3 variable-density track. It decodes like every
        // other supported timing type. Skipped when the gitignored fixture is absent.
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/amiga/Xenon2_Disk1.ipf");
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let reports = Image::from_bytes(&bytes).unwrap().inspect();
        assert!(reports.iter().all(|r| matches!(
            r.class,
            TrackClass::Decoded { .. } | TrackClass::Unformatted
        )));
    }

    /// (image, golden) fixture pairs under `testdata/` (all gitignored). Each present pair is swept
    /// track-by-track against the real `libcapsimage`; absent pairs are skipped.
    const ORACLE_DISKS: &[(&str, &str)] = &[
        (
            // Forward gaps with a reserved run plus a separate slack pattern — a libcapsimage-only
            // construct MAME's decoder rejects (whole disk; see `has_slack_pattern`).
            "testdata/malformed/StoneAge.ipf",
            "testdata/golden/StoneAge.jsonl",
        ),
        (
            // The same slack-pattern construct on a single protection track (c79h0).
            "testdata/malformed/MonsterBusiness.ipf",
            "testdata/golden/MonsterBusiness.jsonl",
        ),
        (
            "testdata/amiga/AlienBreed_GameDisk1.ipf",
            "testdata/golden/AlienBreed_GameDisk1.jsonl",
        ),
        (
            "testdata/amiga/BattleSquadron.ipf",
            "testdata/golden/BattleSquadron.jsonl",
        ),
        (
            "testdata/amiga/SimonTheSorcerer_DiskNo1.ipf",
            "testdata/golden/SimonTheSorcerer_DiskNo1.jsonl",
        ),
        ("testdata/amiga/Hybris.ipf", "testdata/golden/Hybris.jsonl"),
        (
            "testdata/amiga/Challenger.ipf",
            "testdata/golden/Challenger.jsonl",
        ), // one weak span
        (
            "testdata/amiga/MagicLines.ipf",
            "testdata/golden/MagicLines.jsonl",
        ), // 104 weak tracks
        (
            "testdata/amiga/Xenon2_Disk1.ipf",
            "testdata/golden/Xenon2_Disk1.jsonl",
        ), // a type-3 variable-density track
        (
            "testdata/gaptype/EnchantedLand.ipf",
            "testdata/golden/EnchantedLand.jsonl",
        ), // one gap-type track (c79h0)
        (
            "testdata/gaptype/Airball.ipf",
            "testdata/golden/Airball.jsonl",
        ), // whole-disk gap-type
        (
            "testdata/gaptype/ATFII-AdvancedTacticalFighterII.ipf",
            "testdata/golden/ATFII.jsonl",
        ), // a type-6 variable-density track
        (
            "testdata/gaptype/BlackHornet.ipf",
            "testdata/golden/BlackHornet.jsonl",
        ), // a type-8 variable-density track
    ];

    /// Parse a golden `"timebuf":[…]` integer array.
    fn json_u16_array(line: &str, key: &str) -> Vec<u16> {
        let pat = format!("\"{key}\":[");
        let Some(at) = line.find(&pat) else {
            return Vec::new();
        };
        let rest = &line[at + pat.len()..];
        let rest = &rest[..rest.find(']').unwrap_or(rest.len())];
        rest.split(',').filter_map(|s| s.parse().ok()).collect()
    }

    /// Parse a golden `"weak":[{"start":S,"size":Z},…]` array into `(start, size)` pairs.
    fn json_weak(line: &str) -> Vec<(u32, u32)> {
        let Some(at) = line.find("\"weak\":[") else {
            return Vec::new();
        };
        let arr = &line[at + 8..];
        let arr = &arr[..arr.find(']').unwrap_or(arr.len())];
        arr.split('{')
            .skip(1)
            .filter_map(|o| Some((json_u32(o, "start")?, json_u32(o, "size")?)))
            .collect()
    }

    /// The bit-exact oracle: across every available disk, each track's `len_bits` and decoded
    /// `cells` must equal the golden vectors dumped from the real `libcapsimage`.
    #[test]
    fn lock_track_agrees_with_real_oracle() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut disks = 0;
        for (ipf, golden) in ORACLE_DISKS {
            let (Ok(bytes), Ok(gold)) = (
                std::fs::read(root.join(ipf)),
                std::fs::read_to_string(root.join(golden)),
            ) else {
                continue; // fixture absent on this machine
            };
            disks += 1;
            let image = Image::from_bytes(&bytes).unwrap();
            for line in gold.lines().filter(|l| l.contains("\"kind\":\"track\"")) {
                let cyl = json_u32(line, "cyl").unwrap();
                let head = json_u32(line, "head").unwrap();
                // Variable-density tracks are index-rotated by CAPS (startbit != 0); the decoder
                // now reproduces that rotation, so they are verified like any other track.
                let track = image.decode_track(cyl, head).unwrap();
                match json_u32(line, "tracklen_bits") {
                    // Absent or zero length ⇒ unformatted track.
                    Some(0) | None => {
                        assert!(track.is_none(), "{ipf} cyl {cyl}/{head} unformatted");
                    }
                    Some(bits) => {
                        let track = track.unwrap();
                        assert_eq!(track.len_bits(), bits, "{ipf} cyl {cyl}/{head} len_bits");
                        let overlap = json_u32(line, "overlap_bits").unwrap();
                        assert_eq!(
                            track.overlap_bits(),
                            overlap,
                            "{ipf} cyl {cyl}/{head} overlap"
                        );

                        let want_timing = json_u16_array(line, "timebuf");
                        if track.timing() != want_timing.as_slice() {
                            let differences: Vec<_> = track
                                .timing()
                                .iter()
                                .zip(&want_timing)
                                .enumerate()
                                .filter(|(_, (got, want))| got != want)
                                .take(8)
                                .map(|(i, (got, want))| (i, *got, *want))
                                .collect();
                            panic!("{ipf} cyl {cyl}/{head} timing differs at {differences:?}");
                        }

                        let want_weak = json_weak(line);
                        let got_weak: Vec<_> = track
                            .weak()
                            .iter()
                            .map(|w| (w.start_bit, w.size_bits))
                            .collect();
                        assert_eq!(got_weak, want_weak, "{ipf} cyl {cyl}/{head} weak spans");

                        // Weak-span bits are DENNOISE-random in the golden; mask them in both
                        // (already asserted equal to `track`'s own spans above).
                        let got = track.cells_masked();
                        let mut want = json_hex(line, "trackbuf").unwrap();
                        for (start, size) in &want_weak {
                            for bit in *start..*start + *size {
                                let (b, m) = ((bit / 8) as usize, 0x80u8 >> (bit % 8));
                                want[b] &= !m;
                            }
                        }
                        if got != want {
                            let differences: Vec<_> = got
                                .iter()
                                .zip(&want)
                                .enumerate()
                                .filter(|(_, (got, want))| got != want)
                                .take(8)
                                .map(|(i, (got, want))| (i, *got, *want))
                                .collect();
                            panic!("{ipf} cyl {cyl}/{head} cells differ at {differences:02x?}");
                        }
                    }
                }
            }
        }
        eprintln!("oracle sweep covered {disks}/{} disks", ORACLE_DISKS.len());
    }

    #[test]
    fn rejects_non_caps_signature() {
        let img = info_record(0, 83, 0, 1); // valid record, but not CAPS-first
        assert!(matches!(
            Image::from_bytes(&img),
            Err(IpfError::BadSignature)
        ));
    }

    #[test]
    fn rejects_corrupted_record_crc() {
        let mut img = caps();
        let mut info = info_record(0, 83, 0, 1);
        *info.last_mut().unwrap() ^= 0xFF; // mutate a body byte, leaving the stored CRC stale
        img.extend(info);
        assert!(matches!(Image::from_bytes(&img), Err(IpfError::BadCrc)));
    }

    #[test]
    fn rejects_corrupted_data_payload() {
        let mut img = caps();
        img.extend(info_record(0, 83, 0, 1));
        let mut data = data_record(0, &[1, 2, 3, 4]);
        *data.last_mut().unwrap() ^= 0xFF; // corrupt the payload, not its stored CRC
        img.extend(data);
        assert!(matches!(Image::from_bytes(&img), Err(IpfError::BadCrc)));
    }

    #[test]
    fn missing_info_is_an_error() {
        assert!(matches!(
            Image::from_bytes(&caps()),
            Err(IpfError::MissingInfo)
        ));
    }

    /// Independent oracle: agree with the real `libcapsimage` geometry on a real disk. Skips when
    /// the (gitignored, copyrighted) fixture is absent, so CI and other machines stay green.
    #[test]
    fn agrees_with_real_ipf_geometry() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/amiga/AlienBreed_GameDisk1.ipf");
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let info = Image::from_bytes(&bytes).unwrap().info();
        assert_eq!(
            info,
            ImageInfo {
                min_cyl: 0,
                max_cyl: 83,
                min_head: 0,
                max_head: 1
            }
        );
    }
}
