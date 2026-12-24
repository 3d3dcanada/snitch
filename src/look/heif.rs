//! HEIC and AVIF: pictures stored as numbered items, with a table of where each one is.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};

use super::bmff::{Bx, boxes, handler};
use super::stream::{Shape, fills};
use super::{Area, Ctx, Role, What, icc, path_in, tidy, tiff, xmp};
use crate::bytes::{all_zero, be_uint, be16, be32, slice, until_nul};

const PICTURES: [&[u8; 4]; 11] = [
    b"hvc1", b"hev1", b"av01", b"avc1", b"vvc1", b"jpeg", b"j2k1", b"unci", b"grid", b"iovl",
    b"iden",
];

/// Properties that decide how a picture looks.
const LOOKS: [&[u8; 4]; 24] = [
    b"ispe", b"pixi", b"colr", b"hvcC", b"lhvC", b"av1C", b"avcC", b"vvcC", b"jpgC", b"j2kH",
    b"uncC", b"cmpd", b"irot", b"imir", b"clap", b"pasp", b"auxC", b"lsel", b"a1lx", b"a1op",
    b"clli", b"mdcv", b"cclv", b"amve",
];

#[derive(Default)]
struct Item {
    kind: [u8; 4],
    name: String,
    content: String,
    extents: Vec<(usize, usize)>,
    props: Vec<usize>,
}

pub(super) fn read(ctx: &mut Ctx, area: &mut Area, meta: &Bx) -> Result<(), String> {
    const BAD: &str = "the list of pictures in the file is damaged";
    let data = area.data;
    area.known(meta.start, meta.body + 4);
    let (parts, stop) = boxes(data, meta.body + 4, meta.end);
    if stop != meta.end {
        return Err(BAD.into());
    }
    let get = |name: &[u8; 4]| parts.iter().find(|b| b.is(name)).copied();
    let mut items: BTreeMap<u32, Item> = BTreeMap::new();
    list(ctx, data, &get(b"iinf").ok_or(BAD)?, &mut items).ok_or(BAD)?;
    places(data, &get(b"iloc").ok_or(BAD)?, get(b"idat"), &mut items)?;
    let primary = get(b"pitm")
        .and_then(|b| {
            if data[b.body] == 0 {
                be16(data, b.body + 4).map(u32::from)
            } else {
                be32(data, b.body + 4)
            }
        })
        .ok_or(BAD)?;
    let links = get(b"iref")
        .map_or(Some(Vec::new()), |b| references(data, &b))
        .ok_or(BAD)?;
    let props = match get(b"iprp") {
        Some(b) => properties(data, &b, &mut items).ok_or(BAD)?,
        None => Vec::new(),
    };
    let place = area.at("picture header");
    for b in &parts {
        match &b.name {
            b"hdlr" => {
                handler(ctx, b.of(data), &place);
                area.known(b.start, b.end);
            }
            b"iinf" | b"iloc" | b"pitm" | b"iref" | b"iprp" | b"grpl" | b"dinf" => {
                area.known(b.start, b.end)
            }
            // Only the head: what stands inside has to belong to an item.
            b"idat" => area.known(b.start, b.body),
            b"free" | b"skip" if all_zero(b.of(data)) => area.known(b.start, b.end),
            _ => {
                let size = format!("{} ({} bytes)", b.label(), b.end - b.body);
                ctx.find(What::Other, "a program's own data block", &size, &place);
                area.known(b.start, b.end);
            }
        }
    }
    for p in &props {
        property(ctx, data, p, &place);
    }
    sort(ctx, area, &items, &links, &props, primary)
}

fn list(ctx: &mut Ctx, data: &[u8], iinf: &Bx, items: &mut BTreeMap<u32, Item>) -> Option<()> {
    let wide = *data.get(iinf.body)? != 0;
    let first = iinf.body + if wide { 8 } else { 6 };
    let (entries, stop) = boxes(data, first, iinf.end);
    (stop == iinf.end).then_some(())?;
    ctx.spend(entries.len() / 4).ok()?;
    for e in entries {
        let version = *data.get(e.body)?;
        if !e.is(b"infe") || !matches!(version, 2 | 3) {
            return None;
        }
        let (id, at) = if version == 2 {
            (u32::from(be16(data, e.body + 4)?), e.body + 8)
        } else {
            (be32(data, e.body + 4)?, e.body + 10)
        };
        let body = data.get(at..e.end)?;
        let kind = body.get(..4)?.try_into().ok()?;
        let name = until_nul(&body[4..]);
        let content = until_nul(body.get(4 + name.len() + 1..).unwrap_or_default());
        items.insert(
            id,
            Item {
                kind,
                name: tidy(&String::from_utf8_lossy(name), 100),
                content: String::from_utf8_lossy(content).into_owned(),
                ..Item::default()
            },
        );
    }
    Some(())
}

fn places(
    data: &[u8],
    iloc: &Bx,
    idat: Option<Bx>,
    items: &mut BTreeMap<u32, Item>,
) -> Result<(), String> {
    let bad = || String::from("the table of positions in the file is damaged");
    let version = *data.get(iloc.body).ok_or_else(bad)?;
    if version > 2 {
        return Err(bad());
    }
    let sizes = be16(data, iloc.body + 4).ok_or_else(bad)? as usize;
    let (offset, length, base) = (sizes >> 12, sizes >> 8 & 15, sizes >> 4 & 15);
    let index = if version == 0 { 0 } else { sizes & 15 };
    let id_size = if version == 2 { 4 } else { 2 };
    let mut at = iloc.body + 6;
    let mut take = |n: usize| -> Result<usize, String> {
        let v = be_uint(data, at, n)
            .filter(|_| at + n <= iloc.end)
            .ok_or_else(bad)?;
        at += n;
        usize::try_from(v).map_err(|_| bad())
    };
    let count = take(id_size)?;
    for _ in 0..count {
        let id = take(id_size)? as u32;
        let method = if version == 0 { 0 } else { take(2)? & 15 };
        let elsewhere = take(2)?;
        let start = take(base)?;
        for _ in 0..take(2)? {
            take(index)?;
            let from = start.checked_add(take(offset)?).ok_or_else(bad)?;
            let len = take(length)?;
            // ExifTool empties a metadata item by writing length zero. By the letter that means
            // "all the rest", so for a picture it stays a reason to refuse.
            let meta = |i: &Item| !PICTURES.contains(&&i.kind) && &i.kind != b"tmap";
            if len == 0 && length > 0 && count > 1 && items.get(&id).is_some_and(meta) {
                continue;
            }
            let from = match (method, idat) {
                (0, _) => from,
                (1, Some(b)) => b.body.checked_add(from).ok_or_else(bad)?,
                _ => return Err("the pictures are stored in a way SNITCH cannot follow".into()),
            };
            if elsewhere != 0
                || slice(data, from, len).is_none()
                || (len == 0 && length > 0 && count > 1)
            {
                return Err("a picture lies outside the file".into());
            }
            let end = if length == 0 { data.len() } else { from + len };
            if let Some(item) = items.get_mut(&id) {
                item.extents.push((from, end));
            }
        }
    }
    Ok(())
}

/// (kind, from, to)
type Link = ([u8; 4], u32, Vec<u32>);

fn references(data: &[u8], iref: &Bx) -> Option<Vec<Link>> {
    let size = if *data.get(iref.body)? == 0 { 2 } else { 4 };
    let (list, stop) = boxes(data, iref.body + 4, iref.end);
    (stop == iref.end).then_some(())?;
    let mut out = Vec::new();
    for b in list {
        let from = be_uint(data, b.body, size)? as u32;
        let count = be16(data, b.body + size)? as usize;
        let mut to = Vec::with_capacity(count.min(1024));
        for i in 0..count {
            let at = b.body + size + 2 + i * size;
            to.push(be_uint(data, at, size).filter(|_| at + size <= b.end)? as u32);
        }
        out.push((b.name, from, to));
    }
    Some(out)
}

fn properties(data: &[u8], iprp: &Bx, items: &mut BTreeMap<u32, Item>) -> Option<Vec<Bx>> {
    let (parts, stop) = boxes(data, iprp.body, iprp.end);
    (stop == iprp.end).then_some(())?;
    let ipco = parts.iter().find(|b| b.is(b"ipco"))?;
    let (props, stop) = boxes(data, ipco.body, ipco.end);
    (stop == ipco.end).then_some(())?;
    for ipma in parts.iter().filter(|b| b.is(b"ipma")) {
        let head = be32(data, ipma.body)?;
        let (id_size, wide) = (if head >> 24 == 0 { 2 } else { 4 }, head & 1 == 1);
        let mut at = ipma.body + 8;
        for _ in 0..be32(data, ipma.body + 4)? {
            let id = be_uint(data, at, id_size)? as u32;
            let n = usize::from(*data.get(at + id_size)?);
            at += id_size + 1;
            for _ in 0..n {
                let index = if wide {
                    at += 2;
                    be16(data, at - 2)? & 0x7FFF
                } else {
                    at += 1;
                    u16::from(data.get(at - 1)? & 0x7F)
                } as usize;
                if let (Some(item), true) = (items.get_mut(&id), index > 0) {
                    item.props.push(index - 1);
                }
            }
        }
    }
    Some(props)
}

fn property(ctx: &mut Ctx, data: &[u8], p: &Bx, place: &str) {
    let body = p.of(data);
    match &p.name {
        b"colr" if matches!(body.get(..4), Some(b"prof" | b"rICC")) => {
            icc::note(ctx, &body[4..], place)
        }
        b"udes" => {
            let text: Vec<u8> = body
                .iter()
                .map(|b| if *b == 0 { b' ' } else { *b })
                .collect();
            let text = String::from_utf8_lossy(&text).into_owned();
            path_in(ctx, &text, place);
            ctx.find(
                What::Description,
                "a title, caption or keywords",
                &text,
                place,
            );
        }
        b"crtt" | b"mdft" => ctx.find(What::Time, "when it was taken", "", place),
        name if LOOKS.contains(&name) => {}
        b"free" | b"skip" if all_zero(body) => {}
        // Where the lens stood for each eye of a 3D photo, and HDR hints: display data.
        b"cmin" | b"cmex" | b"rloc" | b"iscl" | b"rref" | b"tols" | b"altt" | b"cclx" => {}
        _ => ctx.find(
            What::Other,
            "a program's own data block",
            &format!("{} ({} bytes)", p.label(), body.len()),
            place,
        ),
    }
}

fn hash(
    data: &[u8],
    items: &BTreeMap<u32, Item>,
    links: &[Link],
    props: &[Bx],
    id: u32,
    deep: u8,
) -> [u8; 32] {
    let mut h = Sha256::new();
    if let Some(item) = items.get(&id) {
        h.update(item.kind);
        for p in item.props.iter().filter_map(|i| props.get(*i)) {
            let body = p.of(data);
            let profile = p.is(b"colr") && matches!(body.get(..4), Some(b"prof" | b"rICC"));
            if LOOKS.contains(&&p.name) && !profile {
                h.update(p.name);
                h.update(body);
            }
        }
        for (start, end) in &item.extents {
            h.update(&data[*start..*end]);
        }
        let parts = links
            .iter()
            .filter(|l| &l.0 == b"dimg" && l.1 == id)
            .flat_map(|l| &l.2);
        if deep < 4 && matches!(&item.kind, b"grid" | b"iovl" | b"iden") {
            for part in parts {
                h.update(hash(data, items, links, props, *part, deep + 1));
            }
        }
    }
    h.finalize().into()
}

fn aux_name(data: &[u8], item: &Item, props: &[Bx]) -> String {
    item.props
        .iter()
        .filter_map(|i| props.get(*i))
        .find(|p| p.is(b"auxC"))
        .map(|p| {
            String::from_utf8_lossy(until_nul(p.of(data).get(4..).unwrap_or_default())).into_owned()
        })
        .unwrap_or_default()
}

fn sort(
    ctx: &mut Ctx,
    area: &mut Area,
    items: &BTreeMap<u32, Item>,
    links: &[Link],
    props: &[Bx],
    primary: u32,
) -> Result<(), String> {
    let data = area.data;
    let from = |kind: &[u8; 4], id: u32| links.iter().any(|l| &l.0 == kind && l.1 == id);
    let tone: BTreeSet<u32> = items
        .iter()
        .filter(|i| &i.1.kind == b"tmap")
        .map(|i| *i.0)
        .collect();
    // A tile belongs to the picture that is put together from it, and is counted there.
    let tile = |id: u32| {
        links
            .iter()
            .any(|l| &l.0 == b"dimg" && !tone.contains(&l.1) && l.2.contains(&id))
    };
    let gain = |id: u32| {
        links
            .iter()
            .any(|l| &l.0 == b"dimg" && tone.contains(&l.1) && l.2.iter().skip(1).any(|x| *x == id))
    };
    let hdr = "the file holds a brightness layer for HDR screens. It was read too";
    let mut ids: Vec<u32> = items.keys().copied().filter(|i| *i != primary).collect();
    ids.insert(0, primary);
    let mut main = false;
    for id in ids {
        ctx.spend(1)?;
        let Some(item) = items.get(&id) else {
            return Err("the main picture is missing".into());
        };
        // The names two common writers give, which say nothing.
        if !item.name.is_empty()
            && !matches!(
                item.name.as_str(),
                "Color" | "Alpha" | "GMap" | "Image" | "Exif" | "XMP"
            )
        {
            ctx.find(
                What::Description,
                "a name inside the file",
                &item.name,
                &area.at("picture header"),
            );
        }
        if PICTURES.contains(&&item.kind) {
            for (s, e) in &item.extents {
                area.known(*s, *e);
            }
            let shape = item
                .props
                .iter()
                .filter_map(|i| props.get(*i))
                .find_map(|p| Shape::new(&p.name, p.of(data)));
            if let Some(shape) = shape {
                let whole: Vec<u8> = item
                    .extents
                    .iter()
                    .flat_map(|(s, e)| data[*s..*e].iter().copied())
                    .collect();
                if !fills(ctx, &whole, shape) {
                    return Err("a picture in the file is damaged, or is no picture".into());
                }
            }
            if tile(id) && id != primary {
                continue;
            }
            let aux = aux_name(data, item, props);
            let role = if id == primary {
                // Without its size no program can show it, and the list of properties is broken.
                if !item
                    .props
                    .iter()
                    .filter_map(|i| props.get(*i))
                    .any(|p| p.is(b"ispe"))
                {
                    return Err("the list of pictures in the file is damaged".into());
                }
                main = true;
                Role::Main
            } else if from(b"thmb", id) {
                ctx.find(
                    What::Preview,
                    "a small copy of the picture, which can show what was cut out later",
                    "",
                    &area.at("thumbnail"),
                );
                Role::Extra
            } else if aux.contains("hdrgainmap") || gain(id) {
                ctx.note("hdr-layer", hdr);
                Role::HdrLayer
            } else if aux.ends_with(":alpha") || aux.ends_with("auxid:1") {
                Role::Alpha
            } else if from(b"auxl", id) || !aux.is_empty() {
                let says = if aux.contains("depth") || aux.ends_with("auxid:2") {
                    "a depth map of the scene"
                } else if aux.contains("matte") || aux.contains("skin") || aux.contains("hair") {
                    "a cut-out of the people in the picture"
                } else {
                    "a hidden helper picture"
                };
                ctx.find(What::HiddenPicture, says, &aux, &area.at("hidden picture"));
                Role::Extra
            } else {
                Role::Another
            };
            ctx.picture(role, hash(data, items, links, props, id, 0));
            continue;
        }
        let bytes: Vec<u8> = item
            .extents
            .iter()
            .flat_map(|(s, e)| data[*s..*e].iter().copied())
            .collect();
        for (s, e) in &item.extents {
            area.read(*s, *e);
        }
        match &item.kind {
            b"tmap" => {
                ctx.note("hdr-layer", hdr);
                ctx.picture(Role::HdrLayer, hash(data, items, links, props, id, 0));
                if bytes.len() > 300 {
                    ctx.find(
                        What::Other,
                        "notes in the HDR settings",
                        "",
                        &area.at("HDR settings"),
                    );
                }
            }
            b"Exif" => {
                // Four bytes say where the block starts, counted from behind them.
                let skip = be32(&bytes, 0).unwrap_or(0) as usize;
                let start = 4usize.saturating_add(skip).min(bytes.len());
                let block = &bytes[start..];
                let block = block.strip_prefix(b"Exif\0\0").unwrap_or(block);
                let gap = bytes.get(4..start).unwrap_or_default();
                if gap != b"Exif\0\0" && !all_zero(gap) {
                    ctx.find(
                        What::HiddenData,
                        "bytes in front of the metadata block",
                        &format!("{} bytes", gap.len()),
                        &area.at("EXIF"),
                    );
                }
                if !all_zero(&bytes) {
                    tiff::block(ctx, block, &area.at("EXIF"));
                }
            }
            b"mime" if item.content.contains("rdf") || item.content.contains("xmp") => {
                if !all_zero(&bytes) {
                    xmp::read(ctx, &bytes, &area.at("XMP"));
                }
            }
            _ if all_zero(&bytes) => {}
            _ => ctx.find(
                What::Other,
                "a program's own data block",
                &format!(
                    "{} {} ({} bytes)",
                    tidy(&String::from_utf8_lossy(&item.kind), 8),
                    item.content,
                    bytes.len()
                ),
                &area.at("picture header"),
            ),
        }
    }
    if !main {
        return Err("the main picture is missing".into());
    }
    Ok(())
}
