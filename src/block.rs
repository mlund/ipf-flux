// SPDX-License-Identifier: BSD-3-Clause
//! The `DATA` payload begins with `block_count` fixed 32-byte block descriptors, one per sector,
//! each pointing (via byte offsets) at data and gap cell streams. This module expands one block:
//! its data stream (raw / MFM / weak elements) then its gap. Ported from MAME's `generate_block*`
//! (BSD). Offsets pinned against real payloads + the libcapsimage oracle.

use super::IpfError;
use super::chunk::be_u32;
use super::mfm::{self, Cell};

/// Minimum cell margin either side of an index-aligned splice hint for it to be used instead of a
/// gap type's default splice position (MAME's `>= 16` / `< gap_cells - 16` guards).
const SPLICE_MARGIN: u32 = 16;

const DESC: usize = 32;
const B_DATA_CELLS: usize = 0;
const B_GAP_CELLS: usize = 4;
const B_GAP_DESC_OFF: usize = 8; // offset of the gap description stream (gap types 1–3)
const B_GAP_TYPE: usize = 20;
const B_GAP_PATTERN: usize = 24;
const B_DATA_DESC_OFF: usize = 28;

/// Gaps shorter than 8 cells are dropped, changing the real track size — a reference quirk.
const fn effective_gap(gap_cells: u32) -> u32 {
    if gap_cells < 8 { 0 } else { gap_cells }
}

/// Largest cell count we accept for one track. A real revolution is ~100k cells (DD) to ~200k
/// (HD); this ~10× ceiling rejects a crafted descriptor whose data/weak counts would otherwise
/// drive a multi-gigabyte allocation from a tiny file, while admitting every real disk.
const MAX_TRACK_CELLS: u32 = 2_000_000;

/// Σ over blocks of data + (effective) gap cells — the real track length. Rejects a malformed
/// descriptor whose counts overflow or exceed [`MAX_TRACK_CELLS`] instead of allocating on them.
pub(super) fn compute_size_cells(payload: &[u8], count: u32) -> Result<u32, IpfError> {
    let count = count as usize;
    // `count * DESC` can itself overflow `usize` on a 32-bit target for a hostile `block_count`.
    let Some(descriptors_len) = count.checked_mul(DESC) else {
        return Err(IpfError::Short);
    };
    if payload.len() < descriptors_len {
        return Err(IpfError::Short);
    }
    let mut size = 0u32;
    for i in 0..count {
        let o = i * DESC;
        let block = be_u32(payload, o + B_DATA_CELLS)
            .checked_add(effective_gap(be_u32(payload, o + B_GAP_CELLS)))
            .ok_or(IpfError::MalformedStream)?;
        size = size
            .checked_add(block)
            .filter(|&s| s <= MAX_TRACK_CELLS)
            .ok_or(IpfError::MalformedStream)?;
    }
    Ok(size)
}

/// Where a decoded block landed in the track, in cell coordinates.
pub(super) struct BlockPos {
    /// The block's write-splice (overlap) cell.
    pub splice: usize,
    /// The block's gap-start cell (its timing regions are keyed here for variable-density tracks).
    pub gap: usize,
}

/// The `ipos` sentinel for every block but the last: no index-aligned splice, so each gap type
/// falls back to its default splice position (matching MAME's `0xffffffff`).
pub(super) const IPOS_NONE: u32 = u32::MAX;

/// Expand block `idx` into `track`, advancing `pos` past it; return where it landed. `ipos` is the
/// index-aligned splice cell for the last block (`size_cells - index_cells`) or [`IPOS_NONE`].
pub(super) fn generate_block(
    payload: &[u8],
    idx: usize,
    ipos: u32,
    track: &mut [Cell],
    pos: &mut usize,
    ctx: &mut bool,
) -> Result<BlockPos, IpfError> {
    let o = idx * DESC;
    let data_cells = be_u32(payload, o + B_DATA_CELLS) as usize;
    let gap_cells = effective_gap(be_u32(payload, o + B_GAP_CELLS));

    let data_pos = *pos;
    let gap_pos = data_pos + data_cells;
    *pos = gap_pos + gap_cells as usize;
    if *pos > track.len() {
        return Err(IpfError::MalformedStream);
    }

    let data_off = be_u32(payload, o + B_DATA_DESC_OFF) as usize;
    let stream = payload.get(data_off..).ok_or(IpfError::MalformedStream)?;
    generate_block_data(stream, &mut track[data_pos..gap_pos], ctx)?;

    let gap_type = be_u32(payload, o + B_GAP_TYPE);
    let pattern = (be_u32(payload, o + B_GAP_PATTERN) & 0xff) as u8;
    let gap_stream = payload
        .get(be_u32(payload, o + B_GAP_DESC_OFF) as usize..)
        .unwrap_or(&[]);
    // The splice-position hint is relative to the gap start (MAME: `ipos > gpos ? ipos-gpos : 0`).
    let gap_ipos = ipos.saturating_sub(gap_pos as u32);
    let splice = generate_block_gap(
        gap_type,
        &mut track[gap_pos..],
        gap_cells,
        pattern,
        gap_stream,
        gap_ipos,
        ctx,
    )?;
    Ok(BlockPos {
        splice: splice as usize + gap_pos,
        gap: gap_pos,
    })
}

/// Read one data/gap stream element header at `*pos`: its `kind` (low 5 bits) and big-endian
/// parameter (`val >> 5` bytes wide), advancing `*pos` past both. The stream-bounds guard lives
/// here, shared by every element walk.
fn next_element(stream: &[u8], pos: &mut usize) -> Result<(u8, u32), IpfError> {
    let val = *stream.get(*pos).ok_or(IpfError::MalformedStream)?;
    *pos += 1;
    let nbytes = (val >> 5) as usize;
    if nbytes > stream.len() - *pos {
        return Err(IpfError::MalformedStream);
    }
    Ok((val & 0x1f, rb(stream, pos, nbytes)))
}

/// Decode a data stream (raw / MFM / weak elements) into exactly `out.len()` cells.
fn generate_block_data(stream: &[u8], out: &mut [Cell], ctx: &mut bool) -> Result<(), IpfError> {
    let (mut d, mut at) = (0usize, 0usize);
    loop {
        let (kind, param) = next_element(stream, &mut d)?;
        let param = param as usize;
        let tleft = out.len() - at;
        match kind {
            0 => {
                return if at == out.len() {
                    Ok(())
                } else {
                    Err(IpfError::MalformedStream)
                };
            }
            1 => {
                // Raw bytes: `param` source bytes → 8·param cells.
                if 8 * param > tleft || param > stream.len() - d {
                    return Err(IpfError::MalformedStream);
                }
                mfm::write_raw(out, &mut at, &stream[d..], 8 * param, ctx);
                d += param;
            }
            2 | 3 => {
                // MFM-decoded data/gap bytes: `param` source bytes → 16·param cells.
                if 16 * param > tleft || param > stream.len() - d {
                    return Err(IpfError::MalformedStream);
                }
                mfm::write_mfm(
                    out,
                    &mut at,
                    &stream[d..],
                    0,
                    8 * param as u32,
                    16 * param as u32,
                    ctx,
                );
                d += param;
            }
            5 => {
                // Weak bytes: 16·param cells, no source bytes.
                if 16 * param > tleft {
                    return Err(IpfError::MalformedStream);
                }
                mfm::write_weak(out, &mut at, 16 * param);
                *ctx = false;
            }
            _ => return Err(IpfError::MalformedStream),
        }
    }
}

/// Dispatch gap generation, returning the block's write-splice cell (relative to the gap start).
/// Type 0 fills the gap from a repeating pattern byte; types 1–3 fill it from a *gap description*
/// stream (forward, backward, or both meeting at the splice). `ipos` is the index-aligned splice
/// hint (in range only for the last block of an index-rotated track): when it lands inside the gap
/// it becomes the splice, otherwise each type uses its default position. Empty gaps write nothing.
fn generate_block_gap(
    gap_type: u32,
    gap: &mut [Cell],
    gap_cells: u32,
    pattern: u8,
    stream: &[u8],
    ipos: u32,
    ctx: &mut bool,
) -> Result<u32, IpfError> {
    if gap_cells == 0 {
        return Ok(0);
    }
    match gap_type {
        0 => {
            // Type 0's bound is inclusive (`ipos + 16 <= gap_cells`), unlike the strict
            // `hint_inside` used by types 1–3 — a deliberate MAME distinction, not drift.
            // `saturating_add` (vs MAME's wrapping `ipos+16`) keeps the huge `IPOS_NONE` sentinel
            // from ever wrapping small and passing this test — equivalent for every in-range hint.
            let spos = if ipos >= SPLICE_MARGIN && ipos.saturating_add(SPLICE_MARGIN) <= gap_cells {
                ipos
            } else {
                gap_cells >> 1
            };
            Ok(generate_block_gap_0(gap, gap_cells, pattern, spos, ctx))
        }
        1 => {
            generate_gap_from_description(stream, gap, gap_cells, true, ctx)?;
            // Forward gap: splice at the hint if it lands inside, else the start.
            Ok(if hint_inside(ipos, gap_cells) {
                ipos
            } else {
                0
            })
        }
        2 => {
            generate_gap_from_description(stream, gap, gap_cells, false, ctx)?;
            // Backward gap: splice at the hint if it lands inside, else the end.
            Ok(if hint_inside(ipos, gap_cells) {
                ipos
            } else {
                gap_cells
            })
        }
        3 => generate_block_gap_3(gap, gap_cells, stream, ipos, ctx),
        other => Err(IpfError::UnsupportedGapType(other)),
    }
}

/// Whether an index-aligned splice hint lands strictly inside a gap (MAME's `ipos < gap_cells-16`,
/// with at least 16 cells of margin either side). `saturating_add` keeps the huge [`IPOS_NONE`]
/// sentinel from wrapping into range; equivalent to the reference test for every valid hint.
const fn hint_inside(ipos: u32, gap_cells: u32) -> bool {
    ipos >= SPLICE_MARGIN && ipos.saturating_add(SPLICE_MARGIN) < gap_cells
}

/// A type-3 gap: a forward (pre-splice) description then a backward (post-splice) one, meeting at
/// the splice. Ports `generate_block_gap_3`, but matches libcapsimage rather than MAME at the
/// meeting point: MAME inserts a hard `0` cell between the two halves when `gap_cells` is odd;
/// libcapsimage does not, so the backward half simply covers `gap_cells - spos` cells. (Verified
/// against the oracle on odd-length type-3 gaps, e.g. StoneAge.)
fn generate_block_gap_3(
    gap: &mut [Cell],
    gap_cells: u32,
    stream: &[u8],
    ipos: u32,
    ctx: &mut bool,
) -> Result<u32, IpfError> {
    let (presize, post_start) = gap_reserved_size(stream)?;
    let post_stream = stream.get(post_start..).unwrap_or(&[]);
    let (postsize, _) = gap_reserved_size(post_stream)?;
    let sum = presize
        .checked_add(postsize)
        .ok_or(IpfError::MalformedStream)?;
    if sum > gap_cells {
        return Err(IpfError::MalformedStream);
    }
    // The index-aligned hint wins when it lands inside the gap. Otherwise, when only the forward
    // description has a slack pattern, it owns all space not reserved by the backward description.
    // If both sides can absorb slack (or neither can), split it evenly around the reserved halves.
    // `presize <= sum <= gap_cells <= gap.len()`, so `spos` indexes within the gap either way.
    let spos = if hint_inside(ipos, gap_cells) {
        ipos
    } else if has_slack_pattern(stream) && !has_slack_pattern(post_stream) {
        gap_cells - postsize
    } else {
        presize + (gap_cells - sum) / 2
    };
    generate_gap_from_description(stream, &mut gap[..spos as usize], spos, true, ctx)?;
    let post_size = gap_cells
        .checked_sub(spos)
        .ok_or(IpfError::MalformedStream)?;
    generate_gap_from_description(
        post_stream,
        gap.get_mut(spos as usize..)
            .ok_or(IpfError::MalformedStream)?,
        post_size,
        false,
        ctx,
    )?;
    Ok(spos)
}

/// Sum the fixed-size runs a gap description reserves (without writing), and return the byte
/// position just past the description's end marker. Ports `gap_description_to_reserved_size`.
fn gap_reserved_size(stream: &[u8]) -> Result<(u32, usize), IpfError> {
    let mut pos = 0usize;
    let mut res = 0u32;
    loop {
        let (kind, param) = next_element(stream, &mut pos)?;
        match kind {
            0 => return Ok((res, pos)),
            // Checked (MAME wraps u32): a real gap is tiny, so an overflow here means malformed
            // input — and reserved sizes must stay trustworthy for the callers' bounds checks.
            1 => {
                res = param
                    .checked_mul(2)
                    .and_then(|v| res.checked_add(v))
                    .ok_or(IpfError::MalformedStream)?;
            }
            2 => pos += (param as usize).div_ceil(8),
            _ => return Err(IpfError::MalformedStream),
        }
    }
}

/// Whether a forward gap description carries a *slack* pattern — a pattern element not immediately
/// preceded by a sized run. libcapsimage lets such a pattern absorb the gap's unreserved remainder,
/// so a preceding reserved pattern must then write only its own run rather than extending to the
/// end. MAME's `ipf_dsk` never supported this (it rejects the second pattern), so decoding the disks
/// that use it — e.g. some Eclipse titles — is a deliberate divergence toward libcapsimage.
fn has_slack_pattern(stream: &[u8]) -> bool {
    let mut pos = 0usize;
    let mut sized = false; // the previous element was a sized run
    loop {
        let Ok((kind, param)) = next_element(stream, &mut pos) else {
            return false;
        };
        match kind {
            0 => return false,
            1 => sized = true,
            2 => {
                if !sized {
                    return true;
                }
                sized = false;
                pos += (param as usize).div_ceil(8); // skip the pattern bytes
            }
            _ => return false,
        }
    }
}

/// Emit `size` gap cells into `out` from a gap description: a stream of sized runs (element 1) and
/// MFM-encoded patterns (element 2). `pre` places an unsized pattern at the front (forward gap);
/// otherwise at the back (backward gap). Ports `generate_gap_from_description`.
fn generate_gap_from_description(
    stream: &[u8],
    out: &mut [Cell],
    size: u32,
    pre: bool,
    ctx: &mut bool,
) -> Result<(), IpfError> {
    let (res_size, _) = gap_reserved_size(stream)?;
    if res_size > size {
        return Err(IpfError::MalformedStream);
    }
    // A forward slack pattern fills the unreserved remainder itself, so reserved patterns must not
    // also extend to the gap end (see [`has_slack_pattern`]).
    let slack = pre && has_slack_pattern(stream);
    let mut pos = 0usize; // read cursor in `stream`
    let mut at = 0usize; // write cursor in `out`
    let mut written = 0u32; // cells emitted so far
    let mut block_size = 0u32; // pending sized run
    let mut pattern = [0u8; 16];

    loop {
        let (kind, param) = next_element(stream, &mut pos)?;
        match kind {
            0 => {
                return if written == size {
                    Ok(())
                } else {
                    Err(IpfError::MalformedStream)
                };
            }
            1 => {
                if block_size != 0 {
                    return Err(IpfError::MalformedStream);
                }
                block_size = param.checked_mul(2).ok_or(IpfError::MalformedStream)?;
            }
            2 => {
                let pattern_size = param;
                // A zero-bit pattern would make `write_mfm` divide by `patlen = pattern_size * 2`.
                let pbytes = (pattern_size as usize).div_ceil(8);
                if pattern_size == 0
                    || pattern_size as usize > pattern.len() * 8
                    || pbytes > stream.len() - pos
                {
                    return Err(IpfError::MalformedStream);
                }
                pattern[..pbytes].copy_from_slice(&stream[pos..pos + pbytes]);
                pos += pbytes;

                // `res_size <= size` and `written <= size` are invariants here, so the plain
                // subtractions below can't underflow; the one difference that could
                // (`res_size - block_size`) is `checked_sub`.
                let run = if pre {
                    if block_size == 0 {
                        // A slack pattern (no preceding sized run) fills the remainder of the gap.
                        size - written
                    } else if !slack && written.checked_add(block_size) == Some(res_size) {
                        // The last reserved block extends to the end — unless a later slack pattern
                        // will fill that remainder instead.
                        size - written
                    } else {
                        block_size
                    }
                } else if written == 0 && block_size != 0 && res_size != size {
                    res_size
                        .checked_sub(block_size)
                        .and_then(|d| size.checked_sub(d))
                        .ok_or(IpfError::MalformedStream)?
                } else if block_size == 0 {
                    size - res_size
                } else {
                    block_size
                };
                // `run` fits in both the remaining gap and the output slice (guards against a
                // crafted stream inflating a run past either).
                if run > size - written || run as usize > out.len() - at {
                    return Err(IpfError::MalformedStream);
                }
                // Forward runs read the pattern from bit 0; backward runs anchor it to the run end.
                let offset = if pre { 0 } else { run.wrapping_neg() };
                mfm::write_mfm(out, &mut at, &pattern, offset, pattern_size, run, ctx);
                written += run;
                block_size = 0;
            }
            _ => return Err(IpfError::MalformedStream),
        }
    }
}

/// Type-0 gap: the `pattern` byte MFM-encoded across `gap_cells`, split at `spos` (the splice —
/// the gap centre by default, or the index-aligned hint for the last block of a rotated track).
fn generate_block_gap_0(
    gap: &mut [Cell],
    gap_cells: u32,
    pattern: u8,
    spos: u32,
    ctx: &mut bool,
) -> u32 {
    let pat = [pattern];
    let mut at = 0usize;
    mfm::write_mfm(gap, &mut at, &pat, 0, 8, spos, ctx);
    let mut delta = 0u32;
    if gap_cells & 1 == 1 {
        gap[at] = Cell::Zero;
        at += 1;
        delta = 1;
    }
    let tail_off = spos.wrapping_add(delta).wrapping_sub(gap_cells);
    mfm::write_mfm(
        gap,
        &mut at,
        &pat,
        tail_off,
        8,
        gap_cells - spos - delta,
        ctx,
    );
    spos
}

/// Read `count` big-endian bytes from `p` at `*cur`, advancing it. Caller has bounds-checked.
fn rb(p: &[u8], cur: &mut usize, count: usize) -> u32 {
    let mut v = 0u32;
    for _ in 0..count {
        v = (v << 8) | u32::from(p[*cur]);
        *cur += 1;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    // A kind-2 gap-pattern element with a zero-length pattern (param 0) would make `write_mfm`
    // evaluate `pos % 0` — a divide-by-zero triggerable from a crafted `.ipf`. Reject it instead.
    #[test]
    fn gap_pattern_rejects_zero_length_pattern() {
        let mut out = vec![Cell::Zero; 8];
        let mut ctx = false;
        let r = generate_gap_from_description(&[0x02, 0x00], &mut out, 8, true, &mut ctx);
        assert!(matches!(r, Err(IpfError::MalformedStream)));
    }

    // A descriptor claiming far more cells than any real track (~200k) must be rejected before it
    // drives a multi-gigabyte allocation — not summed into a huge `size_cells`.
    #[test]
    fn compute_size_cells_rejects_oversize_track() {
        let mut desc = [0u8; DESC];
        desc[B_DATA_CELLS..B_DATA_CELLS + 4].copy_from_slice(&(MAX_TRACK_CELLS + 1).to_be_bytes());
        assert!(matches!(
            compute_size_cells(&desc, 1),
            Err(IpfError::MalformedStream)
        ));
    }

    #[test]
    fn type_3_forward_slack_owns_all_unreserved_cells() {
        // Forward: an unsized pattern. Backward: an 8-cell reserved run and its pattern.
        let stream = [
            0x22, 0x08, 0x4e, 0x00, // pre pattern + end
            0x21, 0x04, 0x22, 0x08, 0x00, 0x00, // post run + pattern + end
        ];
        let mut gap = [Cell::Zero; 32];
        let mut ctx = false;
        let splice = generate_block_gap_3(&mut gap, 32, &stream, IPOS_NONE, &mut ctx).unwrap();
        assert_eq!(splice, 24); // 32 cells minus the backward description's 8 reserved cells
    }

    #[test]
    fn type_3_splits_unreserved_cells_when_both_sides_absorb_slack() {
        let stream = [
            0x22, 0x08, 0x4e, 0x00, // pre slack pattern + end
            0x22, 0x08, 0x00, 0x00, // post slack pattern + end
        ];
        let mut gap = [Cell::Zero; 32];
        let mut ctx = false;
        let splice = generate_block_gap_3(&mut gap, 32, &stream, IPOS_NONE, &mut ctx).unwrap();
        assert_eq!(splice, 16);
    }
}
