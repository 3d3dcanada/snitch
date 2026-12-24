//! `no-comment` over whole folders, and as a check that writes nothing.

mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::{TempDir, sample};
use serde_json::Value;
use snitch::look::{Verdict, look};

fn no_comment(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_no-comment"))
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .expect("run no-comment")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(out)))
}

fn put(path: &Path, name: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, sample(name)).unwrap();
}

/// Two pictures, one of them in a folder below, a text file, and a picture with the wrong name.
fn holiday(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    put(&dir.path("holiday/one.jpg"), "photo.jpg");
    put(&dir.path("holiday/below/two.heic"), "photo.heic");
    put(&dir.path("holiday/below/three.txt"), "stereo.mpo");
    std::fs::write(dir.path("holiday/notes.txt"), "no picture").unwrap();
    dir
}

fn verdict(path: &Path) -> Verdict {
    look(&std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).verdict()
}

#[test]
fn a_folder_gives_a_clean_folder_and_keeps_the_original() {
    let dir = holiday("folder");
    let from = dir.path("holiday");
    let out = no_comment(&[from.to_str().unwrap()]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        text(&out).contains("3 files: 3 cleaned. 1 other file left alone."),
        "{}",
        text(&out)
    );
    assert_eq!(verdict(&dir.path("holiday-clean/one.jpg")), Verdict::Clean);
    assert_eq!(
        verdict(&dir.path("holiday-clean/below/two.heic")),
        Verdict::Clean
    );
    assert_eq!(
        verdict(&dir.path("holiday-clean/below/three.txt")),
        Verdict::CleanWithNotes
    );
    assert!(!dir.path("holiday-clean/notes.txt").exists());
    assert_eq!(
        std::fs::read(from.join("one.jpg")).unwrap(),
        sample("photo.jpg")
    );

    // The same again changes nothing without --force, and says so.
    let again = no_comment(&[from.to_str().unwrap()]);
    assert_eq!(again.status.code(), Some(1));
    assert!(text(&again).contains("pass --force"), "{}", text(&again));
    let forced = no_comment(&["--force", from.to_str().unwrap()]);
    assert_eq!(forced.status.code(), Some(0), "{}", text(&forced));
}

#[test]
fn a_check_only_reads_and_its_exit_code_is_the_answer() {
    let dir = holiday("check");
    let from = dir.path("holiday");
    let out = no_comment(&["--check", from.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("PRIVATE DATA IS IN THIS FILE"));
    // A log of a check is often public, so it names what it found and leaves the value out.
    assert!(!text(&out).contains("48.85"), "{}", text(&out));
    assert!(!dir.path("holiday-clean").exists());

    assert!(no_comment(&[from.to_str().unwrap()]).status.success());
    let clean = no_comment(&["--check", dir.path("holiday-clean").to_str().unwrap()]);
    assert_eq!(clean.status.code(), Some(0), "{}", text(&clean));

    put(&dir.path("holiday-clean/letter.pdf"), "letter.pdf");
    std::fs::write(dir.path("broken.jpg"), "not a picture").unwrap();
    let broken = no_comment(&["--check", dir.path("broken.jpg").to_str().unwrap()]);
    assert_eq!(broken.status.code(), Some(3), "{}", text(&broken));
}

#[test]
fn a_check_can_let_kinds_pass() {
    let dir = TempDir::new("allow");
    put(&dir.path("a.gif"), "moving.gif");
    let file = dir.path("a.gif");
    let file = file.to_str().unwrap();
    let all = "name,hidden-data,software,description,other";
    assert_eq!(no_comment(&["--check", file]).status.code(), Some(1));
    assert_eq!(
        no_comment(&["--check", "--allow", "name", file])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(
        no_comment(&["--check", "--allow", all, file]).status.code(),
        Some(0)
    );
    let wrong = no_comment(&["--check", "--allow", "nonsense", file]);
    assert_eq!(wrong.status.code(), Some(2));
    assert!(text(&wrong).contains("serial-number"), "{}", text(&wrong));
}

#[test]
fn a_dry_run_says_everything_and_writes_nothing() {
    let dir = holiday("dry");
    let out = no_comment(&["--dry-run", dir.path("holiday").to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(text(&out).contains("48.85840, 2.29450"), "{}", text(&out));
    assert!(text(&out).contains("3 would be cleaned"), "{}", text(&out));
    assert!(!dir.path("holiday-clean").exists());
}

#[test]
fn the_json_report_keeps_its_shape() {
    let dir = holiday("json");
    put(&dir.path("holiday/drawn.png"), "picture.png");
    let report = json(&no_comment(&[
        "--json",
        dir.path("holiday").to_str().unwrap(),
    ]));
    let keys = |v: &Value| -> Vec<String> { v.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(
        keys(&report),
        [
            "schema",
            "tool",
            "version",
            "mode",
            "files",
            "summary",
            "exit_code"
        ]
    );
    assert_eq!(report["schema"], 1);
    assert_eq!(report["mode"], "clean");
    assert_eq!(report["exit_code"], 0);
    assert_eq!(
        keys(&report["summary"]),
        [
            "files",
            "clean",
            "cleaned",
            "found",
            "not_checked",
            "failed",
            "other_files",
            "links_not_followed"
        ]
    );
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    for file in files {
        assert_eq!(
            keys(file),
            [
                "path",
                "output",
                "format",
                "result",
                "error",
                "bytes_before",
                "bytes_after",
                "pixels_identical",
                "ai_mark_removed",
                "findings",
                "notes",
                "unread"
            ]
        );
        assert_eq!(file["result"], "cleaned");
        assert_eq!(
            keys(&file["findings"][0]),
            ["what", "says", "value", "place"]
        );
    }
    // In the order of the names, however many worked on it.
    let names: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    let marked: Vec<bool> = files.iter().map(|f| f["ai_mark_removed"] == true).collect();
    assert_eq!(marked.iter().filter(|m| **m).count(), 1);
}

#[test]
fn an_ai_mark_is_never_taken_out_in_silence() {
    let dir = TempDir::new("ai");
    put(&dir.path("a.png"), "picture.png");
    let file = dir.path("a.png");
    let out = no_comment(&[file.to_str().unwrap()]);
    assert!(
        text(&out).contains("said that it was made with AI"),
        "{}",
        text(&out)
    );

    // A label in the standard words can stay, on its own.
    let label = "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia";
    let packet = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:e=\"http://iptc.org/std/Iptc4xmpExt/2008-02-29/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" e:DigitalSourceType=\"{label}\" \
         dc:source=\"Sample Person\"/></rdf:RDF></x:xmpmeta>"
    );
    let mut body = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
    body.extend(packet.bytes());
    common::plain_png(&dir.path("b.png"), 16, 16);
    common::insert_chunk(&dir.path("b.png"), &snitch::png::chunk(b"iTXt", &body));
    let file = dir.path("b.png");
    let out = no_comment(&["--keep-ai-label", file.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out));
    let clean = std::fs::read(dir.path("b-clean.png")).unwrap();
    let clean = String::from_utf8_lossy(&clean);
    assert!(clean.contains(label) && !clean.contains("Sample Person"));
}

#[test]
fn nothing_is_written_inside_the_folder_it_comes_from() {
    let dir = holiday("inside");
    let from = dir.path("holiday");
    let inside = from.join("clean");
    let out = no_comment(&["--out", inside.to_str().unwrap(), from.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(!inside.exists());
}

#[test]
fn copies_can_get_names_that_say_nothing() {
    let dir = TempDir::new("rename");
    put(&dir.path("in/IMG_20260714_182241.JPG"), "photo.jpg");
    put(&dir.path("in/Kitchen at home.png"), "picture.png");
    let from = dir.path("in");
    let plain = no_comment(&["--dry-run", from.to_str().unwrap()]);
    assert!(
        text(&plain).contains("still holds a date, 2026-07-14"),
        "{}",
        text(&plain)
    );
    let out = no_comment(&["--rename", from.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.path("in-clean/picture-0001.jpg").exists());
    assert!(dir.path("in-clean/picture-0002.png").exists());
}

#[test]
fn in_place_replaces_the_file_and_leaves_a_clean_one_alone() {
    let dir = TempDir::new("in-place");
    put(&dir.path("a.jpg"), "photo.jpg");
    let file = dir.path("a.jpg");
    let run = || no_comment(&["--in-place", "--keep-dates", file.to_str().unwrap()]);
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    let open = std::fs::File::options().write(true).open(&file).unwrap();
    open.set_modified(long_ago).unwrap();
    drop(open);

    assert!(run().status.success());
    assert_eq!(verdict(&file), Verdict::Clean);
    assert_eq!(
        std::fs::metadata(&file).unwrap().modified().unwrap(),
        long_ago
    );
    let once = std::fs::read(&file).unwrap();
    let out = run();
    assert!(text(&out).contains("removed 0 bytes"), "{}", text(&out));
    assert_eq!(std::fs::read(&file).unwrap(), once);
    assert_eq!(
        std::fs::read_dir(&dir.0).unwrap().count(),
        1,
        "something was left behind"
    );
}

#[test]
fn a_file_that_is_too_large_is_refused_without_reading_it() {
    let dir = TempDir::new("large");
    let file = dir.path("a.jpg");
    std::fs::File::create(&file)
        .unwrap()
        .set_len((1 << 30) + 1)
        .unwrap();
    let out = no_comment(&["--check", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    assert!(text(&out).contains("larger than 1 GB"), "{}", text(&out));
}

#[cfg(unix)]
#[test]
fn links_are_never_followed_out_of_the_folder() {
    use std::os::unix::fs::symlink;
    let dir = holiday("links");
    put(&dir.path("elsewhere/private.jpg"), "photo.jpg");
    symlink(dir.path("elsewhere"), dir.path("holiday/link")).unwrap();
    symlink(
        dir.path("elsewhere/private.jpg"),
        dir.path("holiday/link.jpg"),
    )
    .unwrap();
    let from = dir.path("holiday");
    let out = no_comment(&["--in-place", from.to_str().unwrap()]);
    assert!(
        text(&out).contains("2 links not followed"),
        "{}",
        text(&out)
    );
    assert_eq!(
        std::fs::read(dir.path("elsewhere/private.jpg")).unwrap(),
        sample("photo.jpg")
    );

    // A link in the way of the output does not lead the writing somewhere else either.
    std::fs::create_dir(dir.path("out")).unwrap();
    symlink(dir.path("elsewhere"), dir.path("out/below")).unwrap();
    put(&dir.path("fresh/below/a.jpg"), "photo.jpg");
    let (to, from) = (dir.path("out"), dir.path("fresh"));
    let out = no_comment(&["--out", to.to_str().unwrap(), from.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(!dir.path("elsewhere/a.jpg").exists());

    // Named on the command line, a link is still not replaced by a file.
    let link = dir.path("holiday/link.jpg");
    let out = no_comment(&["--in-place", link.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(link.is_symlink());
}

#[cfg(unix)]
#[test]
fn a_file_name_cannot_give_orders_to_the_terminal() {
    let dir = TempDir::new("names");
    put(&dir.path("in/a\x1b[2Jb\nc.jpg"), "photo.jpg");
    for mode in ["--dry-run", "--check"] {
        let out = no_comment(&[mode, dir.path("in").to_str().unwrap()]);
        assert!(!out.stdout.contains(&0x1b), "{}", text(&out));
        assert!(text(&out).contains("a [2Jb c.jpg"), "{}", text(&out));
    }
}

#[cfg(unix)]
#[test]
fn the_git_hook_looks_at_what_is_staged() {
    let dir = TempDir::new("hook");
    let bin = Path::new(env!("CARGO_BIN_EXE_no-comment"))
        .parent()
        .unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let git = |args: &[&str]| {
        Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .current_dir(&dir.0)
            .env("PATH", &path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("NO_COLOR", "1")
            .output()
            .expect("run git")
    };
    assert!(git(&["init", "-q"]).status.success());
    let hook = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pre-commit");
    std::fs::create_dir_all(dir.path(".git/hooks")).unwrap();
    std::fs::copy(hook, dir.path(".git/hooks/pre-commit")).unwrap();

    std::fs::write(dir.path("notes.txt"), "no picture").unwrap();
    git(&["add", "."]);
    let plain = git(&["commit", "-qm", "text"]);
    assert!(plain.status.success(), "{}", text(&plain));

    let photo = dir.path("my photo.jpg");
    put(&photo, "photo.jpg");
    git(&["add", "."]);
    // Cleaned after `git add`: the staged one still has the place in it.
    assert!(
        no_comment(&["--in-place", photo.to_str().unwrap()])
            .status
            .success()
    );
    let stopped = git(&["commit", "-qm", "photo"]);
    assert!(!stopped.status.success(), "{}", text(&stopped));
    assert!(
        text(&stopped).contains("my photo.jpg"),
        "{}",
        text(&stopped)
    );

    git(&["add", "."]);
    let clean = git(&["commit", "-qm", "photo"]);
    assert!(clean.status.success(), "{}", text(&clean));

    // What cannot be checked is said out loud and does not stop the work.
    std::fs::write(dir.path("broken.png"), "not a picture").unwrap();
    git(&["add", "."]);
    let unsure = git(&["commit", "-qm", "broken"]);
    assert!(unsure.status.success(), "{}", text(&unsure));
    assert!(
        text(&unsure).contains("could not be checked"),
        "{}",
        text(&unsure)
    );
}
