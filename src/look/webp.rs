//! WebP, still and animated.

use sha2::{Digest, Sha256};

use super::{Area, Ctx, Role, What, file, icc, sweep, tiff, xmp};
use crate::bytes::{all_zero, fourcc, le32, slice};

pub(super) fn read(ctx: &mut Ctx, area: &mut Area) -> Result<(), String> {
    let data = area.data;
    let size = le32(data, 4).ok_or("the WebP is cut short")? as usize;
    let end = size
        .checked_add(8)
        .filter(|e| *e <= data.len())
        .ok_or("the WebP is cut short")?;
    area.known(0, 12);
    let mut hash = Sha256::new();
    let images = chunks(ctx, area, 12, end, false, &mut hash)?;
    if images == 0 {
        return Err("the WebP holds no picture".into());
    }
    ctx.picture(Role::Main, hash.finalize().into());
    let rest = &data[end..];
    if !all_zero(rest) {
        let place = area.at("after the picture");
        ctx.find(
            What::HiddenData,
            "bytes after the end of the picture",
            &format!("{} bytes", rest.len()),
            &place,
        );
        if let crate::kind::Sniffed::Known(_) = crate::kind::sniff(rest) {
            area.read(end, data.len());
            let found = ctx.pictures.len();
            file(
                ctx,
                rest,
                area.base + end,
                &format!("{place}, "),
                area.depth + 1,
            );
            ctx.pictures.truncate(found);
        } else {
            area.known(end, data.len());
        }
    }
    Ok(())
}

fn chunks(
    ctx: &mut Ctx,
    area: &mut Area,
    from: usize,
    end: usize,
    in_frame: bool,
    hash: &mut Sha256,
) -> Result<usize, String> {
    let data = area.data;
    let mut at = from;
    let mut images = 0;
    while at < end {
        let name = fourcc(data, at).ok_or("the WebP is cut short")?;
        let len = le32(data, at + 4).ok_or("the WebP is cut short")? as usize;
        let stop = at.checked_add(8 + len).ok_or("the WebP is damaged")?;
        let next = stop + len % 2;
        // Some writers leave the padding byte off the last chunk.
        if stop > end || (next > end && stop != end) {
            return Err("the WebP is damaged".into());
        }
        let next = next.min(end);
        let body = slice(data, at + 8, len).ok_or("the WebP is cut short")?;
        ctx.spend(1)?;
        let exact = |n: usize| {
            if len == n {
                Ok(())
            } else {
                Err(String::from("a WebP part has the wrong size"))
            }
        };
        match &name {
            b"VP8 " | b"VP8L" => {
                if &name == b"VP8L" && body.first() != Some(&0x2F) {
                    return Err("the WebP picture data is damaged".into());
                }
                hash.update(name);
                hash.update(body);
                images += 1;
                area.known(at, next);
            }
            b"ALPH" => {
                hash.update(name);
                hash.update(body);
                area.known(at, next);
            }
            b"VP8X" if !in_frame => {
                exact(10)?;
                // The size of the canvas. The flags only say which parts follow.
                hash.update(&body[4..]);
                area.known(at, next);
            }
            b"ANIM" if !in_frame => {
                exact(6)?;
                hash.update(body);
                area.known(at, next);
            }
            b"ANMF" if !in_frame => {
                hash.update(slice(body, 0, 16).ok_or("a WebP frame is damaged")?);
                area.known(at, at + 24);
                images += chunks(ctx, area, at + 24, stop, true, hash)?;
                area.known(stop, next);
            }
            b"ICCP" if !in_frame => {
                icc::note(ctx, body, &area.at("WebP"));
                area.read(at, next);
            }
            b"EXIF" => {
                let place = area.at("EXIF");
                tiff::block(ctx, body.strip_prefix(b"Exif\0\0").unwrap_or(body), &place);
                area.read(at, next);
            }
            b"XMP " => {
                xmp::read(ctx, body, &area.at("XMP"));
                area.read(at, next);
            }
            b"C2PA" => {
                sweep::credential(ctx, body, &area.at("C2PA"));
                area.read(at, next);
            }
            _ => {
                let label = String::from_utf8_lossy(&name).into_owned();
                ctx.find(
                    What::Other,
                    "a part no viewer uses",
                    &format!("{label} ({len} bytes)"),
                    &area.at("WebP"),
                );
                area.known(at, next);
            }
        }
        if next > stop && data[stop] != 0 {
            return Err("the WebP is damaged (padding)".into());
        }
        at = next;
    }
    Ok(images)
}
