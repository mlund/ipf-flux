// SPDX-License-Identifier: BSD-3-Clause
//! IPF container walk: a stream of records `{id, len, crc}` (all big-endian) starting with the
//! canonical `CAPS` record. Every record's CRC is validated (header with its own CRC field
//! zeroed; `DATA` additionally carries a trailing payload with its own CRC). Clean-room from the
//! MAME `ipf_dsk.cpp` layout — see `docs/ipf-port-plan.md`. `INFO` gives geometry; each `IMGE`
//! track descriptor is paired with its `DATA` block-stream payload by a shared key.

use super::crc::crc32;
use super::{ImageInfo, IpfError};
use alloc::collections::BTreeMap;
#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
use core::ops::Range;

const RECORD_HEADER: usize = 12; // id(4) + len(4) + crc(4)

// INFO body field offsets (big-endian u32), after the 12-byte record header.
const INFO_MIN_CYL: usize = 24;
const INFO_MAX_CYL: usize = 28;
const INFO_MIN_HEAD: usize = 32;
const INFO_MAX_HEAD: usize = 36;

// IMGE body field offsets. size_cells is the header's bit length (0 marks an unformatted track);
// the DATA key pairs this track with its block-stream payload. (Pinned against real images + the
// libcapsimage oracle: cyl/head at 0/4, block_count at 40, DATA key at 52.)
const IMGE_CYL: usize = 0;
const IMGE_HEAD: usize = 4;
const IMGE_TIMING_TYPE: usize = 8; // per-density timing scheme (2 = uniform, 3–9 variable)
const IMGE_INDEX_CELLS: usize = 24; // index cell offset; variable-density tracks rotate by it
const IMGE_SIZE_CELLS: usize = 36;
const IMGE_BLOCK_COUNT: usize = 40;
const IMGE_DATA_KEY: usize = 52;
const IMGE_MIN_LEN: usize = IMGE_DATA_KEY + 4;

// DATA body: data_size(4) at 0, data_size_bits(4) at 4, payload CRC(4) at 8, key(4) at 12.
const DATA_SIZE: usize = 0;
const DATA_CRC: usize = 8;
const DATA_KEY: usize = 12;
const DATA_MIN_LEN: usize = DATA_KEY + 4;

/// A per-track descriptor: the IMGE header fields plus the byte range of its `DATA` block-stream
/// payload within the image. `payload` is `0..0` for a track with no matching `DATA`.
pub(super) struct TrackDesc {
    pub cyl: u32,
    pub head: u32,
    /// Track length in bit-cells from the IMGE header; 0 for an unformatted track.
    pub size_cells: u32,
    /// Per-density timing scheme (2 = uniform, 3–9 variable).
    pub timing_type: u32,
    /// Index cell offset; variable-density tracks are rotated left so this becomes cell 0.
    pub index_cells: u32,
    pub block_count: u32,
    pub payload: Range<usize>,
}

/// Everything a single container walk yields.
pub(super) struct Scanned {
    pub info: ImageInfo,
    pub tracks: Vec<TrackDesc>,
}

/// IMGE header fields captured during the walk, before pairing with a `DATA` payload.
struct RawImge {
    cyl: u32,
    head: u32,
    size_cells: u32,
    timing_type: u32,
    index_cells: u32,
    block_count: u32,
    data_key: u32,
}

/// Walk the container, validating every CRC; return the geometry and per-track descriptors.
pub(super) fn scan(buf: &[u8]) -> Result<Scanned, IpfError> {
    let mut info: Option<ImageInfo> = None;
    let mut imges: Vec<RawImge> = Vec::new();
    let mut payloads: BTreeMap<u32, Range<usize>> = BTreeMap::new();
    let mut off = 0usize;
    let mut first = true;

    while off < buf.len() {
        let rec = &buf[off..];
        if rec.len() < RECORD_HEADER {
            return Err(IpfError::Truncated);
        }
        let id: [u8; 4] = rec[0..4].try_into().unwrap();
        let len = be_u32(rec, 4) as usize;
        let crc = be_u32(rec, 8);
        if len < RECORD_HEADER || len > rec.len() {
            return Err(IpfError::Truncated);
        }
        if record_crc(&buf[off..off + len]) != crc {
            return Err(IpfError::BadCrc);
        }
        let body = &buf[off + RECORD_HEADER..off + len];

        if first {
            if &id != b"CAPS" {
                return Err(IpfError::BadSignature);
            }
            first = false;
            off += len;
            continue;
        }

        let mut advance = len;
        match &id {
            b"INFO" => info = Some(read_info(body)?),
            b"IMGE" => imges.push(read_imge(body)?),
            b"DATA" => {
                let payload_start = off + len;
                let size = validate_payload(buf, payload_start, body)?;
                payloads.insert(be_u32(body, DATA_KEY), payload_start..payload_start + size);
                advance += size;
            }
            _ => return Err(IpfError::UnknownRecord(id)),
        }
        off += advance;
    }

    let tracks = imges
        .into_iter()
        .map(|i| TrackDesc {
            cyl: i.cyl,
            head: i.head,
            size_cells: i.size_cells,
            timing_type: i.timing_type,
            index_cells: i.index_cells,
            block_count: i.block_count,
            payload: payloads.get(&i.data_key).cloned().unwrap_or(0..0),
        })
        .collect();

    Ok(Scanned {
        info: info.ok_or(IpfError::MissingInfo)?,
        tracks,
    })
}

/// Read the four geometry fields from an `INFO` body.
fn read_info(body: &[u8]) -> Result<ImageInfo, IpfError> {
    if body.len() < INFO_MAX_HEAD + 4 {
        return Err(IpfError::Short);
    }
    Ok(ImageInfo {
        min_cyl: be_u32(body, INFO_MIN_CYL),
        max_cyl: be_u32(body, INFO_MAX_CYL),
        min_head: be_u32(body, INFO_MIN_HEAD),
        max_head: be_u32(body, INFO_MAX_HEAD),
    })
}

/// Read the geometry, block count, and DATA key from an `IMGE` body.
fn read_imge(body: &[u8]) -> Result<RawImge, IpfError> {
    if body.len() < IMGE_MIN_LEN {
        return Err(IpfError::Short);
    }
    Ok(RawImge {
        cyl: be_u32(body, IMGE_CYL),
        head: be_u32(body, IMGE_HEAD),
        size_cells: be_u32(body, IMGE_SIZE_CELLS),
        timing_type: be_u32(body, IMGE_TIMING_TYPE),
        index_cells: be_u32(body, IMGE_INDEX_CELLS),
        block_count: be_u32(body, IMGE_BLOCK_COUNT),
        data_key: be_u32(body, IMGE_DATA_KEY),
    })
}

/// Verify a `DATA` record's trailing payload against its stored CRC; return the payload length so
/// the caller can advance past it.
fn validate_payload(buf: &[u8], payload_start: usize, body: &[u8]) -> Result<usize, IpfError> {
    if body.len() < DATA_MIN_LEN {
        return Err(IpfError::Short);
    }
    let size = be_u32(body, DATA_SIZE) as usize;
    let stored = be_u32(body, DATA_CRC);
    let end = payload_start.checked_add(size).ok_or(IpfError::Truncated)?;
    let payload = buf.get(payload_start..end).ok_or(IpfError::Truncated)?;
    if crc32(payload) != stored {
        return Err(IpfError::BadCrc);
    }
    Ok(size)
}

/// CRC-32 of a record with its own 4-byte CRC field (bytes 8..12) treated as zero.
fn record_crc(rec: &[u8]) -> u32 {
    let mut tmp = rec.to_vec();
    tmp[8..12].fill(0);
    crc32(&tmp)
}

/// Big-endian u32 at `offset`; the caller guarantees `slice[offset..offset+4]` is in range.
pub(super) fn be_u32(slice: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(slice[offset..offset + 4].try_into().unwrap())
}
