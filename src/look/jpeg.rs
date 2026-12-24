//! JPEG: every picture in the file, what stands between them, and what comes after the last.

use sha2::{Digest, Sha256};

use super::scan::Walk;
use super::{Area, Ctx, Role, What, file, icc, iptc, ordinal, sweep, tiff, xmp};
use crate::bytes::{all_zero, be16, be32, find, le16, le32, slice};

const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const XMP_MORE: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const ISO_GAIN: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";

/// What one picture said about itself while it was read.
#[derive(Default)]
struct One {
    end: usize,
    /// It is the brightness layer for HDR screens.
    gain: bool,
    /// (offset in the file, type) of the pictures its index lists.
    index: Vec<(usize, u32)>,
}

pub(super) fn read(ctx: &mut Ctx, area: &mut Area) -> Result<(), String> {
    let first = picture(ctx, area, 0, Role::Main, "")?;
    let mut at = first.end;
    let mut count = 1;
    while at < area.data.len() {
        let rest = &area.data[at..];
        if all_zero(rest) {
            break;
        }
        let zeros = rest.iter().position(|b| *b != 0).unwrap_or(0);
        // The first bytes of a film are its size, which starts with zeros of its own.
        let zeros = (zeros.saturating_sub(3)..zeros)
            .find(|z| slice(rest, z + 4, 4) == Some(b"ftyp"))
            .unwrap_or(zeros);
        let rest = &rest[zeros..];
        if rest.starts_with(&[0xFF, 0xD8, 0xFF]) {
            at += zeros;
            count += 1;
            let listed = first.index.iter().find(|e| e.0 == at).map(|e| e.1);
            let name = ordinal(count);
            let found = ctx.pictures.len();
            // The role is known only after reading, so it is filled in below.
            let one = match picture(ctx, area, at, Role::Extra, &format!("{name}, ")) {
                Ok(one) => one,
                Err(why) => {
                    let what = "bytes after the end of the picture";
                    ctx.find(
                        What::HiddenData,
                        what,
                        &format!("{} bytes", rest.len()),
                        &area.at(&name),
                    );
                    return Err(format!("{name}: {why}"));
                }
            };
            let role = match listed {
                _ if one.gain => Role::HdrLayer,
                Some(0x02_0001..=0x02_0003) => Role::Another,
                _ => Role::Extra,
            };
            if let Some(p) = ctx.pictures.get_mut(found) {
                p.role = role;
            }
            match role {
                Role::HdrLayer => ctx.note(
                    "hdr-layer",
                    &format!("the {name} is the brightness layer for HDR screens. It was read too"),
                ),
                Role::Another => ctx.note(
                    "more-pictures",
                    &format!("the {name} is another view of the same scene. It was read too"),
                ),
                _ => ctx.find(
                    What::HiddenPicture,
                    "another picture stored after the first one",
                    &format!("{} bytes", one.end - at),
                    &area.at(&name),
                ),
            }
            at = one.end;
            continue;
        }
        at = other(ctx, area, at + zeros);
    }
    Ok(())
}

/// Something after a picture that is not a JPEG. Returns where it ends.
fn other(ctx: &mut Ctx, area: &mut Area, at: usize) -> usize {
    let rest = &area.data[at..];
    if slice(rest, 4, 4) == Some(b"ftyp") {
        // The short film of a "live" or "motion" photo.
        let mut len = 0;
        while let (Some(size), Some(name)) = (be32(rest, len), slice(rest, len + 4, 4)) {
            let ok = size >= 8
                && name
                    .iter()
                    .all(|c| c.is_ascii_graphic() || *c == b' ' || *c == 0xA9);
            if !ok || slice(rest, len, size as usize).is_none() {
                break;
            }
            len += size as usize;
        }
        if len > 0 {
            let place = area.at("the video after the picture");
            ctx.find(
                What::Video,
                "a short video behind the picture, usually with sound",
                &format!("{len} bytes"),
                &place,
            );
            area.read(at, at + len);
            let found = ctx.pictures.len();
            file(
                ctx,
                &rest[..len],
                area.base + at,
                &format!("{place}, "),
                area.depth + 1,
            );
            ctx.pictures.truncate(found);
            return at + len;
        }
    }
    // Unknown. Stop at the next thing that has a proper beginning.
    let next = (1..rest.len())
        .find(|i| {
            let r = &rest[*i..];
            r.starts_with(&[0xFF, 0xD8, 0xFF])
                || (slice(r, 4, 4) == Some(b"ftyp")
                    && be32(r, 0).is_some_and(|s| (8..=256).contains(&s)))
        })
        .unwrap_or(rest.len());
    let says = if find(&rest[..next], b"SEFH").is_some() || rest.starts_with(b"SEF") {
        "the phone's own notes, stored after the picture"
    } else {
        "bytes after the end of the picture"
    };
    ctx.find(
        What::HiddenData,
        says,
        &format!("{next} bytes"),
        &area.at("after the picture"),
    );
    // Claimed as known and not as read, so the sweep still goes through it.
    area.known(at, at + next);
    at + next
}

/// Read one picture, from its start marker to its end marker.
fn picture(
    ctx: &mut Ctx,
    area: &mut Area,
    start: usize,
    role: Role,
    prefix: &str,
) -> Result<One, String> {
    let data = area.data;
    let mut one = One::default();
    let mut hash = Sha256::new();
    let mut more_xmp: Vec<(u32, &[u8])> = Vec::new();
    let mut profile: Vec<(u8, &[u8])> = Vec::new();
    let mut scans = 0;
    let mut frame = false;
    let mut walk = Walk::default();
    let mut at = start + 2;
    area.known(start, at);
    area.starts.insert(start);
    loop {
        if data.get(at) != Some(&0xFF) {
            return Err("the JPEG is damaged or cut short".into());
        }
        let mut m = at + 1;
        while data.get(m) == Some(&0xFF) {
            m += 1;
        }
        let marker = *data.get(m).ok_or("the JPEG is cut short")?;
        area.known(at, m + 1);
        if marker == 0xD9 {
            if scans == 0 || !frame {
                return Err("the JPEG holds no picture".into());
            }
            one.end = m + 1;
            break;
        }
        let len = be16(data, m + 1)
            .filter(|l| *l >= 2)
            .ok_or("the JPEG is damaged")? as usize;
        let end = m + 1 + len;
        let body = slice(data, m + 3, len - 2).ok_or("the JPEG is cut short")?;
        ctx.spend(1)?;
        let place = |name: &str| format!("{}{prefix}{name}", area.place);
        match marker {
            0xE0..=0xEF | 0xFE => {
                let display = segment(
                    ctx,
                    marker,
                    body,
                    &place,
                    &mut one,
                    &mut more_xmp,
                    &mut profile,
                )?;
                if marker == 0xE2 && body.starts_with(b"MPF\0") {
                    index(ctx, &mut one, body, m + 3, &place("picture index"));
                }
                if marker == 0xEE && display {
                    hash.update([marker]);
                    hash.update(body.get(..12).unwrap_or(body));
                }
                area.read(at, end);
            }
            // Tables, frame and scan headers. Their size follows from what is in them, and a
            // table longer than its own contents has something else in it.
            0xC0..=0xCF | 0xDA..=0xDD => {
                if !exact(marker, body) {
                    return Err(format!(
                        "a picture table (marker {marker:02X}) is longer than it should be"
                    ));
                }
                match marker {
                    0xC4 => walk.table(body)?,
                    0xDD => walk.every(body),
                    0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                        walk.frame(marker, body)?;
                        frame = true;
                    }
                    _ => {}
                }
                hash.update([marker]);
                hash.update(body);
                area.known(at, end);
            }
            _ => {
                return Err(format!(
                    "a JPEG part SNITCH does not know (marker {marker:02X})"
                ));
            }
        }
        at = end;
        if marker == 0xDA {
            let stop = scan_end(data, at).ok_or("the picture data has no end")?;
            if !walk.scan(body, &data[at..stop], &mut ctx.blocks)? {
                ctx.note(
                    "picture-data-not-read",
                    "the picture is stored in a rare way (arithmetic or lossless JPEG), and what is \
                     inside its compressed data was not checked",
                );
            }
            hash.update(&data[at..stop]);
            area.known(at, stop);
            scans += 1;
            at = stop;
        }
    }
    if !more_xmp.is_empty() {
        more_xmp.sort_by_key(|p| p.0);
        let all: Vec<u8> = more_xmp.iter().flat_map(|p| p.1.iter().copied()).collect();
        xmp::read(
            ctx,
            &all,
            &format!("{}{prefix}XMP, second part", area.place),
        );
    }
    if !profile.is_empty() {
        profile.sort_by_key(|p| p.0);
        let all: Vec<u8> = profile.iter().flat_map(|p| p.1.iter().copied()).collect();
        let place = format!("{}{prefix}JPEG", area.place);
        icc::note(ctx, &all, &place);
    }
    ctx.picture(role, hash.finalize().into());
    Ok(one)
}

/// Where the compressed data stops: the next marker that is neither a stuffed byte nor a restart.
fn scan_end(data: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        at += data.get(at..)?.iter().position(|b| *b == 0xFF)?;
        match data.get(at + 1)? {
            0x00 | 0xD0..=0xD7 => at += 2,
            0xFF => at += 1,
            _ => return Some(at),
        }
    }
}

/// Does the length of a table agree with its contents?
fn exact(marker: u8, body: &[u8]) -> bool {
    let n = |i: usize| body.get(i).map(|v| usize::from(*v));
    match marker {
        0xC4 => {
            let mut at = 0;
            while at < body.len() {
                let Some(counts) = slice(body, at + 1, 16) else {
                    return false;
                };
                at += 17 + counts.iter().map(|c| usize::from(*c)).sum::<usize>();
            }
            at == body.len()
        }
        0xDB => {
            let mut at = 0;
            while at < body.len() {
                at += if body[at] >> 4 == 0 { 65 } else { 129 };
            }
            at == body.len()
        }
        0xDD => body.len() == 2,
        0xDC => body.len() == 2,
        0xCC => body.len() % 2 == 0,
        0xDA => n(0).is_some_and(|c| body.len() == 4 + 2 * c),
        0xC8 => false,
        _ => n(5).is_some_and(|c| body.len() == 6 + 3 * c),
    }
}

/// One application segment or comment. Returns true when it only helps to show the picture.
fn segment<'a>(
    ctx: &mut Ctx,
    marker: u8,
    body: &'a [u8],
    place: &dyn Fn(&str) -> String,
    one: &mut One,
    more_xmp: &mut Vec<(u32, &'a [u8])>,
    profile: &mut Vec<(u8, &'a [u8])>,
) -> Result<bool, String> {
    match marker {
        0xE0 if body.starts_with(b"JFIF\0") => {
            if body.len() > 14 {
                ctx.find(
                    What::Preview,
                    "a small copy of the picture, which can show what was cut out later",
                    &format!("{} bytes", body.len() - 14),
                    &place("JFIF"),
                );
            }
            return Ok(true);
        }
        0xE0 if body.starts_with(b"JFXX\0") => ctx.find(
            What::Preview,
            "a small copy of the picture, which can show what was cut out later",
            &format!("{} bytes", body.len()),
            &place("JFIF"),
        ),
        0xE1 if body.starts_with(b"Exif\0") => {
            tiff::block(ctx, body.get(6..).unwrap_or_default(), &place("EXIF"));
        }
        0xE1 if body.starts_with(XMP) => {
            let packet = &body[XMP.len()..];
            one.gain |= find(packet, b"GainMapMax").is_some()
                || find(packet, b"urn:com:apple:photo:2020:aux:hdrgainmap").is_some();
            xmp::read(ctx, packet, &place("XMP"));
        }
        0xE1 if body.starts_with(XMP_MORE) => {
            // A 32-byte id, the full length, and where this part goes.
            let at = be32(body, XMP_MORE.len() + 36).unwrap_or(0);
            more_xmp.push((at, body.get(XMP_MORE.len() + 40..).unwrap_or_default()));
        }
        0xE2 if body.starts_with(b"ICC_PROFILE\0") => {
            profile.push((
                body.get(12).copied().unwrap_or(0),
                body.get(14..).unwrap_or_default(),
            ));
            return Ok(true);
        }
        0xE2 if body.starts_with(b"MPF\0") => {
            // The index of the pictures in the file. Positions and sizes, and rarely more.
            if body.len() > 4 + 8 + 2 + 5 * 12 + 4 + 16 * 16 {
                ctx.find(
                    What::Other,
                    "notes in the index of pictures",
                    "",
                    &place("picture index"),
                );
            }
            return Ok(true);
        }
        0xE2 if body.starts_with(ISO_GAIN) => {
            // The full block belongs to the brightness layer; the main picture has only a version.
            one.gain |= body.len() > ISO_GAIN.len() + 8;
            if body.len() > ISO_GAIN.len() + 200 {
                ctx.find(
                    What::Other,
                    "notes in the HDR settings",
                    "",
                    &place("HDR settings"),
                );
            }
            return Ok(true);
        }
        0xED if body.starts_with(iptc::PHOTOSHOP) => {
            iptc::resources(ctx, body, &place("Photoshop block"));
        }
        0xEB if find(body.get(..64.min(body.len())).unwrap_or_default(), b"jumb").is_some()
            || body.starts_with(b"JP") =>
        {
            sweep::credential(ctx, body, &place("C2PA"));
        }
        0xEE if body.starts_with(b"Adobe") => {
            if body.len() > 12 {
                ctx.find(
                    What::HiddenData,
                    "extra bytes in the colour marker",
                    "",
                    &place("Adobe marker"),
                );
            }
            return Ok(true);
        }
        0xFE => {
            let text = String::from_utf8_lossy(body).into_owned();
            super::path_in(ctx, &text, &place("comment"));
            ctx.find(What::Description, "a comment", &text, &place("comment"));
        }
        _ => {
            let name = String::from_utf8_lossy(super::super::bytes::until_nul(body)).into_owned();
            ctx.find(
                What::Other,
                "a program's own data block",
                &format!("{name} ({} bytes)", body.len()),
                &place(&format!("APP{}", marker & 0x0F)),
            );
        }
    }
    Ok(false)
}

/// The picture index of an MPO, Ultra HDR or iPhone file.
fn index(ctx: &mut Ctx, one: &mut One, body: &[u8], body_at: usize, place: &str) {
    let t = &body[4..];
    let little = t.starts_with(b"II");
    let u16 = |at| if little { le16(t, at) } else { be16(t, at) };
    let u32 = |at| if little { le32(t, at) } else { be32(t, at) };
    let Some(ifd) = u32(4).map(|v| v as usize) else {
        return;
    };
    for i in 0..u16(ifd).unwrap_or(0).min(32) as usize {
        let e = ifd + 2 + i * 12;
        if u16(e) == Some(0xB003) {
            ctx.find(
                What::Identifier,
                "a number that is unique to this picture",
                "",
                place,
            );
        }
        if u16(e) != Some(0xB002) {
            continue;
        }
        let (Some(len), Some(at)) = (u32(e + 4), u32(e + 8)) else {
            return;
        };
        for k in 0..(len as usize / 16).min(64) {
            let r = at as usize + k * 16;
            let (Some(kind), Some(offset)) = (u32(r), u32(r + 8)) else {
                return;
            };
            if offset != 0 {
                one.index
                    .push((body_at + 4 + offset as usize, kind & 0x00FF_FFFF));
            }
        }
    }
}
