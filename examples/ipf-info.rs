// SPDX-License-Identifier: BSD-3-Clause
//! `ipf-info` — summarise each IPF image's geometry and per-track format as one CSV row, flagging
//! unsupported timing or gap types and malformed streams. Standard variable-density timing types
//! 3–9 decode normally. Runs entirely offline from the file — no hardware, no `libcapsimage`.
//!
//!     cargo run --example ipf-info -- disk1.ipf disk2.ipf > formats.csv
//!
//! A file that fails to parse still yields a row: its geometry columns are blank and the reason
//! lands in the `error` column, so a batch scan is never interrupted. Pass `--no-header` to omit
//! the leading header line (for appending), or `--header` to print just the header and exit.
//!
//! With `--checksum`, print instead a 16-hex fingerprint of the fully decoded disk (or `error`) —
//! one per file. It hashes every formatted track's geometry, splice, timing, and cells (weak spans
//! masked), so it equals the fingerprint the `caps_dump --checksum` oracle computes from the real
//! `libcapsimage`. A corpus-wide sweep comparing the two turns every disk into an oracle check.

use ipf_flux::{Image, TrackClass};
use std::process::ExitCode;

const HEADER: &str = "file,tracks,weak,unformatted,unsupported_timing,gap_type,malformed,error";

fn main() -> ExitCode {
    let mut header = true;
    let mut checksum_mode = false;
    let mut files = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--no-header" => header = false,
            "--checksum" => checksum_mode = true,
            "--header" => {
                println!("{HEADER}");
                return ExitCode::SUCCESS;
            }
            "-h" | "--help" => {
                eprintln!("usage: ipf-info [--header | --no-header | --checksum] FILE.ipf...");
                return ExitCode::SUCCESS;
            }
            _ => files.push(arg),
        }
    }
    if files.is_empty() {
        eprintln!("usage: ipf-info [--header | --no-header | --checksum] FILE.ipf...");
        return ExitCode::FAILURE;
    }
    if checksum_mode {
        for file in &files {
            match checksum(file) {
                Some(h) => println!("{h:016x}"),
                None => println!("error"),
            }
        }
        return ExitCode::SUCCESS;
    }
    if header {
        println!("{HEADER}");
    }
    for file in &files {
        println!("{}", row(file));
    }
    ExitCode::SUCCESS
}

/// FNV-1a (64-bit) over the canonical decoding of `path`: for each formatted track in
/// cyl-major/head-minor order, the little-endian `cyl`, `head`, `len_bits`, `overlap_bits`, the
/// `u16` timing array, then the cell bytes with weak spans zeroed. Returns `None` if the image
/// fails to open or any present track fails to decode (so the fingerprint is all-or-nothing). The
/// byte layout is fixed so `caps_dump --checksum` reproduces it exactly from `libcapsimage`.
fn checksum(path: &str) -> Option<u64> {
    // FNV-1a: xor each byte into the accumulator, then multiply by the 64-bit FNV prime.
    fn feed(h: &mut u64, bytes: &[u8]) {
        for &b in bytes {
            *h = (*h ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
    }
    let image = Image::open(path).ok()?;
    let info = image.info();
    let mut h = 0xcbf29ce484222325u64; // FNV offset basis
    for cyl in info.min_cyl..=info.max_cyl {
        for head in info.min_head..=info.max_head {
            let Some(track) = image.decode_track(cyl, head).ok()? else {
                continue; // unformatted / absent
            };
            feed(&mut h, &cyl.to_le_bytes());
            feed(&mut h, &head.to_le_bytes());
            feed(&mut h, &track.len_bits().to_le_bytes());
            feed(&mut h, &track.overlap_bits().to_le_bytes());
            for d in track.timing() {
                feed(&mut h, &d.to_le_bytes());
            }
            // Weak cells already pack to 0, but mask defensively to match the oracle's masking.
            let mut cells = track.cells().to_vec();
            for w in track.weak() {
                for bit in w.start_bit..w.start_bit + w.size_bits {
                    cells[(bit / 8) as usize] &= !(0x80u8 >> (bit % 8));
                }
            }
            feed(&mut h, &cells);
        }
    }
    Some(h)
}

/// One CSV record for `path`: geometry + per-track survey, or blank geometry with the parse error
/// in the final column.
fn row(path: &str) -> String {
    let image = match Image::open(path) {
        Ok(image) => image,
        // 6 empty fields (tracks..malformed) between the file and error columns.
        Err(e) => return format!("{},,,,,,,{}", csv(path), csv(&e.to_string())),
    };
    let reports = image.inspect();

    let (mut unformatted, mut weak) = (0u32, 0u32);
    let (mut timing, mut gap, mut malformed) = (Vec::new(), Vec::new(), Vec::new());
    for r in &reports {
        let at = format!("c{}h{}", r.cylinder, r.head);
        match r.class {
            TrackClass::Decoded { weak_regions, .. } => weak += u32::from(weak_regions > 0),
            TrackClass::Unformatted => unformatted += 1,
            TrackClass::UnsupportedTiming(t) => timing.push(format!("{at}(type{t})")),
            TrackClass::UnsupportedGap => gap.push(at),
            TrackClass::Malformed => malformed.push(at),
        }
    }

    format!(
        "{},{},{},{},{},{},{},",
        csv(path),
        reports.len(),
        weak,
        unformatted,
        csv(&timing.join(" ")),
        csv(&gap.join(" ")),
        csv(&malformed.join(" ")),
    )
}

/// Minimal CSV field quoting: wrap in quotes and double any embedded quotes only when the field
/// contains a comma, quote, or newline. The track-list fields are space-separated, so they pass
/// through unquoted.
fn csv(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}
