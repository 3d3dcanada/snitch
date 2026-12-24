//! The box format behind MP4, MOV, HEIC and AVIF: the outer boxes, and the movie part. Pictures
//! stored as items are in `heif`.

use sha2::{Digest, Sha256};

use super::{Area, Ctx, Role, What, file, heif, path_in, stream, sweep, tidy, xmp};
use crate::bytes::{all_zero, be16, be32, be64, fourcc, slice, until_nul};
use crate::kind::Kind;

#[derive(Debug, Clone, Copy)]
pub(super) struct Bx {
    pub name: [u8; 4],
    pub start: usize,
    pub body: usize,
    pub end: usize,
}

impl Bx {
    pub fn is(&self, name: &[u8; 4]) -> bool {
        &self.name == name
    }

    pub fn of<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.body..self.end]
    }

    pub fn label(&self) -> String {
        tidy(&String::from_utf8_lossy(&self.name), 8)
    }
}

/// The boxes from here to `end`, and where that stopped making sense.
pub(super) fn boxes(data: &[u8], from: usize, end: usize) -> (Vec<Bx>, usize) {
    let mut out = Vec::new();
    let mut at = from;
    while at + 8 <= end && out.len() < 10_000 {
        let (Some(size), Some(name)) = (be32(data, at), fourcc(data, at + 4)) else {
            break;
        };
        let (size, head) = match size {
            0 => (end - at, 8),
            1 => match be64(data, at + 8).and_then(|s| usize::try_from(s).ok()) {
                Some(s) => (s, 16),
                None => break,
            },
            s => (s as usize, 8),
        };
        if size < head || size > end - at {
            break;
        }
        out.push(Bx {
            name,
            start: at,
            body: at + head,
            end: at + size,
        });
        at += size;
    }
    (out, at)
}

pub(super) fn child(data: &[u8], parent: &Bx, name: &[u8; 4]) -> Option<Bx> {
    boxes(data, parent.body, parent.end)
        .0
        .into_iter()
        .find(|b| b.is(name))
}

const XMP_ID: [u8; 16] = [
    0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC,
];
const C2PA_ID: [u8; 16] = [
    0xD8, 0xFE, 0xC3, 0xD6, 0x1B, 0x0E, 0x48, 0x3C, 0x92, 0x97, 0x58, 0x28, 0x87, 0x7E, 0xC4, 0x81,
];

pub(super) fn read(ctx: &mut Ctx, area: &mut Area, kind: Kind) -> Result<(), String> {
    let data = area.data;
    let (top, stop) = boxes(data, 0, data.len());
    if stop < data.len() && !all_zero(&data[stop..]) {
        // Not a tidy end. Either the file is cut short, or something was stuck on behind it.
        let whole = top.iter().any(|b| b.is(b"moov") || b.is(b"meta"));
        if !whole {
            return Err("the file is damaged or cut short".into());
        }
        ctx.find(
            What::HiddenData,
            "bytes after the end of the file proper",
            &format!("{} bytes", data.len() - stop),
            &area.at("after the picture"),
        );
        area.known(stop, data.len());
    }
    if top
        .iter()
        .any(|b| [*b"moof", *b"sidx", *b"mfra", *b"ssix"].contains(&b.name))
    {
        return Err("a video in fragments, which SNITCH cannot read all the way".into());
    }
    let still = kind != Kind::Video;
    let (mut metas, mut movies) = (0, 0);
    for b in &top {
        ctx.spend(1)?;
        match &b.name {
            b"mdat" => area.known(b.start, b.body),
            b"meta" if still => {
                heif::read(ctx, area, b)?;
                metas += 1;
            }
            b"moov" => {
                movie(ctx, area, b, &top)?;
                movies += 1;
            }
            _ => outer(ctx, area, b),
        }
    }
    if metas + movies == 0 {
        return Err("the file holds no picture".into());
    }
    Ok(())
}

/// A box that is not picture data. Used at the top and inside the movie header.
fn outer(ctx: &mut Ctx, area: &mut Area, b: &Bx) {
    let data = area.data;
    let body = b.of(data);
    let place = area.at(&format!("{} box", b.label()));
    match &b.name {
        b"ftyp" if body.len() <= 256 => area.known(b.start, b.end),
        b"free" | b"skip" | b"wide" => {
            if !all_zero(body) {
                let text = tidy(&String::from_utf8_lossy(&body[..body.len().min(400)]), 100);
                ctx.find(
                    What::HiddenData,
                    "bytes in an unused part of the file",
                    &text,
                    &place,
                );
            }
            area.known(b.start, b.end);
        }
        b"udta" => {
            user_data(ctx, data, b, &area.at("video notes"));
            area.read(b.start, b.end);
        }
        b"meta" => {
            keyed(ctx, data, b, &area.at("video notes"));
            area.read(b.start, b.end);
        }
        b"uuid" => {
            let id = body.get(..16).unwrap_or_default();
            let rest = body.get(16..).unwrap_or_default();
            if id == XMP_ID {
                xmp::read(ctx, rest, &area.at("XMP"));
                area.read(b.start, b.end);
            } else if id == C2PA_ID {
                sweep::credential(ctx, rest, &area.at("C2PA"));
                area.read(b.start, b.end);
            } else {
                ctx.find(
                    What::Other,
                    "a program's own data block",
                    &format!("{} bytes", rest.len()),
                    &place,
                );
                area.known(b.start, b.end);
            }
        }
        b"mpvd" => {
            let place = area.at("the video behind the picture");
            ctx.find(
                What::Video,
                "a short video behind the picture, usually with sound",
                &format!("{} bytes", body.len()),
                &place,
            );
            let found = ctx.pictures.len();
            file(
                ctx,
                body,
                area.base + b.body,
                &format!("{place}, "),
                area.depth + 1,
            );
            ctx.pictures.truncate(found);
            area.read(b.start, b.end);
        }
        b"sefd" => {
            ctx.find(
                What::HiddenData,
                "the phone's own notes",
                &format!("{} bytes", body.len()),
                &place,
            );
            area.known(b.start, b.end);
        }
        b"PICT" | b"pnot" => {
            ctx.find(What::Preview, "a small copy of the picture", "", &place);
            area.known(b.start, b.end);
        }
        _ => {
            ctx.find(
                What::Other,
                "a program's own data block",
                &format!("{} ({} bytes)", b.label(), body.len()),
                &place,
            );
            area.known(b.start, b.end);
        }
    }
}

/// Seconds since 1904, which is how these files count.
fn date(seconds: u64) -> String {
    let unix = seconds as i64 - 2_082_844_800;
    let days = unix.div_euclid(86_400);
    let clock = unix.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        clock / 3600,
        clock / 60 % 60,
        clock % 60
    )
}

/// The two time stamps at the start of `mvhd`, `tkhd` and `mdhd`.
fn stamp(ctx: &mut Ctx, body: &[u8], place: &str) {
    let long = body.first() == Some(&1);
    let read = |i: usize| {
        if long {
            be64(body, 4 + i * 8)
        } else {
            be32(body, 4 + i * 4).map(u64::from)
        }
    };
    if let Some(t) = read(0).filter(|t| *t > 0).or(read(1).filter(|t| *t > 0)) {
        ctx.find(
            What::Time,
            "when it was filmed",
            &date(t.min(1 << 40)),
            place,
        );
    }
}

struct Chunk {
    start: usize,
    /// `None` when the file does not say, which old sound formats do not.
    end: Option<usize>,
}

fn movie(ctx: &mut Ctx, area: &mut Area, moov: &Bx, top: &[Bx]) -> Result<(), String> {
    let data = area.data;
    let place = area.at("video header");
    area.known(moov.start, moov.body);
    let (children, stop) = boxes(data, moov.body, moov.end);
    if stop < moov.end && !all_zero(&data[stop..moov.end]) {
        return Err("the video header is damaged".into());
    }
    area.known(stop, moov.end);
    let mut tracks: Vec<(Vec<Chunk>, Option<Role>, Sha256)> = Vec::new();
    let mut seen = 0;
    for b in &children {
        ctx.spend(1)?;
        match &b.name {
            b"mvhd" => {
                stamp(ctx, b.of(data), &place);
                area.known(b.start, b.end);
            }
            b"iods" => area.known(b.start, b.end),
            b"cmov" | b"mvex" | b"rmra" | b"pssh" => {
                return Err("a kind of video SNITCH cannot read all the way".into());
            }
            b"trak" => {
                let (chunks, shown, hash) = track(ctx, area, b)?;
                let role = shown.then(|| {
                    seen += 1;
                    if seen == 1 { Role::Main } else { Role::Another }
                });
                tracks.push((chunks, role, hash));
            }
            _ => outer(ctx, area, b),
        }
    }
    // An open-ended chunk runs to the start of the next one, or to the end of its data box.
    let mut stops: Vec<usize> = tracks
        .iter()
        .flat_map(|t| t.0.iter().map(|c| c.start))
        .collect();
    stops.extend(top.iter().filter(|b| b.is(b"mdat")).map(|b| b.end));
    stops.push(data.len());
    stops.sort_unstable();
    for (chunks, role, mut hash) in tracks {
        for c in &chunks {
            let end = c.end.unwrap_or_else(|| {
                stops[stops
                    .partition_point(|s| *s <= c.start)
                    .min(stops.len() - 1)]
            });
            let bytes = data
                .get(c.start..end)
                .ok_or("the video points outside the file")?;
            hash.update(bytes);
            area.known(c.start, end);
        }
        if let Some(role) = role {
            ctx.picture(role, hash.finalize().into());
        }
    }
    Ok(())
}

/// Names every encoder writes, which say nothing.
fn plain_handler(name: &str) -> bool {
    let n = name
        .trim_matches(|c: char| !c.is_ascii_graphic())
        .to_ascii_lowercase();
    n.is_empty()
        || matches!(
            n.as_str(),
            "videohandler"
                | "video handler"
                | "soundhandler"
                | "sound handler"
                | "subtitlehandler"
                | "datahandler"
                | "picturehandler"
                | "pict"
                | "video"
                | "sound"
                | "alias data handler"
                | "apple alias data handler"
        )
}

pub(super) fn handler(ctx: &mut Ctx, body: &[u8], place: &str) -> [u8; 4] {
    let name = String::from_utf8_lossy(body.get(24..).unwrap_or_default()).into_owned();
    // QuickTime puts a length byte in front of the name.
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    if !plain_handler(&name) {
        ctx.find(
            What::Software,
            "the program or camera that wrote it",
            &name,
            place,
        );
    }
    fourcc(body, 8).unwrap_or_default()
}

type Track = (Vec<Chunk>, bool, Sha256);

fn track(ctx: &mut Ctx, area: &mut Area, trak: &Bx) -> Result<Track, String> {
    const BAD: &str = "a track of the video is damaged";
    let data = area.data;
    let place = area.at("video track");
    let mdia = child(data, trak, b"mdia").ok_or(BAD)?;
    let minf = child(data, &mdia, b"minf").ok_or(BAD)?;
    let stbl = child(data, &minf, b"stbl").ok_or(BAD)?;
    let hdlr = child(data, &mdia, b"hdlr").ok_or(BAD)?;
    let kind = handler(ctx, hdlr.of(data), &place);
    let mut hash = Sha256::new();
    hash.update(kind);
    for b in [trak, &mdia, &minf, &stbl] {
        area.known(b.start, b.body);
    }
    for b in inside(ctx, data, trak)? {
        match &b.name {
            b"mdia" => {}
            b"tkhd" => {
                let body = b.of(data);
                stamp(ctx, body, &place);
                // Layer, volume, rotation and size.
                hash.update(
                    body.get(body.len().saturating_sub(52)..)
                        .unwrap_or_default(),
                );
                area.known(b.start, b.end);
            }
            b"edts" => {
                hash.update(b.of(data));
                area.known(b.start, b.end);
            }
            b"tref" | b"tapt" | b"load" => area.known(b.start, b.end),
            _ => outer(ctx, area, &b),
        }
    }
    for b in inside(ctx, data, &mdia)? {
        match &b.name {
            b"minf" => {}
            b"mdhd" => {
                stamp(ctx, b.of(data), &place);
                area.known(b.start, b.end);
            }
            b"hdlr" | b"elng" => area.known(b.start, b.end),
            _ => outer(ctx, area, &b),
        }
    }
    for b in inside(ctx, data, &minf)? {
        match &b.name {
            b"stbl" => {}
            b"hdlr" => {
                handler(ctx, b.of(data), &place);
                area.known(b.start, b.end);
            }
            b"dinf" => {
                references(ctx, data, &b, &place)?;
                area.known(b.start, b.end);
            }
            b"vmhd" | b"smhd" | b"nmhd" | b"gmhd" | b"hmhd" | b"sthd" => area.known(b.start, b.end),
            _ => outer(ctx, area, &b),
        }
    }
    let chunks = samples(ctx, area, &stbl, &kind, &mut hash)?;
    let mut shown = true;
    match &kind {
        b"vide" | b"soun" | b"auxv" | b"pict" => {}
        b"text" | b"sbtl" | b"subt" | b"clcp" => {
            let mut words = String::new();
            // All of it: a drone may fly for minutes before it knows where it is.
            for c in &chunks {
                if let Some(bytes) = c.end.and_then(|e| data.get(c.start..e)) {
                    words.push_str(&String::from_utf8_lossy(bytes));
                    words.push(' ');
                }
                if words.len() > 32 << 20 {
                    return Err("more subtitles than SNITCH reads".into());
                }
            }
            let lower = words.to_ascii_lowercase();
            if ["gps", "latitude", "longitude"]
                .iter()
                .any(|w| lower.contains(w))
            {
                shown = false;
                ctx.find(
                    What::Location,
                    "the route, written as subtitles",
                    &words,
                    &place,
                );
            } else {
                let text = tidy(&words, 60);
                ctx.note(
                    "subtitles",
                    &format!("subtitles or chapter names stay in the file: \"{text}\""),
                );
            }
        }
        b"tmcd" => {
            shown = false;
            ctx.find(What::Time, "a time code track", "", &place);
        }
        _ => {
            shown = false;
            let entry = child(data, &stbl, b"stsd")
                .and_then(|b| fourcc(data, b.body + 12))
                .unwrap_or_default();
            let says = match &entry {
                b"gpmd" => {
                    "a hidden track with the camera's sensor log, which can hold the whole route"
                }
                b"camm" => {
                    "a hidden track with how the camera moved, which can hold the whole route"
                }
                _ => "a hidden track of data the camera wrote while filming",
            };
            ctx.find(
                What::HiddenData,
                says,
                &tidy(&String::from_utf8_lossy(&entry), 8),
                &place,
            );
        }
    }
    Ok((chunks, shown, hash))
}

/// The children of a box, which have to fill it.
fn inside(ctx: &mut Ctx, data: &[u8], b: &Bx) -> Result<Vec<Bx>, String> {
    let (children, stop) = boxes(data, b.body, b.end);
    ctx.spend(children.len())?;
    // QuickTime allows four zero bytes at the end of a list.
    if stop < b.end && !all_zero(&data[stop..b.end]) {
        return Err(format!("the {} part of the video is damaged", b.label()));
    }
    Ok(children)
}

/// Where the samples are. Older editing programs wrote the path of the original file here.
fn references(ctx: &mut Ctx, data: &[u8], dinf: &Bx, place: &str) -> Result<(), String> {
    let Some(dref) = child(data, dinf, b"dref") else {
        return Ok(());
    };
    for b in boxes(data, dref.body + 8, dref.end).0 {
        let body = b.of(data);
        if body.get(3).is_none_or(|f| f & 1 == 0) {
            return Err("the video points to another file for its pictures".into());
        }
        if !all_zero(body.get(4..).unwrap_or_default()) {
            let text = String::from_utf8_lossy(&body[4..]).into_owned();
            ctx.find(
                What::FilePath,
                "where the original file was on somebody's computer",
                &text,
                place,
            );
        }
    }
    Ok(())
}

/// Parts of a sample description that a decoder needs.
const CODEC: [&[u8; 4]; 47] = [
    b"avcC", b"hvcC", b"lhvC", b"hvcE", b"av1C", b"vpcC", b"vvcC", b"esds", b"colr", b"pasp",
    b"btrt", b"clap", b"fiel", b"gama", b"chan", b"chnl", b"wave", b"dvcC", b"dvvC", b"dvwC",
    b"vexu", b"hfov", b"mdcv", b"clli", b"amve", b"cclv", b"SmDm", b"CoLL", b"st3d", b"sv3d",
    b"dac3", b"dec3", b"dOps", b"alac", b"pcmC", b"srat", b"damr", b"d263", b"ftab", b"frma",
    b"ccst", b"auxi", b"cslg", b"m4ds", b"SA3D", b"jp2h", b"mp4a",
];

fn description(
    ctx: &mut Ctx,
    area: &mut Area,
    stsd: &Bx,
    kind: &[u8; 4],
    hash: &mut Sha256,
) -> Result<(), String> {
    let data = area.data;
    let place = area.at("video track");
    area.known(stsd.start, stsd.body + 8);
    let (entries, stop) = boxes(data, stsd.body + 8, stsd.end);
    if stop != stsd.end {
        return Err("the video description is damaged".into());
    }
    for e in entries {
        hash.update(e.name);
        let body = e.of(data);
        let fixed = match kind {
            b"vide" | b"auxv" | b"pict" => {
                // 32 bytes for the name of the encoder, with its length in front.
                let name = slice(body, 42, 32).unwrap_or_default();
                let name = tidy(
                    &String::from_utf8_lossy(until_nul(name.get(1..).unwrap_or_default())),
                    40,
                );
                if !name.is_empty() {
                    ctx.find(What::Software, "the encoder of the video", &name, &place);
                }
                78
            }
            b"soun" => match be16(body, 8) {
                Some(1) => 44,
                Some(2) => 64,
                _ => 28,
            },
            _ => {
                area.known(e.start, e.end);
                continue;
            }
        };
        // Everything but the encoder's name.
        hash.update(body.get(..42.min(body.len())).unwrap_or_default());
        area.known(e.start, (e.body + fixed).min(e.end));
        let (parts, _) = boxes(data, e.body + fixed, e.end);
        for p in parts {
            if CODEC.contains(&&p.name) {
                hash.update(p.name);
                hash.update(p.of(data));
                area.known(p.start, p.end);
            } else if p.is(b"free") && all_zero(p.of(data)) {
                area.known(p.start, p.end);
            }
        }
        // What is left stays unclaimed, and so turns up as bytes nobody accounts for.
    }
    Ok(())
}

fn samples(
    ctx: &mut Ctx,
    area: &mut Area,
    stbl: &Bx,
    kind: &[u8; 4],
    hash: &mut Sha256,
) -> Result<Vec<Chunk>, String> {
    const BAD: &str = "the sample table of the video is damaged";
    let data = area.data;
    let parts = inside(ctx, data, stbl)?;
    let get = |name: &[u8; 4]| parts.iter().find(|b| b.is(name)).copied();
    for b in &parts {
        match &b.name {
            b"stsd" => description(ctx, area, b, kind, hash)?,
            b"stts" | b"ctts" | b"stss" | b"stsz" | b"stz2" | b"stsc" | b"sdtp" | b"sbgp"
            | b"sgpd" | b"cslg" | b"stsh" | b"stdp" | b"padb" | b"stps" | b"subs" => {
                hash.update(b.name);
                hash.update(b.of(data));
                area.known(b.start, b.end);
            }
            b"stco" | b"co64" => area.known(b.start, b.end),
            b"free" if all_zero(b.of(data)) => area.known(b.start, b.end),
            // `saiz` and `saio` belong to encrypted video; anything else is unknown.
            _ => {
                return Err(format!(
                    "a part of the video SNITCH does not know ({})",
                    b.label()
                ));
            }
        }
    }
    let offsets: (Bx, usize) = match (get(b"stco"), get(b"co64")) {
        (Some(b), _) => (b, 4),
        (None, Some(b)) => (b, 8),
        _ => return Err(BAD.into()),
    };
    let stsc = get(b"stsc").ok_or(BAD)?;
    let count = be32(data, offsets.0.body + 4).ok_or(BAD)? as usize;
    if slice(
        data,
        offsets.0.body + 8,
        count.checked_mul(offsets.1).ok_or(BAD)?,
    )
    .is_none()
    {
        return Err(BAD.into());
    }
    let size = Sizes::new(data, &parts).ok_or(BAD)?;
    let sure = kind != b"soun" || size.sure(data, get(b"stsd"));
    let runs = be32(data, stsc.body + 4).ok_or(BAD)? as usize;
    if slice(data, stsc.body + 8, runs.checked_mul(12).ok_or(BAD)?).is_none() {
        return Err(BAD.into());
    }
    let run = |i: usize| -> Option<(usize, usize)> {
        (i < runs).then_some(())?;
        let at = stsc.body + 8 + i * 12;
        Some((be32(data, at)? as usize, be32(data, at + 4)? as usize))
    };
    let shape = get(b"stsd").and_then(|b| shape(data, &b));
    // In Motion JPEG every frame of the film is a JPEG of its own.
    let frames = get(b"stsd")
        .and_then(|b| fourcc(data, b.body + 12))
        .is_some_and(|c| matches!(&c, b"jpeg" | b"mjpa" | b"mjpb" | b"png "));
    let mut out = Vec::with_capacity(count);
    let (mut current, mut sample) = (0, 0usize);
    for c in 0..count {
        let at = offsets.0.body + 8 + c * offsets.1;
        let start = crate::bytes::be_uint(data, at, offsets.1)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(BAD)?;
        while run(current + 1).is_some_and(|r| r.0 <= c + 1) {
            current += 1;
        }
        let per = run(current).ok_or(BAD)?.1;
        let len = size.sum(data, sample, per).ok_or(BAD)?;
        if frames {
            let mut from = start;
            for i in sample..sample.saturating_add(per).min(size.count) {
                area.starts.insert(from);
                from += size.sum(data, i, 1).ok_or(BAD)?;
            }
        }
        if let Some(shape) = shape.filter(|_| kind != b"soun") {
            let mut from = start;
            for i in sample..sample.saturating_add(per).min(size.count) {
                let one = size.sum(data, i, 1).ok_or(BAD)?;
                let bytes = slice(data, from, one).ok_or(BAD)?;
                if !stream::fills(ctx, bytes, shape) {
                    return Err("the picture data of the video is damaged, or is no picture".into());
                }
                from += one;
            }
        }
        sample = sample.checked_add(per).ok_or(BAD)?;
        let end = start
            .checked_add(len)
            .filter(|e| *e <= data.len())
            .ok_or(BAD)?;
        out.push(Chunk {
            start,
            end: sure.then_some(end),
        });
    }
    Ok(out)
}

/// What the pictures of this track have to look like, when it is one of the formats SNITCH knows.
fn shape(data: &[u8], stsd: &Bx) -> Option<stream::Shape> {
    let entries = boxes(data, stsd.body + 8, stsd.end).0;
    // Two descriptions in one track can differ, and nothing here says which sample has which.
    let [entry] = entries.as_slice() else {
        return None;
    };
    let (parts, _) = boxes(data, entry.body + 78, entry.end);
    parts
        .iter()
        .find_map(|p| stream::Shape::new(&p.name, p.of(data)))
}

/// The sizes of the samples: one for all, or a table.
struct Sizes {
    same: usize,
    table: usize,
    bits: usize,
    count: usize,
}

impl Sizes {
    fn new(data: &[u8], parts: &[Bx]) -> Option<Sizes> {
        let find = |name: &[u8; 4]| parts.iter().find(|b| b.is(name));
        if let Some(b) = find(b"stsz") {
            let (same, count) = (
                be32(data, b.body + 4)? as usize,
                be32(data, b.body + 8)? as usize,
            );
            if same == 0 {
                slice(data, b.body + 12, count.checked_mul(4)?)
                    .filter(|_| b.body + 12 + count * 4 <= b.end)?;
            }
            return Some(Sizes {
                same,
                table: b.body + 12,
                bits: 32,
                count,
            });
        }
        let b = find(b"stz2")?;
        let bits = usize::from(*data.get(b.body + 7)?);
        let count = be32(data, b.body + 8)? as usize;
        if !matches!(bits, 8 | 16) {
            return None;
        }
        slice(data, b.body + 12, count.checked_mul(bits / 8)?)?;
        Some(Sizes {
            same: 0,
            table: b.body + 12,
            bits,
            count,
        })
    }

    fn sum(&self, data: &[u8], from: usize, n: usize) -> Option<usize> {
        if self.same > 0 {
            return self.same.checked_mul(n);
        }
        let end = from.checked_add(n)?.min(self.count);
        let mut sum = 0usize;
        for i in from..end {
            sum = sum.checked_add(crate::bytes::be_uint(
                data,
                self.table + i * self.bits / 8,
                self.bits / 8,
            )? as usize)?;
        }
        Some(sum)
    }

    /// Old sound formats give one sample size that is not a size in bytes. It can be trusted only
    /// when it is what plain uncompressed sound would need.
    fn sure(&self, data: &[u8], stsd: Option<Bx>) -> bool {
        if self.same == 0 {
            return true;
        }
        let Some(e) = stsd.map(|b| b.body + 16) else {
            return false;
        };
        match (be16(data, e + 16), be16(data, e + 18)) {
            (Some(channels), Some(bits)) => {
                self.same == usize::from(channels) * usize::from(bits) / 8
            }
            _ => false,
        }
    }
}

/// Text in the QuickTime way (length, language, words), in the iTunes way, or bare.
fn words(data: &[u8], b: &Bx) -> String {
    let body = b.of(data);
    if let Some(d) = child(data, b, b"data") {
        return tidy(
            &String::from_utf8_lossy(d.of(data).get(8..).unwrap_or_default()),
            120,
        );
    }
    let len = be16(body, 0).unwrap_or(0) as usize;
    let text = if len > 0 && len + 4 <= body.len() && b.name[0] == 0xA9 {
        &body[4..4 + len]
    } else if body.starts_with(&[0, 0, 0, 0]) {
        // The 3GPP kind: version, flags, language.
        body.get(6..).unwrap_or_default()
    } else {
        body
    };
    let text: Vec<u8> = text.iter().copied().filter(|c| *c != 0).collect();
    tidy(&String::from_utf8_lossy(&text), 120)
}

/// The place box of the 3GPP standard: language, a name, a role, and then the numbers.
fn place_3gpp(body: &[u8]) -> Option<String> {
    let name = crate::bytes::until_nul(body.get(6..)?);
    let at = 6 + name.len() + 2;
    let part = |i: usize| Some(f64::from(be32(body, at + i * 4)? as i32) / 65_536.0);
    let (lon, lat) = (part(0)?, part(1)?);
    let name = String::from_utf8_lossy(name);
    Some(tidy(&format!("{lat:.4}, {lon:.4} {name}"), 120))
}

fn user_data(ctx: &mut Ctx, data: &[u8], udta: &Bx, place: &str) {
    let mut other = 0;
    for b in boxes(data, udta.body, udta.end).0 {
        if ctx.spend(1).is_err() {
            return;
        }
        if b.is(b"meta") {
            keyed(ctx, data, &b, place);
            continue;
        }
        if b.is(b"free") {
            continue;
        }
        let text = if b.is(b"loci") {
            place_3gpp(b.of(data)).unwrap_or_default()
        } else {
            words(data, &b)
        };
        let (what, says) = match &b.name {
            b"\xA9xyz" | b"loci" => (What::Location, "where it was filmed"),
            b"\xA9day" | b"yrrc" => (What::Time, "when it was filmed"),
            b"\xA9mak" | b"\xA9mod" | b"manu" | b"modl" => (What::Camera, "the camera or phone"),
            b"\xA9swr" | b"\xA9too" | b"\xA9enc" => (What::Software, "the program that wrote it"),
            b"\xA9nam" | b"\xA9cmt" | b"\xA9des" | b"\xA9inf" | b"titl" | b"dscp" | b"kywd"
            | b"name" | b"chpl" => (What::Description, "a title, caption or keywords"),
            b"\xA9ART" | b"\xA9aut" | b"\xA9wrt" | b"auth" | b"perf" => {
                (What::Name, "the name of the person who made it")
            }
            b"\xA9cpy" | b"cprt" => (What::Credit, "a credit or copyright line"),
            b"CAME" => (What::SerialNumber, "a number that is unique to the camera"),
            b"XMP_" => {
                xmp::read(ctx, b.of(data), &format!("{place}, XMP"));
                continue;
            }
            b"Exif" | b"thmb" | b"PICT" => (What::Preview, "a small copy of the picture"),
            _ => {
                path_in(ctx, &text, place);
                other += 1;
                continue;
            }
        };
        path_in(ctx, &text, place);
        ctx.find(what, says, &text, place);
    }
    if other > 0 {
        ctx.find(
            What::Other,
            "the camera's own notes",
            &super::fields(other),
            place,
        );
    }
}

/// `meta` with its list of keys, which is where phones put the place and the model.
fn keyed(ctx: &mut Ctx, data: &[u8], meta: &Bx, place: &str) {
    // QuickTime leaves out the version field that the MP4 standard asks for.
    let body = if slice(data, meta.body + 4, 4) == Some(b"hdlr") {
        meta.body
    } else {
        meta.body + 4
    };
    let (parts, _) = boxes(data, body, meta.end);
    let mut names: Vec<String> = Vec::new();
    let mut other = 0;
    if let Some(keys) = parts.iter().find(|b| b.is(b"keys")) {
        for b in boxes(data, keys.body + 8, keys.end)
            .0
            .into_iter()
            .take(1000)
        {
            names.push(tidy(&String::from_utf8_lossy(b.of(data)), 100));
        }
    }
    for part in &parts {
        match &part.name {
            b"hdlr" | b"keys" | b"ilst" | b"free" => {}
            b"xml " => xmp::read(
                ctx,
                part.of(data).get(4..).unwrap_or_default(),
                &format!("{place}, XMP"),
            ),
            _ => other += 1,
        }
    }
    let Some(list) = parts.iter().find(|b| b.is(b"ilst")) else {
        return;
    };
    for b in boxes(data, list.body, list.end).0 {
        if ctx.spend(1).is_err() {
            return;
        }
        let text = words(data, &b);
        let index = u32::from_be_bytes(b.name) as usize;
        let name = names
            .get(index.wrapping_sub(1))
            .cloned()
            .unwrap_or_else(|| b.label());
        path_in(ctx, &text, place);
        let n = name.to_ascii_lowercase();
        let (what, says) = match n.rsplit('.').next().unwrap_or_default() {
            "horizontal" if n.contains("accuracy") => {
                (What::Location, "how exact that place is, in metres")
            }
            "iso6709" => (What::Location, "where it was filmed"),
            _ if n.contains("location") => (What::Location, "more about where it was filmed"),
            "make" | "model" => (What::Camera, "the camera or phone"),
            "software" | "too" | "encoder" => (What::Software, "the program that wrote it"),
            "creationdate" | "day" | "date" => (What::Time, "when it was filmed"),
            "identifier" => (What::Identifier, "an id that ties this video to a photo"),
            "author" | "artist" | "art" | "director" | "producer" => {
                (What::Name, "the name of the person who made it")
            }
            "copyright" | "cprt" => (What::Credit, "a credit or copyright line"),
            "title" | "nam" | "comment" | "cmt" | "description" | "desc" | "keywords"
            | "displayname" => (What::Description, "a title, caption or keywords"),
            _ => {
                other += 1;
                continue;
            }
        };
        ctx.find(what, says, &text, place);
    }
    if other > 0 {
        ctx.find(
            What::Other,
            "the camera's own notes",
            &super::fields(other),
            place,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::date;

    #[test]
    fn the_movie_clock_starts_in_1904() {
        assert_eq!(date(0), "1904-01-01 00:00:00 UTC");
        assert_eq!(date(2_082_844_800), "1970-01-01 00:00:00 UTC");
        assert_eq!(date(2_082_844_800 + 951_782_400), "2000-02-29 00:00:00 UTC");
    }
}
