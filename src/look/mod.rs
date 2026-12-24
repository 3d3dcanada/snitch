//! The second opinion: read a whole file and say what it gives away.
//!
//! THIS CODE SHARES NO PARSER WITH `clean`. The cleaner rewrites a file; this module then reads the
//! finished file from disk, from the first byte to the last, and that reading decides the answer.
//! If both used the same walker, one mistake would hide the same bytes from both.
//!
//! Every byte has to be accounted for. A reader *claims* the ranges it understood: picture data,
//! structure, or a metadata block it took apart. What nobody claimed and is not plain zeros goes on
//! the `unread` list, and a file with anything on that list is never called clean.
//!
//! On top of that a sweep looks for the signatures of metadata in every byte that was not read as
//! metadata, picture data included, so a block in a place nobody expected still turns up.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::kind::{Kind, Sniffed, sniff};

mod bmff;
mod gif;
mod heif;
pub mod icc;
mod iptc;
mod jpeg;
mod pdf;
mod png;
mod scan;
mod stream;
mod svg;
mod sweep;
mod tiff;
mod webp;
mod xmp;

/// What sort of thing was given away. The names are part of the JSON and of `--allow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum What {
    Location,
    Name,
    People,
    Contact,
    SerialNumber,
    Time,
    FilePath,
    Preview,
    HiddenPicture,
    Video,
    HiddenData,
    Identifier,
    Camera,
    Software,
    Description,
    Credit,
    EditHistory,
    AiMark,
    Credential,
    MakerNotes,
    ColourProfile,
    Other,
}

impl What {
    pub const ALL: [What; 22] = [
        What::Location,
        What::Name,
        What::People,
        What::Contact,
        What::SerialNumber,
        What::Time,
        What::FilePath,
        What::Preview,
        What::HiddenPicture,
        What::Video,
        What::HiddenData,
        What::Identifier,
        What::Camera,
        What::Software,
        What::Description,
        What::Credit,
        What::EditHistory,
        What::AiMark,
        What::Credential,
        What::MakerNotes,
        What::ColourProfile,
        What::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            What::Location => "location",
            What::Name => "name",
            What::People => "people",
            What::Contact => "contact",
            What::SerialNumber => "serial-number",
            What::Time => "time",
            What::FilePath => "file-path",
            What::Preview => "preview",
            What::HiddenPicture => "hidden-picture",
            What::Video => "video",
            What::HiddenData => "hidden-data",
            What::Identifier => "identifier",
            What::Camera => "camera",
            What::Software => "software",
            What::Description => "description",
            What::Credit => "credit",
            What::EditHistory => "edit-history",
            What::AiMark => "ai-mark",
            What::Credential => "credential",
            What::MakerNotes => "maker-notes",
            What::ColourProfile => "colour-profile",
            What::Other => "other",
        }
    }

    /// In two words, for a list.
    pub fn label(self) -> &'static str {
        match self {
            What::Location => "place",
            What::People => "people in it",
            What::Contact => "contact details",
            What::SerialNumber => "serial number",
            What::FilePath => "folder path",
            What::HiddenPicture => "hidden picture",
            What::HiddenData => "hidden data",
            What::EditHistory => "edit history",
            What::AiMark => "AI mark",
            What::Credential => "content credential",
            What::MakerNotes => "maker notes",
            What::ColourProfile => "colour profile notes",
            What::Other => "other fields",
            other => other.key(),
        }
    }

    pub fn from_key(key: &str) -> Option<What> {
        What::ALL.into_iter().find(|w| w.key() == key)
    }
}

/// One thing the file tells people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub what: What,
    /// A sentence part a person understands: "the serial number of the camera".
    pub says: String,
    pub value: Option<String>,
    /// Where in the file: "EXIF", "second picture, EXIF".
    pub place: String,
}

impl Finding {
    /// Does it point at a spot on the map? A city in a caption does not.
    pub fn is_position(&self) -> bool {
        self.what == What::Location && !self.says.contains("the name of the place")
    }
}

/// Something that is in the file on purpose, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    pub what: String,
    pub says: String,
}

/// Bytes nobody could account for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unread {
    pub start: usize,
    pub end: usize,
    pub why: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Main,
    /// The extra brightness layer an HDR screen uses.
    HdrLayer,
    /// Transparency, stored as a picture of its own.
    Alpha,
    /// The other eye of a 3D picture, or a page or frame beside the first.
    Another,
    /// A small copy, a cut-out mask, a depth map: nothing a viewer shows.
    Extra,
    /// A picture placed inside an SVG drawing.
    Embedded,
}

/// One picture and the SHA-256 of its compressed data. Two files with the same digests decode to
/// the same pixels, whatever the decoder, bit depth or number of frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub role: Role,
    pub digest: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Clean,
    CleanWithNotes,
    /// It gives something away.
    Found,
    /// Nothing was found, but not every byte could be read, so there is no promise.
    NotChecked,
}

#[derive(Debug, Clone, Serialize)]
pub struct Look {
    pub kind: Option<Kind>,
    pub bytes: u64,
    #[serde(skip)]
    pub pictures: Vec<Picture>,
    pub findings: Vec<Finding>,
    pub notes: Vec<Note>,
    pub unread: Vec<Unread>,
}

impl Look {
    /// For a file that was not read at all.
    pub fn unreadable(bytes: u64, why: &str) -> Look {
        Look {
            kind: None,
            bytes,
            pictures: Vec::new(),
            findings: Vec::new(),
            notes: Vec::new(),
            unread: vec![Unread {
                start: 0,
                end: bytes as usize,
                why: tidy(why, 200),
            }],
        }
    }

    pub fn verdict(&self) -> Verdict {
        if !self.findings.is_empty() {
            Verdict::Found
        } else if !self.unread.is_empty() {
            Verdict::NotChecked
        } else if !self.notes.is_empty() {
            Verdict::CleanWithNotes
        } else {
            Verdict::Clean
        }
    }

    pub fn has(&self, what: What) -> bool {
        self.findings.iter().any(|f| f.what == what)
    }
}

/// How a claimed range was understood.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// Structure or compressed picture data. The sweep still reads it.
    Known,
    /// A metadata block that a reader took apart, or a nested file with its own full reading.
    Read,
}

/// No real photo comes near these. They bound the work a hostile file can cause.
const MAX_FINDINGS: usize = 300;
const MAX_NESTING: u8 = 4;
const START_BUDGET: usize = 20_000;

struct Ctx {
    findings: Vec<Finding>,
    notes: Vec<Note>,
    unread: Vec<Unread>,
    pictures: Vec<Picture>,
    /// True while the net is out. What a reader already reported is then not reported again.
    sweeping: bool,
    /// Falls with every block, tag table and text chunk. At zero the rest is reported as unread.
    budget: usize,
    /// How many blocks of JPEG pictures may still be followed.
    blocks: usize,
}

impl Ctx {
    fn new() -> Ctx {
        Ctx {
            findings: Vec::new(),
            notes: Vec::new(),
            unread: Vec::new(),
            pictures: Vec::new(),
            sweeping: false,
            budget: START_BUDGET,
            blocks: 500_000_000,
        }
    }

    fn find(&mut self, what: What, says: &str, value: &str, place: &str) {
        let value = tidy(value, 160);
        let finding = Finding {
            what,
            says: tidy(says, 200),
            value: (!value.is_empty()).then_some(value),
            place: place.to_string(),
        };
        let known = |f: &Finding| {
            *f == finding || (self.sweeping && f.what == finding.what && f.value == finding.value)
        };
        if self.findings.len() < MAX_FINDINGS && !self.findings.iter().any(known) {
            self.findings.push(finding);
        }
    }

    fn note(&mut self, what: &str, says: &str) {
        let note = Note {
            what: what.to_string(),
            says: tidy(says, 240),
        };
        if self.notes.len() < MAX_FINDINGS && !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    fn unread(&mut self, start: usize, end: usize, why: &str) {
        if self.unread.len() < 100 {
            self.unread.push(Unread {
                start,
                end,
                why: tidy(why, 200),
            });
        }
    }

    fn picture(&mut self, role: Role, digest: [u8; 32]) {
        if self.pictures.len() < 100_000 {
            self.pictures.push(Picture { role, digest });
        }
    }

    /// Take `n` steps of work, or say that the file asked for too much.
    fn spend(&mut self, n: usize) -> Result<(), String> {
        if self.budget < n {
            self.budget = 0;
            return Err("this file has too many parts to read them all".into());
        }
        self.budget -= n;
        Ok(())
    }
}

/// One file, or one file inside another.
struct Area<'a> {
    data: &'a [u8],
    /// Where it starts in the outermost file.
    base: usize,
    /// "", or "second picture, " and the like.
    place: String,
    depth: u8,
    claims: Vec<(usize, usize, Claim)>,
    /// Where the pictures start that a reader went through, so the sweep does not count them twice.
    starts: BTreeSet<usize>,
}

impl<'a> Area<'a> {
    fn new(data: &'a [u8], base: usize, place: &str, depth: u8) -> Area<'a> {
        Area {
            data,
            base,
            place: place.to_string(),
            depth,
            claims: Vec::new(),
            starts: BTreeSet::new(),
        }
    }

    fn known(&mut self, start: usize, end: usize) {
        self.claim(start, end, Claim::Known);
    }

    fn read(&mut self, start: usize, end: usize) {
        self.claim(start, end, Claim::Read);
    }

    fn claim(&mut self, start: usize, end: usize, how: Claim) {
        let end = end.min(self.data.len());
        if start >= end {
            return;
        }
        if let Some(last) = self.claims.last_mut() {
            if last.2 == how && last.1 == start {
                last.1 = end;
                return;
            }
        }
        self.claims.push((start, end, how));
    }

    fn at(&self, name: &str) -> String {
        format!("{}{name}", self.place)
    }

    /// The ranges nobody claimed.
    fn gaps(&mut self) -> Vec<(usize, usize)> {
        self.claims.sort_unstable_by_key(|c| (c.0, c.1));
        let mut gaps = Vec::new();
        let mut at = 0;
        for &(start, end, _) in &self.claims {
            if start > at {
                gaps.push((at, start));
            }
            at = at.max(end);
        }
        if at < self.data.len() {
            gaps.push((at, self.data.len()));
        }
        gaps
    }
}

/// Read a file held in memory, all of it.
pub fn look(data: &[u8]) -> Look {
    let mut ctx = Ctx::new();
    let kind = match sniff(data) {
        Sniffed::Known(kind) => Some(kind),
        _ => None,
    };
    file(&mut ctx, data, 0, "", 0);
    ctx.findings.sort_by_key(|f| f.what);
    Look {
        kind,
        bytes: data.len() as u64,
        pictures: ctx.pictures,
        findings: ctx.findings,
        notes: ctx.notes,
        unread: ctx.unread,
    }
}

fn file(ctx: &mut Ctx, data: &[u8], base: usize, place: &str, depth: u8) {
    if depth > MAX_NESTING {
        ctx.unread(
            base,
            base + data.len(),
            "files inside files, too deep to follow",
        );
        return;
    }
    let mut area = Area::new(data, base, place, depth);
    let kind = match sniff(data) {
        Sniffed::Known(kind) => kind,
        Sniffed::NotHandled(name) => {
            ctx.unread(
                base,
                base + data.len(),
                &format!("this is {name}, which SNITCH cannot read"),
            );
            sweep::sweep(ctx, &mut area);
            return;
        }
        Sniffed::Unknown => {
            ctx.unread(base, base + data.len(), "not a picture format SNITCH knows");
            sweep::sweep(ctx, &mut area);
            return;
        }
    };
    let result = match kind {
        Kind::Jpeg => jpeg::read(ctx, &mut area),
        Kind::Png => png::read(ctx, &mut area),
        Kind::Webp => webp::read(ctx, &mut area),
        Kind::Gif => gif::read(ctx, &mut area),
        Kind::Tiff => tiff::read_file(ctx, &mut area),
        Kind::Heic | Kind::Avif | Kind::Video => bmff::read(ctx, &mut area, kind),
        Kind::Svg => svg::read(ctx, &mut area),
        Kind::Pdf => pdf::read(ctx, &mut area),
    };
    if let Err(why) = result {
        ctx.unread(base, base + data.len(), &why);
    }
    let gaps = area.gaps();
    let mut loose = 0;
    let mut span: Option<(usize, usize)> = None;
    for (start, end) in gaps {
        if !crate::bytes::all_zero(&data[start..end]) {
            loose += end - start;
            span = Some((span.map_or(start, |s| s.0), end));
        }
    }
    if let Some((start, end)) = span {
        ctx.unread(
            base + start,
            base + end,
            &format!("{loose} bytes that no part of the file accounts for"),
        );
    }
    sweep::sweep(ctx, &mut area);
}

/// Make a value out of a file safe to print: no control characters, no escape sequences, no
/// invisible or direction-changing marks, and not longer than a line or two.
pub fn tidy(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut space = false;
    let mut count = 0;
    for c in text.chars() {
        let hidden = matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}');
        if c.is_control() || c.is_whitespace() || hidden {
            space = !out.is_empty();
            continue;
        }
        if count >= limit {
            out.push('\u{2026}');
            break;
        }
        if space {
            out.push(' ');
            space = false;
            count += 1;
        }
        out.push(c);
        count += 1;
    }
    out
}

/// A folder path in a piece of text, if there is one: the usual way a computer's user name leaks.
fn home_path(text: &str) -> Option<&str> {
    for marker in [
        "/Users/",
        "/home/",
        ":\\Users\\",
        ":/Users/",
        ":\\Documents and Settings\\",
    ] {
        for (p, _) in text.match_indices(marker) {
            let before = text[..p].chars().next_back();
            let start = if marker.starts_with(':') {
                // The drive letter belongs to the path.
                match before {
                    Some(c) if c.is_ascii_alphabetic() => p - 1,
                    _ => continue,
                }
            } else {
                // "https://example.com/home/" is a web address and not a folder.
                if before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')) {
                    continue;
                }
                p
            };
            let tail = &text[start..];
            let end = tail
                .char_indices()
                .find(|(_, c)| c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '|' | '&'))
                .map_or(tail.len(), |(i, _)| i);
            if end > marker.len() + 1 {
                return Some(&tail[..end]);
            }
        }
    }
    None
}

/// Report a folder path when a value holds one.
fn path_in(ctx: &mut Ctx, text: &str, place: &str) {
    if let Some(path) = home_path(text) {
        ctx.find(
            What::FilePath,
            "a folder on somebody's computer, with the user name in it",
            path,
            place,
        );
    }
}

fn fields(n: usize) -> String {
    format!("{n} field{}", if n == 1 { "" } else { "s" })
}

fn ordinal(n: usize) -> String {
    match n {
        2 => "second picture".into(),
        3 => "third picture".into(),
        n => format!("picture {n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_cannot_reach_the_terminal_with_an_escape_in_it() {
        assert_eq!(tidy("a\x1b[31mb\nc\u{202E}d", 50), "a [31mb c d");
        assert_eq!(tidy("abcdef", 3), "abc\u{2026}");
    }

    #[test]
    fn every_kind_has_a_key_that_comes_back() {
        for w in What::ALL {
            assert_eq!(What::from_key(w.key()), Some(w));
            assert_eq!(serde_json::to_value(w).unwrap(), w.key());
        }
    }

    #[test]
    fn a_home_folder_is_noticed() {
        assert_eq!(
            home_path("file:///home/sample/a.png\""),
            Some("/home/sample/a.png")
        );
        assert_eq!(
            home_path("C:\\Users\\Sample\\a.psd"),
            Some("C:\\Users\\Sample\\a.psd")
        );
        assert_eq!(home_path("homework"), None);
        assert_eq!(home_path("https://example.com/home/page"), None);
    }
}
