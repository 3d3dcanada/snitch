//! Every sample file, all the way through: read, clean, read again. The samples are drawn by
//! `tests/samples/make.py`.

mod common;

use common::{CLEANABLE, TempDir, sample, skipping};
use snitch::clean::{Options, clean};
use snitch::look::{Role, Verdict, What, look};
use snitch::strip::prove;

fn holds(data: &[u8], word: &[u8]) -> bool {
    data.windows(word.len()).any(|w| w == word)
}

#[test]
fn every_sample_is_found_out_and_then_comes_out_clean() {
    for name in CLEANABLE {
        let source = sample(name);
        let before = look(&source);
        assert_eq!(before.verdict(), Verdict::Found, "{name}");
        assert!(before.unread.is_empty(), "{name}: {:?}", before.unread);

        let cleaned = clean(source, &Options::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let after = look(&cleaned);
        prove(&before, &after, &Options::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            matches!(after.verdict(), Verdict::Clean | Verdict::CleanWithNotes),
            "{name}: {after:?}"
        );
        for word in ["Sample", "SN-TEST", "48.85", "+48.8", "2026:07:14", "Paris"] {
            assert!(
                !holds(&cleaned, word.as_bytes()),
                "{name} still says {word}"
            );
        }

        let again = clean(cleaned.clone(), &Options::default()).expect(name);
        assert!(again == cleaned, "{name}: cleaning twice changed something");
    }
}

#[test]
fn the_place_is_found_wherever_it_hides() {
    // In all but one of these the first picture says nothing. The second one does.
    for name in [
        "photo.jpg",
        "stereo.mpo",
        "preview.jpg",
        "ultra-hdr.jpg",
        "motion.jpg",
        "picture.png",
        "cropped.png",
        "picture.webp",
        "scan.tif",
        "photo.heic",
        "picture.avif",
        "drawing.svg",
        "clip.mp4",
        "phone.mov",
    ] {
        let seen = look(&sample(name));
        let place = seen
            .findings
            .iter()
            .filter(|f| f.what == What::Location)
            .filter_map(|f| f.value.as_deref())
            .any(|v| v.contains("48.858") && v.contains("2.29"));
        assert!(place, "{name}: {:?}", seen.findings);
    }
}

#[test]
fn pictures_a_screen_uses_stay_and_the_others_go() {
    let roles = |name: &str, options: &Options| -> Vec<Role> {
        let cleaned = clean(sample(name), options).expect(name);
        look(&cleaned).pictures.iter().map(|p| p.role).collect()
    };
    let all = Options::default();
    let single = Options {
        single: true,
        ..Options::default()
    };
    assert_eq!(roles("ultra-hdr.jpg", &all), [Role::Main, Role::HdrLayer]);
    assert_eq!(roles("ultra-hdr.jpg", &single), [Role::Main]);
    assert_eq!(roles("stereo.mpo", &all), [Role::Main, Role::Another]);
    assert_eq!(roles("stereo.mpo", &single), [Role::Main]);
    assert_eq!(roles("preview.jpg", &all), [Role::Main]);
    assert_eq!(roles("photo.heic", &all), [Role::Main]);
    assert_eq!(roles("scan.tif", &single), [Role::Main]);
}

#[test]
fn a_pdf_is_read_and_never_called_clean() {
    let seen = look(&sample("letter.pdf"));
    assert!(seen.has(What::Name), "{:?}", seen.findings);
    assert!(!seen.unread.is_empty());
    assert!(clean(sample("letter.pdf"), &Options::default()).is_err());
}

#[test]
fn exiftool_agrees_that_nothing_is_left() {
    // A program that shares no code with this one gets the last word.
    if skipping("exiftool", "exiftool_agrees_that_nothing_is_left") {
        return;
    }
    let dir = TempDir::new("samples-exiftool");
    for name in CLEANABLE {
        std::fs::write(
            dir.path(name),
            clean(sample(name), &Options::default()).expect(name),
        )
        .unwrap();
    }
    let out = std::process::Command::new("exiftool")
        .args(["-j", "-a", "-G1", "-ee", "-u", "-r"])
        .arg(&dir.0)
        .output()
        .expect("run exiftool");
    let files: Vec<serde_json::Map<String, serde_json::Value>> =
        serde_json::from_slice(&out.stdout).expect("exiftool json");
    assert_eq!(files.len(), CLEANABLE.len());
    let private = [
        "gps",
        "serial",
        "make",
        "model",
        "artist",
        "creator",
        "author",
        "software",
        "toolkit",
        "comment",
        "location",
        ":city",
        "thumbnail",
        "previewimage",
        "date",
        "encoder",
        "warning",
        "error",
        "by-line",
    ];
    for file in files {
        let name = file["SourceFile"].as_str().unwrap_or_default().to_string();
        for (key, value) in file {
            // The disk, ExifTool itself, and what a standard colour profile says of itself.
            if ["System:", "ExifTool:", "ICC"]
                .iter()
                .any(|g| key.starts_with(g))
            {
                continue;
            }
            let lower = key.to_lowercase();
            let empty = value.as_str().is_some_and(|v| v.starts_with("0000:00:00"));
            assert!(
                empty || !private.iter().any(|p| lower.contains(p)),
                "{name}: {key} = {value}"
            );
        }
    }
}

#[test]
fn the_rotation_stays_and_needs_no_other_program() {
    // An empty PATH: no ExifTool, no c2patool. This is what a fresh Windows machine looks like.
    let dir = TempDir::new("rotation");
    // Orientation 6 as a TIFF tag: number 0x0112, a short, one of them, value 6.
    let big = [1, 0x12, 0, 3, 0, 0, 0, 1, 0, 6];
    let little = [0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0];
    for name in [
        "photo.jpg",
        "ultra-hdr.jpg",
        "picture.png",
        "picture.webp",
        "scan.tif",
    ] {
        let (from, to) = (dir.path(name), dir.path(&format!("clean-{name}")));
        std::fs::write(&from, sample(name)).unwrap();
        let run = |bin: &str, args: &[&std::path::Path]| {
            std::process::Command::new(bin)
                .args(args)
                .env("PATH", &dir.0)
                .env("HOME", &dir.0)
                .env("USERPROFILE", &dir.0)
                .env("NO_COLOR", "1")
                .output()
                .expect("run")
        };
        let out = run(
            env!("CARGO_BIN_EXE_no-comment"),
            &["-o".as_ref(), to.as_ref(), from.as_ref()],
        );
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let clean = std::fs::read(&to).unwrap();
        let kept = clean.windows(10).any(|w| w == big || w == little);
        assert!(kept, "{name} lost its rotation");

        let report = run(env!("CARGO_BIN_EXE_snitch"), &[from.as_ref()]);
        let text = String::from_utf8_lossy(&report.stdout);
        assert!(text.contains("48.85840, 2.29450"), "{name}: {text}");
    }
}

#[test]
fn colours_stay_unless_asked() {
    for name in ["photo.jpg", "picture.png", "picture.webp", "picture.avif"] {
        let profile = |options: &Options| {
            let out = clean(sample(name), options).expect(name);
            // In a PNG the profile is compressed, so there its chunk is looked for.
            holds(&out, b"acsp") || holds(&out, b"iCCP")
        };
        assert!(
            profile(&Options::default()),
            "{name} lost its colour profile"
        );
        let without = Options {
            drop_profile: true,
            ..Options::default()
        };
        assert!(!profile(&without), "{name} kept the colour profile");
    }
}

#[test]
fn the_index_of_a_cleaned_photo_points_at_its_pictures() {
    // Positions in an MPF index count from inside the index itself, which is easy to get wrong.
    for name in ["stereo.mpo", "ultra-hdr.jpg"] {
        let out = clean(sample(name), &Options::default()).expect(name);
        let at = out.windows(4).position(|w| w == b"MPF\0").expect(name) + 4;
        let number = |p: usize| u32::from_be_bytes(out[p..p + 4].try_into().unwrap()) as usize;
        let entries = at + number(at + 8 + 2 + 24 + 8);
        let (size, offset) = (number(entries + 16 + 4), number(entries + 16 + 8));
        assert_eq!(number(entries + 4) + size, out.len(), "{name}");
        assert_eq!(
            &out[at + offset..at + offset + 3],
            [0xFF, 0xD8, 0xFF],
            "{name}"
        );
    }
}

#[test]
fn files_that_exiftool_wrote_are_read_and_cleaned_too() {
    if skipping("exiftool", "files_that_exiftool_wrote") {
        return;
    }
    let dir = TempDir::new("after-exiftool");
    for name in [
        "photo.heic",
        "picture.avif",
        "picture.webp",
        "picture.png",
        "photo.jpg",
    ] {
        let (from, to) = (dir.path(name), dir.path(&format!("x-{name}")));
        std::fs::write(&from, sample(name)).unwrap();
        let out = std::process::Command::new("exiftool")
            .args([
                "-q",
                "-all=",
                "-tagsfromfile",
                "@",
                "-Orientation",
                "-icc_profile",
                "-o",
            ])
            .args([&to, &from])
            .output()
            .unwrap();
        assert!(
            to.exists(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // It is an ordinary file, so it can be judged, and cleaned if anything is left in it.
        let written = std::fs::read(&to).unwrap();
        let seen = look(&written);
        assert!(seen.unread.is_empty(), "{name}: {:?}", seen.unread);
        // It leaves the small copy in a HEIC file where it is. Nothing else may be reported.
        let mut rest = seen.findings.iter().filter(|f| f.what != What::Preview);
        assert!(rest.next().is_none(), "{name}: {:?}", seen.findings);
        let clean = clean(written, &Options::default()).expect(name);
        assert!(look(&clean).findings.is_empty(), "{name}");
    }
}

/// Bytes that belong to no block of the picture must never pass as picture data.
#[test]
fn words_between_the_picture_data_and_its_end_are_not_called_clean() {
    for name in ["photo.jpg", "ultra-hdr.jpg"] {
        let whole = clean(sample(name), &Options::default()).expect(name);
        let end = whole.windows(2).position(|w| w == [0xFF, 0xD9]).unwrap();
        let mut with = whole.clone();
        with.splice(end..end, b"written by Sample Person".iter().copied());
        assert!(!look(&with).unread.is_empty(), "{name}");
        assert!(
            clean(with.clone(), &Options::default()).is_err() || {
                let out = clean(with, &Options::default()).unwrap();
                prove(&look(&whole), &look(&out), &Options::default()).is_err()
            }
        );
        // Cut short, the same picture has data for fewer blocks than it says.
        let mut short = whole.clone();
        short.drain(end - 40..end);
        assert!(!look(&short).unread.is_empty(), "{name}");
    }
}

#[test]
fn words_in_the_picture_data_of_a_gif_are_not_called_clean() {
    let whole = clean(sample("moving.gif"), &Options::default()).unwrap();
    // The empty block that ends the last frame, and then the end of the file.
    let end = whole.len() - 2;
    assert_eq!(whole[end..], [0, 0x3B]);
    let words = b"written by Sample Person";
    let mut with = whole.clone();
    with.splice(end..end, [words.len() as u8].into_iter().chain(*words));
    assert_eq!(look(&with).verdict(), Verdict::NotChecked);
}

#[test]
fn a_doctype_cannot_hold_a_name() {
    let drawing = |top: &str| format!("{top}\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
    for top in [
        "<!DOCTYPE svg [ <!-- by Sample Person --> ]>",
        "<!DOCTYPE svg PUBLIC \"-//Sample Person//EN\" \"a.dtd\">",
        "<?xml version=\"1.0\" by=\"Sample Person\"?>",
    ] {
        let file = drawing(top).into_bytes();
        assert_eq!(look(&file).verdict(), Verdict::Found, "{top}");
        let out = clean(file, &Options::default()).expect(top);
        assert_eq!(look(&out).verdict(), Verdict::Clean, "{top}");
        assert!(!holds(&out, b"Sample Person"), "{top}");
    }
    // Not a declaration that XML knows, so nothing here is understood.
    let file = drawing("<!p- by Sample Person -->").into_bytes();
    assert_eq!(look(&file).verdict(), Verdict::NotChecked);
    assert!(clean(file, &Options::default()).is_err());
}
