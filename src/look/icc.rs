//! Colour profiles. A profile decides how the colours look, so it stays, but it is not always
//! anonymous: a profile made for one screen can hold that screen's name, model and serial number.

use super::{Ctx, What, path_in, tidy};
use crate::bytes::{be32, slice, until_nul};

/// Tags that name a device and change no colour.
const PRIVATE: [(&[u8; 4], &str); 3] = [
    (b"mmod", "the make, model and serial number of a screen"),
    (
        b"meta",
        "notes about the screen or the program that made the profile",
    ),
    (b"dscm", ""),
];

/// Profile names that everybody has.
const COMMON: [&str; 26] = [
    "srgb",
    "display p3",
    "adobe rgb",
    "adobergb",
    "prophoto",
    "rec. 709",
    "rec.709",
    "rec. 2020",
    "rec2020",
    "dci-p3",
    "dci p3",
    "p3",
    "gray gamma",
    "dot gain",
    "generic",
    "u.s. web coated",
    "coated fogra",
    "iso coated",
    "japan color",
    "e-srgb",
    "romm rgb",
    "hd 709-a",
    "swop",
    "uncalibrated",
    "scrgb",
    "linear",
];

fn name(data: &[u8]) -> String {
    let count = be32(data, 128).unwrap_or(0).min(200) as usize;
    for i in 0..count {
        let e = 132 + i * 12;
        if slice(data, e, 4) != Some(b"desc") {
            continue;
        }
        let (Some(at), Some(len)) = (be32(data, e + 4), be32(data, e + 8)) else {
            break;
        };
        let Some(tag) = slice(data, at as usize, len as usize) else {
            break;
        };
        if tag.starts_with(b"desc") {
            let len = be32(tag, 8).unwrap_or(0) as usize;
            let raw = slice(tag, 12, len).unwrap_or_default();
            return tidy(&String::from_utf8_lossy(until_nul(raw)), 100);
        }
        if tag.starts_with(b"mluc") {
            let (len, at) = (be32(tag, 20).unwrap_or(0), be32(tag, 24).unwrap_or(0));
            let raw = slice(tag, at as usize, len as usize).unwrap_or_default();
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            return tidy(&String::from_utf16_lossy(&units), 100);
        }
    }
    String::new()
}

/// Report what a profile says about a device, or note that it was kept.
pub(super) fn note(ctx: &mut Ctx, data: &[u8], place: &str) {
    let place = &format!("{place}, colour profile");
    if slice(data, 36, 4) != Some(b"acsp") {
        ctx.find(What::Other, "a colour profile that is damaged", "", place);
        return;
    }
    let count = be32(data, 128).unwrap_or(0) as usize;
    if count > 200 || slice(data, 132, count * 12).is_none() {
        ctx.find(What::Other, "a colour profile that is damaged", "", place);
        return;
    }
    let end = (0..count)
        .filter_map(|i| {
            let e = 132 + i * 12;
            Some(be32(data, e + 4)? as usize + be32(data, e + 8)? as usize)
        })
        .max()
        .unwrap_or(0);
    if data.len() > end.max(132) + 3 {
        ctx.find(
            What::HiddenData,
            "bytes after the end of the colour profile",
            &format!("{} bytes", data.len() - end),
            place,
        );
    }
    for i in 0..count {
        let tag = slice(data, 132 + i * 12, 4).unwrap_or_default();
        if let Some((_, says)) = PRIVATE.iter().find(|(t, s)| *t == tag && !s.is_empty()) {
            ctx.find(What::ColourProfile, says, "", place);
        }
    }
    let name = name(data);
    path_in(ctx, &name, place);
    let lower = name.to_lowercase();
    if name.is_empty() {
        ctx.note(
            "colour-profile",
            "a colour profile with no name was kept, so the colours stay right",
        );
    } else if !COMMON.iter().any(|c| lower.contains(c)) {
        ctx.note(
            "colour-profile",
            &format!(
                "the colour profile was kept, so the colours stay right. Its name is \"{name}\""
            ),
        );
    }
}
