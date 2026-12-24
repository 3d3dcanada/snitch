//! The few bits of EXIF and XMP that decide how a picture looks, rebuilt from nothing.
//!
//! Rebuilt and not copied: only a rotation, a colour space and a list of numbers can come through
//! here, so nothing else can come along with them.

use crate::bytes::{be16, be32, le16, le32, slice};
use crate::exif::orientation_payload;
use crate::xml::{self, Field};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Display {
    /// 2 to 8. A value of 1 means "as stored" and is left out.
    pub orientation: Option<u16>,
    /// The camera wrote Adobe RGB, and said so only in EXIF.
    pub adobe_rgb: bool,
}

impl Display {
    /// Read them from the start of a TIFF header. Anything damaged means "nothing to keep".
    pub fn from_exif(tiff: &[u8]) -> Display {
        let mut out = Display::default();
        let little = match tiff.get(..4) {
            Some(b"II*\0") => true,
            Some(b"MM\0*") => false,
            _ => return out,
        };
        let short = |at| {
            if little {
                le16(tiff, at)
            } else {
                be16(tiff, at)
            }
        };
        let long = |at| {
            if little {
                le32(tiff, at)
            } else {
                be32(tiff, at)
            }
        };
        // The first four value bytes of a tag, or where its value is.
        let seek = |table: usize, tag: u16| -> Option<usize> {
            let n = usize::from(short(table)?);
            (0..n)
                .map(|i| table + 2 + i * 12)
                .find(|e| short(*e) == Some(tag))
                .map(|e| e + 8)
        };
        let Some(first) = long(4).map(|v| v as usize) else {
            return out;
        };
        out.orientation = seek(first, 0x0112)
            .and_then(short)
            .filter(|v| (2..=8).contains(v));
        let interop = seek(first, 0x8769)
            .and_then(long)
            .and_then(|t| seek(t as usize, 0xA005))
            .and_then(long)
            .and_then(|t| seek(t as usize, 0x0001));
        out.adobe_rgb = interop.is_some_and(|at| slice(tiff, at, 3) == Some(b"R03"));
        out
    }

    /// The smallest EXIF block that says it, starting at the TIFF header.
    pub fn block(self) -> Option<Vec<u8>> {
        if !self.adobe_rgb {
            return self
                .orientation
                .map(|o| orientation_payload(o)[6..].to_vec());
        }
        let mut out = b"MM\0*\0\0\0\x08".to_vec();
        let entry = |out: &mut Vec<u8>, tag: u16, typ: u16, count: u32, value: [u8; 4]| {
            out.extend_from_slice(&tag.to_be_bytes());
            out.extend_from_slice(&typ.to_be_bytes());
            out.extend_from_slice(&count.to_be_bytes());
            out.extend_from_slice(&value);
        };
        let count = 1 + u16::from(self.orientation.is_some());
        let exif = 8 + 2 + u32::from(count) * 12 + 4;
        out.extend_from_slice(&count.to_be_bytes());
        if let Some(o) = self.orientation {
            let o = o.to_be_bytes();
            entry(&mut out, 0x0112, 3, 1, [o[0], o[1], 0, 0]);
        }
        entry(&mut out, 0x8769, 4, 1, exif.to_be_bytes());
        out.extend_from_slice(&[0; 4]);
        let interop = exif + 2 + 24 + 4;
        out.extend_from_slice(&2u16.to_be_bytes());
        entry(&mut out, 0xA001, 3, 1, [0xFF, 0xFF, 0, 0]);
        entry(&mut out, 0xA005, 4, 1, interop.to_be_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&1u16.to_be_bytes());
        entry(&mut out, 0x0001, 2, 4, *b"R03\0");
        out.extend_from_slice(&[0; 4]);
        Some(out)
    }
}

pub(super) const HDRGM: &str = "http://ns.adobe.com/hdr-gain-map/1.0/";
const APPLE_GAIN: &str = "http://ns.apple.com/HDRGainMap/1.0/";
const APPLE_PIXELS: &str = "http://ns.apple.com/pixeldatainfo/1.0/";
const GAIN_MAP: &str = "urn:com:apple:photo:2020:aux:hdrgainmap";

fn number(v: &str) -> bool {
    !v.is_empty() && v.len() <= 40 && v.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c))
}

/// The fields of an XMP packet that tell a screen how to use the HDR layer.
fn gain_fields(packet: &[u8]) -> Vec<Field> {
    let Ok(text) = std::str::from_utf8(packet) else {
        return Vec::new();
    };
    let Ok((fields, _)) = xml::fields(text.trim_matches('\0'), 5000) else {
        return Vec::new();
    };
    fields
        .into_iter()
        .filter(|f| match f.ns.as_str() {
            HDRGM => number(&f.value) || matches!(f.value.as_str(), "True" | "False"),
            APPLE_GAIN => number(&f.value),
            APPLE_PIXELS => f.name == "AuxiliaryImageType" && f.value == GAIN_MAP,
            _ => false,
        })
        .filter(|f| f.name.chars().all(|c| c.is_ascii_alphanumeric()))
        .take(64)
        .collect()
}

/// Is this the packet of a file with an HDR layer in the Android way?
pub(super) fn is_ultra_hdr(packet: &[u8]) -> bool {
    gain_fields(packet)
        .iter()
        .any(|f| f.ns == HDRGM && f.name == "Version")
}

/// Is this the packet of the HDR layer itself?
pub(super) fn is_gain_map(packet: &[u8]) -> bool {
    gain_fields(packet)
        .iter()
        .any(|f| (f.ns == HDRGM && f.name == "GainMapMax") || f.value == GAIN_MAP)
}

const HEAD: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
                    xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\"";
const TAIL: &str = "</rdf:Description></rdf:RDF></x:xmpmeta>";

/// The settings of an HDR layer and nothing else.
pub(super) fn gain_packet(packet: &[u8]) -> Option<Vec<u8>> {
    let fields = gain_fields(packet);
    if fields.is_empty() {
        return None;
    }
    let prefix = |ns: &str| match ns {
        HDRGM => "hdrgm",
        APPLE_GAIN => "HDRGainMap",
        _ => "apdi",
    };
    let mut out = String::from(HEAD);
    for ns in [HDRGM, APPLE_GAIN, APPLE_PIXELS] {
        if fields.iter().any(|f| f.ns == ns) {
            out.push_str(&format!(" xmlns:{}=\"{ns}\"", prefix(ns)));
        }
    }
    // A field that appears more than once holds one number for each colour.
    let same = |f: &Field| {
        fields
            .iter()
            .filter(|g| g.ns == f.ns && g.name == f.name)
            .count()
    };
    for f in fields.iter().filter(|f| same(f) == 1) {
        out.push_str(&format!(" {}:{}=\"{}\"", prefix(&f.ns), f.name, f.value));
    }
    out.push('>');
    let mut done: Vec<(&str, &str)> = Vec::new();
    for f in fields.iter().filter(|f| same(f) > 1) {
        if done.contains(&(&f.ns, &f.name)) {
            continue;
        }
        done.push((&f.ns, &f.name));
        let name = format!("{}:{}", prefix(&f.ns), f.name);
        out.push_str(&format!("<{name}><rdf:Seq>"));
        for g in fields.iter().filter(|g| g.ns == f.ns && g.name == f.name) {
            out.push_str(&format!("<rdf:li>{}</rdf:li>", g.value));
        }
        out.push_str(&format!("</rdf:Seq></{name}>"));
    }
    out.push_str(TAIL);
    Some(out.into_bytes())
}

/// The packet of the main picture: where the HDR layer is, and the AI label when it was asked for.
pub(super) fn main_packet(hdr_layer: Option<usize>, ai_label: Option<&str>) -> Option<Vec<u8>> {
    if hdr_layer.is_none() && ai_label.is_none() {
        return None;
    }
    let mut out = String::from(HEAD);
    if hdr_layer.is_some() {
        out.push_str(&format!(
            " xmlns:hdrgm=\"{HDRGM}\" xmlns:Container=\"http://ns.google.com/photos/1.0/container/\" \
             xmlns:Item=\"http://ns.google.com/photos/1.0/container/item/\""
        ));
    }
    if let Some(url) = ai_label {
        out.push_str(&format!(
            " xmlns:Iptc4xmpExt=\"http://iptc.org/std/Iptc4xmpExt/2008-02-29/\" Iptc4xmpExt:DigitalSourceType=\"{url}\""
        ));
    }
    if hdr_layer.is_some() {
        out.push_str(" hdrgm:Version=\"1.0\"");
    }
    out.push('>');
    if let Some(len) = hdr_layer {
        out.push_str(&format!(
            "<Container:Directory><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><Container:Item \
             Item:Semantic=\"Primary\" Item:Mime=\"image/jpeg\"/></rdf:li><rdf:li rdf:parseType=\"Resource\">\
             <Container:Item Item:Semantic=\"GainMap\" Item:Mime=\"image/jpeg\" Item:Length=\"{len}\"/>\
             </rdf:li></rdf:Seq></Container:Directory>"
        ));
    }
    out.push_str(TAIL);
    Some(out.into_bytes())
}

/// The IPTC address for "made with AI" that a file carries anywhere in its metadata, if any.
pub(super) fn ai_label(data: &[u8]) -> Option<&'static str> {
    use crate::bytes::contains;
    if contains(data, b"compositeWithTrainedAlgorithmicMedia") {
        Some("http://cv.iptc.org/newscodes/digitalsourcetype/compositeWithTrainedAlgorithmicMedia")
    } else if contains(data, b"trainedAlgorithmicMedia") {
        Some("http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rotation_and_a_colour_space_survive_the_round_trip() {
        for orientation in [None, Some(6)] {
            for adobe_rgb in [false, true] {
                let d = Display {
                    orientation,
                    adobe_rgb,
                };
                match d.block() {
                    Some(block) => assert_eq!(Display::from_exif(&block), d),
                    None => assert_eq!(d, Display::default()),
                }
            }
        }
    }

    #[test]
    fn a_gain_map_packet_keeps_numbers_only_and_settles_at_once() {
        let source = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Secret Camera"><rdf:RDF
            xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description
            xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/"
            hdrgm:Version="1.0" hdrgm:Gamma="1" hdrgm:Note="Sample Person" dc:creator="Sample Person">
            <hdrgm:GainMapMax><rdf:Seq><rdf:li>3.1</rdf:li><rdf:li>3.2</rdf:li></rdf:Seq></hdrgm:GainMapMax>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        assert!(is_gain_map(source) && is_ultra_hdr(source));
        let once = gain_packet(source).unwrap();
        let text = String::from_utf8(once.clone()).unwrap();
        assert!(
            !text.contains("Sample") && !text.contains("Secret"),
            "{text}"
        );
        assert!(
            text.contains("<rdf:li>3.1</rdf:li><rdf:li>3.2</rdf:li>"),
            "{text}"
        );
        assert!(text.contains("hdrgm:Gamma=\"1\""), "{text}");
        assert_eq!(gain_packet(&once).unwrap(), once);
    }
}
