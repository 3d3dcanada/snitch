//! PDF: read for what it gives away, and never called clean.
//!
//! A PDF keeps old versions of itself, packs its parts, and can hide text under a black box. This
//! reads the document fields and the photos it can reach. That is worth telling somebody, and it
//! is not enough to promise that nothing else is there.

use super::{Area, Ctx, What, path_in, tidy};
use crate::bytes::{contains, find};

pub(super) fn read(ctx: &mut Ctx, area: &mut Area) -> Result<(), String> {
    let data = area.data;
    let place = area.at("PDF");
    fields(ctx, data, &place);
    // Parts can be packed together. Open each one, within reason, and look inside.
    let mut at = 0;
    let mut opened = 0;
    while let Some(p) = find(&data[at..], b"stream") {
        at += p + 6;
        let body = &data[at..];
        let body = body
            .strip_prefix(b"\r\n")
            .or(body.strip_prefix(b"\n"))
            .unwrap_or(body);
        if !matches!(body.first(), Some(0x78 | 0x68 | 0x48 | 0x58)) || opened > 2000 {
            continue;
        }
        if ctx.spend(4).is_err() {
            break;
        }
        opened += 1;
        if let Some((text, _)) = super::png::inflate(&body[..body.len().min(4 << 20)]) {
            if contains(&text, b"/Author")
                || contains(&text, b"/Producer")
                || contains(&text, b"/CreationDate")
            {
                fields(ctx, &text, &place);
            }
        }
    }
    Err("SNITCH reads the main fields of a PDF and cannot check all of it, or clean it".into())
}

fn fields(ctx: &mut Ctx, data: &[u8], place: &str) {
    for (key, what, says) in [
        (
            &b"/Author"[..],
            What::Name,
            "the name of the person who made it",
        ),
        (b"/Title", What::Description, "a title"),
        (b"/Subject", What::Description, "a subject"),
        (b"/Keywords", What::Description, "keywords"),
        (b"/Creator", What::Software, "the program it was written in"),
        (
            b"/Producer",
            What::Software,
            "the program that made the PDF",
        ),
        (b"/CreationDate", What::Time, "when it was made"),
        (b"/ModDate", What::Time, "when it was last saved"),
        (b"/Company", What::Name, "the name of a company"),
    ] {
        let mut at = 0;
        for _ in 0..50 {
            let Some(p) = find(&data[at..], key) else {
                break;
            };
            at += p + key.len();
            if let Some(text) = string(&data[at..data.len().min(at + 2000)]) {
                path_in(ctx, &text, place);
                ctx.find(what, says, &text, place);
            }
        }
    }
}

/// A PDF string, in round or in pointed brackets.
fn string(data: &[u8]) -> Option<String> {
    let start = data.iter().position(|b| !b.is_ascii_whitespace())?;
    let data = &data[start..];
    let mut raw = Vec::new();
    if data.first() == Some(&b'(') {
        let (mut depth, mut i) = (1, 1);
        while depth > 0 {
            match *data.get(i)? {
                b'\\' => {
                    i += 1;
                    let c = *data.get(i)?;
                    if (b'0'..=b'7').contains(&c) {
                        let digits: Vec<u8> = data[i..]
                            .iter()
                            .take(3)
                            .copied()
                            .take_while(|c| (b'0'..=b'7').contains(c))
                            .collect();
                        raw.push(digits.iter().fold(0u32, |a, d| a * 8 + u32::from(d - b'0')) as u8);
                        i += digits.len() - 1;
                    } else {
                        raw.push(c);
                    }
                }
                b'(' => {
                    depth += 1;
                    raw.push(b'(');
                }
                b')' => {
                    depth -= 1;
                    if depth > 0 {
                        raw.push(b')');
                    }
                }
                c => raw.push(c),
            }
            i += 1;
        }
    } else if data.first() == Some(&b'<') && data.get(1) != Some(&b'<') {
        let digits: Vec<u8> = data[1..]
            .iter()
            .take_while(|b| **b != b'>')
            .filter_map(|b| (*b as char).to_digit(16).map(|d| d as u8))
            .collect();
        raw.extend(digits.chunks(2).map(|c| c[0] << 4 | c.get(1).unwrap_or(&0)));
    } else {
        return None;
    }
    let text = if raw.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8(raw).unwrap_or_else(|e| e.as_bytes().iter().map(|b| *b as char).collect())
    };
    let text = tidy(&text, 160);
    (!text.is_empty()).then_some(text)
}
