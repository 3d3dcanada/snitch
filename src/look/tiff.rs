//! EXIF blocks and TIFF files: the same tag tables, read for what they say about a person.

use std::collections::BTreeSet;

use sha2::{Digest, Sha256};

use super::{Area, Ctx, Role, What, icc, iptc, path_in, tidy, xmp};
use crate::bytes::{all_zero, be16, be32, le16, le32, slice, until_nul};

pub(super) struct Table<'a> {
    pub b: &'a [u8],
    pub little: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: usize,
    /// Where the value is, and how long it is, already checked against the block.
    pub at: usize,
    pub len: usize,
}

fn type_size(typ: u16) -> Option<usize> {
    Some(match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => return None,
    })
}

impl<'a> Table<'a> {
    /// The header of a TIFF block, and the offset of its first table.
    pub fn open(b: &'a [u8]) -> Option<(Table<'a>, usize)> {
        let little = match b.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        let t = Table { b, little };
        let first = t.u32(4)? as usize;
        Some((t, first))
    }

    pub fn u16(&self, at: usize) -> Option<u16> {
        if self.little {
            le16(self.b, at)
        } else {
            be16(self.b, at)
        }
    }

    pub fn u32(&self, at: usize) -> Option<u32> {
        if self.little {
            le32(self.b, at)
        } else {
            be32(self.b, at)
        }
    }

    /// The entries of one table, how many of them pointed outside, and the next table.
    pub fn entries(&self, at: usize) -> Option<(Vec<Entry>, usize, usize)> {
        let n = self.u16(at)? as usize;
        let mut out = Vec::with_capacity(n.min(256));
        let mut broken = 0;
        for i in 0..n {
            let e = at + 2 + i * 12;
            let (tag, typ) = (self.u16(e)?, self.u16(e + 2)?);
            let count = self.u32(e + 4)? as usize;
            let Some(len) = type_size(typ).and_then(|s| s.checked_mul(count)) else {
                broken += 1;
                continue;
            };
            let value = if len <= 4 {
                e + 8
            } else {
                self.u32(e + 8)? as usize
            };
            if slice(self.b, value, len).is_none() {
                broken += 1;
                continue;
            }
            out.push(Entry {
                tag,
                typ,
                count,
                at: value,
                len,
            });
        }
        let next = self.u32(at + 2 + n * 12).unwrap_or(0) as usize;
        Some((out, broken, next))
    }

    pub fn bytes(&self, e: &Entry) -> &'a [u8] {
        &self.b[e.at..e.at + e.len]
    }

    pub fn text(&self, e: &Entry) -> String {
        let raw = self.bytes(e);
        // A copyright field may hold two names with a NUL between them, so NULs become spaces.
        let joined: Vec<u8> = raw
            .iter()
            .map(|b| if *b == 0 { b' ' } else { *b })
            .collect();
        tidy(&String::from_utf8_lossy(&joined), 160)
    }

    pub fn number(&self, e: &Entry, i: usize) -> Option<u64> {
        if i >= e.count {
            return None;
        }
        match e.typ {
            1 | 7 => self.b.get(e.at + i).map(|v| u64::from(*v)),
            3 => self.u16(e.at + i * 2).map(u64::from),
            4 | 13 => self.u32(e.at + i * 4).map(u64::from),
            _ => None,
        }
    }

    /// Numerator and denominator.
    fn rational(&self, e: &Entry, i: usize) -> Option<(f64, f64)> {
        if i >= e.count || !matches!(e.typ, 5 | 10) {
            return None;
        }
        let (n, d) = (self.u32(e.at + i * 8)?, self.u32(e.at + i * 8 + 4)?);
        Some(if e.typ == 10 {
            (f64::from(n as i32), f64::from(d as i32))
        } else {
            (f64::from(n), f64::from(d))
        })
    }

    fn real(&self, e: &Entry, i: usize) -> Option<f64> {
        self.rational(e, i)
            .filter(|(_, d)| *d != 0.0)
            .map(|(n, d)| n / d)
    }
}

/// What the tags added up to, so the report can put it in one sentence.
#[derive(Default)]
struct Facts {
    make: String,
    model: String,
    lens: String,
    taken: String,
    saved: String,
    zone: String,
    settings: usize,
    other: usize,
    maker_note: bool,
    /// Where blocks stand that another reader took apart.
    blocks: Vec<(usize, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    /// The first table of an EXIF block, and every page of a TIFF file.
    Main,
    Exif,
    Gps,
    Interop,
}

/// Tags that describe how to show the picture, or say nothing about anybody.
const HARMLESS: [u16; 55] = [
    0x00FE, 0x00FF, 0x0100, 0x0101, 0x0102, 0x0103, 0x0106, 0x0107, 0x0108, 0x0109, 0x010A, 0x0111,
    0x0112, 0x0115, 0x0116, 0x0117, 0x0118, 0x0119, 0x011A, 0x011B, 0x011C, 0x011E, 0x011F, 0x0122,
    0x0123, 0x0124, 0x0125, 0x0128, 0x0129, 0x012D, 0x013D, 0x013E, 0x013F, 0x0140, 0x0141, 0x0142,
    0x0143, 0x0144, 0x0145, 0x014C, 0x014E, 0x0150, 0x0152, 0x0153, 0x0154, 0x0155, 0x015B, 0x0200,
    0x0201, 0x0202, 0x0211, 0x0212, 0x0213, 0x0214, 0x8769,
];
const HARMLESS_EXIF: [u16; 7] = [0x9000, 0x9101, 0xA000, 0xA001, 0xA002, 0xA003, 0xA005];

/// Exposure, ISO, focal length and the rest: technical, removed, and worth one line together.
fn is_setting(tag: u16) -> bool {
    matches!(
        tag,
        0x829A | 0x829D | 0x8822 | 0x8824 | 0x8827..=0x8835 | 0x9102 | 0x9201..=0x920A
            | 0x9214 | 0x9400..=0x9405 | 0xA20B | 0xA20E..=0xA217 | 0xA300..=0xA302 | 0xA401..=0xA40C
            | 0xA432 | 0xA460..=0xA462 | 0xA500 | 0x4746 | 0x4749
    )
}

/// Read an EXIF block of unknown length, found by its signature.
pub(super) fn found(ctx: &mut Ctx, data: &[u8], place: &str) {
    let mut facts = Facts::default();
    let _ = walk(ctx, data, place, &mut Vec::new(), &mut facts, None);
    say(ctx, &facts, place);
}

/// Read an EXIF block, which is a small TIFF file on its own.
pub(super) fn block(ctx: &mut Ctx, data: &[u8], place: &str) {
    let mut used = vec![(0, 8)];
    let mut facts = Facts::default();
    let done = walk(ctx, data, place, &mut used, &mut facts, None);
    if let Err(why) = done {
        ctx.find(What::Other, "a metadata block that is damaged", &why, place);
    }
    say(ctx, &facts, place);
    // A tool that only cut the pointer to the GPS table leaves the table behind. Say so.
    if !facts.maker_note {
        // ExifTool signs a block that it writes anew with this word, right behind the header.
        if data.get(8..16) == Some(b"ExifMeta") {
            used.push((8, 16));
        }
        let left = leftover(data, &mut used);
        if left > 0 {
            let text = format!("{left} bytes");
            ctx.find(
                What::HiddenData,
                "leftover bytes in the metadata block that no tag points to",
                &text,
                place,
            );
        }
    }
}

fn leftover(data: &[u8], used: &mut [(usize, usize)]) -> usize {
    used.sort_unstable();
    let (mut at, mut left) = (0, 0);
    for &(start, end) in used.iter() {
        if start > at && start <= data.len() && !all_zero(&data[at..start]) {
            left += start - at;
        }
        at = at.max(end);
    }
    if at < data.len() && !all_zero(&data[at..]) {
        left += data.len() - at;
    }
    left
}

/// Everything a page of a TIFF file needs besides its tags.
pub(super) struct Pages {
    digests: Vec<(bool, [u8; 32])>,
    raw: bool,
}

/// Read a TIFF file: every page, every strip, every byte.
pub(super) fn read_file(ctx: &mut Ctx, area: &mut Area) -> Result<(), String> {
    let place = area.at("TIFF tags");
    let mut used = vec![(0, 8)];
    let mut facts = Facts::default();
    let mut pages = Pages {
        digests: Vec::new(),
        raw: false,
    };
    let done = walk(
        ctx,
        area.data,
        &place,
        &mut used,
        &mut facts,
        Some(&mut pages),
    );
    say(ctx, &facts, &place);
    for (start, end) in used {
        area.known(start, end);
    }
    for (start, end) in std::mem::take(&mut facts.blocks) {
        area.read(start, end);
    }
    for (i, (small, digest)) in pages.digests.iter().enumerate() {
        if *small && i > 0 {
            ctx.find(
                What::Preview,
                "a small copy of the picture, which can show what was cut out later",
                "",
                &place,
            );
        }
        let role = match (i, small) {
            (0, _) => Role::Main,
            (_, true) => Role::Extra,
            _ => Role::Another,
        };
        ctx.picture(role, *digest);
    }
    done?;
    if pages.raw {
        return Err("this is a camera raw file, which SNITCH cannot clean".into());
    }
    if pages.digests.is_empty() {
        return Err("the file holds no picture".into());
    }
    Ok(())
}

fn walk(
    ctx: &mut Ctx,
    data: &[u8],
    place: &str,
    used: &mut Vec<(usize, usize)>,
    facts: &mut Facts,
    mut pages: Option<&mut Pages>,
) -> Result<(), String> {
    let (t, first) = Table::open(data).ok_or("the block does not start like one")?;
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    // (where, which group, page number, hangs below a page)
    let mut todo = vec![(first, Group::Main, 0usize, false)];
    let mut broken = 0;
    while let Some((at, group, index, below)) = todo.pop() {
        if at == 0 || !seen.insert(at) {
            continue;
        }
        ctx.spend(1)?;
        let (entries, bad, next) = t.entries(at).ok_or("a tag table runs past the end")?;
        ctx.spend(entries.len() / 8)?;
        broken += bad;
        used.push((at, at + 2 + (entries.len() + bad) * 12 + 4));
        for e in &entries {
            if e.len > 4 {
                used.push((e.at, e.at + e.len));
                // XMP, IPTC, Photoshop, maker notes: whole blocks with a reader of their own.
                if matches!(e.tag, 0x02BC | 0x83BB | 0x8649 | 0x927C) {
                    facts.blocks.push((e.at, e.at + e.len));
                }
            }
        }
        if group == Group::Gps {
            gps(ctx, &t, &entries, place, facts);
        }
        for e in &entries {
            match (group, e.tag) {
                (Group::Main | Group::Exif, 0x8769) => {
                    todo.push((
                        t.number(e, 0).unwrap_or(0) as usize,
                        Group::Exif,
                        index,
                        below,
                    ));
                }
                (Group::Main | Group::Exif, 0x8825) => {
                    todo.push((
                        t.number(e, 0).unwrap_or(0) as usize,
                        Group::Gps,
                        index,
                        below,
                    ));
                }
                (Group::Exif, 0xA005) => {
                    todo.push((
                        t.number(e, 0).unwrap_or(0) as usize,
                        Group::Interop,
                        index,
                        below,
                    ));
                }
                (Group::Main, 0x014A) => {
                    for i in 0..e.count.min(64) {
                        todo.push((
                            t.number(e, i).unwrap_or(0) as usize,
                            Group::Main,
                            index + 1,
                            true,
                        ));
                    }
                }
                (Group::Main | Group::Exif, _) => tag(ctx, &t, e, group, place, facts),
                (Group::Interop, 1 | 2) | (Group::Gps, _) => {}
                (Group::Interop, _) => facts.other += 1,
            }
        }
        if group == Group::Main {
            match pages.as_deref_mut() {
                Some(pages) => page(&t, &entries, index, below, used, pages)?,
                None => thumbnail(ctx, &t, &entries, place, used),
            }
            if next != 0 && next < data.len() {
                todo.push((next, Group::Main, index + 1, below));
            }
        }
    }
    if broken > 0 {
        return Err(format!("{broken} damaged tags"));
    }
    Ok(())
}

fn field(entries: &[Entry], tag: u16) -> Option<&Entry> {
    entries.iter().find(|e| e.tag == tag)
}

/// The small JPEG most cameras put in the EXIF block.
fn thumbnail(
    ctx: &mut Ctx,
    t: &Table,
    entries: &[Entry],
    place: &str,
    used: &mut Vec<(usize, usize)>,
) {
    let get = |tag| {
        field(entries, tag)
            .and_then(|e| t.number(e, 0))
            .unwrap_or(0) as usize
    };
    let mut size = 0;
    for (at, len) in [(get(0x0201), get(0x0202)), (get(0x0111), get(0x0117))] {
        if at > 0 && len > 0 && slice(t.b, at, len).is_some() {
            used.push((at, at + len));
            size = size.max(len);
        }
    }
    if size > 0 {
        ctx.find(
            What::Preview,
            "a small copy of the picture, which can show what was cut out later",
            &format!("{size} bytes"),
            place,
        );
    }
}

/// Account for the picture data of one page and fingerprint it.
fn page(
    t: &Table,
    entries: &[Entry],
    index: usize,
    below: bool,
    used: &mut Vec<(usize, usize)>,
    pages: &mut Pages,
) -> Result<(), String> {
    let num = |tag| field(entries, tag).and_then(|e| t.number(e, 0));
    let photometric = num(0x0106).unwrap_or(0);
    let raw_tag = |e: &Entry| matches!(e.tag, 0xC612 | 0x828D | 0x828E | 0x9217);
    if matches!(photometric, 32803 | 34892) || entries.iter().any(raw_tag) {
        pages.raw = true;
    }
    let mut hash = Sha256::new();
    for e in entries {
        // Everything that decides how the data becomes pixels.
        if HARMLESS.contains(&e.tag)
            && !matches!(
                e.tag,
                0x0111 | 0x0117 | 0x0144 | 0x0145 | 0x0201 | 0x0202 | 0x8769
            )
        {
            hash.update(e.tag.to_be_bytes());
            hash.update(t.bytes(e));
        }
    }
    let mut any = false;
    for (offsets, lengths) in [(0x0111, 0x0117), (0x0144, 0x0145), (0x0201, 0x0202)] {
        let (Some(o), Some(l)) = (field(entries, offsets), field(entries, lengths)) else {
            continue;
        };
        if o.count != l.count {
            return Err("the list of strips and the list of their sizes do not match".into());
        }
        for i in 0..o.count {
            let (at, len) = (t.number(o, i), t.number(l, i));
            let (Some(at), Some(len)) = (at, len) else {
                return Err("a strip has no usable position".into());
            };
            let data =
                slice(t.b, at as usize, len as usize).ok_or("a strip is outside the file")?;
            // Strips are usually back to back. Merging keeps the list short.
            match used.last_mut() {
                Some(last) if last.1 == at as usize => last.1 += data.len(),
                _ => used.push((at as usize, at as usize + data.len())),
            }
            hash.update((data.len() as u64).to_be_bytes());
            hash.update(data);
            any = true;
        }
    }
    if any {
        let small = below || (index > 0 && num(0x00FE).unwrap_or(0) & 1 == 1);
        pages.digests.push((small, hash.finalize().into()));
    }
    Ok(())
}

fn utf16(raw: &[u8]) -> String {
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    tidy(&String::from_utf16_lossy(&units), 160)
}

fn tag(ctx: &mut Ctx, t: &Table, e: &Entry, group: Group, place: &str, facts: &mut Facts) {
    let text = || t.text(e);
    let mut say = |what, says: &str, value: String| {
        if !value.is_empty() {
            path_in(ctx, &value, place);
            ctx.find(what, says, &value, place);
        }
    };
    match e.tag {
        0x010F => facts.make = text(),
        0x0110 => facts.model = text(),
        0x0132 => facts.saved = text(),
        0x9003 => facts.taken = text(),
        0x9004 if facts.taken.is_empty() => facts.taken = text(),
        0x9010..=0x9012 => facts.zone = text(),
        0x9004 | 0x9290..=0x9292 => {}
        0xA434 => facts.lens = text(),
        0xA433 => {}
        0x010D => say(What::Description, "the document name", text()),
        0x010E => say(What::Description, "a description", text()),
        0x011D => say(What::Description, "a page name", text()),
        0x0131 => say(
            What::Software,
            "the program or phone software that wrote it",
            text(),
        ),
        0x013B => say(What::Name, "the name of the person who took it", text()),
        0x013C => say(What::Camera, "the computer or phone it was made on", text()),
        0x8298 => say(What::Credit, "a copyright line", text()),
        0x9286 => {
            let raw = t.bytes(e);
            let body = raw.get(8..).unwrap_or(raw);
            let body: Vec<u8> = body.iter().copied().filter(|b| *b != 0).collect();
            say(
                What::Description,
                "a comment",
                tidy(&String::from_utf8_lossy(&body), 160),
            );
        }
        0x9C9B => say(What::Description, "a title", utf16(t.bytes(e))),
        0x9C9C => say(What::Description, "a comment", utf16(t.bytes(e))),
        0x9C9D => say(
            What::Name,
            "the name of the person who took it",
            utf16(t.bytes(e)),
        ),
        0x9C9E => say(What::Description, "keywords", utf16(t.bytes(e))),
        0x9C9F => say(What::Description, "a subject", utf16(t.bytes(e))),
        0xA420 => say(
            What::Identifier,
            "a number that is unique to this picture",
            text(),
        ),
        0xA430 | 0xFDE8 => say(
            What::Name,
            "the name in the owner field of the camera",
            text(),
        ),
        0xA431 | 0xC62F | 0xFDE9 => say(
            What::SerialNumber,
            "the serial number of the camera",
            text(),
        ),
        0xA435 => say(What::SerialNumber, "the serial number of the lens", text()),
        0xA436 => say(What::Description, "a title", text()),
        0xA437 => say(What::Name, "the name of the person who took it", text()),
        0xA438 => say(What::Name, "the name of the person who edited it", text()),
        0xA439..=0xA43C => say(What::Software, "a program that worked on it", text()),
        0x927C => {
            facts.maker_note = true;
            maker(ctx, t, e, &facts.make, place);
        }
        0x02BC => xmp::read(ctx, t.bytes(e), &format!("{place}, XMP")),
        0x83BB => iptc::datasets(ctx, t.bytes(e), &format!("{place}, IPTC")),
        0x8649 => iptc::resources(ctx, t.bytes(e), &format!("{place}, Photoshop block")),
        0x8773 => icc::note(ctx, t.bytes(e), place),
        0x830E | 0x8482 | 0x8480 | 0x85D8 | 0x87AF | 0x87B0 | 0x87B1 => {
            ctx.find(What::Location, "where the picture lies on a map", "", place);
        }
        0xA480 | 0xA481 => say(What::Other, "mapping data", text()),
        tag if HARMLESS.contains(&tag) => {}
        tag if group == Group::Exif && HARMLESS_EXIF.contains(&tag) => {}
        tag if is_setting(tag) => facts.settings += 1,
        // Padding that Windows leaves, and tags with nothing in them.
        0xEA1C | 0xEA1D => {}
        _ if all_zero(t.bytes(e)) => {}
        _ => facts.other += 1,
    }
}

fn say(ctx: &mut Ctx, facts: &Facts, place: &str) {
    let camera = if facts.model.starts_with(&facts.make) {
        facts.model.clone()
    } else {
        format!("{} {}", facts.make, facts.model)
    };
    if !camera.trim().is_empty() {
        ctx.find(What::Camera, "the camera or phone", &camera, place);
    }
    if !facts.lens.is_empty() {
        ctx.find(What::Camera, "the lens", &facts.lens, place);
    }
    // Cameras with no clock set write a blank date.
    let real = |s: &str| s.chars().any(|c| c.is_ascii_digit() && c != '0');
    if real(&facts.taken) {
        let value = format!("{} {}", facts.taken, facts.zone);
        ctx.find(What::Time, "when it was taken", &value, place);
    } else if real(&facts.saved) {
        ctx.find(What::Time, "when it was last saved", &facts.saved, place);
    }
    if facts.settings > 0 {
        ctx.find(
            What::Other,
            "camera settings, such as exposure and focal length",
            &super::fields(facts.settings),
            place,
        );
    }
    if facts.other > 0 {
        ctx.find(
            What::Other,
            "other metadata fields",
            &super::fields(facts.other),
            place,
        );
    }
}

fn degrees(t: &Table, value: &Entry, reference: Option<&Entry>) -> Option<(f64, f64)> {
    let mut degrees = 0.0;
    let mut finest = 1.0f64;
    let mut any = false;
    for (i, unit) in [1.0, 60.0, 3600.0].into_iter().enumerate() {
        let Some((n, d)) = t.rational(value, i).filter(|(_, d)| *d != 0.0) else {
            continue;
        };
        any = true;
        degrees += n / d / unit;
        // A zero with a denominator of 1 in the last place adds no precision.
        if i == 0 || n != 0.0 || d > 1.0 {
            finest = 1.0 / (d * unit);
        }
    }
    let minus = reference
        .and_then(|e| t.bytes(e).first().copied())
        .is_some_and(|c| matches!(c, b'S' | b's' | b'W' | b'w'));
    any.then_some((if minus { -degrees } else { degrees }, finest))
}

fn metres(m: f64) -> String {
    let m = m.max(1.0);
    if m < 1.5 {
        "1 metre".into()
    } else if m < 1000.0 {
        format!("{} metres", m.ceil())
    } else {
        format!("{} km", (m / 1000.0).ceil())
    }
}

fn gps(ctx: &mut Ctx, t: &Table, entries: &[Entry], place: &str, facts: &mut Facts) {
    let get = |tag| field(entries, tag);
    let position = |lat: u16, lon: u16| {
        let (a, fine_a) = degrees(t, get(lat)?, get(lat - 1))?;
        let (o, fine_o) = degrees(t, get(lon)?, get(lon - 1))?;
        // Blanked fields are often left as zeros. Nobody took this photo at 0, 0.
        (a != 0.0 || o != 0.0).then_some((a, o, fine_a.max(fine_o)))
    };
    if let Some((lat, lon, fine)) = position(2, 4) {
        // The phone's own estimate of its error, when it wrote one. Otherwise only the precision
        // of the numbers is known, and that is what is said.
        let says = match get(0x1F).and_then(|e| t.real(e, 0)).filter(|m| *m > 0.0) {
            Some(error) => format!("where it was taken, to about {}", metres(error)),
            None => format!(
                "where it was taken, written to the nearest {}",
                metres(fine * 111_320.0)
            ),
        };
        ctx.find(What::Location, &says, &format!("{lat:.5}, {lon:.5}"), place);
    } else if let Some(e) = get(2).or(get(4)) {
        if t.bytes(e).chunks_exact(8).any(|c| !all_zero(&c[..4])) {
            ctx.find(What::Location, "part of a map position", "", place);
        }
    }
    if let Some((lat, lon, _)) = position(0x14, 0x16) {
        ctx.find(
            What::Location,
            "where it was headed",
            &format!("{lat:.5}, {lon:.5}"),
            place,
        );
    }
    if let Some(alt) = get(6).and_then(|e| t.real(e, 0)).filter(|a| *a != 0.0) {
        ctx.find(
            What::Location,
            "how high it was",
            &format!("{alt:.0} metres"),
            place,
        );
    }
    if let Some(way) = get(0x11).or(get(0x18)).and_then(|e| t.real(e, 0)) {
        ctx.find(
            What::Location,
            "which way the camera pointed",
            &format!("{way:.0} degrees"),
            place,
        );
    }
    if let Some(speed) = get(0x0D).and_then(|e| t.real(e, 0)).filter(|v| *v > 0.0) {
        ctx.find(
            What::Location,
            "how fast it was moving",
            &format!("{speed:.1}"),
            place,
        );
    }
    for tag in [0x1B, 0x1C] {
        if let Some(e) = get(tag) {
            let raw = t.bytes(e);
            let body: Vec<u8> = raw
                .get(8..)
                .unwrap_or(raw)
                .iter()
                .copied()
                .filter(|b| *b != 0)
                .collect();
            let text = tidy(&String::from_utf8_lossy(&body), 80);
            if tag == 0x1C && !text.is_empty() {
                ctx.find(What::Location, "the name of the place", &text, place);
            }
        }
    }
    let date = get(0x1D).map(|e| t.text(e)).unwrap_or_default();
    let clock: Vec<f64> = (0..3)
        .filter_map(|i| get(7).and_then(|e| t.real(e, i)))
        .collect();
    if date.chars().any(|c| c.is_ascii_digit() && c != '0') || clock.iter().any(|v| *v != 0.0) {
        let clock = match clock[..] {
            [h, m, s] => format!("{h:02.0}:{m:02.0}:{s:02.0} UTC"),
            _ => String::new(),
        };
        ctx.find(
            What::Time,
            "the time from the satellites",
            &format!("{date} {clock}"),
            place,
        );
    }
    let known = |tag: u16| tag <= 0x1F;
    facts.other += entries.iter().filter(|e| !known(e.tag)).count();
}

/// The camera maker's private block. It is undocumented and different for every brand, so the few
/// fields that name a camera or an owner are read, and the block as a whole is always reported.
fn maker(ctx: &mut Ctx, t: &Table, e: &Entry, make: &str, place: &str) {
    let note = t.bytes(e);
    if all_zero(note) {
        return;
    }
    let place = &format!("{place}, maker notes");
    ctx.find(
        What::MakerNotes,
        "the camera maker's private notes, which often hold serial numbers",
        &format!("{} bytes", note.len()),
        place,
    );
    let make = make.to_ascii_lowercase();
    let whole = |b| Table {
        b,
        little: t.little,
    };
    let (table, at): (Table, usize) = if note.starts_with(b"Apple iOS\0") {
        (
            Table {
                b: note,
                little: false,
            },
            14,
        )
    } else if note.starts_with(b"Nikon\0\x02") && note.len() > 18 {
        match Table::open(&note[10..]) {
            Some(open) => open,
            None => return,
        }
    } else if note.starts_with(b"FUJIFILM") {
        let at = le32(note, 8).unwrap_or(0) as usize;
        (
            Table {
                b: note,
                little: true,
            },
            at,
        )
    } else if note.starts_with(b"Panasonic\0") {
        (whole(t.b), e.at + 12)
    } else if make.starts_with("canon") {
        (whole(t.b), e.at)
    } else {
        return;
    };
    let brand = note.first().copied().unwrap_or(0);
    let Some((entries, _, _)) = table.entries(at) else {
        return;
    };
    for e in &entries {
        let text = || tidy(&String::from_utf8_lossy(until_nul(table.bytes(e))), 80);
        let (what, says, value) = match (brand, e.tag) {
            (b'A', 0x0011 | 0x000B | 0x0015 | 0x002B) if e.typ == 2 => (
                What::Identifier,
                "an id that ties this picture to others from the same phone",
                text(),
            ),
            (b'N', 0x001D) | (b'F', 0x0010) | (b'P', 0x0025) => (
                What::SerialNumber,
                "the serial number of the camera",
                text(),
            ),
            (b'N', 0x00A7) => (
                What::Identifier,
                "how many pictures the camera has taken",
                table.number(e, 0).unwrap_or(0).to_string(),
            ),
            (_, 0x000C) if make.starts_with("canon") && e.typ == 4 => (
                What::SerialNumber,
                "the serial number of the camera",
                table.number(e, 0).unwrap_or(0).to_string(),
            ),
            (_, 0x0009) if make.starts_with("canon") => (
                What::Name,
                "the name in the owner field of the camera",
                text(),
            ),
            _ => continue,
        };
        if !value.is_empty() && value != "0" {
            ctx.find(what, says, &value, place);
        }
    }
}

/// True when a block at this place reads like the start of a real EXIF block. For the sweep.
pub(super) fn plausible(data: &[u8]) -> bool {
    let Some((t, first)) = Table::open(data) else {
        return false;
    };
    if first < 8 {
        return false;
    }
    match t.entries(first) {
        Some((entries, broken, _)) => {
            !entries.is_empty() && broken == 0 && entries.windows(2).all(|w| w[0].tag <= w[1].tag)
        }
        None => false,
    }
}
