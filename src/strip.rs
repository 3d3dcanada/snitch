//! Cleaning one file: read it, clean it, write it beside the target, read the finished file back
//! from disk, and only then give it its name.
//!
//! THE ORDER IS THE SAFETY. Nothing partial and nothing unproven ever appears at the target. Three
//! questions are asked of the finished file, by code that did not write it: is the compressed
//! picture data the same, does it still give anything away, and was every byte understood. A "no"
//! to any of them deletes the temporary file and leaves the target as it was.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::clean::{self, Options};
use crate::kind::Kind;
use crate::look::{self, Look, Note, Picture, Role};

/// Files larger than this are refused. A whole file is held in memory while it is checked.
pub const MAX_BYTES: u64 = 1 << 30;

/// Why there is no clean copy. The difference matters to a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// The file cannot be read all the way, so no promise can be made about it.
    NotChecked(String),
    /// Something went wrong: a missing file, a full disk, private data that would not go.
    Failed(String),
}

impl Trouble {
    pub fn text(&self) -> &str {
        match self {
            Trouble::NotChecked(s) | Trouble::Failed(s) => s,
        }
    }
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

#[derive(Debug, Clone, Default)]
pub struct How {
    pub options: Options,
    /// Give the clean copy the file date of the original.
    pub keep_dates: bool,
    /// Replace a file that is already there.
    pub replace: bool,
    /// Do everything except write.
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub struct Done {
    pub before: Look,
    pub after: Look,
    /// The file on disk was already clean, and was left alone. Only when cleaning in place.
    pub untouched: bool,
}

impl Done {
    pub fn removed(&self) -> u64 {
        self.before.bytes.saturating_sub(self.after.bytes)
    }
}

/// Read a file, refusing anything too large to hold.
pub fn read(path: &Path) -> Result<Vec<u8>, Trouble> {
    let failed = |e: std::io::Error| Trouble::Failed(e.to_string());
    let file = fs::File::open(path).map_err(failed)?;
    let size = file.metadata().map_err(failed)?.len();
    if size > MAX_BYTES {
        return Err(Trouble::NotChecked(
            "larger than 1 GB, which is more than SNITCH reads".into(),
        ));
    }
    let mut data = Vec::with_capacity(size as usize);
    // The size can change while it is read, so the limit holds here too.
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(failed)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(Trouble::NotChecked(
            "larger than 1 GB, which is more than SNITCH reads".into(),
        ));
    }
    Ok(data)
}

/// The pictures that have to be in the clean file, out of those in the source.
fn wanted(before: &Look, options: &Options) -> Vec<Picture> {
    let single = options.single && before.kind != Some(Kind::Video);
    before
        .pictures
        .iter()
        .filter(|p| match p.role {
            Role::Extra => false,
            Role::HdrLayer | Role::Another => !single,
            _ => true,
        })
        .cloned()
        .collect()
}

/// Judge a finished file against its source.
pub fn prove(before: &Look, after: &Look, options: &Options) -> Result<(), Trouble> {
    if after.pictures.is_empty() || wanted(before, options) != after.pictures {
        return Err(Trouble::NotChecked(
            "the picture could not be shown to be the same afterwards, so nothing was written"
                .into(),
        ));
    }
    if let Some(f) = after.findings.first() {
        let value = f
            .value
            .as_deref()
            .map(|v| format!(" ({v})"))
            .unwrap_or_default();
        return Err(Trouble::Failed(format!(
            "could not get everything out, so nothing was written. Still there: {}{value}, {}",
            f.says, f.place
        )));
    }
    if let Some(u) = after.unread.first() {
        return Err(Trouble::NotChecked(format!(
            "{}, so nothing was written",
            u.why
        )));
    }
    Ok(())
}

/// Clean `source` into `target`. They may be the same file.
pub fn clean_file(source: &Path, target: &Path, how: &How) -> Result<Done, Trouble> {
    let data = read(source)?;
    let before = look::look(&data);
    let in_place = same_file(source, target);
    let print = fingerprint(&data);
    let cleaned = clean::clean(data, &how.options).map_err(Trouble::NotChecked)?;
    if how.dry_run {
        let after = look::look(&cleaned);
        prove(&before, &after, &how.options)?;
        return Ok(Done {
            before,
            after,
            untouched: false,
        });
    }
    if in_place && fingerprint(&cleaned) == print {
        let after = look::look(&cleaned);
        prove(&before, &after, &how.options)?;
        return Ok(Done {
            before,
            after,
            untouched: true,
        });
    }
    let temporary = temporary_sibling(target, false).map_err(Trouble::Failed)?;
    let result = (|| {
        let failed = |e: std::io::Error| Trouble::Failed(format!("{}: {e}", target.display()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&temporary)
            .map_err(failed)?;
        file.write_all(&cleaned).map_err(failed)?;
        file.sync_all().map_err(failed)?;
        drop(file);
        drop(cleaned);
        // From here on only the file on disk counts.
        let after = look::look(&read(&temporary)?);
        prove(&before, &after, &how.options)?;
        let meta = fs::metadata(source).map_err(failed)?;
        fs::set_permissions(&temporary, meta.permissions()).map_err(failed)?;
        if how.keep_dates {
            keep_date(&temporary, &meta).map_err(failed)?;
        }
        place(&temporary, target, how.replace || in_place).map_err(Trouble::Failed)?;
        Ok(after)
    })();
    match result {
        Ok(after) => Ok(Done {
            before,
            after,
            untouched: false,
        }),
        Err(e) => {
            let _ = fs::remove_file(&temporary);
            Err(e)
        }
    }
}

fn fingerprint(data: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).into()
}

fn keep_date(path: &Path, from: &fs::Metadata) -> std::io::Result<()> {
    let mut times = fs::FileTimes::new().set_modified(from.modified()?);
    if let Ok(t) = from.accessed() {
        times = times.set_accessed(t);
    }
    // A read-only photo gives a read-only copy, so the handle comes from before that matters.
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .or_else(|_| fs::File::open(path))?
        .set_times(times)
}

/// Move a finished file to its name in one step.
pub fn place(temporary: &Path, target: &Path, replace: bool) -> Result<(), String> {
    if !replace {
        // A link refuses to replace anything, even a file that appeared a moment ago.
        match fs::hard_link(temporary, target) {
            Ok(()) => {
                let _ = fs::remove_file(temporary);
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err("output exists; pass --force to replace it".into());
            }
            // Some memory cards and network disks have no links.
            Err(_) if target.exists() => {
                return Err("output exists; pass --force to replace it".into());
            }
            Err(_) => {}
        }
    }
    fs::rename(temporary, target).map_err(|e| format!("{}: {e}", target.display()))
}

/// A name can give away what the file no longer does. Phones and chat programs put the date there.
pub fn name_note(path: &Path) -> Option<Note> {
    let name = path.file_stem()?.to_str()?;
    let date = date_in(name)?;
    Some(Note {
        what: "file-name".into(),
        says: format!(
            "the name of the file still holds a date, {date}. Rename it, or use --rename"
        ),
    })
}

/// A date like 20260714 or 2026-07-14 inside a file name.
fn date_in(name: &str) -> Option<String> {
    let b = name.as_bytes();
    let num = |at: usize, len: usize| -> Option<u32> {
        let s = b.get(at..at + len)?;
        s.iter()
            .all(u8::is_ascii_digit)
            .then(|| s.iter().fold(0, |a, d| a * 10 + u32::from(d - b'0')))
    };
    for at in 0..b.len() {
        if at > 0 && b[at - 1].is_ascii_digit() {
            continue;
        }
        let Some(y) = num(at, 4).filter(|y| (1990..2100).contains(y)) else {
            continue;
        };
        let gap = usize::from(matches!(b.get(at + 4), Some(b'-' | b'_' | b'.' | b' ')));
        let (Some(m), Some(d)) = (num(at + 4 + gap, 2), num(at + 6 + 2 * gap, 2)) else {
            continue;
        };
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some(format!("{y}-{m:02}-{d:02}"));
        }
    }
    None
}

// ----------------------------------------------------------------------------------------------
// The same thing in the shape older callers use.
// ----------------------------------------------------------------------------------------------

/// Clean without the proof, straight to `dst`. Returns bytes removed. Prefer `clean_file`.
pub fn strip(src: &Path, dst: &Path) -> Result<u64, String> {
    let data = read(src).map_err(|e| e.to_string())?;
    let size = data.len();
    let out = clean::clean(data, &Options::default())?;
    fs::write(dst, &out).map_err(|e| format!("{}: {e}", dst.display()))?;
    Ok(size.saturating_sub(out.len()) as u64)
}

/// Clean, prove and move into place. Returns bytes removed, and `true` for the proof, because
/// without the proof this is an error.
pub fn strip_atomic(source: &Path, target: &Path) -> Result<(u64, bool), String> {
    let how = How {
        replace: true,
        ..How::default()
    };
    clean_file(source, target, &how)
        .map(|d| (d.removed(), true))
        .map_err(|e| e.to_string())
}

/// Do two files hold the same pictures? Compares the compressed data and everything that decides
/// how it is decoded, for every frame and at every bit depth.
///
/// `None` means the comparison could not be made, which is not the same as `Some(false)`.
pub fn pixels_identical(a: &Path, b: &Path) -> Option<bool> {
    let pictures = |p: &Path| {
        let look = look::look(&read(p).ok()?);
        let list = wanted(&look, &Options::default());
        (!list.is_empty()).then_some(list)
    };
    Some(pictures(a)? == pictures(b)?)
}

/// Is there still a position in this file, and where? For tools that write a file by other means:
/// ExifTool takes the place out of the first picture and leaves later ones as they are.
pub fn still_says_where(path: &Path) -> Result<Option<String>, String> {
    let look = look::look(&read(path).map_err(|e| e.to_string())?);
    Ok(look
        .findings
        .iter()
        .find(|f| f.is_position())
        .map(|f| f.place.clone()))
}

/// The promise of a tool that puts credit in: the place is gone, or nothing is written.
pub fn no_position(path: &Path) -> Result<(), String> {
    match still_says_where(path)? {
        None => Ok(()),
        Some(place) => Err(format!(
            "the file still says where it was taken ({place}), in a part this cannot change. Run \
             no-comment on it first, or keep the place on purpose"
        )),
    }
}

// ----------------------------------------------------------------------------------------------
// Safe output. Shared by every caller so nobody reimplements the guards more weakly.
// ----------------------------------------------------------------------------------------------

pub fn outpath(src: &Path, out: Option<&Path>, suffix: &str) -> PathBuf {
    if let Some(out) = out {
        return out.to_path_buf();
    }
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    let ext = src.extension().and_then(|e| e.to_str());
    let name = match ext {
        Some(ext) => format!("{stem}{suffix}.{ext}"),
        None => format!("{stem}{suffix}"),
    };
    src.parent().unwrap_or(Path::new(".")).join(name)
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => absolute(a) == absolute(b),
    }
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    }
}

/// A temporary file beside the target, so the eventual rename is on the same filesystem and is
/// therefore atomic. A temp file in /tmp would make it a copy across devices, which is not.
pub fn temporary_sibling(path: &Path, keep_extension: bool) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let directory = absolute(path)
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let extension = path.extension().and_then(|e| e.to_str());
    let suffix = match (keep_extension, extension) {
        (true, Some(ext)) => format!(".{ext}"),
        _ => ".tmp".to_string(),
    };
    // No tempfile crate: a counter plus process id plus O_EXCL is the same guarantee in ten lines.
    // Only the start of a long name goes in, so that it cannot push the whole over the limit.
    let stem: String = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("out")
        .chars()
        .take(40)
        .collect();
    for _ in 0..4096u32 {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let candidate =
            directory.join(format!(".{stem}.snitch-{}-{n}{suffix}", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", directory.display())),
        }
    }
    Err("could not create a temporary file".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_in_a_file_name_is_found() {
        for (name, date) in [
            ("IMG_20260714_182241", Some("2026-07-14")),
            ("Screenshot 2026-07-14 at 18.22", Some("2026-07-14")),
            ("PXL_20260714_182241123", Some("2026-07-14")),
            ("20269914", None),
            ("DSC01234", None),
            ("holiday", None),
        ] {
            assert_eq!(date_in(name).as_deref(), date, "{name}");
        }
    }
}
