//! XMP packets: which of the hundreds of possible fields say something about a person.

use super::{Ctx, What, path_in, tidy};
use crate::xml::{self, Field};

const GAIN: &str = "http://ns.adobe.com/hdr-gain-map/1.0/";
const CONTAINER: &str = "http://ns.google.com/photos/1.0/container/";
const ITEM: &str = "http://ns.google.com/photos/1.0/container/item/";
const APPLE_GAIN: &str = "http://ns.apple.com/HDRGainMap/1.0/";
const APPLE_PIXELS: &str = "http://ns.apple.com/pixeldatainfo/1.0/";
const IPTC_EXT: &str = "http://iptc.org/std/Iptc4xmpExt/2008-02-29/";

/// The packet only a screen reads: how to use the HDR layer. Numbers and fixed words, nothing free.
pub(super) fn is_display(f: &Field) -> bool {
    let plain = f.value.len() <= 60
        && f.value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-./: ".contains(c));
    let numeric = !f.value.is_empty()
        && f.value
            .chars()
            .all(|c| c.is_ascii_digit() || "+-.eE ".contains(c));
    match f.ns.as_str() {
        GAIN => numeric || matches!(f.value.as_str(), "True" | "False"),
        APPLE_GAIN => numeric,
        APPLE_PIXELS => {
            numeric
                || (plain
                    && f.value
                        .starts_with("urn:com:apple:photo:2020:aux:hdrgainmap"))
        }
        ITEM => match f.name.as_str() {
            "Length" | "Padding" => numeric,
            "Mime" => f.value == "image/jpeg",
            "Semantic" => matches!(f.value.as_str(), "Primary" | "GainMap"),
            _ => false,
        },
        CONTAINER => f.value.is_empty(),
        xml::RDF => {
            matches!(f.name.as_str(), "parseType" | "about")
                && matches!(f.value.as_str(), "" | "Resource")
        }
        _ => false,
    }
}

/// "trainedAlgorithmicMedia" and its composite cousin: the words for "made with AI".
pub(super) fn is_ai_source(value: &str) -> bool {
    value.contains("rainedAlgorithmic") || value.ends_with("/algorithmicMedia")
}

fn text(data: &[u8]) -> Option<String> {
    // UTF-16 packets are allowed and rare. Drop the padding zeros and try again as ASCII.
    if data.iter().take(64).filter(|b| **b == 0).count() > 8 {
        let thin: Vec<u8> = data.iter().copied().filter(|b| *b != 0).collect();
        return String::from_utf8(thin).ok();
    }
    std::str::from_utf8(data).ok().map(str::to_string)
}

pub(super) fn read(ctx: &mut Ctx, data: &[u8], place: &str) {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    if data.iter().all(|b| b.is_ascii_whitespace() || *b == 0) {
        return;
    }
    let parsed = text(data).map(|t| xml::fields(t.trim_matches('\0'), 20_000));
    let Some(Ok((fields, complete))) = parsed else {
        ctx.find(
            What::Other,
            "a block of descriptive text that is damaged",
            &format!("{} bytes", data.len()),
            place,
        );
        // Damaged or not, the words in it can still be read by anyone.
        loose(ctx, data, place);
        return;
    };
    if ctx.spend(fields.len() / 16).is_err() || !complete {
        ctx.find(
            What::Other,
            "more descriptive fields than can be listed",
            "",
            place,
        );
    }
    let mut other = 0;
    let mut label = false;
    let (mut lat, mut lon) = (String::new(), String::new());
    for f in &fields {
        if f.value.is_empty() || is_display(f) {
            continue;
        }
        if f.ns == IPTC_EXT && f.name == "DigitalSourceType" && is_ai_source(&f.value) {
            label = true;
            continue;
        }
        path_in(ctx, &f.value, place);
        match f.name.as_str() {
            "GPSLatitude" | "GpsLatitude" | "Latitude" => lat = f.value.clone(),
            "GPSLongitude" | "GpsLongitude" | "GpsLongtitude" | "Longitude" => {
                lon = f.value.clone()
            }
            _ => match sort(f) {
                Some((what, says)) => ctx.find(what, says, &f.value, place),
                None => other += 1,
            },
        }
    }
    if !lat.is_empty() || !lon.is_empty() {
        ctx.find(
            What::Location,
            "where it was taken",
            &format!("{lat}, {lon}"),
            place,
        );
    }
    if other > 0 {
        ctx.find(
            What::Other,
            "other descriptive fields",
            &super::fields(other),
            place,
        );
    }
    if label {
        // A bare AI label and nothing else is a label somebody chose to leave on. It says nothing
        // about a person, so it is a note and never a reason to strip it.
        if ctx.findings.iter().any(|f| f.place == place) {
            ctx.find(
                What::AiMark,
                "a label that says it was made with AI",
                "",
                place,
            );
        } else {
            ctx.note(
                "ai-label",
                "the label that says this was made with AI is in the file",
            );
        }
    }
}

fn sort(f: &Field) -> Option<(What, &'static str)> {
    let above = |name: &str| f.inside.iter().any(|i| i == name);
    if above("History") || above("Versions") || above("DocumentAncestors") || above("Pantry") {
        return Some((What::EditHistory, "how it was edited, step by step"));
    }
    if above("Regions") || above("RegionInfo") || above("RegionList") {
        return matches!(
            f.name.as_str(),
            "Name" | "PersonDisplayName" | "PersonEmailDigest" | "PersonLiveIdCID"
        )
        .then_some((What::People, "the name of a person marked in the picture"));
    }
    let n = f.name.as_str();
    Some(match n {
        "PersonInImage" | "PersonInImageName" => {
            (What::People, "the name of a person in the picture")
        }
        "creator" | "Creator" | "Author" | "Artist" | "author" | "OwnerName"
        | "CameraOwnerName" | "Owner" | "CaptionWriter" | "AuthorsPosition" | "Photographer" => {
            (What::Name, "the name of the person who made or owns it")
        }
        "CiEmailWork" | "CiTelWork" | "CiUrlWork" | "CiAdrExtadr" | "CiAdrCity" | "CiAdrRegion"
        | "CiAdrPcode" | "CiAdrCtry" | "CreatorContactInfo" | "LicensorEmail"
        | "LicensorTelephone1" => (What::Contact, "contact details"),
        "City" | "State" | "Country" | "CountryCode" | "CountryName" | "Location"
        | "Sublocation" | "ProvinceState" | "WorldRegion" | "LocationName"
        | "GPSAreaInformation" => (What::Location, "the name of the place"),
        "rights" | "Rights" | "Copyright" | "CopyrightNotice" | "Credit" | "Source"
        | "UsageTerms" | "WebStatement" | "Marked" | "LicensorName" | "LicensorURL" => {
            (What::Credit, "a credit or copyright line")
        }
        "CreatorTool" | "Software" | "xmptk" | "Producer" | "ProcessingSoftware" => {
            (What::Software, "the program that wrote it")
        }
        "title"
        | "Title"
        | "description"
        | "Description"
        | "subject"
        | "Headline"
        | "Caption"
        | "UserComment"
        | "hierarchicalSubject"
        | "Keywords"
        | "Instructions"
        | "comment"
        | "Label" => (What::Description, "a title, caption or keywords"),
        "DocumentID" | "InstanceID" | "OriginalDocumentID" | "ImageUniqueID" | "documentID"
        | "instanceID" | "originalDocumentID" | "PreservedFileName" | "about"
        | "MediaGroupUUID" | "AssetIdentifier" => (
            What::Identifier,
            "an id that ties this file to its earlier versions",
        ),
        "Make" | "Model" | "Lens" | "LensModel" | "LensInfo" | "LensID" => {
            (What::Camera, "the camera or lens")
        }
        "Data" if f.ns.contains("google.com/photos") => (
            What::HiddenPicture,
            "another copy of the picture, stored as text",
        ),
        "Prompt"
        | "AIPromptInformation"
        | "AISystemUsed"
        | "AISystemVersionUsed"
        | "AIPromptWriterName" => (What::AiMark, "what was asked of an AI picture tool"),
        "DigitalSourceType" => (What::Other, "how the picture was made"),
        _ if n.contains("SerialNumber") => (What::SerialNumber, "a serial number"),
        _ if n.starts_with("GPS") || n.starts_with("Gps") || n.ends_with("Altitude") => {
            (What::Location, "more about where it was taken")
        }
        _ if n.contains("Date") || n.contains("Time") => (What::Time, "a date and time"),
        _ => return None,
    })
}

/// Pick the words that matter out of a packet that does not parse.
fn loose(ctx: &mut Ctx, data: &[u8], place: &str) {
    let text = String::from_utf8_lossy(data);
    for (marker, what, says) in [
        ("GPSL", What::Location, "where it was taken"),
        ("SerialNumber", What::SerialNumber, "a serial number"),
        (
            "creator",
            What::Name,
            "the name of the person who made or owns it",
        ),
    ] {
        if let Some(p) = text.find(marker) {
            let near: String = text[p..].chars().take(80).collect();
            ctx.find(what, says, &tidy(&near, 60), place);
        }
    }
    path_in(ctx, &text, place);
}
