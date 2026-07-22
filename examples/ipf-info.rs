// SPDX-License-Identifier: BSD-3-Clause
//! `ipf-info` — summarise each IPF image's geometry and per-track format as one CSV row, flagging
//! the rare/undecodable tracks (variable-density timing, out-of-range gap types, malformed
//! streams). Runs entirely offline from the file — no hardware, no `libcapsimage`.
//!
//!     cargo run --example ipf-info -- disk1.ipf disk2.ipf > formats.csv
//!
//! A file that fails to parse still yields a row: its geometry columns are blank and the reason
//! lands in the `error` column, so a batch scan is never interrupted. Pass `--no-header` to omit
//! the leading header line (for appending), or `--header` to print just the header and exit.

use ipf_flux::{Image, TrackClass};
use std::process::ExitCode;

const HEADER: &str = "file,tracks,weak,unformatted,variable_density,gap_type,malformed,error";

fn main() -> ExitCode {
    let mut header = true;
    let mut files = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--no-header" => header = false,
            "--header" => {
                println!("{HEADER}");
                return ExitCode::SUCCESS;
            }
            "-h" | "--help" => {
                eprintln!("usage: ipf-info [--no-header] FILE.ipf...");
                return ExitCode::SUCCESS;
            }
            _ => files.push(arg),
        }
    }
    if files.is_empty() {
        eprintln!("usage: ipf-info [--no-header] FILE.ipf...");
        return ExitCode::FAILURE;
    }
    if header {
        println!("{HEADER}");
    }
    for file in &files {
        println!("{}", row(file));
    }
    ExitCode::SUCCESS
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
    let (mut variable, mut gap, mut malformed) = (Vec::new(), Vec::new(), Vec::new());
    for r in &reports {
        let at = format!("c{}h{}", r.cylinder, r.head);
        match r.class {
            TrackClass::Decoded { weak_regions, .. } => weak += u32::from(weak_regions > 0),
            TrackClass::Unformatted => unformatted += 1,
            TrackClass::VariableDensity(t) => variable.push(format!("{at}(type{t})")),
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
        csv(&variable.join(" ")),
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
