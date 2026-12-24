//! What a file is, from its bytes. The name is never trusted: a `.png` that holds a JPEG is
//! cleaned as a JPEG.

use crate::bytes::{be32, contains, fourcc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Jpeg,
    Png,
    Webp,
    Gif,
    Tiff,
    Heic,
    Avif,
    Svg,
    Video,
    Pdf,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Jpeg => "JPEG",
            Kind::Png => "PNG",
            Kind::Webp => "WebP",
            Kind::Gif => "GIF",
            Kind::Tiff => "TIFF",
            Kind::Heic => "HEIC",
            Kind::Avif => "AVIF",
            Kind::Svg => "SVG",
            Kind::Video => "MP4 or MOV video",
            Kind::Pdf => "PDF",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Kind::Jpeg => "image/jpeg",
            Kind::Png => "image/png",
            Kind::Webp => "image/webp",
            Kind::Gif => "image/gif",
            Kind::Tiff => "image/tiff",
            Kind::Heic => "image/heic",
            Kind::Avif => "image/avif",
            Kind::Svg => "image/svg+xml",
            Kind::Video => "video/mp4",
            Kind::Pdf => "application/pdf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniffed {
    Known(Kind),
    /// A picture or video this tool recognises and does not handle. Named, so the refusal can be.
    NotHandled(&'static str),
    Unknown,
}

const HEIC_BRANDS: [&[u8; 4]; 10] = [
    b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs", b"mif1", b"msf1",
];
const AVIF_BRANDS: [&[u8; 4]; 2] = [b"avif", b"avis"];

/// What a TIFF container really is. Camera raw files are TIFF underneath, and rewriting one as a
/// plain picture would destroy it, so they are told apart here.
fn tiff_flavour(b: &[u8]) -> Sniffed {
    if b.get(8..10) == Some(b"CR") {
        return Sniffed::NotHandled("a Canon raw file (CR2)");
    }
    Sniffed::Known(Kind::Tiff)
}

pub fn sniff(b: &[u8]) -> Sniffed {
    use Sniffed::{Known, NotHandled, Unknown};
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Known(Kind::Jpeg);
    }
    if b.starts_with(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n']) {
        return Known(Kind::Png);
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return Known(Kind::Webp);
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        return Known(Kind::Gif);
    }
    if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        return tiff_flavour(b);
    }
    if b.starts_with(b"II+\0") || b.starts_with(b"MM\0+") {
        return NotHandled("a BigTIFF file");
    }
    if b.starts_with(b"%PDF-") {
        return Known(Kind::Pdf);
    }
    for (magic, name) in [
        (&b"FUJIFILMCCD-RAW"[..], "a Fujifilm raw file (RAF)"),
        (b"IIU\0", "a Panasonic raw file (RW2)"),
        (b"IIRO", "an Olympus raw file (ORF)"),
        (b"IIRS", "an Olympus raw file (ORF)"),
        (b"8BPS", "a Photoshop file (PSD)"),
        (b"\0\0\0\x0cJXL ", "a JPEG XL file"),
        (&[0xFF, 0x0A], "a JPEG XL file"),
        (b"\0\0\0\x0cjP  ", "a JPEG 2000 file"),
        (&[0xFF, 0x4F, 0xFF, 0x51], "a JPEG 2000 file"),
        (b"BM", "a BMP file"),
        (&[0, 0, 1, 0], "an ICO file"),
        (&[0x1A, 0x45, 0xDF, 0xA3], "a Matroska or WebM video"),
        (&[0x1F, 0x8B], "a gzip file (SVGZ?)"),
        (b"gimp xcf", "a GIMP file"),
    ] {
        if b.starts_with(magic) {
            return NotHandled(name);
        }
    }
    if b.get(4..8) == Some(b"ftyp") {
        return iso_brand(b);
    }
    // A QuickTime movie from before `ftyp` existed starts with one of these.
    if let Some(t) = fourcc(b, 4) {
        let size = be32(b, 0).unwrap_or(0);
        if (size == 1 || size >= 8) && [*b"moov", *b"mdat", *b"wide", *b"pnot"].contains(&t) {
            return Known(Kind::Video);
        }
    }
    if looks_like_svg(b) {
        return Known(Kind::Svg);
    }
    Unknown
}

fn iso_brand(b: &[u8]) -> Sniffed {
    let size = (be32(b, 0).unwrap_or(0) as usize).min(b.len()).min(4096);
    let mut brands: Vec<[u8; 4]> = fourcc(b, 8).into_iter().collect();
    let mut at = 16;
    while at + 4 <= size {
        brands.extend(fourcc(b, at));
        at += 4;
    }
    let major = brands.first().copied().unwrap_or_default();
    match &major {
        b"crx " => return Sniffed::NotHandled("a Canon raw file (CR3)"),
        b"jxl " => return Sniffed::NotHandled("a JPEG XL file"),
        b"jp2 " | b"jpx " | b"jph " => return Sniffed::NotHandled("a JPEG 2000 file"),
        b"M4A " | b"M4B " | b"M4P " => return Sniffed::NotHandled("an audio file"),
        _ => {}
    }
    // The major brand answers first; `mif1` on its own says only "some HEIF picture".
    if brands.iter().any(|x| AVIF_BRANDS.contains(&x)) {
        return Sniffed::Known(Kind::Avif);
    }
    if brands.iter().any(|x| HEIC_BRANDS.contains(&x)) {
        return Sniffed::Known(Kind::Heic);
    }
    Sniffed::Known(Kind::Video)
}

fn looks_like_svg(b: &[u8]) -> bool {
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    let start = b
        .iter()
        .position(|c| !c.is_ascii_whitespace())
        .unwrap_or(b.len());
    let b = &b[start..];
    if !b.starts_with(b"<") {
        return false;
    }
    let head = &b[..b.len().min(64 << 10)];
    contains(head, b"<svg") || contains(head, b":svg")
}

/// Names that promise a picture. Used in folder runs to tell "a photo we could not read" from "a
/// text file that happens to be there".
pub fn picture_name(ext: &str) -> bool {
    const NAMES: [&str; 46] = [
        "jpg", "jpeg", "jpe", "jfif", "mpo", "png", "apng", "webp", "gif", "tif", "tiff", "heic",
        "heif", "hif", "avif", "avifs", "svg", "svgz", "mp4", "m4v", "mov", "qt", "3gp", "pdf",
        "dng", "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "rw2", "orf", "pef", "srw",
        "psd", "psb", "jxl", "jp2", "bmp", "ico", "xcf", "webm", "mkv",
    ];
    let ext = ext.to_ascii_lowercase();
    NAMES.contains(&ext.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_decide_and_not_the_name() {
        assert_eq!(sniff(b"\xFF\xD8\xFF\xE0"), Sniffed::Known(Kind::Jpeg));
        assert_eq!(
            sniff(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"),
            Sniffed::Known(Kind::Heic)
        );
        assert_eq!(
            sniff(b"\0\0\0\x1cftypavif\0\0\0\0mif1avifmiaf"),
            Sniffed::Known(Kind::Avif)
        );
        assert_eq!(
            sniff(b"\0\0\0\x14ftypqt  \0\0\0\0qt  "),
            Sniffed::Known(Kind::Video)
        );
        assert_eq!(
            sniff(b"<?xml version='1.0'?>\n<svg xmlns='x'/>"),
            Sniffed::Known(Kind::Svg)
        );
        assert!(matches!(sniff(b"8BPS\0\x01"), Sniffed::NotHandled(_)));
        assert_eq!(sniff(b"hello"), Sniffed::Unknown);
        assert_eq!(sniff(b""), Sniffed::Unknown);
    }
}
