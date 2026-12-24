//! A small XML tokenizer for XMP packets and SVG files.
//!
//! It keeps byte ranges, so an SVG can be cleaned by copying what stays and skipping what goes,
//! with no re-formatting. It never expands entities, never opens anything, and gives an error on
//! input that is not well formed instead of guessing.

use std::ops::Range;

#[derive(Debug, Clone)]
pub struct Attr {
    /// From the white space before the name to the closing quote, so dropping it leaves no gap.
    pub whole: Range<usize>,
    pub name: Range<usize>,
    /// Between the quotes, still escaped.
    pub value: Range<usize>,
}

#[derive(Debug, Clone)]
pub enum Token {
    Pi(Range<usize>),
    Comment(Range<usize>),
    Doctype(Range<usize>),
    Cdata(Range<usize>),
    Text(Range<usize>),
    Open {
        whole: Range<usize>,
        name: Range<usize>,
        attrs: Vec<Attr>,
        closed: bool,
    },
    Close {
        whole: Range<usize>,
        name: Range<usize>,
    },
}

pub struct Tokens<'a> {
    src: &'a str,
    at: usize,
    failed: bool,
}

pub fn tokens(src: &str) -> Tokens<'_> {
    Tokens {
        src,
        at: 0,
        failed: false,
    }
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.') || b >= 0x80
}

impl Tokens<'_> {
    fn until(&self, end: &str, from: usize) -> Result<usize, String> {
        self.src[from..]
            .find(end)
            .map(|p| from + p + end.len())
            .ok_or_else(|| format!("XML: no {end:?} after byte {from}"))
    }

    fn name_from(&self, from: usize) -> Range<usize> {
        let bytes = self.src.as_bytes();
        let mut end = from;
        while end < bytes.len() && is_name_byte(bytes[end]) {
            end += 1;
        }
        from..end
    }

    fn spaces_from(&self, mut at: usize) -> usize {
        let bytes = self.src.as_bytes();
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        at
    }

    fn step(&mut self) -> Result<Token, String> {
        let bytes = self.src.as_bytes();
        let start = self.at;
        let rest = &bytes[start..];
        if rest[0] != b'<' {
            let end = self.src[start..]
                .find('<')
                .map_or(self.src.len(), |p| start + p);
            self.at = end;
            return Ok(Token::Text(start..end));
        }
        if rest.starts_with(b"<!--") {
            self.at = self.until("-->", start + 4)?;
            return Ok(Token::Comment(start..self.at));
        }
        if rest.starts_with(b"<![CDATA[") {
            self.at = self.until("]]>", start + 9)?;
            return Ok(Token::Cdata(start..self.at));
        }
        if rest.starts_with(b"<?") {
            self.at = self.until("?>", start + 2)?;
            return Ok(Token::Pi(start..self.at));
        }
        if rest
            .get(..9)
            .is_some_and(|r| r.eq_ignore_ascii_case(b"<!DOCTYPE"))
        {
            // A DOCTYPE, with an internal subset in square brackets when there is one.
            let close = self.until(">", start + 2)?;
            let bracket = self.src[start..close].find('[');
            self.at = if bracket.is_some() {
                let after = self.until("]", start)?;
                self.until(">", after)?
            } else {
                close
            };
            return Ok(Token::Doctype(start..self.at));
        }
        if rest.starts_with(b"</") {
            let name = self.name_from(start + 2);
            let end = self.spaces_from(name.end);
            if name.is_empty() || bytes.get(end) != Some(&b'>') {
                return Err(format!("XML: bad closing tag at byte {start}"));
            }
            self.at = end + 1;
            return Ok(Token::Close {
                whole: start..self.at,
                name,
            });
        }
        self.open(start)
    }

    fn open(&mut self, start: usize) -> Result<Token, String> {
        let bytes = self.src.as_bytes();
        let bad = |at: usize| format!("XML: bad tag at byte {at}");
        let name = self.name_from(start + 1);
        if name.is_empty() {
            return Err(bad(start));
        }
        let mut attrs = Vec::new();
        let mut at = name.end;
        loop {
            let from = at;
            at = self.spaces_from(at);
            match bytes.get(at) {
                Some(b'>') => {
                    self.at = at + 1;
                    return Ok(Token::Open {
                        whole: start..self.at,
                        name,
                        attrs,
                        closed: false,
                    });
                }
                Some(b'/') if bytes.get(at + 1) == Some(&b'>') => {
                    self.at = at + 2;
                    return Ok(Token::Open {
                        whole: start..self.at,
                        name,
                        attrs,
                        closed: true,
                    });
                }
                _ => {}
            }
            let key = self.name_from(at);
            let eq = self.spaces_from(key.end);
            if key.is_empty() || bytes.get(eq) != Some(&b'=') {
                return Err(bad(at));
            }
            let open = self.spaces_from(eq + 1);
            let quote = match bytes.get(open) {
                Some(b'"') => "\"",
                Some(b'\'') => "'",
                _ => return Err(bad(at)),
            };
            let end = self.until(quote, open + 1)?;
            attrs.push(Attr {
                whole: from..end,
                name: key,
                value: open + 1..end - 1,
            });
            at = end;
        }
    }
}

impl Iterator for Tokens<'_> {
    type Item = Result<Token, String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.at >= self.src.len() {
            return None;
        }
        let step = self.step();
        self.failed = step.is_err();
        Some(step)
    }
}

/// The five named entities and the numeric ones. Anything else is left as it stands.
pub fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let known = match &rest[1..end] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            other => other
                .strip_prefix("#x")
                .map(|h| u32::from_str_radix(h, 16))
                .or_else(|| other.strip_prefix('#').map(str::parse))
                .and_then(Result::ok)
                .and_then(char::from_u32),
        };
        match known {
            Some(c) => out.push(c),
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Which prefix means which namespace, by nesting level.
#[derive(Default)]
pub struct Spaces {
    declared: Vec<(usize, String, String)>,
    /// Short names for addresses, which Illustrator defines at the top of the file.
    short: Vec<(String, String)>,
}

impl Spaces {
    /// Take the `<!ENTITY name "value">` lines out of a DOCTYPE. Only a namespace address that is
    /// one of these names as a whole is ever looked up, so nothing can expand without end.
    pub fn define(&mut self, doctype: &str) {
        for part in doctype.split("<!ENTITY").skip(1).take(200) {
            let mut words = part.splitn(3, ['"', '\'']);
            if let (Some(name), Some(value)) = (words.next(), words.next()) {
                self.short
                    .push((format!("&{};", name.trim()), value.to_string()));
            }
        }
    }

    pub fn enter(&mut self, src: &str, depth: usize, attrs: &[Attr]) {
        for a in attrs {
            let name = &src[a.name.clone()];
            let prefix = match name.strip_prefix("xmlns") {
                Some("") => "",
                Some(rest) if rest.starts_with(':') => &rest[1..],
                _ => continue,
            };
            let value = &src[a.value.clone()];
            let uri = match self.short.iter().find(|s| s.0 == value) {
                Some(s) => s.1.clone(),
                None => unescape(value),
            };
            self.declared.push((depth, prefix.to_string(), uri));
        }
    }

    pub fn leave(&mut self, depth: usize) {
        while self.declared.last().is_some_and(|d| d.0 >= depth) {
            self.declared.pop();
        }
    }

    pub fn uri(&self, prefix: &str) -> &str {
        self.declared
            .iter()
            .rev()
            .find(|d| d.1 == prefix)
            .map_or("", |d| d.2.as_str())
    }
}

pub fn split_name(name: &str) -> (&str, &str) {
    name.split_once(':').unwrap_or(("", name))
}

/// One value out of an XMP packet: an attribute, or the text of an element.
#[derive(Debug, Clone)]
pub struct Field {
    pub ns: String,
    pub name: String,
    pub value: String,
    /// The local names above it, outermost first.
    pub inside: Vec<String>,
}

pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const MAX_DEPTH: usize = 128;

/// Every value in an XMP packet, up to `limit`, and whether that was all of them.
pub fn fields(src: &str, limit: usize) -> Result<(Vec<Field>, bool), String> {
    let mut out: Vec<Field> = Vec::new();
    let mut spaces = Spaces::default();
    // (namespace, local name) of every open element.
    let mut open: Vec<(String, String)> = Vec::new();
    for token in tokens(src) {
        if out.len() >= limit {
            return Ok((out, false));
        }
        match token? {
            Token::Open {
                name,
                attrs,
                closed,
                ..
            } => {
                if open.len() >= MAX_DEPTH {
                    return Err("XML: nested too deeply".into());
                }
                spaces.enter(src, open.len(), &attrs);
                let (prefix, local) = split_name(&src[name]);
                open.push((spaces.uri(prefix).to_string(), local.to_string()));
                for a in &attrs {
                    let full = &src[a.name.clone()];
                    if full.starts_with("xmlns") || full.starts_with("xml:") {
                        continue;
                    }
                    let (prefix, local) = split_name(full);
                    out.push(Field {
                        ns: spaces.uri(prefix).to_string(),
                        name: local.to_string(),
                        value: unescape(&src[a.value.clone()]),
                        inside: open.iter().map(|o| o.1.clone()).collect(),
                    });
                }
                if closed {
                    open.pop();
                    spaces.leave(open.len());
                }
            }
            Token::Close { name, .. } => {
                let (_, local) = split_name(&src[name]);
                if open.pop().is_none_or(|o| o.1 != local) {
                    return Err("XML: tags do not match".into());
                }
                spaces.leave(open.len());
            }
            Token::Text(r) | Token::Cdata(r) => {
                let text = src[r]
                    .trim_start_matches("<![CDATA[")
                    .trim_end_matches("]]>")
                    .trim_matches(|c: char| c.is_whitespace() || c == '\0');
                if text.is_empty() {
                    continue;
                }
                let at = open.iter().rposition(|o| o.0 != RDF);
                let (ns, name) = at.map(|i| open[i].clone()).unwrap_or_default();
                out.push(Field {
                    ns,
                    name,
                    value: unescape(text),
                    inside: open.iter().map(|o| o.1.clone()).collect(),
                });
            }
            Token::Comment(r) => out.push(Field {
                ns: String::new(),
                name: "comment".into(),
                value: src[r].to_string(),
                inside: Vec::new(),
            }),
            Token::Pi(_) | Token::Doctype(_) => {}
        }
    }
    if !open.is_empty() {
        return Err("XML: a tag is never closed".into());
    }
    Ok((out, true))
}

/// Is this first line of an XML file only what every such file says?
pub fn plain_declaration(text: &str) -> bool {
    text.strip_prefix("<?xml")
        .and_then(|t| t.strip_suffix("?>"))
        .is_some_and(|t| {
            t.split_whitespace().all(|w| {
                let known = ["version=", "encoding=", "standalone="];
                w.len() <= 32 && known.iter().any(|k| w.starts_with(k))
            })
        })
}

/// A DOCTYPE, taken apart. It can hold comments and texts, and nobody thinks of looking there.
#[derive(Debug, Default, PartialEq)]
pub struct Doctype<'a> {
    pub name: &'a str,
    /// The address of the public rules, when it is one of the W3C.
    pub public: &'a str,
    /// Short names for the addresses of common formats, which the drawing uses further down.
    pub names: Vec<&'a str>,
    /// Something else that the drawing may need.
    pub other: bool,
    /// Something else that it does not need: comments, and rules of somebody's own.
    pub idle: bool,
}

pub fn doctype(text: &str) -> Doctype<'_> {
    const COMMON: [&str; 4] = [
        "http://www.w3.org/",
        "http://ns.adobe.com/",
        "http://purl.org/",
        "http://creativecommons.org/",
    ];
    let mut out = Doctype::default();
    let body = text.get(9..).unwrap_or_default().trim();
    let body = body.strip_suffix('>').unwrap_or(body).trim_end();
    let (head, inner) = match body.split_once('[') {
        Some((head, inner)) => (head, inner.strip_suffix(']').unwrap_or(inner)),
        None => (body, ""),
    };
    let head = head.trim();
    out.name = head.split_whitespace().next().unwrap_or_default();
    let public = head[out.name.len()..].trim();
    let quoted: Vec<&str> = public.split('"').collect();
    // PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd"
    let w3c = matches!(quoted[..], ["PUBLIC ", id, gap, address, ""]
        if id.starts_with("-//W3C//DTD ") && id.len() < 60 && gap.trim().is_empty()
            && address.starts_with("http://www.w3.org/") && address.len() < 90);
    if w3c {
        out.public = public;
    } else if !public.is_empty() {
        out.idle = true;
    }
    let mut rest = inner.trim_start();
    while !rest.is_empty() {
        let end = if rest.starts_with("<!--") {
            out.idle = true;
            rest.find("-->").map(|e| e + 3)
        } else {
            let end = rest.find('>').map(|e| e + 1);
            let part = &rest[..end.unwrap_or(rest.len())];
            let common = part
                .strip_prefix("<!ENTITY")
                .and_then(|p| p.split_once('"'))
                .and_then(|(_, p)| p.split_once('"'))
                .is_some_and(|(value, tail)| {
                    tail.trim() == ">"
                        && value.len() < 90
                        && COMMON.iter().any(|c| value.starts_with(c))
                });
            if common {
                out.names.push(part);
            } else {
                out.other = true;
            }
            end
        };
        rest = rest[end.unwrap_or(rest.len())..].trim_start();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_and_elements_both_become_fields() {
        let src = r#"<?xpacket begin=""?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
            xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description
            xmlns:dc="http://purl.org/dc/elements/1.1/" dc:format="image/jpeg">
            <dc:creator><rdf:Seq><rdf:li>A &amp; B</rdf:li></rdf:Seq></dc:creator>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (all, complete) = fields(src, 100).unwrap();
        assert!(complete);
        assert_eq!(all.len(), 2);
        assert_eq!(
            (all[0].name.as_str(), all[0].value.as_str()),
            ("format", "image/jpeg")
        );
        assert_eq!(
            (all[1].name.as_str(), all[1].value.as_str()),
            ("creator", "A & B")
        );
        assert_eq!(all[1].ns, "http://purl.org/dc/elements/1.1/");
    }

    #[test]
    fn broken_xml_is_an_error_and_never_a_guess() {
        for bad in [
            "<a",
            "<a b=c>",
            "<a></b>",
            "<a>",
            "<!-- never",
            "<!p- never -->",
            "<>",
            "</a",
        ] {
            assert!(fields(bad, 100).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_doctype_is_taken_apart() {
        let plain = "<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/a.dtd\">";
        let d = doctype(plain);
        assert_eq!((d.name, d.idle, d.other), ("svg", false, false));
        assert!(d.public.starts_with("PUBLIC"));
        let d = doctype(
            "<!DOCTYPE svg [ <!-- by me --> <!ENTITY ns \"http://www.w3.org/2000/svg\"> ]>",
        );
        assert_eq!((d.names.len(), d.idle, d.other), (1, true, false));
        assert!(doctype("<!DOCTYPE svg [ <!ENTITY me \"Sample Person\"> ]>").other);
        assert!(doctype("<!DOCTYPE svg PUBLIC \"-//Me//EN\" \"a\">").idle);
        assert!(plain_declaration(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>"
        ));
        assert!(!plain_declaration(
            "<?xml version=\"1.0\" by=\"Sample Person\"?>"
        ));
    }
}
