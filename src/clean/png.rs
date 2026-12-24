//! PNG: keep the chunks that draw the picture, leave the rest, stop at the end marker.

use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use std::io::{Read, Write};

use super::display::{self, Display};
use super::{Options, icc};
use crate::bytes::{be32, slice};
use crate::png::{SIGNATURE, chunk, crc32};

/// Chunks beside the critical ones that change how the picture looks.
const DISPLAY: [&[u8; 4]; 15] = [
    b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"cICP", b"mDCV", b"mDCv", b"cLLI", b"cLLi", b"sBIT",
    b"pHYs", b"bKGD", b"acTL", b"fcTL", b"fdAT",
];

struct Chunk<'a> {
    name: &'a [u8; 4],
    body: &'a [u8],
    whole: &'a [u8],
}

fn chunks(data: &[u8]) -> Result<Vec<Chunk<'_>>, String> {
    if !data.starts_with(&SIGNATURE) {
        return Err("not a PNG".into());
    }
    let mut out: Vec<Chunk> = Vec::new();
    let mut at = SIGNATURE.len();
    loop {
        let len = be32(data, at).ok_or("PNG is missing a required terminal chunk")? as usize;
        let total = len
            .checked_add(12)
            .ok_or("PNG chunk length is not a length")?;
        let whole = slice(data, at, total).ok_or("truncated PNG chunk payload")?;
        let name: &[u8; 4] = whole[4..8].try_into().map_err(|_| "truncated PNG chunk")?;
        if be32(whole, total - 4) != Some(crc32(&whole[4..total - 4])) {
            return Err(format!(
                "bad PNG CRC in {} chunk",
                String::from_utf8_lossy(name)
            ));
        }
        if out.is_empty() != (name == b"IHDR") {
            return Err("PNG does not start with one IHDR".into());
        }
        out.push(Chunk {
            name,
            body: &whole[8..total - 4],
            whole,
        });
        at += total;
        if name == b"IEND" {
            // Whatever stands behind this is not part of the picture.
            return Ok(out);
        }
    }
}

/// How many bytes of the joined picture data belong to the picture.
fn picture_length(chunks: &[Chunk]) -> Result<usize, String> {
    let mut inflate = Decompress::new(true);
    let mut sink = vec![0u8; 64 << 10];
    for c in chunks.iter().filter(|c| c.name == b"IDAT") {
        let mut body = c.body;
        while !body.is_empty() {
            let before = inflate.total_in();
            let state = inflate
                .decompress(body, &mut sink, FlushDecompress::None)
                .map_err(|_| "the picture data of the PNG is damaged")?;
            let used = (inflate.total_in() - before) as usize;
            body = &body[used..];
            if state == Status::StreamEnd {
                return usize::try_from(inflate.total_in()).map_err(|e| e.to_string());
            }
            if used == 0 && state == Status::BufError {
                return Err("the picture data of the PNG is damaged".into());
            }
        }
    }
    // All of it was needed. The end may still be waiting inside the decoder.
    Ok(chunks
        .iter()
        .filter(|c| c.name == b"IDAT")
        .map(|c| c.body.len())
        .sum())
}

/// The colour profile, unpacked, when there is one that can be read.
fn profile(body: &[u8]) -> Option<Vec<u8>> {
    let name = crate::bytes::until_nul(body).len();
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(body.get(name + 2..)?)
        .take(16 << 20)
        .read_to_end(&mut out)
        .ok()?;
    Some(out).filter(|p| icc::usable(p))
}

fn pack(profile: &[u8]) -> Result<Vec<u8>, String> {
    let mut body = b"ICC Profile\0\0".to_vec();
    let mut packer = ZlibEncoder::new(Vec::new(), Compression::best());
    packer.write_all(profile).map_err(|e| e.to_string())?;
    body.extend(packer.finish().map_err(|e| e.to_string())?);
    Ok(chunk(b"iCCP", &body))
}

pub(super) fn clean(data: &[u8], options: &Options) -> Result<Vec<u8>, String> {
    let chunks = chunks(data)?;
    let mut left = picture_length(&chunks)?;
    let has_profile = chunks
        .iter()
        .any(|c| c.name == b"iCCP" || c.name == b"cICP" || c.name == b"sRGB");
    let rotation = chunks.iter().find(|c| c.name == b"eXIf").map(|c| {
        let mut d = Display::from_exif(c.body.strip_prefix(b"Exif\0\0").unwrap_or(c.body));
        d.adobe_rgb &= !has_profile;
        d
    });
    let label = options
        .keep_ai_label
        .then(|| {
            chunks
                .iter()
                .filter(|c| c.name == b"iTXt" || c.name == b"caBX")
                .find_map(|c| display::ai_label(c.body))
        })
        .flatten();

    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(&SIGNATURE);
    let mut started = false;
    for c in &chunks {
        if c.name == b"IDAT" && !started {
            started = true;
            if let Some(block) = rotation.and_then(Display::block) {
                out.extend(chunk(b"eXIf", &block));
            }
            if let Some(packet) = display::main_packet(None, label) {
                out.extend(chunk(
                    b"iTXt",
                    &[&b"XML:com.adobe.xmp\0\0\0\0\0"[..], &packet].concat(),
                ));
            }
        }
        match c.name {
            b"IDAT" => {
                let keep = c.body.len().min(left);
                left -= keep;
                if keep == c.body.len() {
                    out.extend_from_slice(c.whole);
                } else if keep > 0 {
                    out.extend(chunk(b"IDAT", &c.body[..keep]));
                }
            }
            b"IEND" => out.extend(chunk(b"IEND", b"")),
            b"IHDR" | b"PLTE" => out.extend_from_slice(c.whole),
            b"iCCP" if !options.drop_profile => {
                // A profile that cannot be read is no use to a screen either.
                if let Some(p) = profile(c.body) {
                    match icc::clean(&p) {
                        Some(new) => out.extend(pack(&new)?),
                        None if crate::bytes::until_nul(c.body) == b"ICC Profile" => {
                            out.extend_from_slice(c.whole)
                        }
                        // The name in front is free text. Programs write "ICC Profile"; people
                        // and calibration tools write other things.
                        None => out.extend(pack(&p)?),
                    }
                }
            }
            name if DISPLAY.contains(&name) => out.extend_from_slice(c.whole),
            name if name[0].is_ascii_uppercase() => {
                return Err(format!(
                    "a part SNITCH does not know ({}) that decides how the picture looks",
                    String::from_utf8_lossy(name)
                ));
            }
            _ => {}
        }
    }
    Ok(out)
}
