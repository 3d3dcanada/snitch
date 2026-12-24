//! SVG drawings: text that programs fill with file paths, names and whole photos.

use sha2::{Digest, Sha256};

use super::{Area, Ctx, Role, What, file, path_in, tidy};
use crate::bytes::base64_decode;
use crate::xml::{self, Spaces, Token, doctype, plain_declaration, split_name};

/// The namespaces a browser draws. Everything else is a program talking to itself.
const DRAWN: [&str; 5] = [
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1999/xlink",
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/1998/Math/MathML",
    "http://www.w3.org/2001/xml-events",
];

fn is_drawn(prefix: &str, uri: &str) -> bool {
    DRAWN.contains(&uri) || (prefix.is_empty() && uri.is_empty())
}

pub(super) fn read(ctx: &mut Ctx, area: &mut Area) -> Result<(), String> {
    let data = area.data;
    let src = std::str::from_utf8(data).map_err(|_| "the drawing is not plain UTF-8 text")?;
    let src = src.trim_end_matches('\0');
    let place = area.at("SVG");
    let mut hash = Sha256::new();
    let mut spaces = Spaces::default();
    // (local name, is it drawn)
    let mut open: Vec<(String, bool)> = Vec::new();
    let mut foreign = 0;
    let mut root = false;
    for token in xml::tokens(src) {
        ctx.spend(usize::from(foreign > 0))?;
        match token? {
            Token::Open {
                name,
                attrs,
                closed,
                whole,
            } => {
                if open.len() > 500 {
                    return Err("the drawing is nested too deeply".into());
                }
                spaces.enter(src, open.len(), &attrs);
                let (prefix, local) = split_name(&src[name]);
                let outside = open.last().is_some_and(|o| !o.1);
                let drawn = !outside && is_drawn(prefix, spaces.uri(prefix)) && local != "metadata";
                root |= local == "svg";
                if !drawn && !outside {
                    let says = if local == "metadata" {
                        "a block of notes about the file"
                    } else {
                        "a program's own notes"
                    };
                    ctx.find(What::Other, says, &tidy(&src[whole], 80), &place);
                }
                if drawn {
                    hash.update(local.as_bytes());
                }
                for a in &attrs {
                    let full = &src[a.name.clone()];
                    let value = &src[a.value.clone()];
                    if full.starts_with("xmlns") {
                        continue;
                    }
                    let (prefix, local) = split_name(full);
                    let known =
                        matches!(prefix, "xml" | "") || is_drawn(prefix, spaces.uri(prefix));
                    value_of(ctx, area, local, value, &place);
                    if drawn && (!known || local == "data-name") {
                        foreign += 1;
                        ctx.find(
                            What::Software,
                            "notes from the drawing program",
                            &format!("{full} = {value}"),
                            &place,
                        );
                    } else if drawn
                        && !value.contains("data:")
                        && !value.contains("file:")
                        && super::home_path(value).is_none()
                    {
                        hash.update(local.as_bytes());
                        hash.update(value.as_bytes());
                    }
                }
                if closed {
                    spaces.leave(open.len());
                } else {
                    open.push((local.to_string(), drawn));
                }
            }
            Token::Close { name, .. } => {
                let (_, local) = split_name(&src[name]);
                if open.pop().is_none_or(|o| o.0 != local) {
                    return Err("the drawing has tags that do not match".into());
                }
                spaces.leave(open.len());
            }
            Token::Comment(r) => {
                let text = &src[r.start + 4..r.end - 3];
                path_in(ctx, text, &place);
                ctx.find(What::Description, "a comment", text, &place);
            }
            Token::Text(r) | Token::Cdata(r) => {
                let text = &src[r];
                if text.trim().is_empty() {
                    continue;
                }
                value_of(ctx, area, "", text, &place);
                match open.last() {
                    Some((name, true)) => {
                        if !text.contains("data:") {
                            hash.update(text.trim().as_bytes());
                        }
                        if matches!(name.as_str(), "title" | "desc") {
                            ctx.note(
                                "title",
                                &format!(
                                    "the drawing has a {name} that people can read: \"{}\"",
                                    tidy(text, 80)
                                ),
                            );
                        }
                        if name == "script" {
                            ctx.note(
                                "script",
                                "the drawing holds a script. SNITCH does not judge what it does",
                            );
                        }
                    }
                    Some((name, false)) => {
                        let what = match name.as_str() {
                            "creator" | "title" | "publisher" | "rights" | "li" | "Agent" => {
                                What::Name
                            }
                            "date" => What::Time,
                            _ => What::Description,
                        };
                        ctx.find(what, "words in the notes of the file", text, &place);
                    }
                    None => return Err("the drawing has text outside its tags".into()),
                }
            }
            Token::Doctype(r) => {
                let text = &src[r];
                spaces.define(text);
                let parts = doctype(text);
                if parts.idle || parts.other {
                    ctx.find(
                        What::Other,
                        "definitions of its own at the start",
                        &tidy(text, 80),
                        &place,
                    );
                }
            }
            Token::Pi(r) => {
                let text = &src[r];
                if !plain_declaration(text) && !text.starts_with("<?xml-stylesheet") {
                    ctx.find(
                        What::Software,
                        "notes from the drawing program",
                        text,
                        &place,
                    );
                }
            }
        }
    }
    if !open.is_empty() || !root {
        return Err("the drawing is damaged or cut short".into());
    }
    area.known(0, src.len());
    ctx.pictures.insert(
        0,
        super::Picture {
            role: Role::Main,
            digest: hash.finalize().into(),
        },
    );
    Ok(())
}

/// Attribute values and text: photos hidden in them, folders, and things loaded from the web.
fn value_of(ctx: &mut Ctx, area: &Area, name: &str, value: &str, place: &str) {
    path_in(ctx, &xml::unescape(value).replace("%20", " "), place);
    for (at, _) in value.match_indices("data:") {
        let rest = &value[at..];
        let Some(comma) = rest.find(',').filter(|c| *c < 200) else {
            continue;
        };
        if !rest[..comma].contains("image/") {
            continue;
        }
        let end = rest
            .find(['"', '\'', ')', '<'])
            .unwrap_or(rest.len())
            .max(comma + 1);
        let picture = "picture inside the drawing";
        match rest[..comma]
            .ends_with(";base64")
            .then(|| base64_decode(&rest.as_bytes()[comma + 1..end]))
        {
            Some(Some(bytes)) => {
                let first = ctx.pictures.len();
                file(
                    ctx,
                    &bytes,
                    area.base,
                    &area.at(&format!("{picture}, ")),
                    area.depth + 1,
                );
                for p in ctx.pictures[first..]
                    .iter_mut()
                    .filter(|p| p.role == Role::Main)
                {
                    p.role = Role::Embedded;
                }
            }
            _ => ctx.unread(
                area.base,
                area.base + area.data.len(),
                "a picture inside the drawing that cannot be read",
            ),
        }
    }
    if matches!(name, "href" | "src") && (value.starts_with("http:") || value.starts_with("https:"))
    {
        ctx.note(
            "web-link",
            &format!("the drawing links to the web: {}", tidy(value, 80)),
        );
    }
}
