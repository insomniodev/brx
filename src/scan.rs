//! Walking a directory and tallying its files by language.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ignore::{DirEntry, ParallelVisitor, ParallelVisitorBuilder, WalkBuilder, WalkState};
use serde::Serialize;

use crate::language::{self, Language};

/// Totals for one language.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Stats {
    /// Number of files.
    pub files: u64,
    /// Physical lines, counting blank lines and comments.
    pub lines: u64,
    /// Size in bytes.
    pub bytes: u64,
}

impl Stats {
    /// Add `other` to these totals.
    pub fn add(&mut self, other: Stats) {
        self.files += other.files;
        self.lines += other.lines;
        self.bytes += other.bytes;
    }
}

/// A problem that left something out of the totals without stopping the scan.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Warning {
    /// The walk could not read a directory or parse an ignore rule. The
    /// message comes from the walker and already names the path.
    Walk(String),
    /// A recognized file could not be read.
    Unreadable {
        /// The file that was left out.
        path: PathBuf,
        /// Why reading it failed.
        reason: String,
    },
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Warning::Walk(message) => write!(f, "{message}"),
            Warning::Unreadable { path, reason } => write!(f, "{}: {reason}", path.display()),
        }
    }
}

/// Everything the walk found.
#[derive(Debug)]
pub struct Scan {
    /// Per-language totals, in no particular order.
    pub languages: Vec<(&'static Language, Stats)>,
    /// Files that matched no known language.
    pub unrecognized: u64,
    /// Problems met along the way, sorted so they print the same every run.
    pub warnings: Vec<Warning>,
}

/// Walk `root` on several threads, skipping hidden and ignored files, and
/// tally every recognized file by language.
pub fn scan(root: &Path) -> Scan {
    // Honor `.gitignore` even when `root` is not inside a git repository.
    let walker = WalkBuilder::new(root).require_git(false).build_parallel();

    let shared = Mutex::new(Tally::default());
    walker.visit(&mut VisitorBuilder { shared: &shared });
    // `visit` returns once every thread has finished and dropped its
    // `Visitor`, and dropping one merges its tally: `shared` is now complete.
    shared
        .into_inner()
        .expect("a walker thread panicked")
        .into_scan()
}

/// Running totals, kept per thread and merged when each thread finishes.
#[derive(Default)]
struct Tally {
    totals: HashMap<&'static str, (&'static Language, Stats)>,
    unrecognized: u64,
    warnings: Vec<Warning>,
}

impl Tally {
    /// Count one entry from the walk, or note why it could not be counted.
    fn record(&mut self, entry: Result<DirEntry, ignore::Error>) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                self.warnings.push(Warning::Walk(error.to_string()));
                return;
            }
        };
        // An entry can arrive intact and still carry a problem: a directory
        // whose ignore file has a rule that could not be parsed.
        if let Some(error) = entry.error() {
            self.warnings.push(Warning::Walk(error.to_string()));
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            return;
        }
        match measure(entry.path()) {
            Ok(Some((language, stats))) => self.add(language, stats),
            Ok(None) => self.unrecognized += 1,
            Err(error) => self.warnings.push(Warning::Unreadable {
                path: entry.into_path(),
                reason: error.to_string(),
            }),
        }
    }

    /// Add `stats` to the running total for `language`.
    fn add(&mut self, language: &'static Language, stats: Stats) {
        let (_, total) = self
            .totals
            .entry(language.name)
            .or_insert((language, Stats::default()));
        total.add(stats);
    }

    /// Fold another thread's tally into this one.
    fn merge(&mut self, other: Tally) {
        for (language, stats) in other.totals.into_values() {
            self.add(language, stats);
        }
        self.unrecognized += other.unrecognized;
        self.warnings.extend(other.warnings);
    }

    /// Consume the finished tally and turn it into the public result.
    fn into_scan(mut self) -> Scan {
        // Threads finish in any order; sort so warnings print the same every run.
        self.warnings.sort();
        Scan {
            languages: self.totals.into_values().collect(),
            unrecognized: self.unrecognized,
            warnings: self.warnings,
        }
    }
}

/// Hands each walker thread its own [`Visitor`].
struct VisitorBuilder<'s> {
    shared: &'s Mutex<Tally>,
}

impl<'s> ParallelVisitorBuilder<'s> for VisitorBuilder<'s> {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(Visitor {
            tally: Tally::default(),
            shared: self.shared,
        })
    }
}

/// Tallies one thread's entries, then merges them into the shared total.
struct Visitor<'s> {
    tally: Tally,
    shared: &'s Mutex<Tally>,
}

impl ParallelVisitor for Visitor<'_> {
    fn visit(&mut self, entry: Result<DirEntry, ignore::Error>) -> WalkState {
        self.tally.record(entry);
        WalkState::Continue
    }
}

impl Drop for Visitor<'_> {
    fn drop(&mut self) {
        let tally = std::mem::take(&mut self.tally);
        // A poisoned lock means another thread panicked; `scan` reports that.
        if let Ok(mut shared) = self.shared.lock() {
            shared.merge(tally);
        }
    }
}

/// Identify one file's language and measure it, or `None` if it is unrecognized.
fn measure(path: &Path) -> io::Result<Option<(&'static Language, Stats)>> {
    let by_name = language::from_path(path);
    // Only a file without an extension may still be a `#!` script; skip opening the rest.
    if by_name.is_none() && path.extension().is_some() {
        return Ok(None);
    }
    let mut reader = BufReader::new(File::open(path)?);
    let language = match by_name {
        Some(language) => Some(language),
        None => detect_shebang(&mut reader)?,
    };
    let Some(language) = language else {
        return Ok(None);
    };
    let (lines, bytes) = count_lines(reader)?;
    Ok(Some((
        language,
        Stats {
            files: 1,
            lines,
            bytes,
        },
    )))
}

/// Peek at the first line without consuming it, and detect a `#!` interpreter.
fn detect_shebang(reader: &mut BufReader<File>) -> io::Result<Option<&'static Language>> {
    let buffer = reader.fill_buf()?;
    if !buffer.starts_with(b"#!") {
        return Ok(None);
    }
    let end = buffer
        .iter()
        .position(|&b| b == b'\n')
        .unwrap_or(buffer.len());
    Ok(std::str::from_utf8(&buffer[..end])
        .ok()
        .and_then(language::from_shebang))
}

/// Count lines and bytes; a final line without a trailing newline still counts.
fn count_lines(mut reader: impl Read) -> io::Result<(u64, u64)> {
    let mut buffer = [0u8; 64 * 1024];
    let (mut lines, mut bytes) = (0u64, 0u64);
    let mut last = b'\n';
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let chunk = &buffer[..read];
        lines += chunk.iter().filter(|&&b| b == b'\n').count() as u64;
        bytes += read as u64;
        last = chunk[read - 1];
    }
    if last != b'\n' {
        lines += 1;
    }
    Ok((lines, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_lines_with_and_without_trailing_newline() {
        assert_eq!(count_lines(&b""[..]).unwrap(), (0, 0));
        assert_eq!(count_lines(&b"a\nb\n"[..]).unwrap(), (2, 4));
        assert_eq!(count_lines(&b"a\nb"[..]).unwrap(), (2, 3));
        assert_eq!(count_lines(&b"\n\n"[..]).unwrap(), (2, 2));
    }

    #[test]
    fn warnings_come_out_sorted_whatever_order_threads_merged_in() {
        let unreadable = |path: &str| Warning::Unreadable {
            path: PathBuf::from(path),
            reason: String::from("denied"),
        };
        let mut tally = Tally::default();
        for warning in [unreadable("b.rs"), Warning::Walk("z".into())] {
            tally.warnings.push(warning);
        }
        let mut other = Tally::default();
        for warning in [unreadable("a.rs"), Warning::Walk("y".into())] {
            other.warnings.push(warning);
        }
        tally.merge(other);
        assert_eq!(
            tally.into_scan().warnings,
            [
                Warning::Walk("y".into()),
                Warning::Walk("z".into()),
                unreadable("a.rs"),
                unreadable("b.rs"),
            ]
        );
    }

    #[test]
    fn merging_adds_totals_per_language() {
        let rust = language::from_path(Path::new("a.rs")).unwrap();
        let stats = |files, lines, bytes| Stats {
            files,
            lines,
            bytes,
        };
        let mut tally = Tally::default();
        tally.add(rust, stats(1, 10, 100));
        let mut other = Tally::default();
        other.add(rust, stats(2, 5, 50));
        other.unrecognized = 3;
        tally.merge(other);

        let scan = tally.into_scan();
        let [(language, total)] = scan.languages[..] else {
            panic!("expected one language, got {:?}", scan.languages);
        };
        assert_eq!(language.name, "Rust");
        assert_eq!((total.files, total.lines, total.bytes), (3, 15, 150));
        assert_eq!(scan.unrecognized, 3);
    }
}
