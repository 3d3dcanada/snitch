//! IPTC-IIM datasets, and the Photoshop resource blocks they travel in.

use super::{Ctx, What, icc, path_in, tidy, tiff, xmp};
use crate::bytes::{all_zero, be16, be32, slice};

pub(super) const PHOTOSHOP: &[u8] = b"Photoshop 3.0\0";

pub(super) fn datasets(ctx: &mut Ctx, data: &[u8], place: &str) {
    let mut at = 0;
    let mut other = 0;
    let (mut date, mut time) = (String::new(), String::new());
    while data.get(at) == Some(&0x1C) {
        let (Some(&record), Some(&set), Some(len)) =
            (data.get(at + 1), data.get(at + 2), be16(data, at + 3))
        else {
            break;
        };
        let (start, len) = if len & 0x8000 != 0 {
            // An extended length: the low bits say how many bytes hold the real one.
            let n = (len & 0x7FFF) as usize;
            let Some(raw) = slice(data, at + 5, n).filter(|r| r.len() <= 4) else {
                break;
            };
            (
                at + 5 + n,
                raw.iter().fold(0usize, |a, b| (a << 8) | usize::from(*b)),
            )
        } else {
            (at + 5, len as usize)
        };
        let Some(value) = slice(data, start, len) else {
            break;
        };
        at = start + len;
        if ctx.spend(1).is_err() {
            break;
        }
        // Record 1 is the envelope: character set and dates of sending.
        if record != 2 || value.is_empty() {
            continue;
        }
        let text = tidy(&String::from_utf8_lossy(value), 160);
        path_in(ctx, &text, place);
        let (what, says) = match set {
            0 => continue,
            5 | 105 | 25 | 40 | 120 | 15 | 20 => {
                (What::Description, "a title, caption or keywords")
            }
            55 => {
                date = text;
                continue;
            }
            60 => {
                time = text;
                continue;
            }
            30 | 35 | 62 | 63 => (What::Time, "a date and time"),
            80 | 85 | 122 => (What::Name, "the name of the person who made or owns it"),
            90 | 92 | 95 | 100 | 101 | 26 | 27 => (What::Location, "the name of the place"),
            110 | 115 | 116 => (What::Credit, "a credit or copyright line"),
            118 => (What::Contact, "contact details"),
            65 | 70 => (What::Software, "the program that wrote it"),
            _ => {
                other += 1;
                continue;
            }
        };
        ctx.find(what, says, &text, place);
    }
    if !date.is_empty() || !time.is_empty() {
        ctx.find(
            What::Time,
            "when it was taken",
            &format!("{date} {time}"),
            place,
        );
    }
    if other > 0 {
        ctx.find(
            What::Other,
            "other metadata fields",
            &super::fields(other),
            place,
        );
    }
    if at < data.len() && !all_zero(&data[at..]) {
        ctx.find(What::Other, "a metadata block that is damaged", "", place);
    }
}

/// `8BIM` resources, with or without the "Photoshop 3.0" line in front.
pub(super) fn resources(ctx: &mut Ctx, data: &[u8], place: &str) {
    let data = data.strip_prefix(PHOTOSHOP).unwrap_or(data);
    let mut at = 0;
    let mut other = 0;
    while slice(data, at, 4) == Some(b"8BIM") {
        let Some(id) = be16(data, at + 4) else { break };
        let name = 1 + usize::from(data.get(at + 6).copied().unwrap_or(0));
        let head = at + 6 + name + name % 2;
        let Some(len) = be32(data, head).map(|l| l as usize) else {
            break;
        };
        let Some(value) = slice(data, head + 4, len) else {
            break;
        };
        at = head + 4 + len + len % 2;
        if ctx.spend(1).is_err() {
            break;
        }
        match id {
            0x0404 => datasets(ctx, value, &format!("{place}, IPTC")),
            0x0422 | 0x0423 => tiff::block(ctx, value, &format!("{place}, EXIF")),
            0x0424 => xmp::read(ctx, value, &format!("{place}, XMP")),
            0x040F => icc::note(ctx, value, place),
            0x0409 | 0x040C => ctx.find(
                What::Preview,
                "a small copy of the picture, which can show what was cut out later",
                &format!("{len} bytes"),
                place,
            ),
            // A checksum of the IPTC block and the print resolution.
            0x0425 | 0x03ED => {}
            _ => other += 1,
        }
    }
    if other > 0 {
        ctx.find(
            What::Other,
            "Photoshop settings",
            &format!("{other} entries"),
            place,
        );
    }
    if at < data.len() && !all_zero(&data[at..]) {
        ctx.find(What::Other, "a metadata block that is damaged", "", place);
    }
}
