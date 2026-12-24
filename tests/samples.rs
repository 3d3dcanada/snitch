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
