//! PNG and animated PNG: every chunk, every kind of text, and what comes after the end.

use std::io::Read;

use flate2::read::ZlibDecoder;
use flate2::{Decompress, FlushDecompress, Status};
use sha2::{Digest, Sha256};

use super::{Area, Ctx, Role, What, file, icc, iptc, path_in, sweep, tiff, xmp};
use crate::bytes::{all_zero, be32, fourcc, slice, until_nul};
use crate::png::{GENERATOR_KEYWORDS, crc32};

/// Text is read to this length. A longer chunk is still reported, as cut short.
const TEXT_LIMIT: u64 = 4 << 20;

pub(super) fn read(ctx: &mut Ctx, area: &mut Area) -> Result<(), String> {
    let data = area.data;
    area.known(0, 8);
    let mut at = 8;
    let mut hash = Sha256::new();
    let mut pixels = Stream::new();
    let mut size = None;
    let mut ended = false;
    let mut damaged = 0;
    while at < data.len() {
        let (Some(len), Some(name)) = (be32(data, at).map(|l| l as usize), fourcc(data, at + 4))
        else {
            break;
        };
        let Some(body) = slice(data, at + 8, len) else {
            break;
        };
        let end = at + 12 + len;
        let Some(sum) = be32(data, end - 4) else {
            break;
        };
        // Large pictures have thousands of data chunks, so only the others count as work.
        if &name != b"IDAT" && &name != b"fdAT" {
            ctx.spend(1)?;
        }
        if size.is_none() && &name != b"IHDR" {
            return Err("the PNG does not start with its header".into());
        }
        if crc32(&data[at + 4..at + 8 + len]) != sum {
            damaged += 1;
        }
        match &name {
            b"IHDR" => {
                if len != 13 || size.is_some() {
                    return Err("the PNG header is damaged".into());
                }
                size = Some(expected(body));
                hash.update(body);
                area.known(at, end);
            }
            b"IDAT" => {
                pixels.push(body);
                area.known(at, end);
            }
            b"fdAT" => {
                hash.update(b"fdAT");
                hash.update(body.get(4..).unwrap_or_default());
                area.known(at, end);
            }
            b"PLTE" | b"tRNS" | b"gAMA" | b"cHRM" | b"sRGB" | b"cICP" | b"mDCV" | b"mDCv"
            | b"cLLI" | b"cLLi" | b"sBIT" | b"pHYs" | b"bKGD" | b"acTL" | b"fcTL" => {
                // The sequence number of a frame is structure and not a look.
                hash.update(name);
                hash.update(if &name == b"fcTL" {
                    body.get(4..).unwrap_or_default()
                } else {
                    body
                });
                area.known(at, end);
                let limit = if &name == b"PLTE" || &name == b"tRNS" {
                    768
                } else {
                    40
                };
                if len > limit {
                    return Err(format!(
                        "a {} chunk is longer than it can be",
                        String::from_utf8_lossy(&name)
                    ));
                }
            }
            b"IEND" => {
                area.known(at, end);
                if len > 0 {
                    ctx.find(
                        What::HiddenData,
                        "bytes inside the end marker",
                        "",
                        &area.at("PNG"),
                    );
                }
                at = end;
                ended = true;
                break;
            }
            _ => {
                chunk(ctx, area, &name, body)?;
                area.read(at, end);
            }
        }
        at = end;
    }
    if !ended {
        return Err("the PNG is damaged or cut short".into());
    }
    if damaged > 0 {
        return Err(format!(
            "{damaged} parts of the PNG fail their own checksum"
        ));
    }
    let extra = pixels.finish(size.flatten())?;
    if extra > 0 {
        ctx.find(
            What::HiddenData,
            "bytes behind the picture data",
            &format!("{extra} bytes"),
            &area.at("PNG"),
        );
    }
    hash.update(pixels.hash.finalize());
    ctx.picture(Role::Main, hash.finalize().into());
    after(ctx, area, at);
    Ok(())
}

/// What stands behind the end of a PNG. Some screenshot editors left the rest of the uncropped
/// picture there, which is how cropped-out card numbers were recovered in 2023.
fn after(ctx: &mut Ctx, area: &mut Area, at: usize) {
    let rest = &area.data[at..];
    if rest.is_empty() || all_zero(rest) {
        return;
    }
    let says = if crate::bytes::contains(rest, b"IDAT") || crate::bytes::contains(rest, b"IEND") {
        "part of an older version of the picture, after the end"
    } else {
        "bytes after the end of the picture"
    };
    let place = area.at("after the picture");
    ctx.find(
        What::HiddenData,
        says,
        &format!("{} bytes", rest.len()),
        &place,
    );
    if let crate::kind::Sniffed::Known(_) = crate::kind::sniff(rest) {
        area.read(at, area.data.len());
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
        area.known(at, area.data.len());
    }
}

/// How many bytes the decompressed picture must have, from the header.
fn expected(ihdr: &[u8]) -> Option<u64> {
    let (w, h) = (u64::from(be32(ihdr, 0)?), u64::from(be32(ihdr, 4)?));
    let channels = match ihdr[9] {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let bits = u64::from(ihdr[8]) * channels;
    let rows = |w: u64, h: u64| {
        if w == 0 || h == 0 {
            Some(0)
        } else {
            w.checked_mul(bits)?
                .div_ceil(8)
                .checked_add(1)?
                .checked_mul(h)
        }
    };
    if ihdr[12] == 0 {
        return rows(w, h);
    }
    let passes = [
        (8, 8, 0, 0),
        (8, 8, 4, 0),
        (4, 8, 0, 4),
        (4, 4, 2, 0),
        (2, 4, 0, 2),
        (2, 2, 1, 0),
        (1, 2, 0, 1),
    ];
    passes.iter().try_fold(0u64, |sum, (dx, dy, x, y)| {
        let part = |n: u64, start: u64, step: u64| n.saturating_sub(start).div_ceil(step);
        sum.checked_add(rows(part(w, *x, *dx), part(h, *y, *dy))?)
    })
}

/// The compressed picture, decompressed into nothing: only to learn where it ends.
struct Stream {
    hash: Sha256,
    inflate: Decompress,
    ended: bool,
    failed: bool,
    behind: usize,
    sink: Vec<u8>,
}

impl Stream {
    fn new() -> Stream {
        Stream {
            hash: Sha256::new(),
            inflate: Decompress::new(true),
            ended: false,
            failed: false,
            behind: 0,
            sink: vec![0; 64 << 10],
        }
    }

    fn push(&mut self, mut body: &[u8]) {
        while !body.is_empty() && !self.failed {
            if self.ended {
                self.behind += body.len();
                return;
            }
            let before = self.inflate.total_in();
            let step = self
                .inflate
                .decompress(body, &mut self.sink, FlushDecompress::None);
            let used = (self.inflate.total_in() - before) as usize;
            self.hash.update(&body[..used]);
            body = &body[used..];
            match step {
                Ok(Status::StreamEnd) => self.ended = true,
                Ok(Status::Ok) => {}
                Ok(Status::BufError) if used > 0 => {}
                _ => self.failed = true,
            }
        }
    }

    /// The number of bytes that stood behind the end of the picture.
    fn finish(&mut self, expected: Option<u64>) -> Result<usize, String> {
        // Input can run out while output is still waiting.
        while !self.ended && !self.failed {
            let before = self.inflate.total_out();
            match self
                .inflate
                .decompress(&[], &mut self.sink, FlushDecompress::Finish)
            {
                Ok(Status::StreamEnd) => self.ended = true,
                Ok(_) if self.inflate.total_out() > before => {}
                _ => self.failed = true,
            }
        }
        if self.failed {
            return Err("the picture data of the PNG is damaged or cut short".into());
        }
        if expected != Some(self.inflate.total_out()) {
            return Err("the picture data of the PNG does not match its size".into());
        }
        Ok(self.behind)
    }
}

/// Decompress up to the limit. The flag says whether that was everything.
pub(super) fn inflate(data: &[u8]) -> Option<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    ZlibDecoder::new(data)
        .take(TEXT_LIMIT + 1)
        .read_to_end(&mut out)
        .ok()?;
    let complete = out.len() as u64 <= TEXT_LIMIT;
    out.truncate(TEXT_LIMIT as usize);
    Some((out, complete))
}

fn chunk(ctx: &mut Ctx, area: &Area, name: &[u8; 4], body: &[u8]) -> Result<(), String> {
    let label = String::from_utf8_lossy(name).into_owned();
    let place = area.at(&format!("{label} chunk"));
    match name {
        b"tEXt" | b"zTXt" | b"iTXt" => {
            // A bomb of a million packed zeros is cheap to store and dear to open.
            ctx.spend(4 + body.len() / 4096)?;
            match open_text(name, body) {
                Some((keyword, text, complete)) => {
                    let place = area.at(&format!("{label} chunk"));
                    words(ctx, &keyword, &text, &place);
                    if !complete {
                        ctx.find(
                            What::Other,
                            "a very long text, cut short here",
                            &keyword,
                            &place,
                        );
                    }
                }
                None => ctx.find(
                    What::Other,
                    "a text that is damaged",
                    &format!("{} bytes", body.len()),
                    &place,
                ),
            }
        }
        b"eXIf" => tiff::block(
            ctx,
            body.strip_prefix(b"Exif\0\0").unwrap_or(body),
            &area.at("EXIF"),
        ),
        b"tIME" if body.len() == 7 => {
            let year = u16::from_be_bytes([body[0], body[1]]);
            let value = format!(
                "{year}:{:02}:{:02} {:02}:{:02}:{:02}",
                body[2], body[3], body[4], body[5], body[6]
            );
            ctx.find(What::Time, "when it was last saved", &value, &place);
        }
        b"caBX" => sweep::credential(ctx, body, &area.at("C2PA")),
        b"iCCP" => {
            let keyword = until_nul(body);
            let packed = body.get(keyword.len() + 2..).unwrap_or_default();
            match inflate(packed) {
                Some((profile, true)) => icc::note(ctx, &profile, &area.at("PNG")),
                _ => ctx.find(What::Other, "a colour profile that is damaged", "", &place),
            }
            path_in(ctx, &String::from_utf8_lossy(keyword), &place);
        }
        _ if name[0].is_ascii_uppercase() => {
            return Err(format!(
                "a part this tool does not know ({label}) that decides how the picture looks"
            ));
        }
        // Apple's hint for decoding in parallel. Nothing else is in it.
        b"iDOT" | b"hIST" | b"oFFs" | b"gIFg" | b"sTER" if body.len() <= 512 => {}
        _ => ctx.find(
            What::Other,
            "a program's own data block",
            &format!("{label} ({} bytes)", body.len()),
            &place,
        ),
    }
    Ok(())
}

fn latin1(b: &[u8]) -> String {
    b.iter().map(|c| *c as char).collect()
}

/// Keyword, text, and whether the text is complete.
fn open_text(name: &[u8; 4], body: &[u8]) -> Option<(String, Vec<u8>, bool)> {
    let keyword = until_nul(body);
    let rest = body.get(keyword.len() + 1..)?;
    let keyword = latin1(keyword);
    let (raw, packed) = match name {
        b"tEXt" => (rest, false),
        b"zTXt" => (rest.get(1..)?, true),
        _ => {
            let packed = *rest.first()? != 0;
            let rest = rest.get(2..)?;
            let rest = rest.get(until_nul(rest).len() + 1..)?;
            (rest.get(until_nul(rest).len() + 1..)?, packed)
        }
    };
    if packed {
        let (text, complete) = inflate(raw)?;
        Some((keyword, text, complete))
    } else {
        Some((keyword, raw.to_vec(), true))
    }
}

fn words(ctx: &mut Ctx, keyword: &str, text: &[u8], place: &str) {
    let lower = keyword.to_ascii_lowercase();
    let shown = String::from_utf8(
        text.get(..4000.min(text.len()))
            .unwrap_or_default()
            .to_vec(),
    )
    .unwrap_or_else(|_| latin1(&text[..4000.min(text.len())]));
    if lower == "xml:com.adobe.xmp" {
        xmp::read(ctx, text, &place.replace("iTXt chunk", "XMP"));
        return;
    }
    if let Some(kind) = lower.strip_prefix("raw profile type ") {
        // ImageMagick writes whole metadata blocks as hexadecimal text.
        let block = unhex(text).unwrap_or_default();
        match kind.trim() {
            "exif" | "app1" if block.starts_with(b"http") => {
                xmp::read(ctx, &block[until_nul(&block).len()..], place);
            }
            "exif" | "app1" => tiff::block(
                ctx,
                block.strip_prefix(b"Exif\0\0").unwrap_or(&block),
                place,
            ),
            "iptc" => iptc::resources(ctx, &block, place),
            "xmp" => xmp::read(ctx, &block, place),
            "icc" | "icm" => icc::note(ctx, &block, place),
            _ => {}
        }
        ctx.find(
            What::Other,
            "a metadata block stored as text",
            keyword,
            place,
        );
        return;
    }
    path_in(ctx, &String::from_utf8_lossy(text), place);
    if GENERATOR_KEYWORDS.contains(&lower.as_str()) {
        ctx.find(
            What::AiMark,
            "the prompt and settings an AI picture tool wrote into it",
            &shown,
            place,
        );
        return;
    }
    let (what, says) = match lower.as_str() {
        "author" | "artist" | "creator" => {
            (What::Name, "the name of the person who made or owns it")
        }
        "copyright" | "source" | "credit" | "disclaimer" => {
            (What::Credit, "a credit or copyright line")
        }
        "software" => (What::Software, "the program that wrote it"),
        "creation time" | "create-date" | "modify-date" => (What::Time, "a date and time"),
        _ if lower.starts_with("date:") => (What::Time, "a date and time"),
        "title" | "description" | "comment" | "warning" => {
            (What::Description, "a title, caption or keywords")
        }
        _ if lower.contains("gps") => (What::Location, "where it was taken"),
        _ => {
            ctx.find(
                What::Description,
                "a text",
                &format!("{keyword}: {shown}"),
                place,
            );
            return;
        }
    };
    ctx.find(what, says, &shown, place);
}

/// The hexadecimal form: a name line, a length line, then the digits.
fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    let mut lines = text.splitn(4, |b| *b == b'\n');
    let (_, _, _, digits) = (lines.next()?, lines.next()?, lines.next()?, lines.next()?);
    let mut out = Vec::with_capacity(digits.len() / 2);
    let mut high = None;
    for b in digits {
        let v = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => continue,
        };
        match high.take() {
            None => high = Some(v),
            Some(h) => out.push(h << 4 | v),
        }
    }
    Some(out)
}
