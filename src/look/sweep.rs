//! The net under the readers: look for the signatures of metadata in every byte that was not
//! already read as metadata, whatever the structure said was there.
//!
//! Signatures are long, or checked by reading on, because compressed picture data is close to
//! random and a four-byte match turns up by chance in one large photo in a few hundred.

use super::{Area, Claim, Ctx, What, iptc, path_in, tiff, xmp};
use crate::bytes::{be16, be32, find, slice};

const XMP_LIMIT: usize = 4 << 20;
const EXIF_LIMIT: usize = 1 << 20;

/// How everything that `hit` looks for begins.
const SIGNS: [&[u8]; 20] = [
    b"Exif\0\0",
    b"II*\0",
    b"MM\0*",
    b"<x:xmpmeta",
    b"<rdf:RDF",
    iptc::PHOTOSHOP,
    b"PK\x03\x04",
    b"jumdc2pa",
    b"\xFF\xD8\xFF",
    b"\x89PNG",
    b"ftyp",
    b"\xA9xyz",
    b"com.apple.quicktime.location",
    b"GPSLatitude",
    b"GPSLongitude",
    b"SEFH",
    b"/Users/",
    b"/home/",
    b":\\Users\\",
    b"\x17\xEE\x8C\x60",
];

/// The first bytes of those, as a table.
const FIRST: [bool; 256] = {
    let mut table = [false; 256];
    let mut i = 0;
    while i < SIGNS.len() {
        table[SIGNS[i][0] as usize] = true;
        i += 1;
    }
    table
};

pub(super) fn sweep(ctx: &mut Ctx, area: &mut Area) {
    ctx.sweeping = true;
    pass(ctx, area);
    ctx.sweeping = false;
}

fn pass(ctx: &mut Ctx, area: &mut Area) {
    let mut read: Vec<(usize, usize)> = area
        .claims
        .iter()
        .filter(|c| c.2 == Claim::Read)
        .map(|c| (c.0, c.1))
        .collect();
    read.sort_unstable();
    let mut skip = read.into_iter().peekable();
    let data = area.data;
    let mut at = 0;
    while at < data.len() {
        while skip.peek().is_some_and(|r| r.1 <= at) {
            skip.next();
        }
        if let Some(r) = skip.peek().filter(|r| r.0 <= at) {
            at = r.1;
            continue;
        }
        // Almost no byte starts a signature. Going past those quickly is what makes this fast.
        let rest = &data[at..skip.peek().map_or(data.len(), |r| r.0)];
        let Some(next) = rest.iter().position(|b| FIRST[usize::from(*b)]) else {
            at += rest.len();
            continue;
        };
        at += next;
        at += hit(ctx, area, at).unwrap_or(1).max(1);
    }
}

/// Look at one position. The answer is how far to move on when something was there.
fn hit(ctx: &mut Ctx, area: &Area, at: usize) -> Option<usize> {
    let data = area.data;
    let b = &data[at..];
    if !SIGNS.iter().any(|s| b.starts_with(s)) {
        return None;
    }
    let place = &area.at(&format!("found at byte {}", area.base + at));
    match b[0] {
        b'E' if b.starts_with(b"Exif\0\0") => {
            let block = &b[6..b.len().min(EXIF_LIMIT)];
            tiff::plausible(block).then(|| {
                ctx.find(
                    What::HiddenData,
                    "a metadata block where none belongs",
                    "EXIF",
                    place,
                );
                tiff::found(ctx, block, place);
                10
            })
        }
        b'I' | b'M' if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") => {
            let block = &b[..b.len().min(EXIF_LIMIT)];
            // At the very start this is the file itself.
            (at > 0 && tiff::plausible(block)).then(|| {
                ctx.find(
                    What::HiddenData,
                    "a metadata block where none belongs",
                    "EXIF",
                    place,
                );
                tiff::found(ctx, block, place);
                8
            })
        }
        b'<' if b.starts_with(b"<x:xmpmeta") || b.starts_with(b"<rdf:RDF") => {
            let end: &[u8] = if b[1] == b'x' {
                b"</x:xmpmeta>"
            } else {
                b"</rdf:RDF>"
            };
            let window = &b[..b.len().min(XMP_LIMIT)];
            let len = find(window, end).map_or(window.len(), |p| p + end.len());
            let before = ctx.findings.len();
            xmp::read(ctx, &b[..len], place);
            // In a drawing such a block has its place, and the reader has named it.
            if ctx.findings.len() > before && !matches!(area.data.first(), Some(b'<')) {
                ctx.find(
                    What::HiddenData,
                    "a metadata block where none belongs",
                    "XMP",
                    place,
                );
            }
            Some(len)
        }
        b'P' if b.starts_with(iptc::PHOTOSHOP) => {
            iptc::resources(ctx, &b[..b.len().min(EXIF_LIMIT)], place);
            Some(iptc::PHOTOSHOP.len())
        }
        b'P' if b.starts_with(b"PK\x03\x04") && matches!(b.get(4..6), Some([10 | 20 | 45, 0])) => {
            ctx.find(What::HiddenData, "a zip archive inside the file", "", place);
            Some(6)
        }
        b'j' if b.starts_with(b"jumdc2pa") => {
            credential(ctx, &b[..b.len().min(XMP_LIMIT)], place);
            Some(8)
        }
        0xFF if at > 0
            && !area.starts.contains(&at)
            && b.starts_with(&[0xFF, 0xD8, 0xFF])
            && jpeg_chain(b) =>
        {
            ctx.find(
                What::HiddenPicture,
                "another picture inside the file",
                "",
                place,
            );
            Some(3)
        }
        0x89 if at > 0 && !area.starts.contains(&at) && b.starts_with(b"\x89PNG\r\n\x1a\n") => {
            ctx.find(
                What::HiddenPicture,
                "another picture inside the file",
                "",
                place,
            );
            Some(8)
        }
        b'f' if at >= 8 && b.starts_with(b"ftyp") => {
            let size = be32(data, at - 4)?;
            let brand = slice(b, 4, 4)?;
            let known = [
                b"isom", b"mp42", b"mp41", b"qt  ", b"iso2", b"avc1", b"heic", b"avif", b"mif1",
            ];
            (size <= 256 && size % 4 == 0 && known.iter().any(|k| *k == brand)).then(|| {
                ctx.find(
                    What::Video,
                    "a video or another picture inside the file",
                    "",
                    place,
                );
                8
            })
        }
        0xA9 if b.starts_with(b"\xA9xyz") => {
            let len = be16(b, 4)? as usize;
            let text = std::str::from_utf8(slice(b, 8, len.min(80))?).ok()?;
            text.starts_with(['+', '-']).then(|| {
                ctx.find(What::Location, "where it was filmed", text, place);
                8
            })
        }
        b'c' if b.starts_with(b"com.apple.quicktime.location") => {
            ctx.find(What::Location, "where it was filmed", "", place);
            Some(28)
        }
        b'G' if b.starts_with(b"GPSLatitude") || b.starts_with(b"GPSLongitude") => {
            let near: String = String::from_utf8_lossy(&b[..b.len().min(60)]).into_owned();
            ctx.find(
                What::Location,
                "words about where it was taken",
                &near,
                place,
            );
            Some(11)
        }
        b'S' if b.starts_with(b"SEFHe\0")
            || b.starts_with(b"SEFHf\0")
            || b.starts_with(b"SEFHk\0") =>
        {
            ctx.find(What::HiddenData, "the phone's own notes", "", place);
            Some(6)
        }
        0x17 if b.starts_with(
            b"\x17\xEE\x8C\x60\xF8\x4D\x11\xD9\x8C\xD6\x08\x00\x20\x0C\x9A\x66MDPM",
        ) =>
        {
            ctx.find(
                What::Time,
                "camera notes inside the video itself: time, and place if it knew it",
                "",
                place,
            );
            Some(20)
        }
        b'/' | b':'
            if b.starts_with(b"/Users/")
                || b.starts_with(b"/home/")
                || b.starts_with(b":\\Users\\") =>
        {
            let from = at.saturating_sub(1);
            let window = &data[from..data.len().min(at + 200)];
            let printable: Vec<u8> = window
                .iter()
                .map(|c| {
                    if c.is_ascii_graphic() || *c == b' ' {
                        *c
                    } else {
                        0
                    }
                })
                .collect();
            path_in(ctx, &String::from_utf8_lossy(&printable), place);
            Some(7)
        }
        _ => None,
    }
}

/// Follow the markers of what looks like a JPEG: four proper segments in a row are no accident.
fn jpeg_chain(b: &[u8]) -> bool {
    let mut at = 2;
    for _ in 0..4 {
        let (Some(0xFF), Some(marker), Some(len)) = (b.get(at), b.get(at + 1), be16(b, at + 2))
        else {
            return false;
        };
        if !matches!(marker, 0xC0..=0xCF | 0xDA..=0xDF | 0xE0..=0xEF | 0xFE) || len < 2 {
            return false;
        }
        at += 2 + len as usize;
    }
    true
}

/// A C2PA block: a signed record of where a picture came from.
pub(super) fn credential(ctx: &mut Ctx, data: &[u8], place: &str) {
    ctx.find(
        What::Credential,
        "a signed record of where it came from (C2PA Content Credential)",
        "",
        place,
    );
    if find(data, b"rainedAlgorithmicMedia").is_some() {
        ctx.find(
            What::AiMark,
            "that record says it was made with AI",
            "",
            place,
        );
    }
    path_in(
        ctx,
        &String::from_utf8_lossy(&data[..data.len().min(1 << 20)]),
        place,
    );
}
