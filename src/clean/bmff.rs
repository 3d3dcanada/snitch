//! MP4, MOV, HEIC and AVIF: cleaned in place, so that nothing moves.
//!
//! These files are full of positions counted from the start of the file. Cutting a block out means
//! correcting every one of them, and one slip breaks the video without a warning. So nothing is cut
//! out. A block that has to go is overwritten with zeros and renamed to `free`, which is the
//! format's own word for unused space. Every position stays right because nothing moved, and the
//! file keeps its size.
//!
//! The data area is treated the other way round: what the kept tracks and pictures use is kept, and
//! every other byte in it becomes zero, whether or not anything said what it was.

use super::{OVERLAP, Options, heif, overlap};
use crate::bytes::{all_zero, be_uint, be16, be32, be64, fourcc, slice};

pub(super) type Name = [u8; 4];

#[derive(Debug, Clone, Copy)]
pub(super) struct Part {
    pub name: Name,
    pub start: usize,
    pub body: usize,
    pub end: usize,
}

/// Split a range into boxes. The second value is where the last whole box ended.
pub(super) fn split(data: &[u8], from: usize, end: usize) -> (Vec<Part>, usize) {
    let mut out = Vec::new();
    let mut at = from;
    while let (Some(size), Some(name)) = (be32(data, at), fourcc(data, at + 4)) {
        let (head, size) = match size {
            0 => (8, end.saturating_sub(at)),
            1 => (
                16,
                be64(data, at + 8)
                    .and_then(|s| usize::try_from(s).ok())
                    .unwrap_or(0),
            ),
            n => (8, n as usize),
        };
        match at.checked_add(size) {
            Some(stop) if size >= head && stop <= end => {
                out.push(Part {
                    name,
                    start: at,
                    body: at + head,
                    end: stop,
                });
                at = stop;
            }
            _ => break,
        }
        if at + 8 > end {
            break;
        }
    }
    (out, at)
}

/// The changes to make once everything has been read.
#[derive(Default)]
pub(super) struct Edits {
    zero: Vec<(usize, usize)>,
    write: Vec<(usize, Vec<u8>)>,
    /// The parts of the data area that the picture needs.
    pub used: Vec<(usize, usize)>,
    /// What belongs to parts that go, and all of the file outside the data area.
    pub gone: Vec<(usize, usize)>,
}

impl Edits {
    /// Turn a box into unused space.
    fn release(&mut self, p: &Part) {
        self.write.push((p.start + 4, b"free".to_vec()));
        self.zero.push((p.body, p.end));
    }

    pub fn put(&mut self, at: usize, bytes: Vec<u8>) {
        self.write.push((at, bytes));
    }
}

pub(super) fn clean(mut data: Vec<u8>, still: bool, options: &Options) -> Result<Vec<u8>, String> {
    let (top, stop) = split(&data, 0, data.len());
    if !top.iter().any(|p| matches!(&p.name, b"moov" | b"meta")) {
        return Err("the file is damaged or cut short".into());
    }
    let mut edits = Edits::default();
    for p in &top {
        let end = if &p.name == b"mdat" { p.body } else { p.end };
        edits.gone.push((p.start, end));
        match &p.name {
            b"ftyp" | b"mdat" => {}
            b"free" | b"skip" | b"wide" => edits.zero.push((p.body, p.end)),
            b"meta" if still => heif::clean(&data, p, options, &mut edits)?,
            b"moov" => movie(&data, p, &top, &mut edits)?,
            b"moof" | b"sidx" | b"mfra" | b"ssix" => {
                return Err("a video in fragments, which SNITCH cannot clean".into());
            }
            _ => edits.release(p),
        }
    }
    if overlap(&mut edits.used, &mut edits.gone) {
        return Err(OVERLAP.into());
    }
    // Bytes behind the last box are not part of the file.
    data.truncate(stop);
    for (start, end) in &edits.zero {
        data.get_mut(*start..*end)
            .ok_or("a part lies outside the file")?
            .fill(0);
    }
    for (at, bytes) in &edits.write {
        data.get_mut(*at..*at + bytes.len())
            .ok_or("a part lies outside the file")?
            .copy_from_slice(bytes);
    }
    for p in top.iter().filter(|p| &p.name == b"mdat") {
        let mut at = p.body;
        for (start, end) in &edits.used {
            if *start >= p.end {
                break;
            }
            if *start > at {
                data[at..*start].fill(0);
            }
            at = at.max(*end);
        }
        if at < p.end {
            data[at..p.end].fill(0);
        }
    }
    Ok(data)
}

struct Track {
    id: u32,
    handler: Name,
    trak: Part,
    mdia: Vec<Part>,
    minf: Vec<Part>,
    stbl: Vec<Part>,
}

const BAD: &str = "the video header is damaged";

fn within(data: &[u8], p: &Part) -> Result<Vec<Part>, String> {
    let (parts, stop) = split(data, p.body, p.end);
    if stop < p.end && !all_zero(&data[stop..p.end]) {
        return Err(BAD.into());
    }
    Ok(parts)
}

fn named<'a>(parts: &'a [Part], name: &Name) -> Option<&'a Part> {
    parts.iter().find(|p| &p.name == name)
}

/// Does this track show or play something?
fn plays(data: &[u8], t: &Track) -> Result<bool, String> {
    Ok(match &t.handler {
        b"vide" | b"soun" | b"auxv" | b"pict" => true,
        b"text" | b"sbtl" | b"subt" | b"clcp" => {
            // Drones write the flight as subtitles. Real subtitles stay.
            let mut words = Vec::new();
            for (start, end) in chunks(data, t)? {
                if let Some(bytes) = end.and_then(|e| data.get(start..e)) {
                    words.extend(bytes.iter().map(u8::to_ascii_lowercase));
                    words.push(b' ');
                }
            }
            ![&b"gps"[..], b"latitude", b"longitude"]
                .iter()
                .any(|w| crate::bytes::contains(&words, w))
        }
        _ => false,
    })
}

fn movie(data: &[u8], moov: &Part, top: &[Part], edits: &mut Edits) -> Result<(), String> {
    let mut kept: Vec<Track> = Vec::new();
    let mut gone: Vec<u32> = Vec::new();
    let mut all_starts: Vec<usize> = Vec::new();
    for p in within(data, moov)? {
        match &p.name {
            b"mvhd" => edits.zero.push(stamps(data, &p)),
            b"iods" => {}
            b"cmov" | b"mvex" | b"rmra" | b"pssh" => {
                return Err("a kind of video SNITCH cannot clean".into());
            }
            b"free" | b"skip" | b"wide" => edits.zero.push((p.body, p.end)),
            b"trak" => {
                let t = open(data, p)?;
                let parts = chunks(data, &t)?;
                all_starts.extend(parts.iter().map(|c| c.0));
                if plays(data, &t)? {
                    kept.push(t);
                } else {
                    gone.push(t.id);
                    let known = |c: &(usize, Option<usize>)| Some((c.0, c.1?));
                    edits.gone.extend(parts.iter().filter_map(known));
                    edits.release(&p);
                }
            }
            _ => edits.release(&p),
        }
    }
    if kept.is_empty() {
        return Err("the file holds no picture".into());
    }
    all_starts.extend(top.iter().filter(|p| &p.name == b"mdat").map(|p| p.end));
    all_starts.sort_unstable();
    for t in &kept {
        track(data, t, &gone, edits)?;
        for (start, end) in chunks(data, t)? {
            // Where the length is not known, up to the next thing that starts.
            let end = end.or_else(|| {
                all_starts
                    .get(all_starts.partition_point(|s| *s <= start))
                    .copied()
            });
            edits.used.push((start, end.unwrap_or(data.len())));
        }
    }
    Ok(())
}

fn open(data: &[u8], trak: Part) -> Result<Track, String> {
    let parts = within(data, &trak)?;
    let tkhd = named(&parts, b"tkhd").ok_or(BAD)?;
    let id_at = if data.get(tkhd.body) == Some(&1) {
        20
    } else {
        12
    };
    let mdia = within(data, named(&parts, b"mdia").ok_or(BAD)?)?;
    let minf = within(data, named(&mdia, b"minf").ok_or(BAD)?)?;
    let stbl = within(data, named(&minf, b"stbl").ok_or(BAD)?)?;
    let handler = fourcc(data, named(&mdia, b"hdlr").ok_or(BAD)?.body + 8).ok_or(BAD)?;
    Ok(Track {
        id: be32(data, tkhd.body + id_at).ok_or(BAD)?,
        handler,
        trak,
        mdia,
        minf,
        stbl,
    })
}

/// The two dates at the start of a header box.
fn stamps(data: &[u8], p: &Part) -> (usize, usize) {
    let len = if data.get(p.body) == Some(&1) { 16 } else { 8 };
    (p.body + 4, (p.body + 4 + len).min(p.end))
}

fn track(data: &[u8], t: &Track, gone: &[u32], edits: &mut Edits) -> Result<(), String> {
    for p in within(data, &t.trak)? {
        match &p.name {
            b"mdia" | b"edts" | b"tapt" | b"load" => {}
            b"tkhd" => edits.zero.push(stamps(data, &p)),
            b"tref" => {
                // A link to a track that is gone.
                for link in within(data, &p)? {
                    for at in (link.body..link.end.saturating_sub(3)).step_by(4) {
                        if be32(data, at).is_some_and(|id| gone.contains(&id)) {
                            edits.zero.push((at, at + 4));
                        }
                    }
                }
            }
            _ => edits.release(&p),
        }
    }
    // The name of the program or camera, at the end of a handler box.
    let unname = |p: &Part, edits: &mut Edits| edits.zero.push(((p.body + 24).min(p.end), p.end));
    for p in &t.mdia {
        match &p.name {
            b"minf" | b"elng" => {}
            b"mdhd" => edits.zero.push(stamps(data, p)),
            b"hdlr" => unname(p, edits),
            _ => edits.release(p),
        }
    }
    for p in &t.minf {
        match &p.name {
            b"stbl" | b"vmhd" | b"smhd" | b"nmhd" | b"gmhd" | b"hmhd" | b"sthd" => {}
            b"hdlr" => unname(p, edits),
            b"dinf" => {
                for dref in within(data, p)?.iter().filter(|p| &p.name == b"dref") {
                    for entry in split(data, dref.body + 8, dref.end).0 {
                        // Behind the flags: the path of the original file on somebody's disk.
                        edits
                            .zero
                            .push(((entry.body + 4).min(entry.end), entry.end));
                    }
                }
            }
            _ => edits.release(p),
        }
    }
    for p in &t.stbl {
        match &p.name {
            b"stsd" if matches!(&t.handler, b"vide" | b"auxv" | b"pict") => {
                for entry in split(data, p.body + 8, p.end).0 {
                    // 32 bytes that hold the name of the encoder.
                    if entry.end - entry.body >= 78 {
                        edits.zero.push((entry.body + 42, entry.body + 74));
                    }
                }
            }
            b"free" => edits.zero.push((p.body, p.end)),
            _ => {}
        }
    }
    Ok(())
}

/// Start and, when it is known, end of every chunk of a track.
fn chunks(data: &[u8], t: &Track) -> Result<Vec<(usize, Option<usize>)>, String> {
    let bad = || String::from("the sample table of the video is damaged");
    let (offsets, wide) = match (named(&t.stbl, b"stco"), named(&t.stbl, b"co64")) {
        (Some(p), _) => (p, 4),
        (None, Some(p)) => (p, 8),
        _ => return Err(bad()),
    };
    let runs = named(&t.stbl, b"stsc").ok_or_else(bad)?;
    let table = |p: &Part, skip: usize, each: usize| -> Option<(usize, usize)> {
        let n = be32(data, p.body + skip)? as usize;
        let from = p.body + skip + 4;
        (n.checked_mul(each)? <= p.end.checked_sub(from)?).then_some((from, n))
    };
    let (offset_at, count) = table(offsets, 4, wide).ok_or_else(bad)?;
    let (run_at, run_count) = table(runs, 4, 12).ok_or_else(bad)?;

    // One size for every sample, or a list of them.
    let (same, list, bytes, samples) = if let Some(p) = named(&t.stbl, b"stsz") {
        let same = be32(data, p.body + 4).ok_or_else(bad)? as usize;
        if same > 0 {
            (same, 0, 0, 0)
        } else {
            let (from, n) = table(p, 8, 4).ok_or_else(bad)?;
            (0, from, 4, n)
        }
    } else {
        let p = named(&t.stbl, b"stz2").ok_or_else(bad)?;
        let bytes = match data.get(p.body + 7) {
            Some(8) => 1,
            Some(16) => 2,
            _ => return Err(bad()),
        };
        let (from, n) = table(p, 8, bytes).ok_or_else(bad)?;
        (0, from, bytes, n)
    };
    // In old sound formats that one size is not a number of bytes. It is believed only when it is
    // exactly what uncompressed sound needs.
    let believe = same == 0 || &t.handler != b"soun" || {
        let entry = named(&t.stbl, b"stsd").map_or(0, |p| p.body + 16);
        match (be16(data, entry + 16), be16(data, entry + 18)) {
            (Some(channels), Some(bits)) => usize::from(channels) * usize::from(bits) == same * 8,
            _ => false,
        }
    };
    let mut out = Vec::with_capacity(count);
    let mut run = 0;
    let mut sample = 0usize;
    for i in 0..count {
        while run + 1 < run_count
            && be32(data, run_at + (run + 1) * 12).is_some_and(|first| first as usize <= i + 1)
        {
            run += 1;
        }
        let per = be32(data, run_at + run * 12 + 4)
            .filter(|_| run_count > 0)
            .ok_or_else(bad)? as usize;
        let start = be_uint(data, offset_at + i * wide, wide).ok_or_else(bad)?;
        let start = usize::try_from(start).map_err(|_| bad())?;
        let len = if same > 0 {
            same.checked_mul(per)
        } else {
            let last = sample.saturating_add(per).min(samples);
            (sample..last).try_fold(0usize, |sum, s| {
                sum.checked_add(be_uint(data, list + s * bytes, bytes)? as usize)
            })
        }
        .ok_or_else(bad)?;
        sample = sample.saturating_add(per);
        let end = start
            .checked_add(len)
            .filter(|e| slice(data, start, e - start).is_some())
            .ok_or_else(bad)?;
        out.push((start, believe.then_some(end)));
    }
    Ok(out)
}
