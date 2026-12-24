//! JPEG: every picture in the file is taken apart into segments and put together again without the
//! ones that carry metadata. The compressed data is copied byte for byte.
//!
//! WHAT COMES AFTER THE FIRST PICTURE is where this used to go wrong. Phones put more pictures
//! there, each with its own EXIF block: the brightness layer of an HDR photo, the other eye of a
//! 3D photo, previews. Those that a screen uses are cleaned the same way and kept, with a new
//! index. Everything else after the first picture is left out: previews, depth maps, the short
//! film of a motion photo, the phone's own notes, and bytes nobody can explain.

use super::display::{self, Display};
use super::{Options, icc};
use crate::bytes::{be16, be32, le16, le32, slice};

const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const ICC: &[u8] = b"ICC_PROFILE\0";
const ISO_GAIN: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";
const MPF: &[u8] = b"MPF\0";

struct Segment<'a> {
    marker: u8,
    body: &'a [u8],
    /// Where the body starts in the file. The picture index counts from there.
    at: usize,
    /// The compressed data behind a scan header.
    scan: &'a [u8],
}

struct Shot<'a> {
    start: usize,
    end: usize,
    segments: Vec<Segment<'a>>,
}

fn parse(data: &[u8], start: usize) -> Result<Shot<'_>, String> {
    let mut segments = Vec::new();
    let mut at = start + 2;
    let mut scans = 0;
    loop {
        if data.get(at) != Some(&0xFF) {
            return Err("malformed JPEG marker stream".into());
        }
        while data.get(at) == Some(&0xFF) {
            at += 1;
        }
        let marker = *data.get(at).ok_or("truncated JPEG marker")?;
        at += 1;
        match marker {
            0xD9 if scans > 0 => {
                return Ok(Shot {
                    start,
                    end: at,
                    segments,
                });
            }
            0xD9 => return Err("JPEG has no image scan".into()),
            0x00 | 0x01 | 0xD0..=0xD8 => return Err("malformed JPEG marker stream".into()),
            _ => {}
        }
        let len = be16(data, at).ok_or("truncated JPEG segment length")? as usize;
        if len < 2 {
            return Err("invalid JPEG segment length".into());
        }
        let body = slice(data, at + 2, len - 2).ok_or("truncated JPEG segment")?;
        let body_at = at + 2;
        at += len;
        let mut scan: &[u8] = &[];
        if marker == 0xDA {
            let from = at;
            loop {
                match (data.get(at), data.get(at + 1)) {
                    (Some(0xFF), Some(0x00 | 0xD0..=0xD7)) => at += 2,
                    (Some(0xFF), Some(0xFF)) => at += 1,
                    (Some(0xFF), Some(_)) => break,
                    (Some(_), _) => at += 1,
                    _ => return Err("JPEG scan has no end marker".into()),
                }
            }
            scan = &data[from..at];
            scans += 1;
        }
        segments.push(Segment {
            marker,
            body,
            at: body_at,
            scan,
        });
    }
}

impl<'a> Shot<'a> {
    fn body(&self, marker: u8, head: &[u8]) -> Option<&'a [u8]> {
        self.segments
            .iter()
            .find(|s| s.marker == marker && s.body.starts_with(head))
            .map(|s| s.body)
    }

    fn xmp(&self) -> &'a [u8] {
        self.body(0xE1, XMP).map_or(&[], |b| &b[XMP.len()..])
    }

    /// The colour profile, put together from its parts.
    fn profile(&self) -> Option<Vec<u8>> {
        let mut parts: Vec<&[u8]> = self
            .segments
            .iter()
            .filter(|s| s.marker == 0xE2 && s.body.starts_with(ICC) && s.body.len() > 14)
            .map(|s| s.body)
            .collect();
        parts.sort_by_key(|p| p[12]);
        let whole = !parts.is_empty()
            && parts
                .iter()
                .enumerate()
                .all(|(i, p)| usize::from(p[12]) == i + 1 && usize::from(p[13]) == parts.len());
        whole.then(|| parts.iter().flat_map(|p| p[14..].iter().copied()).collect())
    }

    fn is_gain_map(&self) -> bool {
        display::is_gain_map(self.xmp())
            || self
                .body(0xE2, ISO_GAIN)
                .is_some_and(|b| b.len() > ISO_GAIN.len() + 8)
    }
}

/// (kind, offset in the file) of every picture the index lists.
fn index(shot: &Shot) -> Vec<(u32, usize)> {
    let mut out = Vec::new();
    let Some(s) = shot
        .segments
        .iter()
        .find(|s| s.marker == 0xE2 && s.body.starts_with(MPF))
    else {
        return out;
    };
    let t = &s.body[MPF.len()..];
    let little = t.starts_with(b"II");
    let short = |at| if little { le16(t, at) } else { be16(t, at) };
    let long = |at| if little { le32(t, at) } else { be32(t, at) };
    let Some(table) = long(4).map(|v| v as usize) else {
        return out;
    };
    for i in 0..usize::from(short(table).unwrap_or(0)) {
        let e = table + 2 + i * 12;
        if short(e) != Some(0xB002) {
            continue;
        }
        let (Some(len), Some(at)) = (long(e + 4), long(e + 8)) else {
            break;
        };
        for k in 0..(len as usize / 16).min(64) {
            let r = at as usize + k * 16;
            if let (Some(kind), Some(offset)) = (long(r), long(r + 8)) {
                // The first picture has offset 0 and stands at the start.
                let offset = if offset == 0 {
                    shot.start
                } else {
                    s.at + MPF.len() + offset as usize
                };
                out.push((kind, offset));
            }
        }
    }
    out
}

/// A new index: how many pictures, and for each its kind, size and place.
fn new_index(entries: &[(u32, usize, usize)], base: usize) -> Vec<u8> {
    let mut out = MPF.to_vec();
    out.extend_from_slice(b"MM\0*\0\0\0\x08\0\x03");
    out.extend_from_slice(b"\xB0\0\0\x07\0\0\0\x040100");
    out.extend_from_slice(b"\xB0\x01\0\x04\0\0\0\x01");
    out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    out.extend_from_slice(b"\xB0\x02\0\x07");
    out.extend_from_slice(&(entries.len() as u32 * 16).to_be_bytes());
    out.extend_from_slice(&50u32.to_be_bytes());
    out.extend_from_slice(&[0; 4]);
    for (kind, size, at) in entries {
        let offset = if *at == 0 { 0 } else { at - base };
        out.extend_from_slice(&kind.to_be_bytes());
        out.extend_from_slice(&(*size as u32).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&[0; 4]);
    }
    out
}

fn put(out: &mut Vec<u8>, marker: u8, parts: &[&[u8]]) -> Result<(), String> {
    let len = 2 + parts.iter().map(|p| p.len()).sum::<usize>();
    let len = u16::try_from(len).map_err(|_| "a JPEG segment is too large")?;
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&len.to_be_bytes());
    for p in parts {
        out.extend_from_slice(p);
    }
    Ok(())
}

/// Write one picture. `extra` holds the blocks that go in front: rotation, HDR settings, index.
fn rebuild(shot: &Shot, extra: &[(u8, Vec<u8>)], options: &Options) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(shot.end - shot.start);
    out.extend_from_slice(&[0xFF, 0xD8]);
    let profile = shot
        .profile()
        .filter(|p| !options.drop_profile && icc::usable(p));
    let new_profile = profile.as_deref().and_then(icc::clean);
    // JFIF has to come first: twelve bytes of version and resolution, then "no thumbnail".
    if let Some(jfif) = shot.body(0xE0, b"JFIF\0").filter(|b| b.len() >= 14) {
        put(&mut out, 0xE0, &[&jfif[..12], &[0, 0]])?;
    }
    for (marker, body) in extra {
        put(&mut out, *marker, &[body])?;
    }
    let mut profile_done = false;
    for s in &shot.segments {
        match s.marker {
            0xE2 if s.body.starts_with(ICC) => match (&profile, &new_profile) {
                (Some(_), None) => put(&mut out, 0xE2, &[s.body])?,
                (Some(_), Some(new)) if !profile_done => {
                    let parts: Vec<&[u8]> = new.chunks(65_000).collect();
                    for (i, p) in parts.iter().enumerate() {
                        put(&mut out, 0xE2, &[ICC, &[i as u8 + 1, parts.len() as u8], p])?;
                    }
                    profile_done = true;
                }
                _ => {}
            },
            // The colour transform many CMYK pictures depend on.
            0xEE if s.body.starts_with(b"Adobe") && s.body.len() >= 12 => {
                put(&mut out, 0xEE, &[&s.body[..12]])?
            }
            0xE0..=0xEF | 0xFE => {}
            0xC0..=0xCF | 0xDA..=0xDD => {
                put(&mut out, s.marker, &[s.body])?;
                out.extend_from_slice(s.scan);
            }
            other => {
                return Err(format!(
                    "a JPEG part SNITCH does not know (marker {other:02X})"
                ));
            }
        }
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

/// The rotation block of a picture, framed for JPEG.
fn exif(shot: &Shot, options: &Options) -> Option<(u8, Vec<u8>)> {
    let body = shot.body(0xE1, b"Exif\0")?;
    let mut display = Display::from_exif(body.get(6..)?);
    // A profile says it better, and leaving the profile out was asked for.
    display.adobe_rgb &= shot.body(0xE2, ICC).is_none() && !options.drop_profile;
    let mut out = b"Exif\0\0".to_vec();
    out.extend(display.block()?);
    Some((0xE1, out))
}

pub(super) fn clean(data: &[u8], options: &Options) -> Result<Vec<u8>, String> {
    let first = parse(data, 0)?;
    let listed = index(&first);
    // The pictures behind the first one, as far as a screen uses them.
    let mut more: Vec<(u32, Vec<u8>, bool)> = Vec::new();
    let mut at = if options.single {
        data.len()
    } else {
        first.end
    };
    while let Some(next) = data
        .get(at..)
        .and_then(|r| crate::bytes::find(r, &[0xFF, 0xD8, 0xFF]))
    {
        at += next;
        let Ok(shot) = parse(data, at) else {
            // Not a picture after all, or a broken one. Either way it is not kept.
            at += 3;
            continue;
        };
        at = shot.end;
        let kind = listed.iter().find(|e| e.1 == shot.start).map(|e| e.0);
        let gain = shot.is_gain_map();
        // 0x020001 to 0x020003: a panorama, a stereo pair, more angles.
        let view = kind.is_some_and(|k| (0x02_0001..=0x02_0003).contains(&(k & 0xFF_FFFF)));
        if !gain && !view {
            continue;
        }
        let mut extra: Vec<(u8, Vec<u8>)> = exif(&shot, options).into_iter().collect();
        if let Some(packet) = display::gain_packet(shot.xmp()) {
            extra.push((0xE1, [XMP, &packet].concat()));
        }
        if let Some(iso) = shot.body(0xE2, ISO_GAIN) {
            extra.push((0xE2, iso.to_vec()));
        }
        more.push((kind.unwrap_or(0), rebuild(&shot, &extra, options)?, gain));
    }

    let mut extra: Vec<(u8, Vec<u8>)> = exif(&first, options).into_iter().collect();
    let gain = more.iter().find(|m| m.2).map(|m| m.1.len());
    let hdr = gain.filter(|_| display::is_ultra_hdr(first.xmp()));
    let label = if options.keep_ai_label {
        display::ai_label(&data[..first.end])
    } else {
        None
    };
    if let Some(packet) = display::main_packet(hdr, label) {
        extra.push((0xE1, [XMP, &packet].concat()));
    }
    if let Some(iso) = first.body(0xE2, ISO_GAIN).filter(|_| gain.is_some()) {
        extra.push((0xE2, iso.to_vec()));
    }
    if !more.is_empty() {
        // The index has a fixed length, so it is first written with nothing in it, to learn where
        // everything lands.
        let blank = vec![(0, 0, 0); more.len() + 1];
        extra.push((0xE2, new_index(&blank, 0)));
        let draft = rebuild(&first, &extra, options)?;
        let marker = [
            &[0xE2][..],
            &((new_index(&blank, 0).len() + 2) as u16).to_be_bytes(),
            MPF,
        ]
        .concat();
        let base = crate::bytes::find(&draft, &marker).ok_or("the picture index went missing")?
            + marker.len();
        let mut entries = vec![(listed.first().map_or(0x0003_0000, |e| e.0), draft.len(), 0)];
        let mut place = draft.len();
        for (kind, bytes, _) in &more {
            entries.push((*kind, bytes.len(), place));
            place += bytes.len();
        }
        if let Some(last) = extra.last_mut() {
            last.1 = new_index(&entries, base);
        }
    }
    let mut out = rebuild(&first, &extra, options)?;
    for (_, bytes, _) in more {
        out.extend(bytes);
    }
    Ok(out)
}
