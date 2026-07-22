// SPDX-License-Identifier: BSD-3-Clause
//! Assemble a whole track from its blocks: expand each block into a cell buffer, flip the three
//! write-splice cells, and lay down per-cell density. Ported from MAME's
//! `generate_block`/`mark_track_splice`/`generate_timings` (BSD).
//!
//! Uniform (type-2) tracks match the CAPS `trackbuf` directly — block-ordered, not rotated, splice
//! at the gap centre. Variable-density tracks (types 3–9) are index-rotated by CAPS: the last
//! block's splice is placed at `size_cells - index_cells`, then the cells and per-cell density are
//! rotated left by that amount so `index_cells` becomes cell 0 (the library's non-zero `startbit`)
//! and the splice lands at cell 0. The rotated per-cell density is then reduced to CAPS's
//! byte-granular `timebuf`.

use super::mfm::{self, Cell};
use super::{IpfError, Track, WeakRegion, block, timing};
#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};

/// Decode a track's `DATA` payload into a [`Track`]. `index_cells` is the track's index offset;
/// variable-density tracks are rotated so it lands at cell 0.
pub(super) fn generate(
    payload: &[u8],
    block_count: u32,
    timing_type: u32,
    index_cells: u32,
) -> Result<Track, IpfError> {
    let size_cells = block::compute_size_cells(payload, block_count)?;
    if index_cells >= size_cells {
        return Err(IpfError::MalformedStream);
    }

    // Only variable-density tracks (types 3–9) are index-rotated by CAPS; type 2 is used as
    // decoded, with an always-zero `startbit` even when `index_cells` is non-zero.
    let variable_density = timing_type != 2;

    let mut track = vec![Cell::Zero; size_cells as usize];
    let mut ctx = false;
    let mut pos = 0usize;
    let bc = block_count as usize;
    let mut data_pos = vec![0u32; bc + 1]; // block i's data starts here; [bc] = track end
    let mut gap_pos = vec![0u32; bc]; // block i's gap starts here
    let mut splice = 0usize;
    for i in 0..bc {
        data_pos[i] = pos as u32;
        // The last block's splice is aligned to the index so the rotation below lands it at cell 0.
        let ipos = if variable_density && i == bc - 1 {
            size_cells - index_cells
        } else {
            block::IPOS_NONE
        };
        let b = block::generate_block(payload, i, ipos, &mut track, &mut pos, &mut ctx)?;
        gap_pos[i] = b.gap as u32;
        splice = b.splice;
    }
    if pos != size_cells as usize {
        return Err(IpfError::MalformedStream);
    }
    data_pos[bc] = pos as u32;

    mark_splice(&mut track, splice, size_cells as usize);

    // CAPS rotates a variable-density track left by `size_cells - index_cells` so `index_cells`
    // becomes cell 0 (its non-zero `startbit`); the splice, placed at `size_cells - index_cells`
    // for the last block, rotates to cell 0. A type-2 track is left as decoded, all-nominal density.
    let (timing, overlap_bits) = if variable_density {
        let mut density = timing::per_cell_ns(
            timing_type,
            size_cells,
            block_count,
            &data_pos,
            &gap_pos,
            payload,
        )?;
        let shift = (size_cells - index_cells) as usize;
        track.rotate_left(shift);
        density.rotate_left(shift);
        let overlap = (splice as u32 + index_cells) % size_cells; // splice after the rotation
        (timing::per_byte_density(&density, timing_type), overlap)
    } else {
        (timing::uniform_density(size_cells), splice as u32)
    };

    Ok(Track {
        timing,
        weak: weak_spans(&track),
        cells: mfm::pack(&track),
        len_bits: size_cells,
        overlap_bits,
    })
}

/// Collect the runs of weak cells as `(start, size)` spans, in cell coordinates.
fn weak_spans(track: &[Cell]) -> Vec<WeakRegion> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < track.len() {
        if track[i] == Cell::Weak {
            let start = i;
            while i < track.len() && track[i] == Cell::Weak {
                i += 1;
            }
            spans.push(WeakRegion {
                start_bit: start as u32,
                size_bits: (i - start) as u32,
            });
        } else {
            i += 1;
        }
    }
    spans
}

/// Flip three cells at the write splice (`MG_0` ↔ `MG_1`); weak cells are left alone.
fn mark_splice(track: &mut [Cell], offset: usize, size: usize) {
    for i in 0..3 {
        let pos = (offset + i) % size;
        track[pos] = match track[pos] {
            Cell::Zero => Cell::One,
            Cell::One => Cell::Zero,
            Cell::Weak => Cell::Weak,
        };
    }
}
