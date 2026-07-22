// SPDX-License-Identifier: BSD-3-Clause
//! Cell-level writers: turn decoded data/gap bytes into magnetic cells. Ported from MAME's
//! `track_write_*` (BSD). A cell is `One`/`Zero` (an MFM transition / no-transition) or `Weak`
//! (unformatted). The CAPS `trackbuf` bit representation is `One` → 1.

#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Cell {
    Zero,
    One,
    Weak,
}

const fn bit_cell(set: bool) -> Cell {
    if set { Cell::One } else { Cell::Zero }
}

/// Write `cells` raw cells at `out[*at..]`, one per source bit (MSB-first); update `ctx`.
pub(super) fn write_raw(
    out: &mut [Cell],
    at: &mut usize,
    data: &[u8],
    cells: usize,
    ctx: &mut bool,
) {
    for i in 0..cells {
        out[*at + i] = bit_cell(data[i >> 3] & (0x80 >> (i & 7)) != 0);
    }
    if cells != 0 {
        *ctx = out[*at + cells - 1] == Cell::One;
    }
    *at += cells;
}

/// Write `cells` MFM cells, reading a `patlen_bits`-bit pattern cyclically from `start_offset`.
/// Even cells are clock (`(ctx || bit) ? 0 : 1`), odd cells are data (`bit`), MSB-first.
pub(super) fn write_mfm(
    out: &mut [Cell],
    at: &mut usize,
    data: &[u8],
    start_offset: u32,
    patlen_bits: u32,
    cells: u32,
    ctx: &mut bool,
) {
    let patlen = patlen_bits * 2;
    for i in 0..cells {
        let pos = i.wrapping_add(start_offset) % patlen;
        let bit = data[(pos >> 4) as usize] & (0x80 >> ((pos >> 1) & 7)) != 0;
        out[*at] = if pos & 1 == 1 {
            *ctx = bit;
            bit_cell(bit)
        } else if *ctx || bit {
            Cell::Zero
        } else {
            Cell::One
        };
        *at += 1;
    }
}

/// Write `cells` weak (unformatted) cells at `out[*at..]`.
pub(super) fn write_weak(out: &mut [Cell], at: &mut usize, cells: usize) {
    for c in out.iter_mut().skip(*at).take(cells) {
        *c = Cell::Weak;
    }
    *at += cells;
}

/// Pack cells MSB-first into bytes, matching the CAPS `trackbuf` representation (`One` → 1 bit).
pub(super) fn pack(cells: &[Cell]) -> Vec<u8> {
    let mut out = vec![0u8; cells.len().div_ceil(8)];
    for (i, c) in cells.iter().enumerate() {
        if *c == Cell::One {
            out[i >> 3] |= 0x80 >> (i & 7);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mfm(data: &[u8], cells: u32) -> Vec<Cell> {
        let mut out = vec![Cell::Zero; cells as usize];
        let (mut at, mut ctx) = (0, false);
        write_mfm(
            &mut out,
            &mut at,
            data,
            0,
            8 * data.len() as u32,
            cells,
            &mut ctx,
        );
        out
    }

    // Independent MFM facts: encoding all-zero data gives clock cells (packs to 0xAA); encoding
    // all-ones data gives data cells (packs to 0x55). These come from the MFM rule, not our code.
    #[test]
    fn mfm_of_zero_bytes_is_the_clock_pattern() {
        assert_eq!(pack(&mfm(&[0x00], 16)), vec![0xAA, 0xAA]);
    }

    #[test]
    fn mfm_of_one_bytes_is_the_data_pattern() {
        assert_eq!(pack(&mfm(&[0xFF], 16)), vec![0x55, 0x55]);
    }

    #[test]
    fn raw_copies_bits_msb_first_and_sets_context() {
        let mut out = vec![Cell::Zero; 4];
        let (mut at, mut ctx) = (0, false);
        write_raw(&mut out, &mut at, &[0b1011_0000], 4, &mut ctx);
        assert_eq!(out, vec![Cell::One, Cell::Zero, Cell::One, Cell::One]);
        assert!(ctx); // last written bit was 1
    }
}
