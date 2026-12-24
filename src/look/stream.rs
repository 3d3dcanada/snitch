//! Does compressed picture data have the shape its format promises?
//!
//! The data of HEIC, AVIF and most video is a row of units, each with its length in front. When the
//! units fill the space exactly, every byte belongs to one. When they do not, the file points at
//! something that is not a picture, and that something could be anything.

use super::{Ctx, tidy};
use crate::bytes::{all_zero, be_uint};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    /// H.264, with this many bytes to a length.
    Avc(usize),
    /// H.265, the same way.
    Hevc(usize),
    Av1,
}

impl Shape {
    /// `avcC` and `hvcC` say how long the lengths are.
    pub fn new(setup: &[u8; 4], body: &[u8]) -> Option<Shape> {
        let len = |at: usize| body.get(at).map(|b| usize::from(b & 3) + 1);
        match setup {
            b"avcC" => len(4).map(Shape::Avc),
            b"hvcC" => len(21).map(Shape::Hevc),
            b"av1C" => Some(Shape::Av1),
            _ => None,
        }
    }
}

/// Go through the units of one picture. False when they do not add up.
pub(super) fn fills(ctx: &mut Ctx, data: &[u8], shape: Shape) -> bool {
    match shape {
        Shape::Avc(size) | Shape::Hevc(size) => {
            let mut at = 0;
            while at < data.len() {
                let Some(len) = be_uint(data, at, size).map(|l| l as usize) else {
                    return all_zero(&data[at..]);
                };
                at += size;
                let Some(unit) = at.checked_add(len).and_then(|end| data.get(at..end)) else {
                    return false;
                };
                at += len;
                let Some(first) = unit.first() else {
                    continue;
                };
                // The top bit of every unit is zero by definition.
                if first & 0x80 != 0 {
                    return false;
                }
                match shape {
                    Shape::Avc(_) if first & 31 == 6 => message(ctx, &unit[1..]),
                    Shape::Hevc(_) if matches!(first >> 1, 39 | 40) => {
                        message(ctx, unit.get(2..).unwrap_or_default());
                    }
                    _ => {}
                }
            }
            true
        }
        Shape::Av1 => {
            let mut at = 0;
            while at < data.len() {
                let head = data[at];
                let kind = head >> 3 & 15;
                if head & 0x81 != 0 || !matches!(kind, 1..=8 | 15) {
                    return false;
                }
                at += 1 + usize::from(head >> 2 & 1);
                if head & 2 == 0 {
                    // No length: this unit runs to the end. Only the picture itself does that.
                    return at < data.len() && matches!(kind, 3 | 4 | 6);
                }
                let mut len = 0usize;
                for i in 0.. {
                    let Some(b) = data.get(at).filter(|_| i < 5) else {
                        return false;
                    };
                    at += 1;
                    len |= usize::from(b & 0x7F) << (i * 7);
                    if b & 0x80 == 0 {
                        break;
                    }
                }
                at = match at.checked_add(len).filter(|end| *end <= data.len()) {
                    Some(end) => end,
                    None => return false,
                };
            }
            true
        }
    }
}

/// Encoders can leave notes between the pictures. The usual one is their own name and settings.
fn message(ctx: &mut Ctx, unit: &[u8]) {
    if ctx.notes.iter().any(|n| n.what == "encoder-note") {
        return;
    }
    let mut at = 0;
    let number = |at: &mut usize| -> Option<usize> {
        let mut sum = 0;
        loop {
            let b = *unit.get(*at)?;
            *at += 1;
            sum += usize::from(b);
            if b != 0xFF {
                return Some(sum);
            }
        }
    };
    while let (Some(kind), Some(len)) = (number(&mut at), number(&mut at)) {
        let Some(body) = unit.get(at..at + len) else {
            return;
        };
        at += len;
        // Free data: sixteen bytes that say whose, and then anything at all.
        if kind == 5 && len > 16 {
            let text: String = body[16..]
                .iter()
                .map(|b| {
                    if (32..127).contains(b) {
                        *b as char
                    } else {
                        '\0'
                    }
                })
                .collect();
            let words = tidy(&text, 60);
            let says = if words.chars().filter(|c| c.is_alphanumeric()).count() >= 8 {
                format!(
                    "the encoder left a line in the video stream itself, and it stays: \"{words}\""
                )
            } else {
                format!(
                    "the encoder left {len} bytes of its own in the video stream itself, and they stay"
                )
            };
            ctx.note("encoder-note", &says);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx::new()
    }

    #[test]
    fn units_have_to_fill_the_space() {
        let good = [0, 0, 0, 2, 0x65, 1, 0, 0, 0, 1, 0x41];
        assert!(fills(&mut ctx(), &good, Shape::Avc(4)));
        assert!(!fills(&mut ctx(), &good[..10], Shape::Avc(4)));
        assert!(!fills(&mut ctx(), b"Sample Person was here", Shape::Avc(4)));
        assert!(fills(&mut ctx(), &[0x12, 0, 0x32, 2, 7, 7], Shape::Av1));
        assert!(!fills(&mut ctx(), &[0x12, 0, 0x32, 3, 7, 7], Shape::Av1));
        assert!(!fills(&mut ctx(), b"<rdf:RDF>", Shape::Av1));
    }

    #[test]
    fn a_line_in_the_stream_is_named() {
        let mut unit = vec![6, 5, 16 + 20];
        unit.extend([0u8; 16]);
        unit.extend(b"x264 - core 164 test");
        let mut data = (unit.len() as u32).to_be_bytes().to_vec();
        data.extend(unit);
        let mut ctx = ctx();
        assert!(fills(&mut ctx, &data, Shape::Avc(4)));
        assert!(
            ctx.notes[0].says.contains("x264 - core 164"),
            "{:?}",
            ctx.notes
        );
    }
}
