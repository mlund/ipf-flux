// SPDX-License-Identifier: BSD-3-Clause
//! Per-cell recording density. The CAPS `timebuf` the write path consumes holds one density value
//! per cell **byte**, **1000 = nominal** (`density = ns / 2` against MAME's per-cell ns model).
//! Uniform tracks (IMGE type 2) are all-nominal; variable-density schemes (types 3–9) speed up or
//! slow down specific blocks. Ports MAME `generate_timings` (BSD); the per-cell ns array is then
//! reduced to one density per byte. CAPS rounds each contiguous non-nominal density run up to a
//! whole byte and places adjacent runs consecutively, starting at the byte containing the first
//! affected cell.

use super::chunk::be_u32;
use super::IpfError;
#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};

/// Nominal cell time in nanoseconds (a 2 µs cell pair); halved, this is the 1000 density baseline.
const NOMINAL_NS: u32 = 2000;

/// The per-byte density of a nominal (un-sped) cell — the 1000 baseline CAPS reports.
const NOMINAL_DENSITY: u16 = (NOMINAL_NS / 2) as u16;

/// Type 9's per-block fast/slow speeds (ns), selected by its descriptor mask.
const T9_FAST_NS: u32 = 1900;
const T9_SLOW_NS: u32 = 2100;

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
            // The first descriptor's gap-pattern word doubles as a per-block fast/slow mask.
            let mask = be_u32(payload.get(24..28).ok_or(IpfError::MalformedStream)?, 0);
            for i in 1..bc {
                let ns = if mask & (1 << (i - 1)) != 0 {
                    T9_FAST_NS
                } else {
                    T9_SLOW_NS
                };
                fill_range(&mut t, data_pos[i], gap_pos[i], ns);
            }
        }
        _ => return Err(IpfError::UnsupportedTimingType(timing_type)),
    }
    Ok(t)
}

/// Reduce a circular per-cell ns array to CAPS's byte-granular density (`ns / 2`). A connected
/// non-nominal group normally starts in the byte containing its first cell; type 4's initially
/// wrapped run is instead anchored at its ending boundary. Constituent density runs are rounded up
/// separately and written consecutively, so a boundary byte cannot be derived from its own eight
/// cells alone.
pub(super) fn per_byte_density(per_cell: &[u32], timing_type: u32) -> Vec<u16> {
    let mut out = vec![NOMINAL_DENSITY; per_cell.len().div_ceil(8)];
    if per_cell.is_empty() {
        return out;
    }

    let len = per_cell.len();
    let out_len = out.len();

    let (start, steps) = if let Some(nominal) = per_cell.iter().position(|&ns| ns == NOMINAL_NS) {
        // Start immediately after a nominal cell so a non-nominal group that crosses cell zero is
        // visited once as one circular group rather than split into a tail and a head.
        ((nominal + 1) % len, len - 1)
    } else if per_cell.iter().all(|&ns| ns == per_cell[0]) {
        out.fill((per_cell[0] / 2) as u16);
        return out;
    } else {
        // No nominal cells exist, so choose a run boundary as the circular start point and keep
        // the multi-run reduction intact instead of flattening the whole track to one value.
        let start = (0..len)
            .find(|&i| per_cell[i] != per_cell[(i + len - 1) % len])
            .unwrap_or(0);
        (start, len)
    };

    let mut walked = 0usize;
    let mut cursor = start;
    let mut track_first_group = true;
    while walked < steps {
        let cell = cursor;
        if per_cell[cell] == NOMINAL_NS {
            cursor = (cursor + 1) % len;
            walked += 1;
            continue;
        }

        let group_start = cell;
        let mut byte = group_start / 8;
        let mut first_run = true;
        while walked < steps {
            let run_ns = per_cell[cursor];
            if run_ns == NOMINAL_NS {
                break;
            }
            let mut run_cells = 0usize;
            while walked < steps && per_cell[cursor] == run_ns {
                run_cells += 1;
                cursor = (cursor + 1) % len;
                walked += 1;
                if walked == steps {
                    break;
                }
            }
            let run_bytes = run_cells.div_ceil(8);
            if timing_type == 4 && track_first_group && first_run {
                // Type 4 begins with a range that wrapped cell zero before index rotation. CAPS
                // anchors that first run at its end boundary and lays its rounded bytes backward.
                let run_end = (group_start + run_cells) % len;
                byte = (run_end / 8 + out_len - run_bytes % out_len) % out_len;
            }
            for _ in 0..run_bytes {
                out[byte % out_len] = (run_ns / 2) as u16;
                byte += 1;
            }
            first_run = false;
        }
        track_first_group = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{per_byte_density, per_cell_ns, NOMINAL_NS};

    #[test]
    fn density_runs_accumulate_their_byte_rounding() {
        let mut cells = vec![NOMINAL_NS; 40];
        cells[3..12].fill(1890); // 9 cells -> 2 bytes, starting in byte 0
        cells[12..21].fill(1990); // 9 cells -> 2 more bytes, despite starting in byte 1
        assert_eq!(per_byte_density(&cells, 3), [945, 945, 995, 995, 1000]);
    }

    #[test]
    fn density_group_may_cross_the_track_end() {
        let mut cells = vec![NOMINAL_NS; 24];
        cells[20..].fill(1890);
        cells[..5].fill(1890); // one circular 9-cell run
        assert_eq!(per_byte_density(&cells, 3), [945, 1000, 945]);
    }

    #[test]
    fn type_4_anchors_its_wrapped_first_run_at_the_end_boundary() {
        let mut cells = vec![NOMINAL_NS; 32];
        cells[27..].fill(1890);
        cells[..5].fill(1890); // 10 cells -> 2 bytes ending at cell 5
        cells[5..14].fill(1990); // 9 cells -> 2 subsequent bytes
        assert_eq!(per_byte_density(&cells, 4), [995, 995, 945, 945]);
    }

    #[test]
    fn all_non_nominal_tracks_keep_multiple_density_runs() {
        let mut cells = vec![1890; 16];
        cells[8..].fill(1990);
        assert_eq!(per_byte_density(&cells, 3), [945, 995]);
    }

    #[test]
    fn type_9_reads_its_fast_slow_mask_from_the_first_descriptor() {
        let mut payload = [0u8; 32];
        payload[24..28].copy_from_slice(&1u32.to_be_bytes()); // block 1 fast, block 2 slow
        let timing = per_cell_ns(9, 30, 3, &[0, 10, 20, 30], &[5, 15, 25], &payload).unwrap();
        assert_eq!(&timing[10..15], &[1900; 5]);
        assert_eq!(&timing[20..25], &[2100; 5]);
    }

    #[test]
    fn type_9_ignores_other_descriptor_offsets() {
        let mut payload = [0u8; 48];
        payload[24..28].copy_from_slice(&1u32.to_be_bytes()); // block 1 fast, block 2 slow
        payload[36..40].copy_from_slice(&2u32.to_be_bytes()); // would flip both blocks if misread
        let timing = per_cell_ns(9, 30, 3, &[0, 10, 20, 30], &[5, 15, 25], &payload).unwrap();
        assert_eq!(&timing[10..15], &[1900; 5]);
        assert_eq!(&timing[20..25], &[2100; 5]);
    }
}
