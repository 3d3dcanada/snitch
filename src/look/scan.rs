//! The compressed data of a JPEG, followed code by code to the end.
//!
//! Nothing is turned into pixels here. The question is only whether every byte belongs to a block
//! of the picture. Bytes that do not (a text pasted in front of the end marker, or a second
//! picture whose own beginning was cut away) must never be taken for picture data.

use crate::bytes::be16;

const DAMAGED: &str = "the picture data is damaged";

/// More 8 by 8 blocks than this, in a progressive JPEG, would need more than 128 MB of memory. That
/// is a picture of 350 megapixels with full colour.
const MOST_BLOCKS: usize = 16 << 20;

/// One Huffman table.
struct Table {
    /// For every start of 9 bits: the length of the code and what it means. Zero: a longer code.
    short: Vec<(u8, u8)>,
    /// For every length: one past the last code (moved to 16 bits), and what to add to find it.
    long: [(u32, i32); 17],
    means: Vec<u8>,
}

impl Table {
    fn new(counts: &[u8], means: &[u8]) -> Option<Table> {
        let mut table = Table {
            short: vec![(0, 0); 512],
            long: [(0, 0); 17],
            means: means.to_vec(),
        };
        let (mut code, mut at) = (0usize, 0usize);
        for (i, count) in counts.iter().enumerate() {
            let (len, count) = (i + 1, usize::from(*count));
            table.long[len].1 = at as i32 - code as i32;
            for _ in 0..count {
                if code >> len != 0 {
                    return None;
                }
                if len <= 9 {
                    let from = code << (9 - len);
                    table.short[from..from + (1 << (9 - len))].fill((len as u8, means[at]));
                }
                code += 1;
                at += 1;
            }
            table.long[len].0 = (code << (16 - len)) as u32;
            code <<= 1;
        }
        Some(table)
    }
}

/// The bits of one scan. A stuffed zero behind FF is taken out, and a marker stops it.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    hold: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 56 {
            let Some(&b) = self.data.get(self.at) else {
                return;
            };
            if b == 0xFF {
                if self.data.get(self.at + 1) != Some(&0) {
                    return;
                }
                self.at += 1;
            }
            self.at += 1;
            self.hold = self.hold << 8 | u64::from(b);
            self.count += 8;
        }
    }

    fn take(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        if self.count < n {
            self.fill();
            if self.count < n {
                return Err("the picture data ends too early".into());
            }
        }
        self.count -= n;
        Ok((self.hold >> self.count) as u32 & ((1 << n) - 1))
    }

    fn code(&mut self, table: &Table) -> Result<u8, String> {
        if self.count < 16 {
            self.fill();
        }
        // The next 16 bits, with ones behind the end. No code is all ones.
        let next = if self.count >= 16 {
            (self.hold >> (self.count - 16)) as u32 & 0xFFFF
        } else {
            let gap = 16 - self.count;
            ((self.hold << gap) as u32 | ((1 << gap) - 1)) & 0xFFFF
        };
        let (mut len, mut means) = table.short[(next >> 7) as usize];
        if len == 0 {
            let long = (10..=16).find(|l| next < table.long[*l].0).ok_or(DAMAGED)?;
            let at = (next >> (16 - long)) as i32 + table.long[long].1;
            means = *usize::try_from(at)
                .ok()
                .and_then(|i| table.means.get(i))
                .ok_or(DAMAGED)?;
            len = long as u8;
        }
        if u32::from(len) > self.count {
            return Err("the picture data ends too early".into());
        }
        self.count -= u32::from(len);
        Ok(means)
    }

    /// Bytes that were loaded and not used, and then everything up to the next marker.
    fn unused(&mut self) -> usize {
        let mut left = 0;
        loop {
            for i in 0..self.count / 8 {
                // Some cameras fill up with zeros or ones.
                left += usize::from(!matches!((self.hold >> (i * 8)) as u8, 0 | 0xFF));
            }
            self.count = 0;
            self.fill();
            if self.count == 0 {
                return left;
            }
        }
    }

    /// Step over a restart marker. The answer is its number.
    fn restart(&mut self) -> Option<u8> {
        let mut at = self.at;
        while self.data.get(at) == Some(&0xFF) {
            at += 1;
        }
        let n = self.data.get(at).copied();
        self.at = at + 1;
        n.filter(|n| (0xD0..=0xD7).contains(n)).map(|n| n - 0xD0)
    }
}

struct Part {
    id: u8,
    across: usize,
    down: usize,
    /// Its size in blocks when it is stored on its own.
    size: (usize, usize),
    /// For a progressive picture: which of the 64 values of each block are set so far.
    set: Vec<u64>,
}

struct Frame {
    progressive: bool,
    parts: Vec<Part>,
    /// How many groups of blocks there are when the colours are stored together.
    groups: usize,
}

/// Everything in front of a scan that decides how to read it.
#[derive(Default)]
pub(super) struct Walk {
    /// Four tables for the first value of a block, then four for the rest.
    tables: [Option<Table>; 8],
    frame: Option<Frame>,
    every: usize,
}

struct Band {
    from: usize,
    to: usize,
    /// It adds one more bit to values that are known already.
    finer: bool,
}

impl Walk {
    /// A Huffman table segment. Its length was checked before.
    pub(super) fn table(&mut self, body: &[u8]) -> Result<(), String> {
        let mut at = 0;
        while at < body.len() {
            let counts = body.get(at + 1..at + 17).ok_or(DAMAGED)?;
            let n = counts.iter().map(|c| usize::from(*c)).sum::<usize>();
            let means = body.get(at + 17..at + 17 + n).ok_or(DAMAGED)?;
            let (class, id) = (usize::from(body[at] >> 4), usize::from(body[at] & 15));
            if class > 1 || id > 3 {
                return Err(DAMAGED.into());
            }
            self.tables[class * 4 + id] = Some(Table::new(counts, means).ok_or(DAMAGED)?);
            at += 17 + n;
        }
        Ok(())
    }

    pub(super) fn every(&mut self, body: &[u8]) {
        self.every = be16(body, 0).unwrap_or(0).into();
    }

    /// A frame header. Rare kinds (arithmetic coding, lossless) are left out: see `scan`.
    pub(super) fn frame(&mut self, marker: u8, body: &[u8]) -> Result<(), String> {
        self.frame = None;
        let (high, wide) = (be16(body, 1), be16(body, 3));
        let (Some(high @ 1..), Some(wide @ 1..), 0xC0..=0xC2) = (high, wide, marker) else {
            return Ok(());
        };
        let (high, wide) = (usize::from(high), usize::from(wide));
        let list: Vec<(u8, usize, usize)> = body[6..]
            .chunks_exact(3)
            .map(|c| (c[0], usize::from(c[1] >> 4), usize::from(c[1] & 15)))
            .collect();
        if list.is_empty()
            || list
                .iter()
                .any(|p| !(1..=4).contains(&p.1) || !(1..=4).contains(&p.2))
        {
            return Err(DAMAGED.into());
        }
        let most = |f: fn(&(u8, usize, usize)) -> usize| list.iter().map(f).max().unwrap_or(1);
        let (across, down) = (most(|p| p.1), most(|p| p.2));
        self.frame = Some(Frame {
            progressive: marker == 0xC2,
            groups: wide.div_ceil(8 * across) * high.div_ceil(8 * down),
            parts: list
                .iter()
                .map(|&(id, a, d)| Part {
                    id,
                    across: a,
                    down: d,
                    size: (
                        (wide * a).div_ceil(across).div_ceil(8),
                        (high * d).div_ceil(down).div_ceil(8),
                    ),
                    set: Vec::new(),
                })
                .collect(),
        });
        Ok(())
    }

    /// Follow one scan. `Ok(false)` means that it is of a kind this does not read. `work` counts
    /// down, so that a small file cannot ask for endless work.
    pub(super) fn scan(
        &mut self,
        head: &[u8],
        mut data: &[u8],
        work: &mut usize,
    ) -> Result<bool, String> {
        // FF in front of the next marker only fills space.
        while let Some((0xFF, shorter)) = data.split_last() {
            data = shorter;
        }
        let Some(frame) = &mut self.frame else {
            return Ok(false);
        };
        let n = usize::from(head[0]);
        let tail = &head[1 + 2 * n..];
        let band = Band {
            from: tail[0].into(),
            to: tail[1].into(),
            finer: tail[2] >> 4 != 0,
        };
        // Where the part is in the frame, and which two tables it uses.
        let mut uses: Vec<(usize, usize, usize)> = Vec::with_capacity(n);
        for c in head[1..1 + 2 * n].chunks_exact(2) {
            let i = frame
                .parts
                .iter()
                .position(|p| p.id == c[0])
                .ok_or(DAMAGED)?;
            uses.push((i, usize::from(c[1] >> 4), usize::from(c[1] & 15)));
        }
        let rest = frame.progressive && band.from > 0;
        let bad = !(1..=4).contains(&n)
            || uses.iter().any(|u| u.1 > 3 || u.2 > 3)
            || frame.progressive && (band.to > 63 || band.from > band.to)
            || rest && n > 1
            || frame.progressive && !rest && band.to != 0;
        if bad {
            return Err(DAMAGED.into());
        }
        // How many blocks of each part one group holds, and how many groups there are.
        let groups = if n == 1 {
            let size = frame.parts[uses[0].0].size;
            size.0 * size.1
        } else {
            frame.groups
        };
        let shape: Vec<usize> = uses
            .iter()
            .map(|u| match n {
                1 => 1,
                _ => frame.parts[u.0].across * frame.parts[u.0].down,
            })
            .collect();
        let total = groups.saturating_mul(shape.iter().sum::<usize>());
        *work = work
            .checked_sub(total)
            .ok_or("the picture is too large to be followed to the end")?;
        if rest {
            let part = uses[0].0;
            // All colours together: a small file can claim many of them.
            let others: usize = (0..frame.parts.len())
                .filter(|i| *i != part)
                .map(|i| frame.parts[i].set.len())
                .sum();
            if groups.saturating_add(others) > MOST_BLOCKS {
                return Err("the picture is too large to be followed to the end".into());
            }
            frame.parts[part].set.resize(groups, 0);
        }
        let tables = &self.tables;
        let table = |i: usize| {
            tables[i]
                .as_ref()
                .ok_or("a table of the picture is missing")
        };
        let mut bits = Bits {
            data,
            at: 0,
            hold: 0,
            count: 0,
        };
        let mut expect = 0;
        let mut run = 0usize;
        for group in 0..groups {
            if self.every > 0 && group > 0 && group % self.every == 0 {
                if bits.unused() > 0 || bits.restart() != Some(expect) {
                    return Err(DAMAGED.into());
                }
                expect = (expect + 1) % 8;
                run = 0;
            }
            for (u, blocks) in uses.iter().zip(&shape) {
                for _ in 0..*blocks {
                    if rest {
                        let set = &mut frame.parts[u.0].set[group];
                        if band.finer {
                            finer(&mut bits, table(4 + u.2)?, &band, set, &mut run)?;
                        } else {
                            first(&mut bits, table(4 + u.2)?, &band, set, &mut run)?;
                        }
                        continue;
                    }
                    if frame.progressive && band.finer {
                        bits.take(1)?;
                        continue;
                    }
                    let size = bits.code(table(u.1)?)?;
                    if size > 16 {
                        return Err(DAMAGED.into());
                    }
                    bits.take(size.into())?;
                    if !frame.progressive {
                        whole(&mut bits, table(4 + u.2)?)?;
                    }
                }
            }
        }
        let mut left = bits.unused();
        // Some cameras write one more restart marker at the end.
        while bits.at < data.len() {
            left += usize::from(bits.restart().is_none()) + bits.unused();
        }
        if left > 0 {
            return Err(format!(
                "{left} bytes in the picture data that belong to no part of the picture"
            ));
        }
        Ok(true)
    }
}

/// The 63 other values of a block in an ordinary JPEG.
fn whole(bits: &mut Bits, table: &Table) -> Result<(), String> {
    let mut k = 1;
    while k < 64 {
        let code = bits.code(table)?;
        let (skip, size) = (usize::from(code >> 4), code & 15);
        if size == 0 {
            if skip != 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += skip;
        if k > 63 {
            return Err(DAMAGED.into());
        }
        bits.take(size.into())?;
        k += 1;
    }
    Ok(())
}

/// A band of values in a progressive JPEG, seen for the first time.
fn first(
    bits: &mut Bits,
    table: &Table,
    band: &Band,
    set: &mut u64,
    run: &mut usize,
) -> Result<(), String> {
    if *run > 0 {
        *run -= 1;
        return Ok(());
    }
    let mut k = band.from;
    while k <= band.to {
        let code = bits.code(table)?;
        let (skip, size) = (usize::from(code >> 4), code & 15);
        if size == 0 {
            if skip < 15 {
                // This block and so many more have nothing further in this band.
                *run = (1 << skip) - 1 + bits.take(skip as u32)? as usize;
                break;
            }
            k += 16;
            continue;
        }
        k += skip;
        if k > band.to {
            return Err(DAMAGED.into());
        }
        bits.take(size.into())?;
        *set |= 1 << k;
        k += 1;
    }
    Ok(())
}

/// One more bit for the values of a band that are known, and new values between them.
fn finer(
    bits: &mut Bits,
    table: &Table,
    band: &Band,
    set: &mut u64,
    run: &mut usize,
) -> Result<(), String> {
    let mut k = band.from;
    if *run == 0 {
        while k <= band.to {
            let code = bits.code(table)?;
            let (mut skip, size) = (code >> 4, code & 15);
            if size == 0 && skip < 15 {
                *run = (1 << skip) + bits.take(skip.into())? as usize;
                break;
            }
            if size > 1 {
                return Err(DAMAGED.into());
            }
            bits.take(size.into())?;
            // Over so many values that are still zero. Known ones on the way take a bit each.
            while k <= band.to {
                if *set >> k & 1 == 1 {
                    bits.take(1)?;
                } else if skip == 0 {
                    break;
                } else {
                    skip -= 1;
                }
                k += 1;
            }
            if size == 1 {
                if k > band.to {
                    return Err(DAMAGED.into());
                }
                *set |= 1 << k;
            }
            k += 1;
        }
    }
    if *run > 0 {
        if k <= band.to {
            let known = *set >> k & (u64::MAX >> (63 - (band.to - k)));
            for _ in 0..known.count_ones() {
                bits.take(1)?;
            }
        }
        *run -= 1;
    }
    Ok(())
}
