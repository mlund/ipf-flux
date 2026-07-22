// SPDX-License-Identifier: BSD-3-Clause
//! Per-cell recording density. The CAPS `timebuf` the write path consumes holds one density value
//! per cell **byte**, **1000 = nominal** (`density = ns / 2` against MAME's per-cell ns model).
//! Uniform tracks (IMGE type 2) are all-nominal; variable-density schemes (types 3–9) speed up or
//! slow down specific blocks. Ports MAME `generate_timings` (BSD); the per-cell ns array is then
//! reduced to one density per byte — the majority density of the byte's cells — which is what CAPS
//! reports for a byte straddling a density boundary once the track has been index-rotated.

use super::IpfError;
use super::chunk::be_u32;
#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};

/// Nominal cell time in nanoseconds (a 2 µs cell pair); halved, this is the 1000 density baseline.
const NOMINAL_NS: u32 = 2000;

/// The per-byte density of a nominal (un-sped) cell — the 1000 baseline CAPS reports.
const NOMINAL_DENSITY: u16 = (NOMINAL_NS / 2) as u16;

/// The all-nominal per-byte density of a uniform (type-2) track: what [`per_byte_density`] would
/// yield for an all-nominal track, but without building and reducing the full per-cell ns array —
/// the common decode path, where that work would only ever produce this.
pub(super) fn uniform_density(size_cells: u32) -> Vec<u16> {
    vec![NOMINAL_DENSITY; (size_cells as usize).div_ceil(8)]
}

/// Fill the cell range `a..b` of `t` with `v`. Like MAME's `timing_set` (`for i=a; i!=b; i++`),
/// the range is **circular**: when `a > b` it wraps the track end — `[a, len) ∪ [0, b)` — which is
/// how type 4's fast region straddles the index. Positions are clamped so a malformed layout can't
/// panic.
fn fill_range(t: &mut [u32], a: u32, b: u32, v: u32) {
    let (a, b) = ((a as usize).min(t.len()), (b as usize).min(t.len()));
    if a <= b {
        t[a..b].fill(v);
    } else {
        t[a..].fill(v);
        t[..b].fill(v);
    }
}

/// The per-cell density (ns) for a track: nominal everywhere, then the timing type's faster/slower
/// blocks overlaid. `data_pos` has `block_count + 1` entries, `gap_pos` has `block_count`. Ports
/// `generate_timings`; type 2 is uniform, types 3–9 vary specific blocks by their gap/data spans.
pub(super) fn per_cell_ns(
    timing_type: u32,
    size_cells: u32,
    block_count: u32,
    data_pos: &[u32],
    gap_pos: &[u32],
    payload: &[u8],
) -> Result<Vec<u32>, IpfError> {
    let mut t = vec![NOMINAL_NS; size_cells as usize];
    let bc = block_count as usize;
    match timing_type {
        2 => {}
        3 => {
            if bc >= 4 {
                fill_range(&mut t, gap_pos[3], data_pos[4], 1890);
            }
            if bc >= 5 {
                fill_range(&mut t, data_pos[4], gap_pos[4], 1890);
                fill_range(&mut t, gap_pos[4], data_pos[5], 1990);
            }
            if bc >= 6 {
                fill_range(&mut t, data_pos[5], gap_pos[5], 1990);
                fill_range(&mut t, gap_pos[5], data_pos[6], 2090);
            }
            if bc >= 7 {
                fill_range(&mut t, data_pos[6], gap_pos[6], 2090);
            }
        }
        4 => {
            fill_range(&mut t, gap_pos[bc - 1], data_pos[0], 1890);
            fill_range(&mut t, data_pos[0], gap_pos[0], 1890);
            fill_range(&mut t, gap_pos[0], data_pos[1], 1990);
            if bc >= 2 {
                fill_range(&mut t, data_pos[1], gap_pos[1], 1990);
                fill_range(&mut t, gap_pos[1], data_pos[2], 2090);
            }
            if bc >= 3 {
                fill_range(&mut t, data_pos[2], gap_pos[2], 2090);
            }
        }
        5 => {
            if bc >= 6 {
                fill_range(&mut t, data_pos[5], gap_pos[5], 2100);
            }
        }
        6 => {
            if bc >= 2 {
                fill_range(&mut t, data_pos[1], gap_pos[1], 2200);
            }
            if bc >= 3 {
                fill_range(&mut t, data_pos[2], gap_pos[2], 1800);
            }
        }
        7 => {
            if bc >= 2 {
                fill_range(&mut t, data_pos[1], gap_pos[1], 2100);
            }
        }
        8 => {
            if bc >= 2 {
                fill_range(&mut t, data_pos[1], gap_pos[1], 2200);
            }
            if bc >= 3 {
                fill_range(&mut t, data_pos[2], gap_pos[2], 2100);
            }
            if bc >= 5 {
                fill_range(&mut t, data_pos[4], gap_pos[4], 1900);
            }
            if bc >= 6 {
                fill_range(&mut t, data_pos[5], gap_pos[5], 1800);
            }
            if bc >= 7 {
                fill_range(&mut t, data_pos[6], gap_pos[6], 1700);
            }
        }
        9 => {
            // A per-block bit mask (a u32 just past the block descriptors) selects fast vs slow.
            let off = 32 * bc + 12;
            let mask = be_u32(
                payload.get(off..off + 4).ok_or(IpfError::MalformedStream)?,
                0,
            );
            for i in 1..bc {
                let ns = if mask & (1 << (i - 1)) != 0 {
                    1900
                } else {
                    2100
                };
                fill_range(&mut t, data_pos[i], gap_pos[i], ns);
            }
        }
        _ => return Err(IpfError::UnsupportedTimingType(timing_type)),
    }
    Ok(t)
}

/// Reduce a per-cell ns array to one density per byte (`ns / 2`). For a byte straddling a density
/// boundary, CAPS reports the first *non-nominal* cell's density: a sped/slowed region claims a byte
/// the moment it touches it, and nominal wins only for an all-nominal byte. This matches libcapsimage
/// on far more disks than a majority vote, though not all — CAPS's exact byte quantization is
/// internal and not fully reproducible from the per-cell array alone (see `TIMING.md`).
pub(super) fn per_byte_density(per_cell: &[u32]) -> Vec<u16> {
    per_cell
        .chunks(8)
        .map(|byte| {
            let ns = byte
                .iter()
                .copied()
                .find(|&v| v != NOMINAL_NS)
                .unwrap_or(NOMINAL_NS);
            (ns / 2) as u16
        })
        .collect()
}
