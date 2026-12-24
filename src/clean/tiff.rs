//! TIFF: written anew with the tags that draw the picture. The strips and tiles are copied as
//! they are, in the order they had.

use super::{OVERLAP, Options, icc, overlap};
use crate::bytes::{be16, be32, le16, le32, slice};

/// Tags that decide how the stored data becomes a picture.
const KEEP: [u16; 48] = [
    0x00FE, 0x00FF, 0x0100, 0x0101, 0x0102, 0x0103, 0x0106, 0x0107, 0x0108, 0x0109, 0x010A, 0x0112,
    0x0115, 0x0116, 0x0118, 0x0119, 0x011A, 0x011B, 0x011C, 0x011E, 0x011F, 0x0122, 0x0123, 0x0124,
    0x0125, 0x0128, 0x0129, 0x012D, 0x013D, 0x013E, 0x013F, 0x0140, 0x0141, 0x0142, 0x0143, 0x014C,
    0x014E, 0x0150, 0x0152, 0x0153, 0x0154, 0x0155, 0x015B, 0x0211, 0x0212, 0x0213, 0x0214, 0x8773,
];

struct Source<'a> {
    data: &'a [u8],
    little: bool,
}

struct Tag {
    tag: u16,
    typ: u16,
    count: u32,
    value: Vec<u8>,
}

impl Source<'_> {
    fn short(&self, at: usize) -> Option<u16> {
        if self.little {
            le16(self.data, at)
        } else {
            be16(self.data, at)
        }
    }

    fn long(&self, at: usize) -> Option<u32> {
        if self.little {
            le32(self.data, at)
        } else {
            be32(self.data, at)
        }
    }

    fn put16(&self, v: u16) -> [u8; 2] {
        if self.little {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    }

    fn put32(&self, v: u32) -> [u8; 4] {
        if self.little {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    }

    /// Every range that a tag table and the tables below it take up, picture data left out.
    fn spans(&self, at: usize, depth: u8, out: &mut Vec<(usize, usize)>) -> Option<()> {
        let n = usize::from(self.short(at)?);
        out.push((at, at + 2 + n * 12));
        for e in (0..n).map(|i| at + 2 + i * 12) {
            let (tag, typ, count) = (self.short(e)?, self.short(e + 2)?, self.long(e + 4)?);
            let len = (count as usize).saturating_mul(match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            });
            let place = self.long(e + 8)? as usize;
            if len > 4 {
                out.push((place, place.saturating_add(len)));
            } else if depth < 2 && matches!(tag, 0x8769 | 0x8825 | 0xA005) {
                self.spans(place, depth + 1, out);
            }
        }
        Some(())
    }

    fn table(&self, at: usize) -> Option<(Vec<Tag>, usize)> {
        let n = usize::from(self.short(at)?);
        let mut out = Vec::new();
        for i in 0..n {
            let e = at + 2 + i * 12;
            let (tag, typ, count) = (self.short(e)?, self.short(e + 2)?, self.long(e + 4)?);
            let size = match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            };
            let len = (count as usize).checked_mul(size)?;
            let from = if len <= 4 {
                e + 8
            } else {
                self.long(e + 8)? as usize
            };
            let wanted = KEEP.contains(&tag) || matches!(tag, 0x0111 | 0x0117 | 0x0144 | 0x0145);
            if wanted {
                let value = slice(self.data, from, len)?.to_vec();
                out.push(Tag {
                    tag,
                    typ,
                    count,
                    value,
                });
            } else if matches!(tag, 0xC612 | 0x828D | 0x828E | 0x9217) {
                // Raw sensor data. An empty tag is enough of a mark.
                out.push(Tag {
                    tag,
                    typ,
                    count,
                    value: Vec::new(),
                });
            }
        }
        Some((out, self.long(at + 2 + n * 12).unwrap_or(0) as usize))
    }

    fn numbers(&self, t: &Tag) -> Option<Vec<usize>> {
        let read = |c: &[u8]| -> usize {
            let wide = c.iter().map(|b| usize::from(*b));
            if self.little {
                wide.rev().fold(0, |a, b| a << 8 | b)
            } else {
                wide.fold(0, |a, b| a << 8 | b)
            }
        };
        match t.typ {
            3 => Some(t.value.chunks_exact(2).map(read).collect()),
            4 | 13 => Some(t.value.chunks_exact(4).map(read).collect()),
            _ => None,
        }
    }
}

pub(super) fn clean(data: &[u8], options: &Options) -> Result<Vec<u8>, String> {
    const BAD: &str = "the TIFF is damaged or cut short";
    let s = Source {
        data,
        little: data.starts_with(b"II"),
    };
    let mut out = data.get(..4).ok_or(BAD)?.to_vec();
    out.extend_from_slice(&[0; 4]);
    // Where the position of the next table has to be written.
    let mut link = 4;
    let mut at = s.long(4).ok_or(BAD)? as usize;
    let mut seen = std::collections::BTreeSet::new();
    let mut pages = 0;
    let (mut kept, mut others) = (Vec::new(), Vec::new());
    while at != 0 && seen.insert(at) && seen.len() < 20_000 {
        let (tags, next) = s.table(at).ok_or(BAD)?;
        s.spans(at, 0, &mut others);
        at = next;
        let get = |tag: u16| tags.iter().find(|t| t.tag == tag);
        let first = |tag: u16| {
            get(tag)
                .and_then(|t| s.numbers(t))
                .and_then(|n| n.first().copied())
        };
        if matches!(first(0x0106), Some(32803 | 34892))
            || [0xC612, 0x828D, 0x828E, 0x9217]
                .iter()
                .any(|t| get(*t).is_some())
        {
            return Err("this is a camera raw file, which SNITCH cannot clean".into());
        }
        if first(0x0103) == Some(6) {
            return Err("an old kind of TIFF (JPEG inside, 1992) that SNITCH cannot clean".into());
        }
        // Small copies of the page before.
        if pages > 0 && (options.single || first(0x00FE).unwrap_or(0) & 1 == 1) {
            continue;
        }
        let (strips, sizes) = match (get(0x0111), get(0x0117), get(0x0144), get(0x0145)) {
            (Some(a), Some(b), _, _) | (_, _, Some(a), Some(b)) => (a, b),
            _ => continue,
        };
        let (places, lengths) = (s.numbers(strips).ok_or(BAD)?, s.numbers(sizes).ok_or(BAD)?);
        if places.len() != lengths.len() {
            return Err(BAD.into());
        }
        let mut new_places = Vec::with_capacity(places.len() * 4);
        for (from, len) in places.iter().zip(&lengths) {
            out.resize(out.len().next_multiple_of(2), 0);
            new_places
                .extend_from_slice(&s.put32(u32::try_from(out.len()).map_err(|e| e.to_string())?));
            out.extend_from_slice(slice(data, *from, *len).ok_or("a strip lies outside the file")?);
            kept.push((*from, *from + *len));
        }
        let mut rows: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
        for t in &tags {
            let same = |value: &[u8]| (t.tag, t.typ, t.count, value.to_vec());
            if t.tag == strips.tag {
                rows.push((t.tag, 4, t.count, new_places.clone()));
            } else if t.tag == 0x8773 {
                if options.drop_profile || !icc::usable(&t.value) {
                    continue;
                }
                let value = icc::clean(&t.value).unwrap_or_else(|| t.value.clone());
                rows.push((t.tag, 7, value.len() as u32, value));
            } else if t.tag == sizes.tag || KEEP.contains(&t.tag) {
                rows.push(same(&t.value));
            }
        }
        rows.sort_by_key(|r| r.0);
        rows.dedup_by_key(|r| r.0);
        let mut table = s.put16(rows.len() as u16).to_vec();
        for (tag, typ, count, value) in rows {
            table.extend_from_slice(&s.put16(tag));
            table.extend_from_slice(&s.put16(typ));
            table.extend_from_slice(&s.put32(count));
            if value.len() <= 4 {
                table.extend_from_slice(&value);
                table.resize(table.len() + 4 - value.len(), 0);
            } else {
                out.resize(out.len().next_multiple_of(2), 0);
                table.extend_from_slice(
                    &s.put32(u32::try_from(out.len()).map_err(|e| e.to_string())?),
                );
                out.extend_from_slice(&value);
            }
        }
        out.resize(out.len().next_multiple_of(2), 0);
        let place = s.put32(u32::try_from(out.len()).map_err(|e| e.to_string())?);
        out[link..link + 4].copy_from_slice(&place);
        link = out.len() + table.len();
        out.extend_from_slice(&table);
        out.extend_from_slice(&[0; 4]);
        pages += 1;
    }
    if overlap(&mut kept, &mut others) {
        return Err(OVERLAP.into());
    }
    if pages == 0 {
        return Err("the TIFF holds no picture".into());
    }
    Ok(out)
}
