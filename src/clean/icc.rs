//! Colour profiles stay. What some of them say about one particular screen does not.

use crate::bytes::{be32, slice};

/// The make, model and serial number of a screen, and free notes that calibration programs leave.
const GO: [&[u8]; 2] = [b"mmod", b"meta"];

/// Is this something a colour engine can read at all?
pub(super) fn usable(data: &[u8]) -> bool {
    let Some(count) = be32(data, 128).map(|c| c as usize) else {
        return false;
    };
    slice(data, 36, 4) == Some(b"acsp")
        && count <= 200
        && (0..count).all(|i| {
            let e = 132 + i * 12;
            match (be32(data, e + 4), be32(data, e + 8)) {
                (Some(at), Some(len)) => slice(data, at as usize, len as usize).is_some(),
                _ => false,
            }
        })
}

/// The profile without the parts that name a device. `None` when there is nothing to take out.
pub(super) fn clean(data: &[u8]) -> Option<Vec<u8>> {
    let count = be32(data, 128)? as usize;
    let entry = |i: usize| -> Option<(&[u8], usize, usize)> {
        let e = 132 + i * 12;
        Some((
            slice(data, e, 4)?,
            be32(data, e + 4)? as usize,
            be32(data, e + 8)? as usize,
        ))
    };
    let all: Vec<_> = (0..count).filter_map(entry).collect();
    let end = all
        .iter()
        .map(|e| e.1 + e.2)
        .max()
        .unwrap_or(132)
        .max(132 + count * 12);
    let keep: Vec<_> = all.iter().filter(|e| !GO.contains(&e.0)).collect();
    if keep.len() == all.len() && data.len() <= end + 3 {
        return None;
    }
    let mut out = data.get(..128)?.to_vec();
    out.extend_from_slice(&(keep.len() as u32).to_be_bytes());
    out.resize(132 + keep.len() * 12, 0);
    let mut placed: Vec<(usize, usize, usize)> = Vec::new();
    for (i, (name, at, len)) in keep.into_iter().enumerate() {
        // The three colour curves often share one block. They still do afterwards.
        let new = match placed.iter().find(|p| p.0 == *at && p.1 == *len) {
            Some(p) => p.2,
            None => {
                let new = out.len();
                out.extend_from_slice(slice(data, *at, *len)?);
                out.resize(out.len().next_multiple_of(4), 0);
                placed.push((*at, *len, new));
                new
            }
        };
        let e = 132 + i * 12;
        out[e..e + 4].copy_from_slice(name);
        out[e + 4..e + 8].copy_from_slice(&(new as u32).to_be_bytes());
        out[e + 8..e + 12].copy_from_slice(&(*len as u32).to_be_bytes());
    }
    let size = out.len() as u32;
    out[..4].copy_from_slice(&size.to_be_bytes());
    // The checksum no longer fits. All zeros is the way to say it was not computed.
    out[84..100].fill(0);
    Some(out)
}
