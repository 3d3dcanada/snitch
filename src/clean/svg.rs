//! SVG: the text is copied piece by piece, without comments, notes and the private marks of the
//! program that drew it. Photos inside the drawing are cleaned like any other photo.

use std::ops::Range;

use super::{Options, clean_at};
use crate::bytes::{base64_decode, base64_encode};
use crate::xml::{Spaces, Token, doctype, plain_declaration, split_name, tokens};

/// What a browser draws.
const DRAWN: [&str; 5] = [
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1999/xlink",
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/1998/Math/MathML",
    "http://www.w3.org/2001/xml-events",
];

fn drawn(prefix: &str, uri: &str) -> bool {
    DRAWN.contains(&uri) || (prefix.is_empty() && uri.is_empty())
}

pub(super) fn clean(data: &[u8], options: &Options, depth: u8) -> Result<Vec<u8>, String> {
    let src = std::str::from_utf8(data).map_err(|_| "the drawing is not plain UTF-8 text")?;
    let src = src.trim_end_matches('\0');
    let mut out = String::with_capacity(src.len());
    let mut spaces = Spaces::default();
    let mut level = 0usize;
    // The level at which a part that goes was opened.
    let mut skipping: Option<usize> = None;
    for token in tokens(src) {
        match token? {
            Token::Open {
                whole,
                name,
                attrs,
                closed,
            } => {
                spaces.enter(src, level, &attrs);
                let (prefix, local) = split_name(&src[name.clone()]);
                let stays = drawn(prefix, spaces.uri(prefix)) && local != "metadata";
                if skipping.is_none() && !stays {
                    skipping = Some(level);
                }
                if skipping.is_none() {
                    out.push_str(&src[whole.start..name.end]);
                    for a in &attrs {
                        attribute(
                            src,
                            a.whole.clone(),
                            &a.name,
                            &a.value,
                            &spaces,
                            options,
                            depth,
                            &mut out,
                        )?;
                    }
                    out.push_str(if closed { "/>" } else { ">" });
                }
                if closed {
                    spaces.leave(level);
                    if skipping == Some(level) {
                        skipping = None;
                    }
                } else {
                    level += 1;
                }
            }
            Token::Close { whole, .. } => {
                level = level
                    .checked_sub(1)
                    .ok_or("the drawing has tags that do not match")?;
                spaces.leave(level);
                if skipping.is_none() {
                    out.push_str(&src[whole]);
                } else if skipping == Some(level) {
                    skipping = None;
                }
            }
            Token::Text(r) | Token::Cdata(r) if skipping.is_none() => {
                out.push_str(&photos(&src[r], options, depth)?);
            }
            Token::Doctype(r) => {
                let text = &src[r];
                spaces.define(text);
                let parts = doctype(text);
                if parts.other || !parts.idle {
                    out.push_str(text);
                } else {
                    out.push_str(&format!("<!DOCTYPE {}", parts.name));
                    if !parts.public.is_empty() {
                        out.push_str(&format!(" {}", parts.public));
                    }
                    if !parts.names.is_empty() {
                        out.push_str(&format!(" [\n{}\n]", parts.names.join("\n")));
                    }
                    out.push('>');
                }
            }
            Token::Pi(r)
                if plain_declaration(&src[r.clone()])
                    || src[r.clone()].starts_with("<?xml-stylesheet") =>
            {
                out.push_str(&src[r]);
            }
            _ => {}
        }
    }
    Ok(out.into_bytes())
}

#[allow(clippy::too_many_arguments)]
fn attribute(
    src: &str,
    whole: Range<usize>,
    name: &Range<usize>,
    value: &Range<usize>,
    spaces: &Spaces,
    options: &Options,
    depth: u8,
    out: &mut String,
) -> Result<(), String> {
    let full = &src[name.clone()];
    let text = &src[value.clone()];
    let (prefix, local) = split_name(full);
    if prefix == "xmlns" {
        // The declaration of a private language goes with the language.
        if !DRAWN.contains(&spaces.uri(local)) {
            return Ok(());
        }
    } else if full == "data-name"
        || !(matches!(prefix, "" | "xml") || drawn(prefix, spaces.uri(prefix)))
    {
        // `data-name` is where Illustrator writes the name of a layer.
        return Ok(());
    }
    out.push_str(&src[whole.start..value.start]);
    if matches!(local, "href" | "src") {
        // A picture on somebody's own disk. It opens nowhere else, and the path holds a name.
        let own = text.starts_with("file:")
            || text.starts_with("/Users/")
            || text.starts_with("/home/")
            || text.get(1..3).is_some_and(|c| c == ":\\" || c == ":/");
        if own {
            out.push_str(text.rsplit(['/', '\\']).next().unwrap_or_default());
            out.push_str(&src[value.end..whole.end]);
            return Ok(());
        }
    }
    out.push_str(&photos(text, options, depth)?);
    out.push_str(&src[value.end..whole.end]);
    Ok(())
}

/// Clean every photo that is written into a piece of text.
fn photos(text: &str, options: &Options, depth: u8) -> Result<String, String> {
    if !text.contains("data:image/") {
        return Ok(text.to_string());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(p) = rest.find("data:image/") {
        let comma = rest[p..]
            .find(',')
            .map(|c| p + c + 1)
            .ok_or("a photo in the drawing is damaged")?;
        let end = rest[comma..]
            .find(['"', '\'', ')', '<'])
            .map_or(rest.len(), |e| comma + e);
        out.push_str(&rest[..comma]);
        if !rest[..comma].ends_with(";base64,") {
            return Err("a photo in the drawing is written in a way SNITCH cannot read".into());
        }
        let raw = base64_decode(&rest.as_bytes()[comma..end])
            .ok_or("a photo in the drawing is damaged")?;
        let cleaned = clean_at(raw, options, depth + 1)
            .map_err(|e| format!("a photo in the drawing: {e}"))?;
        out.push_str(&base64_encode(&cleaned));
        rest = &rest[end..];
    }
    out.push_str(rest);
    Ok(out)
}
