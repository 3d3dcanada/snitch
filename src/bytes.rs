//! Bounds-checked reads over untrusted bytes. Every parser in this crate goes through these, so a
//! length out of a hostile file becomes a `None` and never a panic.

pub fn slice(b: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(len)?)
}

pub fn be16(b: &[u8], at: usize) -> Option<u16> {
    let s = slice(b, at, 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

pub fn be32(b: &[u8], at: usize) -> Option<u32> {
    let s = slice(b, at, 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

pub fn be64(b: &[u8], at: usize) -> Option<u64> {
    let s = slice(b, at, 8)?;
    Some(u64::from_be_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

pub fn le16(b: &[u8], at: usize) -> Option<u16> {
    be16(b, at).map(u16::swap_bytes)
}

pub fn le32(b: &[u8], at: usize) -> Option<u32> {
    be32(b, at).map(u32::swap_bytes)
}

/// A big-endian unsigned integer of 0, 1, 2, 4 or 8 bytes, which is how `iloc` stores its fields.
pub fn be_uint(b: &[u8], at: usize, size: usize) -> Option<u64> {
    match size {
        0 => Some(0),
        1 => b.get(at).map(|v| u64::from(*v)),
        2 => be16(b, at).map(u64::from),
        4 => be32(b, at).map(u64::from),
        8 => be64(b, at),
        _ => None,
    }
}

pub fn fourcc(b: &[u8], at: usize) -> Option<[u8; 4]> {
    let s = slice(b, at, 4)?;
    Some([s[0], s[1], s[2], s[3]])
}

pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    find(hay, needle).is_some()
}

pub fn all_zero(b: &[u8]) -> bool {
    b.iter().all(|v| *v == 0)
}

/// Text up to the first NUL.
pub fn until_nul(b: &[u8]) -> &[u8] {
    &b[..b.iter().position(|v| *v == 0).unwrap_or(b.len())]
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for part in data.chunks(3) {
        let n = (u32::from(part[0]) << 16)
            | (u32::from(*part.get(1).unwrap_or(&0)) << 8)
            | u32::from(*part.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= part.len() {
                out.push(B64[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Decode base64, ignoring white space. `None` on anything that is not base64.
pub fn base64_decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut ended = false;
    for &c in text {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                ended = true;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        if ended {
            return None;
        }
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_goes_both_ways() {
        for text in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            let coded = base64_encode(text.as_bytes());
            assert_eq!(base64_decode(coded.as_bytes()).unwrap(), text.as_bytes());
        }
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_decode(b"not*base64"), None);
    }

    #[test]
    fn a_read_past_the_end_is_none() {
        assert_eq!(be32(&[1, 2, 3], 0), None);
        assert_eq!(slice(&[1, 2, 3], usize::MAX, 2), None);
        assert_eq!(le16(&[1, 2], 0), Some(0x0201));
    }
}
