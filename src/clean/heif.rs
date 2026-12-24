//! The picture list of a HEIC or AVIF file, written anew at exactly the old size.
//!
//! Dropping an item makes the list shorter, and a `free` box at the end makes up the difference.
//! The pictures behind it do not move, so their positions stay right.

use std::collections::{BTreeMap, BTreeSet};

use super::bmff::{Edits, Name, Part, split};
use super::{Options, icc};
use crate::bytes::{be_uint, be16, be32, slice, until_nul};

const BAD: &str = "the list of pictures in the file is damaged";

/// Items that are pictures, or put a picture together from others.
const PICTURES: [&Name; 12] = [
    b"hvc1", b"hev1", b"av01", b"avc1", b"vvc1", b"jpeg", b"j2k1", b"unci", b"grid", b"iovl",
    b"iden", b"tmap",
];

/// Properties a screen needs. The rest (names, dates, notes) becomes empty space.
const KEEP: [&Name; 32] = [
    b"ispe", b"pixi", b"colr", b"hvcC", b"lhvC", b"av1C", b"avcC", b"vvcC", b"jpgC", b"j2kH",
    b"uncC", b"cmpd", b"irot", b"imir", b"clap", b"pasp", b"auxC", b"lsel", b"a1lx", b"a1op",
    b"clli", b"mdcv", b"cclv", b"amve", b"cmin", b"cmex", b"rloc", b"iscl", b"rref", b"tols",
    b"altt", b"cclx",
];

struct Info {
    kind: Name,
    version: u8,
    flags: [u8; 3],
    protection: u16,
}

struct Place {
    method: u16,
    base: u64,
    /// Index, offset, length.
    extents: Vec<(u64, u64, u64)>,
}

struct Link {
    kind: Name,
    from: u32,
    to: Vec<u32>,
}

/// A cursor that reads whole numbers and stops at the end of its box.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, size: usize) -> Result<u64, String> {
        let v = be_uint(self.data, self.at, size).ok_or(BAD)?;
        self.at += size;
        Ok(v)
    }
}

fn boxed(name: &Name, body: &[&[u8]]) -> Vec<u8> {
    let len = 8 + body.iter().map(|b| b.len()).sum::<usize>();
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&(len as u32).to_be_bytes());
    out.extend_from_slice(name);
    for b in body {
        out.extend_from_slice(b);
    }
    out
}

pub(super) fn clean(
    data: &[u8],
    meta: &Part,
    options: &Options,
    edits: &mut Edits,
) -> Result<(), String> {
    let (parts, stop) = split(data, meta.body + 4, meta.end);
    if stop != meta.end {
        return Err(BAD.into());
    }
    let body = |name: &Name| {
        parts
            .iter()
            .find(|p| &p.name == name)
            .map(|p| &data[p.body..p.end])
    };
    let infos = infos(body(b"iinf").ok_or(BAD)?)?;
    let iloc = body(b"iloc").ok_or(BAD)?;
    let places = places(iloc)?;
    let links = body(b"iref").map_or(Ok(Vec::new()), links)?;
    let pitm = body(b"pitm").ok_or(BAD)?;
    let primary = be_uint(pitm, 4, if pitm.first() == Some(&0) { 2 } else { 4 }).ok_or(BAD)? as u32;
    let iprp = parts.iter().find(|p| &p.name == b"iprp");
    let ipco = iprp.and_then(|p| {
        split(data, p.body, p.end)
            .0
            .into_iter()
            .find(|b| &b.name == b"ipco")
    });
    let props = ipco.map_or(Vec::new(), |p| split(data, p.body, p.end).0);
    let mut uses: BTreeMap<u32, Vec<(bool, usize)>> = BTreeMap::new();
    if let Some(p) = iprp {
        for b in split(data, p.body, p.end)
            .0
            .iter()
            .filter(|b| &b.name == b"ipma")
        {
            associations(&data[b.body..b.end], &mut uses)?;
        }
    }

    let keep = choose(data, &infos, &links, &uses, &props, primary, options)?;

    // The data of what stays. Everything else in the data area is wiped by the caller.
    let mut store = parts
        .iter()
        .find(|p| &p.name == b"idat")
        .map(|p| (p.body, data[p.body..p.end].to_vec()));
    let mut store_used: Vec<(usize, usize)> = Vec::new();
    for (_, place) in places
        .iter()
        .filter(|p| !keep.contains(p.0) && p.1.method == 0)
    {
        for (_, offset, len) in &place.extents {
            let from = place.base.saturating_add(*offset) as usize;
            edits.gone.push((from, from.saturating_add(*len as usize)));
        }
    }
    for (id, place) in places.iter().filter(|p| keep.contains(p.0)) {
        for (_, offset, len) in &place.extents {
            let from = place
                .base
                .checked_add(*offset)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(BAD)?;
            let len = usize::try_from(*len).map_err(|_| BAD)?;
            match (place.method, &store) {
                (0, _) if slice(data, from, len).is_some() => edits.used.push((from, from + len)),
                (1, Some((_, s))) if slice(s, from, len).is_some() => {
                    store_used.push((from, from + len))
                }
                _ => {
                    return Err(format!(
                        "picture {id} is stored in a way SNITCH cannot follow"
                    ));
                }
            }
        }
    }
    if let Some((_, s)) = &mut store {
        store_used.sort_unstable();
        let mut at = 0;
        for (start, end) in store_used {
            if start > at {
                s[at..start].fill(0);
            }
            at = at.max(end);
        }
        s[at..].fill(0);
    }

    let mut out: Vec<Vec<u8>> = Vec::new();
    for p in &parts {
        let body = &data[p.body..p.end];
        out.push(match &p.name {
            // Version, flags, type, three empty fields, and an empty name.
            b"hdlr" => boxed(b"hdlr", &[body.get(..24).ok_or(BAD)?, &[0]]),
            b"pitm" => boxed(b"pitm", &[body]),
            b"iinf" => write_infos(&infos, &keep, body)?,
            b"iloc" => write_places(iloc, &places, &keep),
            b"iref" => match write_links(&links, &keep, body.first() == Some(&1), body) {
                Some(b) => b,
                None => continue,
            },
            b"iprp" => write_props(data, p, &props, &uses, &keep, options)?,
            b"idat" => boxed(b"idat", &[store.as_ref().map_or(&[], |s| &s.1)]),
            b"grpl" => match write_groups(data, p, &keep) {
                Some(b) => b,
                None => continue,
            },
            _ => continue,
        });
    }
    let new = out.iter().map(Vec::len).sum::<usize>();
    let room = meta.end - (meta.body + 4);
    let mut spare = room
        .checked_sub(new)
        .ok_or("the new list of pictures does not fit")?;
    let mut text = Vec::with_capacity(room);
    for b in out {
        if spare > 0 && spare < 8 && &b[4..8] == b"hdlr" {
            // Too little for a box of its own. The empty name can be a few zeros longer.
            text.extend_from_slice(&((b.len() + spare) as u32).to_be_bytes());
            text.extend_from_slice(&b[4..]);
            text.resize(text.len() + spare, 0);
            spare = 0;
        } else {
            text.extend(b);
        }
    }
    if spare > 0 {
        text.extend(boxed(
            b"free",
            &[&vec![0; spare.checked_sub(8).ok_or(BAD)?]],
        ));
    }
    edits.put(meta.body + 4, text);
    Ok(())
}

fn infos(iinf: &[u8]) -> Result<BTreeMap<u32, Info>, String> {
    let from = if iinf.first() == Some(&0) { 6 } else { 8 };
    let (list, stop) = split(iinf, from, iinf.len());
    if stop != iinf.len() {
        return Err(BAD.into());
    }
    let mut out = BTreeMap::new();
    for p in list {
        let b = &iinf[p.body..p.end];
        let version = *b.first().ok_or(BAD)?;
        if &p.name != b"infe" || !matches!(version, 2 | 3) {
            return Err(BAD.into());
        }
        let wide = if version == 2 { 2 } else { 4 };
        let mut c = Cursor { data: b, at: 4 };
        let id = c.take(wide)? as u32;
        let protection = c.take(2)? as u16;
        let kind = slice(b, c.at, 4)
            .and_then(|s| s.try_into().ok())
            .ok_or(BAD)?;
        out.insert(
            id,
            Info {
                kind,
                version,
                flags: [b[1], b[2], b[3]],
                protection,
            },
        );
    }
    Ok(out)
}

fn write_infos(
    infos: &BTreeMap<u32, Info>,
    keep: &BTreeSet<u32>,
    old: &[u8],
) -> Result<Vec<u8>, String> {
    let kept: Vec<_> = infos.iter().filter(|i| keep.contains(i.0)).collect();
    let mut body = old.get(..4).ok_or(BAD)?.to_vec();
    if body[0] == 0 {
        body.extend_from_slice(&(kept.len() as u16).to_be_bytes());
    } else {
        body.extend_from_slice(&(kept.len() as u32).to_be_bytes());
    }
    for (id, info) in kept {
        let id: Vec<u8> = if info.version == 2 {
            (*id as u16).to_be_bytes().to_vec()
        } else {
            id.to_be_bytes().to_vec()
        };
        let [a, b, c] = info.flags;
        // No name: programs put file names and their own there.
        body.extend(boxed(
            b"infe",
            &[
                &[info.version, a, b, c],
                &id,
                &info.protection.to_be_bytes(),
                &info.kind,
                &[0],
            ],
        ));
    }
    Ok(boxed(b"iinf", &[&body]))
}

/// Version, and the sizes of offset, length, base and index.
fn layout(iloc: &[u8]) -> Result<(u8, usize, usize, usize, usize), String> {
    let version = *iloc.first().ok_or(BAD)?;
    let sizes = usize::from(be16(iloc, 4).ok_or(BAD)?);
    let index = if version == 0 { 0 } else { sizes & 15 };
    if version > 2 {
        return Err(BAD.into());
    }
    Ok((
        version,
        sizes >> 12,
        sizes >> 8 & 15,
        sizes >> 4 & 15,
        index,
    ))
}

fn places(iloc: &[u8]) -> Result<BTreeMap<u32, Place>, String> {
    let (version, offset, length, base, index) = layout(iloc)?;
    let id_size = if version == 2 { 4 } else { 2 };
    let mut c = Cursor { data: iloc, at: 6 };
    let mut out = BTreeMap::new();
    for _ in 0..c.take(id_size)? {
        let id = c.take(id_size)? as u32;
        let method = if version == 0 {
            0
        } else {
            c.take(2)? as u16 & 15
        };
        if c.take(2)? != 0 {
            return Err("a picture lies outside the file".into());
        }
        let start = c.take(base)?;
        let mut extents = Vec::new();
        for _ in 0..c.take(2)? {
            extents.push((c.take(index)?, c.take(offset)?, c.take(length)?));
        }
        out.insert(
            id,
            Place {
                method,
                base: start,
                extents,
            },
        );
    }
    Ok(out)
}

fn write_places(old: &[u8], places: &BTreeMap<u32, Place>, keep: &BTreeSet<u32>) -> Vec<u8> {
    let Ok((version, offset, length, base, index)) = layout(old) else {
        return Vec::new();
    };
    let kept: Vec<_> = places.iter().filter(|p| keep.contains(p.0)).collect();
    let mut body = old[..6].to_vec();
    let mut put = |v: u64, size: usize| body.extend_from_slice(&v.to_be_bytes()[8 - size..]);
    let id_size = if version == 2 { 4 } else { 2 };
    put(kept.len() as u64, id_size);
    for (id, p) in kept {
        put(u64::from(*id), id_size);
        if version > 0 {
            put(u64::from(p.method), 2);
        }
        put(0, 2);
        put(p.base, base);
        put(p.extents.len() as u64, 2);
        for (i, o, l) in &p.extents {
            put(*i, index);
            put(*o, offset);
            put(*l, length);
        }
    }
    boxed(b"iloc", &[&body])
}

fn links(iref: &[u8]) -> Result<Vec<Link>, String> {
    let size = if iref.first() == Some(&0) { 2 } else { 4 };
    let (list, stop) = split(iref, 4, iref.len());
    if stop != iref.len() {
        return Err(BAD.into());
    }
    list.iter()
        .map(|p| {
            let mut c = Cursor {
                data: &iref[p.body..p.end],
                at: 0,
            };
            let from = c.take(size)? as u32;
            let count = c.take(2)?;
            let to = (0..count)
                .map(|_| c.take(size).map(|v| v as u32))
                .collect::<Result<_, _>>()?;
            Ok(Link {
                kind: p.name,
                from,
                to,
            })
        })
        .collect()
}

fn write_links(links: &[Link], keep: &BTreeSet<u32>, wide: bool, old: &[u8]) -> Option<Vec<u8>> {
    let mut body = old.get(..4)?.to_vec();
    for l in links.iter().filter(|l| keep.contains(&l.from)) {
        let to: Vec<u32> = l.to.iter().copied().filter(|t| keep.contains(t)).collect();
        if to.is_empty() {
            continue;
        }
        let mut b = Vec::new();
        let id = |b: &mut Vec<u8>, v: u32| {
            if wide {
                b.extend_from_slice(&v.to_be_bytes())
            } else {
                b.extend_from_slice(&(v as u16).to_be_bytes())
            }
        };
        id(&mut b, l.from);
        b.extend_from_slice(&(to.len() as u16).to_be_bytes());
        for t in to {
            id(&mut b, t);
        }
        body.extend(boxed(&l.kind, &[&b]));
    }
    (body.len() > 4).then(|| boxed(b"iref", &[&body]))
}

fn associations(ipma: &[u8], uses: &mut BTreeMap<u32, Vec<(bool, usize)>>) -> Result<(), String> {
    let head = be32(ipma, 0).ok_or(BAD)?;
    let id_size = if head >> 24 == 0 { 2 } else { 4 };
    let mut c = Cursor { data: ipma, at: 4 };
    for _ in 0..c.take(4)? {
        let id = c.take(id_size)? as u32;
        for _ in 0..c.take(1)? {
            let (must, index) = if head & 1 == 1 {
                let v = c.take(2)?;
                (v & 0x8000 != 0, v & 0x7FFF)
            } else {
                let v = c.take(1)?;
                (v & 0x80 != 0, v & 0x7F)
            };
            uses.entry(id).or_default().push((must, index as usize));
        }
    }
    Ok(())
}

/// The properties that stay, in their old order with new numbers, and the new list of who uses them.
fn write_props(
    data: &[u8],
    iprp: &Part,
    props: &[Part],
    uses: &BTreeMap<u32, Vec<(bool, usize)>>,
    keep: &BTreeSet<u32>,
    options: &Options,
) -> Result<Vec<u8>, String> {
    // A reader that does not know a property marked as essential must not show the picture, so
    // taking one out quietly would change what people see.
    for (must, i) in keep.iter().filter_map(|id| uses.get(id)).flatten() {
        if *must
            && props
                .get(i.wrapping_sub(1))
                .is_some_and(|p| !KEEP.contains(&&p.name))
        {
            return Err("a part SNITCH does not know that decides how the picture looks".into());
        }
    }
    let mut number: BTreeMap<usize, usize> = BTreeMap::new();
    let mut list = Vec::new();
    for (i, p) in props.iter().enumerate() {
        let used = keep
            .iter()
            .filter_map(|id| uses.get(id))
            .flatten()
            .any(|u| u.1 == i + 1);
        if !KEEP.contains(&&p.name) || !used {
            continue;
        }
        let body = &data[p.body..p.end];
        let profile = &p.name == b"colr" && matches!(body.get(..4), Some(b"prof" | b"rICC"));
        if profile && (options.drop_profile || !icc::usable(&body[4..])) {
            continue;
        }
        number.insert(i + 1, number.len() + 1);
        match icc::clean(body.get(4..).unwrap_or_default()).filter(|_| profile) {
            Some(new) => list.extend(boxed(b"colr", &[&body[..4], &new])),
            None => list.extend(boxed(&p.name, &[body])),
        }
    }
    let ipco = boxed(b"ipco", &[&list]);
    let (_, old) = split(data, iprp.body, iprp.end)
        .0
        .iter()
        .find(|b| &b.name == b"ipma")
        .map(|b| (b.start, be32(data, b.body).unwrap_or(0)))
        .ok_or(BAD)?;
    let rows: Vec<_> = uses.iter().filter(|u| keep.contains(u.0)).collect();
    let mut body = old.to_be_bytes().to_vec();
    body.extend_from_slice(&(rows.len() as u32).to_be_bytes());
    for (id, list) in rows {
        if old >> 24 == 0 {
            body.extend_from_slice(&(*id as u16).to_be_bytes())
        } else {
            body.extend_from_slice(&id.to_be_bytes())
        }
        let list: Vec<_> = list
            .iter()
            .filter_map(|(must, i)| number.get(i).map(|n| (*must, *n)))
            .collect();
        body.push(list.len() as u8);
        for (must, n) in list {
            if old & 1 == 1 {
                body.extend_from_slice(&(n as u16 | u16::from(must) << 15).to_be_bytes());
            } else {
                body.push(n as u8 | u8::from(must) << 7);
            }
        }
    }
    Ok(boxed(b"iprp", &[&ipco, &boxed(b"ipma", &[&body])]))
}

/// Groups tie alternatives together, for instance the HDR and the plain form of one picture.
fn write_groups(data: &[u8], grpl: &Part, keep: &BTreeSet<u32>) -> Option<Vec<u8>> {
    let mut list = Vec::new();
    for g in split(data, grpl.body, grpl.end).0 {
        let b = &data[g.body..g.end];
        let count = be32(b, 8)? as usize;
        let members: Vec<u32> = (0..count.min(b.len() / 4))
            .filter_map(|i| be32(b, 12 + i * 4))
            .filter(|m| keep.contains(m))
            .collect();
        // Only these two mean something to a viewer: alternatives, and left with right.
        if members.len() < 2 || !matches!(&g.name, b"altr" | b"ster") {
            continue;
        }
        let ids: Vec<u8> = members.iter().flat_map(|m| m.to_be_bytes()).collect();
        list.extend(boxed(
            &g.name,
            &[&b[..8], &(members.len() as u32).to_be_bytes(), &ids],
        ));
    }
    (!list.is_empty()).then(|| boxed(b"grpl", &[&list]))
}

/// Which items stay: the main picture, what it is made of, what a screen shows with it, and other
/// full pictures. Not the thumbnail, and not depth maps or cut-outs of people.
fn choose(
    data: &[u8],
    infos: &BTreeMap<u32, Info>,
    links: &[Link],
    uses: &BTreeMap<u32, Vec<(bool, usize)>>,
    props: &[Part],
    primary: u32,
    options: &Options,
) -> Result<BTreeSet<u32>, String> {
    let is_picture = |id: &u32| infos.get(id).is_some_and(|i| PICTURES.contains(&&i.kind));
    if !is_picture(&primary) {
        return Err("the main picture is missing".into());
    }
    let tone = |id: &u32| infos.get(id).is_some_and(|i| &i.kind == b"tmap");
    let helper = |id: u32| -> Option<String> {
        let p = uses
            .get(&id)?
            .iter()
            .filter_map(|u| props.get(u.1.wrapping_sub(1)))
            .find(|p| &p.name == b"auxC")?;
        Some(String::from_utf8_lossy(until_nul(data.get(p.body + 4..p.end)?)).into_owned())
    };
    // Start with the pictures that stand for themselves, then add their parts.
    let mut keep: BTreeSet<u32> = BTreeSet::from([primary]);
    for id in infos.keys().filter(|id| is_picture(id)) {
        let linked = |kind: &Name| links.iter().any(|l| &l.kind == kind && l.from == *id);
        let part = links
            .iter()
            .any(|l| &l.kind == b"dimg" && l.to.contains(id));
        if part || linked(b"thmb") {
            continue;
        }
        let hdr = tone(id);
        let ok = match helper(*id) {
            Some(name) if name.contains("hdrgainmap") => !options.single,
            Some(name) => name.ends_with(":alpha") || name.ends_with("auxid:1"),
            None if linked(b"auxl") => false,
            None => {
                !options.single
                    && (!hdr
                        || links
                            .iter()
                            .any(|l| l.from == *id && l.to.contains(&primary)))
            }
        };
        if ok {
            keep.insert(*id);
        }
    }
    // Tiles, layers, and the layer behind an HDR recipe. Each round follows one level of links.
    for _ in 0..8 {
        let more: Vec<u32> = links
            .iter()
            .filter(|l| &l.kind == b"dimg" && keep.contains(&l.from))
            .flat_map(|l| l.to.iter().copied())
            .filter(is_picture)
            .filter(|id| !keep.contains(id))
            .collect();
        if more.is_empty() {
            break;
        }
        keep.extend(more);
    }
    Ok(keep)
}
