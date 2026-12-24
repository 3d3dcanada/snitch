//! no-comment: take the private data out, and leave the picture as it was.

use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::json;
use snitch::clean::Options;
use snitch::cli::{self, Args, Parsed, c, show};
use snitch::look::{Verdict, What};
use snitch::run::{self, Entry, Mode, Outcome, Plan, Tally, Task, Where};
use snitch::strip::How;

const HELP: &str = "\
usage: no-comment [options] [--] FILE_OR_FOLDER...

Take the private data out of pictures and videos. The picture itself does not change.

Cleans JPEG (with every picture inside it), PNG, WebP, GIF, TIFF, HEIC, AVIF, SVG, MP4 and MOV.
Reads PDF, and cannot clean it. Nothing is re-encoded. Each finished file is read again to the
last byte before it gets its name, and a file that cannot be accounted for in full is refused.

A file gives FILE-clean beside it. A folder gives FOLDER-clean beside it, with the same names.

where it goes:
  -o, --out OUT     another file, or another folder
  --in-place        replace each file with its clean version
  --force           replace files that are already there
  --rename          give the copies plain names: picture-0001.jpg, picture-0002.jpg

without writing:
  --check           only read. Exit code 1 when private data is in a file
  --allow KINDS     with --check: let these pass, for example software,camera
  --dry-run         say what would go, and write nothing

what stays:
  --single          the main picture only: no HDR layer, no second view, no further pages
  --no-profile      take the colour profile out too. Colours can shift
  --keep-ai-label   put a plain \"made with AI\" label back when the file had one (JPEG, PNG, WebP)
  --keep-dates      give the clean copy the file date of the original

  --json            one JSON report for the whole run
  --jobs N          work on N files at once. The default is one for each processor
  --version         print the version
  -h, --help        this

exit codes: 0 all clean, 1 private data found or something failed, 2 a mistake in the command,
            3 a file could not be checked

In-pixel watermarks are not touched by metadata stripping.";

const FLAGS: [&str; 10] = [
    "in-place",
    "force",
    "rename",
    "check",
    "dry-run",
    "single",
    "no-profile",
    "keep-ai-label",
    "keep-dates",
    "json",
];

const WATERMARK_HEAD: &str = "In-pixel watermarks are not touched by metadata stripping.";
const WATERMARK_TAIL: &str =
    "  SynthID and its relatives live in image data; removal attempts repaint pixels.";

fn main() -> ExitCode {
    cli::quiet_on_closed_pipe();
    let argv = std::env::args_os().skip(1).collect();
    let a = match Args::parse(argv, &FLAGS, &["out", "o", "allow", "jobs"]) {
        Ok(Parsed::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Version) => {
            println!("no-comment {}", snitch::VERSION);
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Args(a)) if a.files.is_empty() => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
        Ok(Parsed::Args(a)) => a,
        Err(e) => {
            eprintln!("no-comment: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match go(&a) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("no-comment: {e}");
            ExitCode::from(2)
        }
    }
}

fn go(a: &Args) -> Result<u8, String> {
    let to = Where {
        out: a.get("out").or_else(|| a.get("o")).map(PathBuf::from),
        in_place: a.has("in-place"),
        rename: a.has("rename"),
    };
    let mode = match (a.has("check"), a.has("dry-run")) {
        (true, true) => return Err("--check and --dry-run are alternatives, not a pair".into()),
        (true, _) => Mode::Check,
        (_, true) => Mode::DryRun,
        _ => Mode::Clean,
    };
    if to.in_place && to.out.is_some() {
        return Err("--in-place and --out are alternatives, not a pair".into());
    }
    if to.in_place && a.has("force") {
        return Err("--force is only meaningful with copied output".into());
    }
    if to.in_place && to.rename {
        return Err("--rename is only meaningful with copied output".into());
    }
    let mut allow = Vec::new();
    for key in a.get("allow").unwrap_or_default().split(',') {
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let known = || What::ALL.map(|w| w.key()).join(", ");
        allow.push(
            What::from_key(key)
                .ok_or_else(|| format!("--allow does not know \"{key}\". One of: {}", known()))?,
        );
    }
    if !allow.is_empty() && mode != Mode::Check {
        return Err("--allow is only meaningful with --check".into());
    }
    let task = Task {
        mode,
        how: How {
            options: Options {
                drop_profile: a.has("no-profile"),
                single: a.has("single"),
                keep_ai_label: a.has("keep-ai-label"),
            },
            keep_dates: a.has("keep-dates"),
            replace: a.has("force"),
            dry_run: false,
        },
        allow,
        jobs: a.parse_number("jobs")?.unwrap_or(0),
    };
    let plan = run::plan(&a.files, mode, &to)?;
    let mut tally = Tally::default();
    if a.has("json") {
        let mut files = Vec::new();
        for (path, why) in &plan.problems {
            tally.add(&Outcome::Failed(String::new()));
            files.push(json!({
                "path": path.display().to_string(), "result": "failed", "error": why,
            }));
        }
        run::run(&plan, &task, |entry| {
            tally.add(&entry.outcome);
            files.push(entry.json());
        });
        let report = json!({
            "schema": run::SCHEMA,
            "tool": "no-comment",
            "version": snitch::VERSION,
            "mode": match mode {
                Mode::Clean => "clean",
                Mode::DryRun => "dry-run",
                Mode::Check => "check",
            },
            "files": files,
            "summary": tally.json(&plan),
            "exit_code": tally.exit(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
        return Ok(tally.exit());
    }
    for (path, why) in &plan.problems {
        eprintln!("  {}: {why}", show(path));
        tally.add(&Outcome::Failed(String::new()));
    }
    run::run(&plan, &task, |entry| {
        tally.add(&entry.outcome);
        print(entry, mode, to.in_place);
    });
    let many = a.files.len() > 1 || a.files.iter().any(|f| f.is_dir());
    if many || mode == Mode::Check {
        println!("\n  {}", sum(&tally, &plan, mode));
    }
    if mode == Mode::Clean {
        println!("\n  {}", c(WATERMARK_HEAD, cli::BOLD));
        println!("{WATERMARK_TAIL}");
    }
    Ok(tally.exit())
}

fn print(entry: &Entry, mode: Mode, in_place: bool) {
    let shown = match &entry.target {
        // A folder run has the same name in many places, so there the whole path is shown.
        Some(target) if mode == Mode::Clean && !in_place && entry.after.is_some() => target,
        _ => &entry.source,
    };
    let name = show(shown);
    match &entry.outcome {
        Outcome::NotChecked(why) => {
            eprintln!("  {name}  {}: {why}", c("COULD NOT BE CHECKED", cli::YEL));
        }
        Outcome::Failed(why) => eprintln!("  {}: {why}", show(&entry.source)),
        Outcome::Found => {
            println!("  {name}  {}", c("PRIVATE DATA IS IN THIS FILE", cli::RED));
            // Without the values: a check often runs where many people can read the log.
            for f in entry.findings() {
                println!("    {:<14} {}  [{}]", f.what.key(), f.says, f.place);
            }
        }
        Outcome::Clean if mode == Mode::Check => {
            // In a folder only what needs a look is listed.
            if entry.listed && entry.notes.is_empty() {
                return;
            }
            let with = if entry.notes.is_empty() {
                "clean"
            } else {
                "clean, with a note"
            };
            println!("  {name}  {}", c(with, cli::GRN));
        }
        Outcome::Clean | Outcome::Cleaned => cleaned(entry, &name, mode),
    }
    for note in &entry.notes {
        println!("    note: {}", note.says);
    }
}

fn cleaned(entry: &Entry, name: &str, mode: Mode) {
    let (Some(before), Some(after)) = (&entry.before, &entry.after) else {
        return;
    };
    let removed = before.bytes.saturating_sub(after.bytes);
    let what = if removed == 0 && entry.outcome == Outcome::Cleaned {
        // Videos and HEIC keep their size: what goes is overwritten with zeros.
        "metadata overwritten, same size".to_string()
    } else {
        format!("removed {} bytes of metadata", cli::thousands(removed))
    };
    let what = if mode == Mode::DryRun {
        format!("dry run, would have {what}")
    } else {
        what
    };
    let name = if mode == Mode::Clean {
        name.to_string()
    } else {
        format!("{name}:")
    };
    println!("  {name}  {what}{}", c("  pixels byte-identical", cli::GRN));
    if mode == Mode::DryRun {
        for f in &before.findings {
            let value = f
                .value
                .as_deref()
                .map(|v| format!(": {v}"))
                .unwrap_or_default();
            println!("    {:<14} {}{value}", f.what.key(), f.says);
        }
    } else if !before.findings.is_empty() {
        let mut kinds: Vec<&str> = before.findings.iter().map(|f| f.what.label()).collect();
        kinds.dedup();
        println!("    out: {}", kinds.join(", "));
    }
    if entry.ai_mark_gone() {
        println!(
            "    This file said that it was made with AI. The clean one does not say so any more."
        );
        println!(
            "    Say it yourself where you post it, or keep a plain label with --keep-ai-label."
        );
    }
    if after.verdict() == Verdict::NotChecked {
        println!("    {}", c("could not be checked in full", cli::YEL));
    }
}

fn sum(tally: &Tally, plan: &Plan, mode: Mode) -> String {
    let mut parts = Vec::new();
    let mut part = |n: usize, text: &str| {
        if n > 0 {
            parts.push(format!("{n} {text}"));
        }
    };
    let cleaned = if mode == Mode::DryRun {
        "would be cleaned"
    } else {
        "cleaned"
    };
    part(tally.cleaned, cleaned);
    part(tally.found, "with private data");
    part(
        tally.clean,
        if mode == Mode::Check {
            "clean"
        } else {
            "already clean"
        },
    );
    part(tally.not_checked, "could not be checked");
    part(tally.failed, "failed");
    let total = tally.total();
    let files = if total == 1 { "file" } else { "files" };
    let mut text = format!("{total} {files}");
    if !parts.is_empty() {
        text = format!("{text}: {}", parts.join(", "));
    }
    text.push('.');
    let many = |n: usize| if n == 1 { "" } else { "s" };
    if plan.others > 0 {
        text.push_str(&format!(
            " {} other file{} left alone.",
            plan.others,
            many(plan.others)
        ));
    }
    if plan.links > 0 {
        text.push_str(&format!(
            " {} link{} not followed.",
            plan.links,
            many(plan.links)
        ));
    }
    text
}
