//! WebP: a list of chunks inside a RIFF frame. The frame says how long it is and the first chunk
//! says which others follow, so both have to be put right.

use super::display::{self, Display};
use super::{Options, icc};
use crate::bytes::{fourcc, le32, slice};

const HAS_PROFILE: u8 = 0x20;
const HAS_EXIF: u8 = 0x08;
const HAS_XMP: u8 = 0x04;

struct Chunk<'a> {
    name: [u8; 4],
    body: &'a [u8],
}

fn chunks(data: &[u8]) -> Result<Vec<Chunk<'_>>, String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let name = fourcc(data, at).ok_or("the WebP is cut short")?;
        let len = le32(data, at + 4).ok_or("the WebP is cut short")? as usize;
        out.push(Chunk {
            name,
            body: slice(data, at + 8, len).ok_or("the WebP is cut short")?,
        });
        at = at + 8 + len + len % 2;
    }
    Ok(out)
}

fn put(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(name);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

pub(super) fn clean(data: &[u8], options: &Options) -> Result<Vec<u8>, String> {
    let size = le32(data, 4).ok_or("the WebP is cut short")? as usize;
    // Anything behind the frame is not part of the picture.
    let list = chunks(slice(data, 12, size.wrapping_sub(4)).ok_or("the WebP is cut short")?)?;
    let find = |name: &[u8; 4]| list.iter().find(|c| &c.name == name).map(|c| c.body);
    // Only the extended form can carry anything besides the picture.
    let extended = find(b"VP8X");

    let mut profile = find(b"ICCP")
        .filter(|p| !options.drop_profile && icc::usable(p))
        .map(<[u8]>::to_vec);
    if let Some(new) = profile.as_deref().and_then(icc::clean) {
        profile = Some(new);
    }
    let rotation = find(b"EXIF")
        .map(|b| {
            let mut d = Display::from_exif(b.strip_prefix(b"Exif\0\0").unwrap_or(b));
            d.adobe_rgb &= find(b"ICCP").is_none();
            d
        })
        .and_then(Display::block)
        .filter(|_| extended.is_some());
    let label = options
        .keep_ai_label
        .then(|| {
            [find(b"XMP "), find(b"C2PA")]
                .into_iter()
                .flatten()
                .find_map(display::ai_label)
        })
        .flatten();
    let label = display::main_packet(None, label).filter(|_| extended.is_some());

    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    for c in &list {
        match &c.name {
            b"VP8X" => {
                let mut body = c.body.to_vec();
                let flags = body.first_mut().ok_or("the WebP is damaged")?;
                *flags &= !(HAS_PROFILE | HAS_EXIF | HAS_XMP);
                *flags |= if profile.is_some() { HAS_PROFILE } else { 0 };
                *flags |= if rotation.is_some() { HAS_EXIF } else { 0 };
                *flags |= if label.is_some() { HAS_XMP } else { 0 };
                put(&mut out, b"VP8X", &body);
                // The profile has to stand before the picture.
                if let Some(p) = &profile {
                    put(&mut out, b"ICCP", p);
                }
            }
            b"VP8 " | b"VP8L" | b"ALPH" | b"ANIM" => put(&mut out, &c.name, c.body),
            b"ANMF" => {
                let mut frame = slice(c.body, 0, 16)
                    .ok_or("a WebP frame is damaged")?
                    .to_vec();
                for part in chunks(&c.body[16..])? {
                    if matches!(&part.name, b"VP8 " | b"VP8L" | b"ALPH") {
                        put(&mut frame, &part.name, part.body);
                    }
                }
                put(&mut out, b"ANMF", &frame);
            }
            _ => {}
        }
    }
    if let Some(block) = &rotation {
        put(&mut out, b"EXIF", block);
    }
    if let Some(packet) = &label {
        put(&mut out, b"XMP ", packet);
    }
    let size = u32::try_from(out.len() - 8).map_err(|e| e.to_string())?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Ok(out)
}
