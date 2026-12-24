//! Many files at once: which files, where each result goes, and who does the work.
//!
//! Links are never followed while walking a folder, so a run cannot leave it. Nothing already
//! there is replaced unless that was asked for. Results are handed over in the order of the names,
//! whichever file was finished first.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, mpsc};

use serde_json::{Value, json};

use crate::cli::show;
use crate::kind::{Sniffed, picture_name, sniff};
use crate::look::{Finding, Look, Note, Verdict, What, look};
use crate::strip::{self, How, Trouble};

/// The shape of the JSON this tool writes. It goes up when a key changes its meaning or goes away.
pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Write clean copies, or clean in place.
    Clean,
    /// Do all the work and write nothing.
    DryRun,
    /// Only read.
    Check,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub source: PathBuf,
    /// Not there when only reading.
    pub target: Option<PathBuf>,
    /// The folder that new folders may be made in, for a run over a folder.
    pub root: Option<PathBuf>,
    /// Found by walking a folder, and not named by the person.
    pub listed: bool,
}

/// What a run is going to do.
#[derive(Debug, Default)]
pub struct Plan {
    pub jobs: Vec<Job>,
    /// Files that are no pictures, and links. Both are left alone.
    pub others: usize,
    pub links: usize,
    /// Things that cannot be done, and why.
    pub problems: Vec<(PathBuf, String)>,
}

/// Where results go.
#[derive(Debug, Clone, Default)]
pub struct Where {
    pub out: Option<PathBuf>,
    pub in_place: bool,
    /// Give the copies plain names, for files whose own names say too much.
    pub rename: bool,
}

/// Work out the whole run before the first byte is written. An error is a mistake in the command.
pub fn plan(inputs: &[PathBuf], mode: Mode, to: &Where) -> Result<Plan, String> {
    let mut plan = Plan::default();
    let folders = inputs.iter().filter(|p| p.is_dir()).count();
    let writes = mode != Mode::Check;
    if writes && !to.in_place {
        if let Some(out) = &to.out {
            if folders > 0 && inputs.len() > 1 {
                return Err("with --out, give one folder at a time".into());
            }
            if folders == 0 && inputs.len() > 1 && !out.is_dir() {
                return Err(
                    "--out must be an existing directory when processing multiple files".into(),
                );
            }
        }
    }
    for input in inputs {
        if input.is_dir() {
            folder(input, writes, to, &mut plan)?;
            continue;
        }
        let problem = if !input.exists() {
            Some("not found")
        } else if !input.is_file() {
            Some("not a regular file")
        } else if writes && to.in_place && input.is_symlink() {
            Some("is a link. Name the file itself to change it in place")
        } else {
            None
        };
        if let Some(why) = problem {
            plan.problems.push((input.clone(), why.into()));
            continue;
        }
        let target = match &to.out {
            _ if !writes => None,
            _ if to.in_place => Some(input.clone()),
            Some(out) if out.is_dir() => {
                let name = input.file_name().unwrap_or_default();
                Some(strip::outpath(&out.join(name), None, "-clean"))
            }
            Some(out) => Some(out.clone()),
            None => Some(strip::outpath(input, None, "-clean")),
        };
        plan.jobs.push(Job {
            source: input.clone(),
            target,
            root: None,
            listed: false,
        });
    }
    if writes && to.rename {
        plain_names(&mut plan.jobs);
    }
    if writes {
        let mut seen = std::collections::BTreeSet::new();
        for target in plan.jobs.iter().filter_map(|j| j.target.as_ref()) {
            let key = target.canonicalize().unwrap_or_else(|_| target.clone());
            if !seen.insert(key) {
                return Err("multiple inputs would write the same output filename".into());
            }
        }
    }
    Ok(plan)
}

fn folder(input: &Path, writes: bool, to: &Where, plan: &mut Plan) -> Result<(), String> {
    let mut found = Vec::new();
    walk(input, Path::new(""), 0, &mut found, plan);
    let root = if !writes || to.in_place {
        None
    } else {
        let full = input
            .canonicalize()
            .map_err(|e| format!("{}: {e}", show(input)))?;
        let out = match &to.out {
            Some(out) => out.clone(),
            None => {
                let mut name = full
                    .file_name()
                    .ok_or("say where the clean copies go, with --out")?
                    .to_os_string();
                name.push("-clean");
                match input.file_name() {
                    Some(_) => input.with_file_name(name),
                    None => full.with_file_name(name),
                }
            }
        };
        if out.exists() && !out.is_dir() {
            return Err(format!("{}: is not a folder", show(&out)));
        }
        // The nearest part that exists tells where the folder really is.
        let place = std::path::absolute(&out).map_err(|e| e.to_string())?;
        let real = place.ancestors().find_map(|p| p.canonicalize().ok());
        if real.is_some_and(|r| r.starts_with(&full)) {
            return Err("the clean copies cannot go inside the folder they come from".into());
        }
        Some(out)
    };
    for (path, relative) in found {
        let target = match &root {
            Some(root) => Some(root.join(relative)),
            None if writes => Some(path.clone()),
            None => None,
        };
        plan.jobs.push(Job {
            source: path,
            target,
            root: root.clone(),
            listed: true,
        });
    }
    Ok(())
}

/// Everything below a folder that looks like a picture, by what is in it and not by its name.
fn walk(
    at: &Path,
    relative: &Path,
    depth: u8,
    found: &mut Vec<(PathBuf, PathBuf)>,
    plan: &mut Plan,
) {
    let list = match std::fs::read_dir(at) {
        Ok(list) => list,
        Err(e) => {
            plan.problems.push((at.to_path_buf(), e.to_string()));
            return;
        }
    };
    let mut entries: Vec<_> = list.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let (path, name) = (entry.path(), entry.file_name());
        let relative = relative.join(&name);
        // This is the type of the entry itself. For a link it says "link".
        match entry.file_type() {
            Ok(t) if t.is_symlink() => plan.links += 1,
            Ok(t) if t.is_dir() => {
                if name == ".git" {
                    continue;
                }
                if depth >= 60 {
                    plan.problems
                        .push((path, "folders too deep to follow".into()));
                    continue;
                }
                walk(&path, &relative, depth + 1, found, plan);
            }
            Ok(t) if t.is_file() => match picture(&path) {
                Ok(true) => found.push((path, relative)),
                Ok(false) => plan.others += 1,
                Err(e) => plan.problems.push((path, e.to_string())),
            },
            _ => plan.others += 1,
        }
    }
}

fn picture(path: &Path) -> std::io::Result<bool> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.starts_with("._") {
        // macOS keeps its own notes about a file in one of these, on disks of other systems.
        return Ok(false);
    }
    let mut head = Vec::with_capacity(4096);
    std::fs::File::open(path)?
        .take(4096)
        .read_to_end(&mut head)?;
    let named = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(picture_name);
    Ok(!head.is_empty() && (named || sniff(&head) != Sniffed::Unknown))
}

/// `picture-0001.jpg` and so on. A name that is taken is passed over.
fn plain_names(jobs: &mut [Job]) {
    let mut n = 0;
    for target in jobs.iter_mut().filter_map(|j| j.target.as_mut()) {
        let ending = target
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e.to_ascii_lowercase()))
            .unwrap_or_default();
        loop {
            n += 1;
            let name = target.with_file_name(format!("picture-{n:04}{ending}"));
            if !name.exists() {
                *target = name;
                break;
            }
        }
    }
}

/// How one file came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing private was in it.
    Clean,
    /// It was taken out, or would be in a dry run.
    Cleaned,
    /// It is still in there. Only when checking.
    Found,
    NotChecked(String),
    Failed(String),
}

impl Outcome {
    pub fn key(&self) -> &'static str {
        match self {
            Outcome::Clean => "clean",
            Outcome::Cleaned => "cleaned",
            Outcome::Found => "found",
            Outcome::NotChecked(_) => "not-checked",
            Outcome::Failed(_) => "failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub source: PathBuf,
    pub target: Option<PathBuf>,
    pub outcome: Outcome,
    /// What was in the file, and what is left in the clean one.
    pub before: Option<Look>,
    pub after: Option<Look>,
    /// What a person should know: what was kept and why.
    pub notes: Vec<Note>,
    /// Found by walking a folder, and not named by the person.
    pub listed: bool,
}

impl Entry {
    fn plain(job: &Job, outcome: Outcome) -> Entry {
        Entry {
            source: job.source.clone(),
            target: None,
            outcome,
            before: None,
            after: None,
            notes: Vec::new(),
            listed: job.listed,
        }
    }

    pub fn findings(&self) -> &[Finding] {
        self.before.as_ref().map_or(&[], |b| &b.findings)
    }

    /// Did the file say that it was made with AI, and does the clean one not say it any more?
    pub fn ai_mark_gone(&self) -> bool {
        let says = |l: &Look| l.has(What::AiMark) || l.notes.iter().any(|n| n.what == "ai-label");
        self.before.as_ref().is_some_and(says) && self.after.as_ref().is_some_and(|l| !says(l))
    }

    pub fn json(&self) -> Value {
        let after = self.after.as_ref();
        let look = self.before.as_ref();
        let error = match &self.outcome {
            Outcome::NotChecked(e) | Outcome::Failed(e) => Some(e),
            _ => None,
        };
        json!({
            "path": self.source.display().to_string(),
            "output": self.target.as_ref().map(|t| t.display().to_string()),
            "format": look.and_then(|l| l.kind).map(|k| k.name()),
            "result": self.outcome.key(),
            "error": error,
            "bytes_before": look.map(|l| l.bytes),
            "bytes_after": after.map(|l| l.bytes),
            "pixels_identical": after.map(|_| true),
            "ai_mark_removed": self.ai_mark_gone(),
            "findings": self.findings(),
            "notes": self.notes,
            "unread": look.map_or(&[][..], |l| &l.unread),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Task {
    pub mode: Mode,
    pub how: How,
    /// Kinds of finding that a check lets pass.
    pub allow: Vec<What>,
    /// Files worked on at the same time. Zero means one for each processor.
    pub jobs: usize,
}

/// Do the work. `each` gets every result, in the order of the plan.
pub fn run(plan: &Plan, task: &Task, mut each: impl FnMut(&Entry)) {
    let total = plan.jobs.len();
    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    let workers = if task.jobs == 0 {
        processors
    } else {
        task.jobs
    };
    let workers = workers.clamp(1, 64).min(total.max(1));
    let room = Room::default();
    let next = AtomicUsize::new(0);
    let (send, receive) = mpsc::channel::<(usize, Entry)>();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let (send, next, room) = (send.clone(), &next, &room);
            scope.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = plan.jobs.get(i) else {
                        return;
                    };
                    let size = std::fs::metadata(&job.source).map_or(0, |m| m.len());
                    let held = room.take(size);
                    // A mistake in a reader must not take the rest of the run down with it.
                    let work = std::panic::AssertUnwindSafe(|| one(job, task));
                    let entry = std::panic::catch_unwind(work).unwrap_or_else(|_| {
                        let why = "SNITCH itself failed on this file. Please report it";
                        Entry::plain(job, Outcome::NotChecked(why.into()))
                    });
                    room.give(held);
                    if send.send((i, entry)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(send);
        let mut waiting = BTreeMap::new();
        let mut due = 0;
        for (i, entry) in receive {
            waiting.insert(i, entry);
            while let Some(entry) = waiting.remove(&due) {
                each(&entry);
                due += 1;
            }
        }
    });
}

/// How much file data the workers may hold together. Each file is in memory about twice while it
/// is cleaned, so one of the largest allowed size has the room to itself.
#[derive(Default)]
struct Room {
    held: Mutex<u64>,
    free: Condvar,
}

impl Room {
    const SIZE: u64 = strip::MAX_BYTES;

    fn take(&self, size: u64) -> u64 {
        let size = size.min(Room::SIZE);
        let Ok(mut held) = self.held.lock() else {
            return 0;
        };
        while *held + size > Room::SIZE {
            held = match self.free.wait(held) {
                Ok(held) => held,
                Err(_) => return 0,
            };
        }
        *held += size;
        size
    }

    fn give(&self, size: u64) {
        if let Ok(mut held) = self.held.lock() {
            *held -= size;
        }
        self.free.notify_all();
    }
}

fn one(job: &Job, task: &Task) -> Entry {
    let mut entry = Entry::plain(job, Outcome::Clean);
    let Some(target) = &job.target else {
        return check(entry, task);
    };
    entry.target = Some(target.clone());
    let replaces = target.exists() && !strip::same_file(&job.source, target);
    if replaces && !task.how.replace {
        entry.outcome = Outcome::Failed("output exists; pass --force to replace it".into());
        return entry;
    }
    if let (Some(root), Mode::Clean) = (&job.root, task.mode) {
        if let Err(why) = make_folders(root, target) {
            entry.outcome = Outcome::Failed(why);
            return entry;
        }
    }
    let how = How {
        dry_run: task.mode == Mode::DryRun,
        ..task.how.clone()
    };
    match strip::clean_file(&job.source, target, &how) {
        Ok(done) => {
            let same = done.before.findings.is_empty() && done.removed() == 0;
            entry.outcome = if same {
                Outcome::Clean
            } else {
                Outcome::Cleaned
            };
            entry.notes = done.after.notes.clone();
            if how.options.keep_ai_label {
                entry.before = Some(done.before.clone());
                entry.after = Some(done.after.clone());
                if entry.ai_mark_gone() {
                    entry.notes.push(Note {
                        what: "ai-label".into(),
                        says: "SNITCH cannot keep the AI label in this format, so it went too"
                            .into(),
                    });
                }
            }
            entry.before = Some(done.before);
            entry.after = Some(done.after);
        }
        Err(trouble) => {
            // Say what is in the file all the same.
            entry.before = strip::read(&job.source).ok().map(|d| look(&d));
            entry.outcome = match trouble {
                Trouble::NotChecked(why) => Outcome::NotChecked(why),
                Trouble::Failed(why) => Outcome::Failed(why),
            };
        }
    }
    entry.notes.extend(strip::name_note(target));
    entry
}

fn check(mut entry: Entry, task: &Task) -> Entry {
    let seen = match strip::read(&entry.source) {
        Ok(data) => look(&data),
        Err(Trouble::NotChecked(why)) => {
            entry.outcome = Outcome::NotChecked(why);
            return entry;
        }
        Err(Trouble::Failed(why)) => {
            entry.outcome = Outcome::Failed(why);
            return entry;
        }
    };
    entry.notes = seen.notes.clone();
    entry.notes.extend(strip::name_note(&entry.source));
    let mut judged = seen.clone();
    judged.findings.retain(|f| !task.allow.contains(&f.what));
    entry.outcome = match judged.verdict() {
        Verdict::Found => Outcome::Found,
        Verdict::NotChecked => {
            let why = judged.unread.first().map(|u| u.why.clone());
            Outcome::NotChecked(why.unwrap_or_default())
        }
        Verdict::Clean | Verdict::CleanWithNotes => Outcome::Clean,
    };
    entry.before = Some(judged);
    entry
}

/// Make the folders between `root` and the file. A link among them would lead somewhere else, so
/// it stops the file and not the run.
fn make_folders(root: &Path, target: &Path) -> Result<(), String> {
    let failed = |p: &Path, e: std::io::Error| format!("{}: {e}", show(p));
    std::fs::create_dir_all(root).map_err(|e| failed(root, e))?;
    let below = target.strip_prefix(root).ok().and_then(Path::parent);
    let mut at = root.to_path_buf();
    for part in below.into_iter().flat_map(Path::components) {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(format!("{}: is in the way and is no folder", show(&at))),
            Err(_) => match std::fs::create_dir(&at) {
                Err(e) if !at.is_dir() => return Err(failed(&at, e)),
                _ => {}
            },
        }
    }
    Ok(())
}

/// The numbers at the end of a run.
#[derive(Debug, Default, Clone, Copy)]
pub struct Tally {
    pub clean: usize,
    pub cleaned: usize,
    pub found: usize,
    pub not_checked: usize,
    pub failed: usize,
}

impl Tally {
    pub fn add(&mut self, outcome: &Outcome) {
        match outcome {
            Outcome::Clean => self.clean += 1,
            Outcome::Cleaned => self.cleaned += 1,
            Outcome::Found => self.found += 1,
            Outcome::NotChecked(_) => self.not_checked += 1,
            Outcome::Failed(_) => self.failed += 1,
        }
    }

    pub fn total(&self) -> usize {
        self.clean + self.cleaned + self.found + self.not_checked + self.failed
    }

    /// 0 all clean. 1 private data is still in a file, or something failed. 3 a file could not be
    /// checked. (2 is a mistake in the command.)
    pub fn exit(&self) -> u8 {
        if self.found + self.failed > 0 {
            1
        } else if self.not_checked > 0 {
            3
        } else {
            0
        }
    }

    pub fn json(&self, plan: &Plan) -> Value {
        json!({
            "files": self.total(),
            "clean": self.clean,
            "cleaned": self.cleaned,
            "found": self.found,
            "not_checked": self.not_checked,
            "failed": self.failed,
            "other_files": plan.others,
            "links_not_followed": plan.links,
        })
    }
}
