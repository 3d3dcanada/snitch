//! GIF, still and animated.

use sha2::{Digest, Sha256};

use super::{Area, Ctx, Role, What, file, icc, path_in, xmp};
use crate::bytes::{all_zero, slice};

pub(super) fn read(ctx: &mut Ctx, area: &mut Area) -> Result<(), String> {
    const CUT: &str = "the GIF is damaged or cut short";
    let data = area.data;
    let mut hash = Sha256::new();
    let screen = slice(data, 6, 7).ok_or(CUT)?;
    hash.update(screen);
    let mut at = 13;
    if screen[4] & 0x80 != 0 {
        let len = 3 << ((screen[4] & 7) + 1);
        hash.update(slice(data, at, len).ok_or(CUT)?);
        at += len;
    }
    area.known(0, at);
    let mut frames = 0;
    loop {
        match *data.get(at).ok_or(CUT)? {
            0x3B => {
                area.known(at, at + 1);
                at += 1;
                break;
            }
            0x2C => {
                let head = slice(data, at, 10).ok_or(CUT)?;
                let mut p = at + 10;
                if head[9] & 0x80 != 0 {
                    p += 3 << ((head[9] & 7) + 1);
                }
                let (codes, end) = blocks(data, p + 1).ok_or(CUT)?;
                let side = |i: usize| usize::from(head[i]) | usize::from(head[i + 1]) << 8;
                follow(data[p], side(5) * side(7), &codes)?;
                hash.update(&data[at..end]);
                area.known(at, end);
                frames += 1;
                at = end;
            }
            0x21 => {
                ctx.spend(1)?;
                let label = *data.get(at + 1).ok_or(CUT)?;
                let (body, end) = blocks(data, at + 2).ok_or(CUT)?;
                extension(ctx, area, label, &body, at, end, &mut hash);
                at = end;
            }
            _ => return Err(CUT.into()),
        }
    }
    if frames == 0 {
        return Err("the GIF holds no picture".into());
    }
    ctx.picture(Role::Main, hash.finalize().into());
    let rest = &data[at..];
    if !all_zero(rest) {
        let place = area.at("after the picture");
        let size = format!("{} bytes", rest.len());
        ctx.find(
            What::HiddenData,
            "bytes after the end of the picture",
            &size,
            &place,
        );
        if let crate::kind::Sniffed::Known(_) = crate::kind::sniff(rest) {
            area.read(at, data.len());
            let found = ctx.pictures.len();
            file(
                ctx,
                rest,
                area.base + at,
                &format!("{place}, "),
                area.depth + 1,
            );
            ctx.pictures.truncate(found);
        } else {
            area.known(at, data.len());
        }
    }
    Ok(())
}

/// Follow the compressed data of one frame code by code, without keeping any pixel. Every byte has
/// to belong to the frame, or it may be something else that stands there.
fn follow(least: u8, pixels: usize, data: &[u8]) -> Result<(), String> {
    const DAMAGED: &str = "the picture data of the GIF is damaged";
    if !(1..=11).contains(&least) {
        return Err(DAMAGED.into());
    }
    let (clear, stop) = (1usize << least, (1usize << least) + 1);
    // How many pixels each code stands for.
    let mut long = vec![1usize; 4096];
    let (mut next, mut size) = (stop + 1, u32::from(least) + 1);
    let mut before: Option<usize> = None;
    let (mut hold, mut count, mut done) = (0u32, 0u32, 0usize);
    let mut bytes = data.iter();
    loop {
        while count < size {
            let Some(b) = bytes.next() else {
                // Some programs leave the stop code out.
                return if done == pixels {
                    Ok(())
                } else {
                    Err(DAMAGED.into())
                };
            };
            hold |= u32::from(*b) << count;
            count += 8;
        }
        let code = (hold & ((1 << size) - 1)) as usize;
        hold >>= size;
        count -= size;
        if code == stop {
            break;
        }
        if code == clear {
            (next, size, before) = (stop + 1, u32::from(least) + 1, None);
            continue;
        }
        let run = match before {
            _ if code < next && (code < clear || before.is_some()) => long[code],
            Some(b) if code == next => long[b] + 1,
            _ => return Err(DAMAGED.into()),
        };
        done += run;
        if done > pixels {
            return Err("the GIF holds more picture data than it shows".into());
        }
        if let Some(b) = before.filter(|_| next < 4096) {
            long[next] = long[b] + 1;
            next += 1;
        }
        if next == 1 << size && size < 12 {
            size += 1;
        }
        before = Some(code);
    }
    let left = bytes.filter(|b| **b != 0).count();
    if left > 0 {
        return Err(format!(
            "{left} bytes in the picture data that belong to no part of the picture"
        ));
    }
    Ok(())
}

/// Join the length-prefixed blocks from here to the empty one.
fn blocks(data: &[u8], mut at: usize) -> Option<(Vec<u8>, usize)> {
    let mut out = Vec::new();
    loop {
        let len = usize::from(*data.get(at)?);
        at += 1;
        if len == 0 {
            return Some((out, at));
        }
        out.extend_from_slice(slice(data, at, len)?);
        at += len;
    }
}

fn extension(
    ctx: &mut Ctx,
    area: &mut Area,
    label: u8,
    body: &[u8],
    at: usize,
    end: usize,
    hash: &mut Sha256,
) {
    let place = area.at("GIF");
    match label {
        // How long a frame shows, and which colour is see-through.
        0xF9 if body.len() == 4 => {
            hash.update(body);
            area.known(at, end);
        }
        0xFF if (body.starts_with(b"NETSCAPE2.0") || body.starts_with(b"ANIMEXTS1.0"))
            && body.len() == 14 =>
        {
            hash.update(body);
            area.known(at, end);
        }
        0xFF if body.starts_with(b"ICCRGBG1012") => {
            icc::note(ctx, &body[11..], &place);
            area.read(at, end);
        }
        0xFF if body.starts_with(b"XMP DataXMP") => {
            // The packet is stored raw, without the length bytes, and ends with a fixed trailer.
            let raw = &area.data[(at + 14).min(end)..end];
            let packet = crate::bytes::find(raw, b"<?xpacket end").map_or(raw, |p| &raw[..p]);
            let packet = match packet.iter().rposition(|b| *b == b'>') {
                Some(p) => &packet[..=p],
                None => packet,
            };
            xmp::read(ctx, packet, &area.at("XMP"));
            ctx.find(
                What::Other,
                "a block of descriptive text",
                &format!("{} bytes", raw.len()),
                &area.at("XMP"),
            );
            area.read(at, end);
        }
        0xFE => {
            let text = String::from_utf8_lossy(body).into_owned();
            path_in(ctx, &text, &place);
            ctx.find(What::Description, "a comment", &text, &area.at("comment"));
            area.read(at, end);
        }
        _ => {
            let name = String::from_utf8_lossy(body.get(..11.min(body.len())).unwrap_or_default())
                .into_owned();
            let what = format!("{name} ({} bytes)", body.len());
            ctx.find(What::Other, "a program's own data block", &what, &place);
            area.known(at, end);
        }
    }
}
