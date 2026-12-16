//! The session files as the app reaches them through `ainum app-server`: listed, read, appended to,
//! given a title and moved to the trash, a whole file at a time.
//!
//! The command line keeps appending to the same files while the app works on them, so nothing here
//! rewrites a file: lines are only added at the end (the file is opened for appending, so a line the
//! command line adds at the same moment is never overwritten). A file's revision,
//! `"<mtime in ms since the Unix epoch>:<size>"`, tells a client whether the file is still the one it
//! read; it is the stamp the app already kept for these files.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::session::{Record, valid_id};

/// The largest text one append takes.
pub const MAX_APPEND: usize = 32 * 1024 * 1024;

/// The folder deleted sessions are moved to, inside the sessions folder.
pub const TRASH: &str = ".trash";

/// When a file was last changed and how long it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// mtime in ms since the Unix epoch (floored, as the app computes it)
    pub modified: i64,
    pub size: u64,
}

impl Stamp {
    fn of(meta: &fs::Metadata) -> Stamp {
        Stamp { modified: meta.modified().map(millis).unwrap_or(0), size: meta.len() }
    }

    /// The revision: `"<modified>:<size>"`.
    pub fn revision(&self) -> String {
        format!("{}:{}", self.modified, self.size)
    }
}

/// [t] in ms since the Unix epoch, cut toward zero like the app's `millisecondsSinceEpoch`.
fn millis(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// Why a request on a session file was not done.
#[derive(Debug)]
pub enum Error {
    /// The file is no longer the one the request named; this is how it is now (none: no file).
    Conflict(Option<Stamp>),
    /// The text is not JSONL of objects (or the file is not UTF-8).
    Invalid(String),
    /// Reading or writing failed.
    Io(String),
}

fn io_error(path: &Path, e: std::io::Error) -> Error {
    Error::Io(format!("{}: {e}", path.display()))
}

/// The file of session [id] in [dir]. The id must be valid (see [valid_id]).
pub fn file_of(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.jsonl"))
}

/// The stamp of the file at [path], or none when there is no file.
pub fn stamp(path: &Path) -> Result<Option<Stamp>, Error> {
    match fs::metadata(path) {
        Ok(meta) => Ok(Some(Stamp::of(&meta))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(path, e)),
    }
}

/// Every session file directly in [dir] (`<valid id>.jsonl`, regular files only; not the trash, not
/// sub-folders), by id. A missing folder has none. Only looks at the files' metadata.
pub fn scan(dir: &Path) -> Result<HashMap<String, Stamp>, Error> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(io_error(dir, e)),
    };
    let mut out = HashMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".jsonl")) else { continue };
        if !valid_id(id) || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        // a file removed between the listing and this look is simply not there
        if let Ok(meta) = entry.metadata() {
            out.insert(id.to_string(), Stamp::of(&meta));
        }
    }
    Ok(out)
}

/// The whole text of session [id] and the stamp that goes with exactly that text, or none when there
/// is no file. A file that is not UTF-8 is [Error::Invalid].
pub fn read(dir: &Path, id: &str) -> Result<Option<(String, Stamp)>, Error> {
    let path = file_of(dir, id);
    let mut file = match File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(&path, e)),
    };
    let stamp = Stamp::of(&file.metadata().map_err(|e| io_error(&path, e))?);
    // only as much as the file held when it was stamped: a line appended meanwhile belongs to the
    // next revision, which the watcher then announces
    let mut bytes = Vec::with_capacity(usize::try_from(stamp.size).unwrap_or(0));
    (&mut file).take(stamp.size).read_to_end(&mut bytes).map_err(|e| io_error(&path, e))?;
    if (bytes.len() as u64) < stamp.size {
        // the file got shorter while it was read: it was rewritten, so its stamp says nothing
        return Err(Error::Io(format!("{}: changed while it was read", path.display())));
    }
    let text = String::from_utf8(bytes).map_err(|_| Error::Invalid(format!("{} is not UTF-8", path.display())))?;
    Ok(Some((text, stamp)))
}

/// The non-empty lines of [text], each checked to be one JSON object, ready to write (each ends in
/// `\n`). Nothing is written when one of them is not.
pub fn checked_lines(text: &str) -> Result<String, Error> {
    if text.len() > MAX_APPEND {
        return Err(Error::Invalid(format!("the text is larger than {} MiB", MAX_APPEND / (1024 * 1024))));
    }
    let mut out = String::with_capacity(text.len() + 1);
    for (n, line) in text.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(serde_json::Value::Object(_)) => {}
            Ok(_) => return Err(Error::Invalid(format!("line {} is not a JSON object", n + 1))),
            Err(e) => return Err(Error::Invalid(format!("line {} is not JSON: {e}", n + 1))),
        }
        out.push_str(line);
        out.push('\n');
    }
    if out.is_empty() {
        return Err(Error::Invalid("there are no lines to add".into()));
    }
    Ok(out)
}

/// Adds the lines of [text] to the end of session [id], if the file is still at revision [base]
/// (none: there must be no file yet; the folder and the file are then made). Returns the file's stamp
/// after the write.
pub fn append(dir: &Path, id: &str, text: &str, base: Option<&str>) -> Result<Stamp, Error> {
    let lines = checked_lines(text)?;
    let path = file_of(dir, id);
    let mut options = OpenOptions::new();
    options.read(true).append(true);
    if base.is_none() {
        fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        // made here and only here: a file someone else made first is a conflict
        options.create_new(true);
    }
    let file = match options.open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(Error::Conflict(stamp(&path)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::Conflict(None)),
        Err(e) => return Err(io_error(&path, e)),
    };
    add_lines(&path, file, &lines, base.map_or(Expect::New, Expect::Revision))
}

/// Adds a title record (the command line's own [Record::Title]) to session [id] when its file is there.
/// Returns the file's stamp after the write, or none (nothing written) when there is no file.
pub fn rename(dir: &Path, id: &str, title: &str) -> Result<Option<Stamp>, Error> {
    let path = file_of(dir, id);
    let file = match OpenOptions::new().read(true).append(true).open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(&path, e)),
    };
    let mut line = serde_json::to_string(&Record::Title { title: title.to_string() }).map_err(|e| Error::Io(e.to_string()))?;
    line.push('\n');
    // no base revision: a title record is always safe to add
    add_lines(&path, file, &line, Expect::Any).map(Some)
}

/// What the file must be before lines are added to it.
enum Expect<'a> {
    /// Just made here, so empty.
    New,
    /// At this revision.
    Revision(&'a str),
    /// Anything.
    Any,
}

/// Writes [lines] (each ending in `\n`) at the end of the open [file], after a `\n` when the file does
/// not end with one, if the file is as [expect] says (checked right before the write).
fn add_lines(path: &Path, mut file: File, lines: &str, expect: Expect) -> Result<Stamp, Error> {
    let before = Stamp::of(&file.metadata().map_err(|e| io_error(path, e))?);
    let fits = match expect {
        Expect::New => before.size == 0,
        Expect::Revision(base) => base == before.revision(),
        Expect::Any => true,
    };
    if !fits {
        return Err(Error::Conflict(Some(before)));
    }
    let mut bytes = Vec::with_capacity(lines.len() + 1);
    if before.size > 0 {
        let mut last = [0u8; 1];
        file.seek(SeekFrom::Start(before.size - 1)).map_err(|e| io_error(path, e))?;
        file.read_exact(&mut last).map_err(|e| io_error(path, e))?;
        if last[0] != b'\n' {
            bytes.push(b'\n');
        }
    }
    bytes.extend_from_slice(lines.as_bytes());
    // one write in append mode: it lands at the end of the file whatever was added meanwhile
    file.write_all(&bytes).map_err(|e| io_error(path, e))?;
    drop(file);
    let mut after = stamp(path)?.ok_or_else(|| Error::Io(format!("{}: gone after the write", path.display())))?;
    let expected = before.size + bytes.len() as u64;
    if after.size != expected {
        // someone else added to the file between the check and this write: the revision given back
        // names the file as this write alone would have left it, so it matches no real revision and
        // the client reads the file again (and the watcher announces it)
        after.size = expected;
    }
    Ok(after)
}

/// Moves session [id] (its file and its folder of file backups) into [TRASH] in [dir]. A name that
/// is taken there gets the time in ms as a prefix (`<ms>-<name>`). Returns whether the file was there.
pub fn delete(dir: &Path, id: &str) -> Result<bool, Error> {
    let trash = dir.join(TRASH);
    let prefix = millis(SystemTime::now());
    let mut deleted = false;
    for (name, is_file) in [(format!("{id}.jsonl"), true), (id.to_string(), false)] {
        let from = dir.join(&name);
        let Ok(meta) = fs::symlink_metadata(&from) else { continue };
        if !(if is_file { meta.is_file() } else { meta.is_dir() }) {
            continue;
        }
        fs::create_dir_all(&trash).map_err(|e| io_error(&trash, e))?;
        let mut to = trash.join(&name);
        let mut n = prefix;
        while fs::symlink_metadata(&to).is_ok() {
            to = trash.join(format!("{n}-{name}"));
            n += 1;
        }
        fs::rename(&from, &to).map_err(|e| io_error(&from, e))?;
        deleted |= is_file;
    }
    Ok(deleted)
}
