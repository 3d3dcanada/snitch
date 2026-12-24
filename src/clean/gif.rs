//! GIF: a row of blocks. Pictures, timing and the loop count stay.

use super::{Options, icc};
use crate::bytes::slice;

/// Where the length-prefixed blocks that start here end.
fn skip(data: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = usize::from(*data.get(at)?);
        at += 1 + len;
        if len == 0 {
            return Some(at);
        }
    }
}

/// Is this extension worth keeping? Timing, the loop, and a colour profile that can be read.
fn wanted(block: &[u8], options: &Options) -> bool {
    let body = &block[2..];
    match block[1] {
        0xF9 => body.len() == 6 && body[0] == 4,
        0xFF if body.len() == 17 => {
            body[1..].starts_with(b"NETSCAPE2.0") || body[1..].starts_with(b"ANIMEXTS1.0")
        }
        0xFF if body[1..].starts_with(b"ICCRGBG1012") && !options.drop_profile => {
            let mut profile = Vec::new();
            let mut at = 12;
            while let Some(len) = body.get(at).map(|l| usize::from(*l)).filter(|l| *l > 0) {
                profile.extend_from_slice(slice(body, at + 1, len).unwrap_or_default());
                at += 1 + len;
            }
            icc::usable(&profile) && icc::clean(&profile).is_none()
        }
        _ => false,
    }
}

pub(super) fn clean(data: &[u8], options: &Options) -> Result<Vec<u8>, String> {
    let bad = || String::from("the GIF is damaged or cut short");
    let table = |flags: u8| {
        if flags & 0x80 == 0 {
            0
        } else {
            3 << ((flags & 7) + 1)
        }
    };
    let mut at = 13 + table(*data.get(10).ok_or_else(bad)?);
    let mut out = data.get(..at).ok_or_else(bad)?.to_vec();
    // A timing block belongs to the picture behind it, so it waits until that turns out to stay.
    let mut timing: &[u8] = &[];
    loop {
        match *data.get(at).ok_or_else(bad)? {
            0x3B => {
                out.push(0x3B);
                return Ok(out);
            }
            0x2C => {
                let flags = *data.get(at + 9).ok_or_else(bad)?;
                let end = skip(data, at + 11 + table(flags)).ok_or_else(bad)?;
                out.extend_from_slice(timing);
                out.extend_from_slice(&data[at..end]);
                timing = &[];
                at = end;
            }
            0x21 => {
                let end = skip(data, at + 2).ok_or_else(bad)?;
                let block = &data[at..end];
                if wanted(block, options) {
                    if block[1] == 0xF9 {
                        timing = block;
                    } else {
                        out.extend_from_slice(block);
                    }
                } else if block[1] == 0x01 {
                    // Text drawn by the viewer. No viewer does, and its timing goes with it.
                    timing = &[];
                }
                at = end;
            }
            _ => return Err(bad()),
        }
    }
}
